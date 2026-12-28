//! PDF dönüşümü. Office, gömülü motor hata verdiğinde kullanılır.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::embedded_pdf;

pub(crate) struct TempFolder(PathBuf);

impl TempFolder {
    pub(crate) fn in_dir(parent: &Path, prefix: &str) -> io::Result<Self> {
        fs::create_dir_all(parent)?;
        for _ in 0..16 {
            let path = parent.join(format!("{prefix}{}", Uuid::new_v4().simple()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Geçici klasör oluşturulamadı.",
        ))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        secure_wipe_dir(&self.0);
    }
}

fn secure_wipe_file(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.file_type().is_symlink() && meta.is_file() {
            let len = usize::try_from(meta.len()).unwrap_or(0).min(64 * 1024 * 1024);
            if len > 0 {
                if let Ok(mut f) = fs::OpenOptions::new().write(true).open(path) {
                    let zeros = [0u8; 64 * 1024];
                    let mut remaining = len;
                    while remaining > 0 {
                        let chunk = remaining.min(zeros.len());
                        if f.write_all(&zeros[..chunk]).is_err() {
                            break;
                        }
                        remaining -= chunk;
                    }
                }
            }
        }
    }
    let _ = fs::remove_file(path);
}

fn secure_wipe_dir(root: &Path) {
    let Ok(meta) = fs::symlink_metadata(root) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_dir() {
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(m) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if m.file_type().is_symlink() {
                    continue;
                }
                if m.is_dir() {
                    stack.push(path);
                } else if m.is_file() {
                    secure_wipe_file(&path);
                }
            }
        }
        let _ = fs::remove_dir_all(root);
    } else {
        secure_wipe_file(root);
    }
}

/// Önceki beklenmedik kapanmadan kalmış olabilecek `.uzlastirma-pdf-*` geçici klasörlerini temizler.
fn clean_stale_pdf_temps(parent: &Path) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(".uzlastirma-pdf-") {
            let path = entry.path();
            if path.is_dir() {
                secure_wipe_dir(&path);
            }
        }
    }
}

/// Hassas dava belgelerinin sistem `%TEMP%` klasörüne sızmaması için geçici klasörü mümkünse
/// hedef belge klasörünün içinde oluşturur; yalnızca yazılamazsa sistem geçici klasörüne düşer.
pub(crate) fn create_pdf_stage(targets: &[(usize, PathBuf)]) -> io::Result<TempFolder> {
    if let Some((_, first_dir)) = targets.first() {
        clean_stale_pdf_temps(first_dir);
        if let Ok(folder) = TempFolder::in_dir(first_dir, ".uzlastirma-pdf-") {
            return Ok(folder);
        }
    }
    TempFolder::in_dir(&std::env::temp_dir(), "uzlastirma-pdf-")
}

#[derive(Debug, Clone, Default)]
pub struct PdfConversionResult {
    pub succeeded: bool,
    pub output_path: Option<String>,
    pub errors: Vec<String>,
    pub missing_fonts: Vec<String>,
}

impl PdfConversionResult {
    fn failure(message: impl Into<String>) -> Self {
        Self { errors: vec![message.into()], ..Self::default() }
    }
}

pub struct PdfConverter {
    office_fallback: bool,
    office_timeout: Duration,
}

impl Default for PdfConverter {
    fn default() -> Self {
        Self { office_fallback: true, office_timeout: Duration::from_secs(60) }
    }
}

impl PdfConverter {
    pub fn embedded_only() -> Self {
        Self { office_fallback: false, ..Self::default() }
    }

    pub fn convert(&self, docx: &Path, directory: &Path) -> PdfConversionResult {
        self.convert_many(&[(docx, directory)], &AtomicBool::new(false)).pop().unwrap_or_default()
    }

    /// Sonuçlar girişlerle aynı sıradadır. Bir belgenin hatası diğerlerini durdurmaz.
    pub fn convert_many<P: AsRef<Path>>(
        &self,
        jobs: &[(P, P)],
        cancelled: &AtomicBool,
    ) -> Vec<PdfConversionResult> {
        let mut results = vec![PdfConversionResult::default(); jobs.len()];
        let mut documents = Vec::new();
        let mut targets = Vec::new();
        for (index, (docx, directory)) in jobs.iter().enumerate() {
            let paths = prepare_paths(docx.as_ref(), directory.as_ref());
            match paths {
                Ok((docx, directory)) => {
                    documents.push(docx);
                    targets.push((index, directory));
                }
                Err(error) => results[index] = PdfConversionResult::failure(error),
            }
        }
        if documents.is_empty() || cancelled.load(Ordering::Relaxed) {
            return results;
        }
        let temp = match create_pdf_stage(&targets) {
            Ok(temp) => temp,
            Err(error) => {
                for (index, _) in targets {
                    results[index] = PdfConversionResult::failure(format!("PDF klasörü hazırlanamadı. {error}"));
                }
                return results;
            }
        };
        let rendered = embedded_pdf::convert_batch(temp.path(), documents.clone(), cancelled);
        for (batch_index, ((index, directory), (docx, outcome))) in
            targets.into_iter().zip(documents.into_iter().zip(rendered)).enumerate()
        {
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
            let pdf = temp.path().join(format!("{batch_index}.pdf"));
            let result = match outcome {
                Ok(rendered) if is_pdf(&pdf) => publish_pdf(&pdf, &docx, &directory, rendered.fonts),
                other => {
                    let error = other.err().unwrap_or_else(|| "Gömülü motor geçerli PDF üretmedi.".to_string());
                    if self.office_fallback {
                        self.office_pdf(&docx, &directory, cancelled)
                            .map_err(|fallback| format!("{error}\n{fallback}"))
                    } else {
                        Err(error)
                    }
                }
            };
            results[index] = result.unwrap_or_else(PdfConversionResult::failure);
        }
        results
    }

    fn office_pdf(
        &self,
        docx: &Path,
        directory: &Path,
        cancelled: &AtomicBool,
    ) -> Result<PdfConversionResult, String> {
        let temp = TempFolder::in_dir(directory, ".uzlastirma-office-")
            .map_err(|error| error.to_string())?;
        let pdf = temp.path().join(docx.file_name().unwrap_or_default()).with_extension("pdf");
        let start = Instant::now();
        let libreoffice = run_office(
            &mut libreoffice_command(&temp, docx),
            &temp,
            self.office_timeout,
            cancelled,
            "LibreOffice",
        );
        if libreoffice.is_ok() && is_pdf(&pdf) {
            return publish_pdf(&pdf, docx, directory, Vec::new());
        }
        let remaining = self.office_timeout.saturating_sub(start.elapsed());
        if cancelled.load(Ordering::Relaxed) || remaining.is_zero() {
            return Err(libreoffice.err().unwrap_or_else(|| "PDF dönüşümü tamamlanamadı.".to_string()));
        }
        let _ = fs::remove_file(&pdf);
        word_pdf(&temp, docx, &pdf, remaining, cancelled)?;
        if !is_pdf(&pdf) {
            return Err("Word geçerli PDF üretmedi. DOCX korundu.".to_string());
        }
        publish_pdf(&pdf, docx, directory, Vec::new())
    }
}

fn prepare_paths(docx: &Path, directory: &Path) -> Result<(PathBuf, PathBuf), String> {
    let docx = std::path::absolute(docx).map_err(|error| error.to_string())?;
    let directory = std::path::absolute(directory).map_err(|error| error.to_string())?;
    reject_links(&docx)?;
    reject_links(&directory)?;
    if !docx.is_file() {
        return Err(format!("DOCX bulunamadı. {}", docx.display()));
    }
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    Ok((docx, directory))
}

fn reject_links(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors() {
        let Ok(metadata) = fs::symlink_metadata(ancestor) else { continue };
        let link = metadata.file_type().is_symlink();
        #[cfg(windows)]
        let link = {
            use std::os::windows::fs::MetadataExt;
            link || metadata.file_attributes() & 0x400 != 0
        };
        if link {
            return Err(format!("Belge yolunda sembolik bağlantı kullanılamaz. {}", ancestor.display()));
        }
    }
    Ok(())
}

fn is_pdf(path: &Path) -> bool {
    let mut header = [0; 5];
    File::open(path).and_then(|mut file| file.read_exact(&mut header)).is_ok() && &header == b"%PDF-"
}

fn publish_pdf(
    fresh: &Path,
    docx: &Path,
    directory: &Path,
    missing_fonts: Vec<String>,
) -> Result<PdfConversionResult, String> {
    let stem = docx.file_stem().unwrap_or_default().to_string_lossy();
    let mut input = File::open(fresh).map_err(|error| error.to_string())?;
    for attempt in 0..100 {
        let target = if attempt == 0 {
            directory.join(format!("{stem}.pdf"))
        } else {
            directory.join(format!("{stem}_{}.pdf", Uuid::new_v4().simple()))
        };
        let mut output = match File::options().write(true).create_new(true).open(&target) {
            Ok(output) => output,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        };
        let copy = io::copy(&mut input, &mut output);
        drop(output);
        if let Err(error) = copy {
            let _ = fs::remove_file(&target);
            return Err(error.to_string());
        }
        return Ok(PdfConversionResult {
            succeeded: true,
            output_path: Some(target.to_string_lossy().into_owned()),
            errors: Vec::new(),
            missing_fonts,
        });
    }
    Err("PDF adı ayrılamadı. DOCX korundu.".to_string())
}

pub(crate) fn hidden(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
}

pub(crate) enum ProcessExit {
    Completed(ExitStatus),
    TimedOut,
    Cancelled,
    Failed(io::Error),
}

impl ProcessExit {
    pub(crate) fn message(&self, name: &str) -> String {
        match self {
            Self::Completed(status) => format!("{name} hata ile kapandı ({status})."),
            Self::TimedOut => format!("{name} izin verilen sürede tamamlanamadı."),
            Self::Cancelled => "Belge üretimi iptal edildi.".to_string(),
            Self::Failed(error) => format!("{name} çalıştırılamadı. {error}"),
        }
    }
}

pub(crate) fn wait_for(
    mut child: Child,
    timeout: Duration,
    cancelled: &AtomicBool,
    process_tree: bool,
) -> ProcessExit {
    let start = Instant::now();
    let result = loop {
        if cancelled.load(Ordering::Relaxed) {
            break ProcessExit::Cancelled;
        }
        if start.elapsed() >= timeout {
            break ProcessExit::TimedOut;
        }
        match child.try_wait() {
            Ok(Some(status)) => return ProcessExit::Completed(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(error) => break ProcessExit::Failed(error),
        }
    };
    #[cfg(windows)]
    if process_tree {
        let mut command = Command::new(system_tool("System32\\taskkill.exe", "taskkill.exe"));
        command.args(["/F", "/T", "/PID"]).arg(child.id().to_string());
        let _ = hidden(&mut command).status();
    }
    #[cfg(not(windows))]
    let _ = process_tree;
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn run_office(
    command: &mut Command,
    stage: &TempFolder,
    timeout: Duration,
    cancelled: &AtomicBool,
    name: &str,
) -> Result<(), String> {
    let error_path = stage.path().join("office-error.txt");
    let error_log = File::create(&error_path).map_err(|error| error.to_string())?;
    let child = hidden(command).stderr(error_log).spawn()
        .map_err(|error| format!("{name} başlatılamadı. {error}"))?;
    let exit = wait_for(child, timeout, cancelled, true);
    if matches!(exit, ProcessExit::Completed(status) if status.success()) {
        return Ok(());
    }
    let detail = fs::read_to_string(error_path).unwrap_or_default();
    Err(format!("{} {}", exit.message(name), detail.trim()))
}

fn libreoffice_command(stage: &TempFolder, docx: &Path) -> Command {
    let path = stage.path();
    let exe = if cfg!(windows) {
        ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"].into_iter()
            .filter_map(std::env::var_os)
            .map(|root| PathBuf::from(root).join("LibreOffice/program/soffice.com"))
            .find(|file| file.is_file())
            .unwrap_or_else(|| PathBuf::from("soffice.exe"))
    } else {
        PathBuf::from("soffice")
    };
    let profile = path.join("profile").to_string_lossy().replace('\\', "/").replace('%', "%25")
        .replace('#', "%23").replace(' ', "%20");
    let mut command = Command::new(exe);
    command.current_dir(path)
        .arg(format!("-env:UserInstallation=file:///{}", profile.trim_start_matches('/')))
        .args(["--headless", "--convert-to", "pdf", "--outdir"]).arg(path).arg(docx)
        .env("TEMP", path).env("TMP", path).env("TMPDIR", path)
        .env("HOME", path).env("USERPROFILE", path)
        .env("XDG_CONFIG_HOME", path).env("XDG_CACHE_HOME", path).env("XDG_DATA_HOME", path)
        .env("APPDATA", path).env("LOCALAPPDATA", path);
    command
}

#[cfg(windows)]
fn system_tool(relative: &str, fallback: &str) -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join(relative))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(fallback))
}

#[cfg(windows)]
fn word_pdf(stage: &TempFolder, docx: &Path, pdf: &Path, timeout: Duration, cancelled: &AtomicBool) -> Result<(), String> {
    let script = stage.path().join("word-export.ps1");
    fs::write(&script, WORD_EXPORT_SCRIPT).map_err(|error| error.to_string())?;
    let mut command = Command::new(system_tool(
        "System32\\WindowsPowerShell\\v1.0\\powershell.exe",
        "powershell.exe",
    ));
    command.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script).arg(docx).arg(pdf);
    let result = run_office(&mut command, stage, timeout, cancelled, "Microsoft Word");
    if result.is_err() {
        stop_owned_word(&stage.path().join("word-process.txt"));
    }
    result
}

#[cfg(windows)]
fn stop_owned_word(record: &Path) {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, id: u32) -> *mut c_void;
        fn GetProcessTimes(handle: *mut c_void, created: *mut FileTime, exit: *mut FileTime,
            kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn TerminateProcess(handle: *mut c_void, exit_code: u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    let Ok(record) = fs::read_to_string(record) else { return };
    let Some((pid, created)) = record.split_once(' ') else { return };
    let (Ok(pid), Ok(created)) = (pid.parse::<u32>(), created.trim().parse::<u64>()) else { return };
    // Word COM süreci PowerShell'in çocuğu değildir. PID'nin tekrar kullanılmış olabileceğini denetle.
    unsafe {
        let handle = OpenProcess(0x1001, 0, pid); // QUERY_LIMITED_INFORMATION | TERMINATE
        if !handle.is_null() {
            let (mut birth, mut exit, mut kernel, mut user) = Default::default();
            if GetProcessTimes(handle, &mut birth, &mut exit, &mut kernel, &mut user) != 0
                && (u64::from(birth.high) << 32 | u64::from(birth.low)) == created
            {
                TerminateProcess(handle, 1);
            }
            CloseHandle(handle);
        }
    }
}

#[cfg(not(windows))]
fn word_pdf(_: &TempFolder, _: &Path, _: &Path, _: Duration, _: &AtomicBool) -> Result<(), String> {
    Err("Word veya LibreOffice ile PDF üretilemedi. DOCX korundu.".to_string())
}

#[cfg(windows)]
const WORD_EXPORT_SCRIPT: &str = r#"param([string]$DocxPath, [string]$PdfPath)
$ErrorActionPreference = 'Stop'
$mutex = [Threading.Mutex]::new($false, 'Local\UzlastirmaWordPdfExport')
$locked = $false
$word = $null
$doc = $null
$owned = $false
try {
    try { $locked = $mutex.WaitOne() } catch [Threading.AbandonedMutexException] { $locked = $true }
    $existing = @(Get-Process WINWORD -ErrorAction SilentlyContinue | ForEach-Object Id)
    $word = New-Object -ComObject Word.Application
    $instances = @(Get-CimInstance Win32_Process -Filter "Name='WINWORD.EXE'" | Where-Object {
        $_.ProcessId -notin $existing -and $_.CommandLine -match '(?i)[-/]Embedding\b'
    })
    $owned = $instances.Count -eq 1 -and $word.UserControl -eq $false
    if (-not $owned) { throw 'Word PDF export needs a separate Word instance.' }
    $process = Get-Process -Id $instances[0].ProcessId
    $stamp = '{0} {1}' -f $process.Id, $process.StartTime.ToFileTimeUtc()
    [IO.File]::WriteAllText((Join-Path $PSScriptRoot 'word-process.txt'), $stamp)
    $word.Visible = $false
    $word.DisplayAlerts = 0
    $word.AutomationSecurity = 3
    $doc = $word.Documents.Open($DocxPath, $false, $true, $false)
    $doc.ExportAsFixedFormat($PdfPath, 17, $false, 0)
} finally {
    if ($doc) {
        try { $doc.Close(0) } catch {}
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($doc)
    }
    if ($word) {
        try { if ($owned) { $word.Quit() } } catch {}
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word)
    }
    if ($locked) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_input_does_not_create_output_directory() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("cikti");
        let result = PdfConverter::embedded_only().convert(&temp.path().join("eksik.docx"), &directory);
        assert!(!result.succeeded);
        assert!(!directory.exists());
    }

    #[test]
    fn publishing_preserves_an_existing_pdf() {
        let temp = tempfile::tempdir().unwrap();
        let fresh = temp.path().join("taslak.pdf");
        let existing = temp.path().join("belge.pdf");
        fs::write(&fresh, b"%PDF-yeni").unwrap();
        fs::write(&existing, b"%PDF-onceki").unwrap();
        let result = publish_pdf(&fresh, Path::new("belge.docx"), temp.path(), Vec::new()).unwrap();
        assert_eq!(fs::read(existing).unwrap(), b"%PDF-onceki");
        assert_eq!(fs::read(result.output_path.unwrap()).unwrap(), b"%PDF-yeni");
    }

    #[test]
    fn pdf_stage_stays_inside_target_directory_and_wipes_on_drop() {
        let temp = tempfile::tempdir().unwrap();
        let target_dir = temp.path().join("Dosyalar").join("Uzl.No.2026-1");
        fs::create_dir_all(&target_dir).unwrap();
        let stage_path = {
            let stage = create_pdf_stage(&[(0, target_dir.clone())]).unwrap();
            assert!(
                stage.path().starts_with(&target_dir),
                "PDF geçici klasörü hedef klasörde kalmalı: {:?}",
                stage.path()
            );
            fs::write(stage.path().join("0.pdf"), b"%PDF-gizli-belge").unwrap();
            stage.path().to_path_buf()
        };
        assert!(!stage_path.exists(), "Drop sonrası geçici klasör silinmeli");
    }
}

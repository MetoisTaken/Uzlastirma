//! Üretilen belgelerin taslak klasöründen son yerine taşınması.
//!
//! Kural: son yerdeki belge hiçbir anda eksik kalmaz. Önce eski belgenin kopyası alınır, sonra
//! yeni belge tek adımda üzerine taşınır. Herhangi bir adım başarısız olursa (dosya başka bir
//! programda açık, disk dolu, veritabanı yazılamadı) eski belgeler geri konur. Geri koyma da
//! başarısız olursa taslak klasörü silinmez; eski kopya orada kalır ve yeri bildirilir.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use uuid::Uuid;
use uzlastirma_persistence::backup::sha256_file;
use uzlastirma_persistence::reject_links;

/// Word ve PDF dosyalarının onay anındaki içeriği.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ContentStamp {
    docx: Option<String>,
    pdf: Option<String>,
}

pub fn content_stamp(path: &Path) -> ContentStamp {
    ContentStamp { docx: file_stamp(path), pdf: file_stamp(&path.with_extension("pdf")) }
}

fn file_stamp(path: &Path) -> Option<String> {
    if path.is_file() {
        // Okunamayan dosya "yok" sayılmaz; aksi hâlde sessizce üzerine yazılırdı.
        Some(sha256_file(path).unwrap_or_else(|_| "okunamadı".to_string()))
    } else {
        None
    }
}

enum Undo {
    /// `backup` içeriğini `original` yerine geri koyar.
    Restore { original: PathBuf, backup: PathBuf },
    /// Daha önce var olmayan yeni dosyayı kaldırır.
    Remove(PathBuf),
}

pub struct PendingDocument {
    target: PathBuf,
    stage: PathBuf,
    expected: ContentStamp,
    undo: Vec<Undo>,
    pdf: Option<PathBuf>,
    kept_pdf: Option<PathBuf>,
    committed: bool,
}

impl PendingDocument {
    pub fn new(target: &Path, expected: ContentStamp) -> Result<Self, String> {
        reject_links(target)?;
        let parent = target.parent().ok_or_else(|| "Belge klasörü geçersiz.".to_string())?;
        fs::create_dir_all(parent).map_err(|e| describe(&e, parent))?;
        let stage = parent.join(format!(".uzlastirma-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&stage).map_err(|e| describe(&e, &stage))?;
        Ok(Self {
            target: target.to_path_buf(),
            stage,
            expected,
            undo: Vec::new(),
            pdf: None,
            kept_pdf: None,
            committed: false,
        })
    }

    pub fn stage_dir(&self) -> &Path {
        &self.stage
    }

    pub fn staged_docx(&self) -> PathBuf {
        self.stage.join(self.target.file_name().unwrap_or_else(|| "belge.docx".as_ref()))
    }

    /// Yayımlanan yeni PDF; PDF üretilemediyse `None`.
    pub fn pdf(&self) -> Option<&Path> {
        self.pdf.as_deref()
    }

    /// Yeni PDF üretilemediği için `-Önceki` adıyla saklanan eski PDF'in adı.
    pub fn kept_pdf_name(&self) -> Option<String> {
        self.kept_pdf
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().to_string())
    }

    /// Üretim onaylandığında aynı adda Word veya PDF var mıydı?
    pub fn had_previous(&self) -> bool {
        self.expected != ContentStamp::default()
    }

    /// Yeni belgeleri son yerine koyar. Hata dönerse eski belgeler yerindedir.
    pub fn publish(&mut self, staged_docx: &Path, staged_pdf: Option<&Path>) -> Result<(), String> {
        match self.try_publish(staged_docx, staged_pdf) {
            Ok(()) => Ok(()),
            Err(error) => Err(match self.rollback() {
                Some(note) => format!("{error} {note}"),
                None => error,
            }),
        }
    }

    fn try_publish(&mut self, staged_docx: &Path, staged_pdf: Option<&Path>) -> Result<(), String> {
        let final_pdf = self.target.with_extension("pdf");
        reject_links(&self.target)?;
        reject_links(&final_pdf)?;
        if content_stamp(&self.target) != self.expected {
            return Err(format!(
                "{} onaydan sonra değişti; yeniden deneyin.",
                display_name(&self.target)
            ));
        }
        // PDF önce: görüntüleyicide açık kalma olasılığı en yüksek dosya odur ve bu adım
        // başarısız olduğunda henüz hiçbir şey değişmemiş olur.
        match staged_pdf {
            Some(staged) => {
                self.replace(staged, &final_pdf, "previous.pdf")?;
                self.pdf = Some(final_pdf);
            }
            None if final_pdf.is_file() => {
                // Eski PDF artık yeni Word belgesinin karşılığı değildir; silinmez, adı değişir.
                let kept = previous_pdf_path(&final_pdf);
                fs::rename(&final_pdf, &kept).map_err(|e| describe(&e, &final_pdf))?;
                self.undo.push(Undo::Restore { original: final_pdf, backup: kept.clone() });
                self.kept_pdf = Some(kept);
            }
            None => {}
        }
        let target = self.target.clone();
        self.replace(staged_docx, &target, "previous.docx")
    }

    fn replace(&mut self, staged: &Path, original: &Path, backup_name: &str) -> Result<(), String> {
        let undo = if original.is_file() {
            let backup = self.stage.join(backup_name);
            fs::copy(original, &backup).map_err(|e| describe(&e, original))?;
            Undo::Restore { original: original.to_path_buf(), backup }
        } else {
            Undo::Remove(original.to_path_buf())
        };
        fs::rename(staged, original).map_err(|e| describe(&e, original))?;
        self.undo.push(undo);
        Ok(())
    }

    /// Veritabanı kaydı başarılı olduktan sonra çağrılır; yeni belgeler kalıcı olur.
    pub fn commit(mut self) {
        self.committed = true;
    }

    /// Yayımlamayı geri alır. Eski belge yerine konamadıysa kopyasının yerini bildirir.
    pub fn abort(mut self) -> Option<String> {
        self.rollback()
    }

    fn rollback(&mut self) -> Option<String> {
        let mut stranded = Vec::new();
        for step in self.undo.drain(..).rev() {
            match step {
                Undo::Restore { original, backup } => {
                    if with_retry(|| fs::rename(&backup, &original)).is_err() {
                        stranded.push(backup.to_string_lossy().to_string());
                    }
                }
                Undo::Remove(path) => {
                    let _ = with_retry(|| fs::remove_file(&path));
                }
            }
        }
        self.pdf = None;
        self.kept_pdf = None;
        if stranded.is_empty() {
            return None;
        }
        // Eski kopya taslak klasöründe kaldı: Drop bu klasörü silmemelidir.
        self.stage = PathBuf::new();
        Some(format!("{STRANDED} kopyası burada: {}", stranded.join(", ")))
    }
}

const STRANDED: &str = "Önceki belge yerine konamadı;";

/// Yayımlama veya kayıt hatasının kullanıcıya gösterilecek metni: hangi belge, neden ve
/// önceki belgenin durumu.
pub fn failure_text(target: &Path, had_previous: bool, error: &str) -> String {
    let (cause, stranded) = match error.find(STRANDED) {
        Some(index) => (error[..index].trim_end(), Some(&error[index..])),
        None => (error, None),
    };
    let pdf = display_name(&target.with_extension("pdf"));
    let name = if cause.contains(&pdf) { pdf } else { display_name(target) };
    let text = match crate::errors::failure_reason(cause) {
        Some(reason) => {
            let retry = if reason.contains("başka bir programda açık") { " Kapatıp yeniden deneyin." } else { "" };
            format!("{name}: Dosya kaydedilemedi. {reason}{retry}")
        }
        None => match crate::errors::explanation(cause) {
            Some(own) if own.contains(&name) => own.to_string(),
            Some(own) => format!("{name}: {own}"),
            None => format!("{name}: Dosya kaydedilemedi."),
        },
    };
    match stranded {
        Some(note) => format!("{text} {note}"),
        None if had_previous => text + kept_note(target),
        None => text,
    }
}

/// Belge veya PDF'i yerinde duruyorsa bunu bildirir; duran belge yoksa bir şey söylemez.
pub fn kept_note(target: &Path) -> &'static str {
    if target.is_file() || target.with_extension("pdf").is_file() { " Önceki belge korundu." } else { "" }
}

impl Drop for PendingDocument {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.rollback();
        }
        if !self.stage.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.stage);
        }
    }
}

/// Virüs tarayıcısı ve arama dizinleyici dosyayı çok kısa süre tutabilir.
fn with_retry(action: impl Fn() -> io::Result<()>) -> io::Result<()> {
    let mut result = action();
    for _ in 0..4 {
        if result.is_ok() {
            break;
        }
        thread::sleep(Duration::from_millis(60));
        result = action();
    }
    result
}

fn previous_pdf_path(pdf: &Path) -> PathBuf {
    let stem = pdf.file_stem().unwrap_or_default().to_string_lossy().to_string();
    (1u32..)
        .map(|index| {
            pdf.with_file_name(if index == 1 {
                format!("{stem}-Önceki.pdf")
            } else {
                format!("{stem}-Önceki-{index}.pdf")
            })
        })
        .find(|candidate| !candidate.exists())
        .expect("sınırsız ad dizisi")
}

pub fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string())
}

/// Windows hata kodlarını kullanıcının ne yapacağını söyleyen metne çevirir.
fn describe(error: &io::Error, path: &Path) -> String {
    let name = display_name(path);
    match error.raw_os_error() {
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_USER_MAPPED_FILE
        Some(32 | 33 | 1224) => format!("{name} başka bir programda açık. Kapatıp yeniden deneyin."),
        Some(5) => format!("{name} değiştirilemiyor. Dosya açık veya salt okunur olabilir; kapatıp yeniden deneyin."),
        Some(39 | 112) => "Diskte yeterli yer yok.".to_string(),
        _ => format!("{name}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        target: PathBuf,
        pdf: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Teklifler").join("Teklif.docx");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, "eski word").unwrap();
        let pdf = target.with_extension("pdf");
        fs::write(&pdf, "eski pdf").unwrap();
        Fixture { target, pdf, _dir: dir }
    }

    fn staged(pending: &PendingDocument, with_pdf: bool) -> (PathBuf, Option<PathBuf>) {
        let docx = pending.staged_docx();
        fs::write(&docx, "yeni word").unwrap();
        let pdf = with_pdf.then(|| {
            let path = docx.with_extension("pdf");
            fs::write(&path, "yeni pdf").unwrap();
            path
        });
        (docx, pdf)
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn names(fixture: &Fixture) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(fixture.target.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }

    #[cfg(windows)]
    fn hold_open(path: &Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        // Word ve PDF okuyucular gibi: okumaya izin verir, silmeye ve taşımaya vermez.
        fs::OpenOptions::new().read(true).share_mode(1).open(path).unwrap()
    }

    #[test]
    fn commit_replaces_both_files_and_removes_the_stage() {
        let f = fixture();
        let mut pending = PendingDocument::new(&f.target, content_stamp(&f.target)).unwrap();
        let (docx, pdf) = staged(&pending, true);
        pending.publish(&docx, pdf.as_deref()).unwrap();
        assert_eq!(pending.pdf(), Some(f.pdf.as_path()));
        pending.commit();
        assert_eq!(read(&f.target), "yeni word");
        assert_eq!(read(&f.pdf), "yeni pdf");
        assert_eq!(names(&f), ["Teklif.docx", "Teklif.pdf"]);
    }

    #[test]
    fn missing_new_pdf_keeps_the_old_one_under_a_previous_name() {
        let f = fixture();
        for expected in ["Teklif-Önceki.pdf", "Teklif-Önceki-2.pdf"] {
            fs::write(&f.pdf, expected).unwrap();
            let mut pending = PendingDocument::new(&f.target, content_stamp(&f.target)).unwrap();
            let (docx, _) = staged(&pending, false);
            pending.publish(&docx, None).unwrap();
            assert_eq!(pending.kept_pdf_name().as_deref(), Some(expected));
            pending.commit();
            assert_eq!(read(&f.pdf.with_file_name(expected)), expected);
            assert!(!f.pdf.exists());
        }
        assert_eq!(read(&f.target), "yeni word");
    }

    #[test]
    fn dropping_without_commit_restores_every_file() {
        for with_pdf in [true, false] {
            let f = fixture();
            let mut pending = PendingDocument::new(&f.target, content_stamp(&f.target)).unwrap();
            let (docx, pdf) = staged(&pending, with_pdf);
            pending.publish(&docx, pdf.as_deref()).unwrap();
            drop(pending); // veritabanı kaydı başarısız oldu
            assert_eq!(read(&f.target), "eski word");
            assert_eq!(read(&f.pdf), "eski pdf");
            assert_eq!(names(&f), ["Teklif.docx", "Teklif.pdf"]);
        }
    }

    #[test]
    fn aborting_a_first_time_document_leaves_nothing_behind() {
        let f = fixture();
        fs::remove_file(&f.target).unwrap();
        fs::remove_file(&f.pdf).unwrap();
        let mut pending = PendingDocument::new(&f.target, ContentStamp::default()).unwrap();
        let (docx, pdf) = staged(&pending, true);
        pending.publish(&docx, pdf.as_deref()).unwrap();
        assert_eq!(pending.abort(), None);
        assert!(names(&f).is_empty());
    }

    #[test]
    fn a_document_edited_after_the_confirmation_is_not_overwritten() {
        let f = fixture();
        let stamp = content_stamp(&f.target);
        fs::write(&f.target, "kullanıcının Word'de yaptığı düzeltme").unwrap();
        let mut pending = PendingDocument::new(&f.target, stamp).unwrap();
        let (docx, pdf) = staged(&pending, true);
        let error = pending.publish(&docx, pdf.as_deref()).unwrap_err();
        assert!(error.contains("onaydan sonra değişti"), "{error}");
        drop(pending);
        assert_eq!(read(&f.target), "kullanıcının Word'de yaptığı düzeltme");
        assert_eq!(read(&f.pdf), "eski pdf");
    }

    #[test]
    fn a_pdf_edited_after_the_confirmation_preserves_both_files() {
        let f = fixture();
        let mut pending = PendingDocument::new(&f.target, content_stamp(&f.target)).unwrap();
        let (docx, pdf) = staged(&pending, true);
        fs::write(&f.pdf, "yeniden imzalanan pdf").unwrap();
        let error = pending.publish(&docx, pdf.as_deref()).unwrap_err();
        assert!(error.contains("onaydan sonra değişti"), "{error}");
        drop(pending);
        assert_eq!(read(&f.target), "eski word");
        assert_eq!(read(&f.pdf), "yeniden imzalanan pdf");
        assert_eq!(names(&f), ["Teklif.docx", "Teklif.pdf"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_open_elsewhere_blocks_the_update_and_nothing_is_lost() {
        for with_pdf in [true, false] {
            for locked_pdf in [true, false] {
                let f = fixture();
                let locked = if locked_pdf { &f.pdf } else { &f.target };
                let handle = hold_open(locked);
                let mut pending = PendingDocument::new(&f.target, content_stamp(&f.target)).unwrap();
                let (docx, pdf) = staged(&pending, with_pdf);
                let error = pending.publish(&docx, pdf.as_deref()).unwrap_err();
                assert!(error.contains("yeniden deneyin"), "{error}");
                drop(pending);
                drop(handle);
                assert_eq!(read(&f.target), "eski word", "with_pdf={with_pdf} locked_pdf={locked_pdf}");
                assert_eq!(read(&f.pdf), "eski pdf", "with_pdf={with_pdf} locked_pdf={locked_pdf}");
                assert_eq!(names(&f), ["Teklif.docx", "Teklif.pdf"]);
            }
        }
    }

    #[test]
    fn hata_metni_belgeyi_nedeni_ve_korunan_kopyayi_yazar() {
        let f = fixture();
        let locked = "Teklif.pdf başka bir programda açık. Kapatıp yeniden deneyin.";
        let reason = "Dosya kaydedilemedi. Dosya başka bir programda açık. Kapatıp yeniden deneyin.";
        assert_eq!(failure_text(&f.target, true, locked), format!("Teklif.pdf: {reason} Önceki belge korundu."));
        assert_eq!(failure_text(&f.target, false, locked), format!("Teklif.pdf: {reason}"));
        let stranded = format!(r"{locked} {STRANDED} kopyası burada: C:\Belgeler\Av. Ali\previous.pdf");
        assert_eq!(
            failure_text(&f.target, true, &stranded),
            format!(r"Teklif.pdf: {reason} {STRANDED} kopyası burada: C:\Belgeler\Av. Ali\previous.pdf"),
        );
        let unknown = "Teklif.docx: Ağ yolu bulunamadı. (os error 53)";
        assert_eq!(failure_text(&f.target, true, unknown), "Teklif.docx: Dosya kaydedilemedi. Önceki belge korundu.");
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_rollback_never_deletes_the_saved_copy() {
        let f = fixture();
        let mut pending = PendingDocument::new(&f.target, content_stamp(&f.target)).unwrap();
        let (docx, pdf) = staged(&pending, true);
        pending.publish(&docx, pdf.as_deref()).unwrap();
        let handle = hold_open(&f.target); // yeni belge hemen Word'de açıldı
        let note = pending.abort().expect("kopyanın yeri bildirilmeli");
        drop(handle);
        let kept = PathBuf::from(note.split("burada: ").nth(1).unwrap());
        assert_eq!(read(&kept), "eski word");
        assert_eq!(read(&f.pdf), "eski pdf");
    }
}

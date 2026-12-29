use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::paths::{hide, is_reparse_point, is_within, normalize_path, reject_links, to_slash};

#[derive(Debug, Clone, Default)]
pub struct BackupResult {
    pub succeeded: bool,
    pub archive_path: Option<String>,
    pub errors: Vec<String>,
}

impl BackupResult {
    pub fn failure(message: impl Into<String>) -> Self {
        Self {
            succeeded: false,
            archive_path: None,
            errors: vec![message.into()],
        }
    }

    pub fn first_error(&self) -> String {
        self.errors
            .first()
            .cloned()
            .unwrap_or_else(|| "Bilinmeyen yedek hatası.".to_string())
    }
}

pub struct BackupService {
    source_root: PathBuf,
    backup_directory: PathBuf,
    documents_root: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    Manual,
    Automatic,
    Safety,
}

impl BackupKind {
    fn file_tag(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Automatic => "auto",
            Self::Safety => "safety",
        }
    }

    pub fn from_file_name(name: &str) -> Self {
        match name.to_ascii_lowercase().split('-').nth(1) {
            Some("auto") => Self::Automatic,
            Some("safety") => Self::Safety,
            _ => Self::Manual,
        }
    }
}

pub const BACKUP_CORRUPT: &str = "Yedek dosyası bozuk veya eksik.";
pub const BACKUP_CHANGED: &str = "Yedek değişti. Geri yükleme özetini yeniden açın.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupArchiveInfo {
    pub file_count: usize,
}

impl BackupArchiveInfo {
    pub fn read(path: &Path) -> Result<Self, String> {
        Self::from_file(open_archive_file(path)?)
    }

    pub fn for_confirmation(path: &Path) -> Result<(Self, String), String> {
        let mut file = open_archive_file(path)?;
        let digest = sha256_reader(&mut file).map_err(|_| BACKUP_CORRUPT.to_string())?;
        file.rewind().map_err(|_| BACKUP_CORRUPT.to_string())?;
        Ok((Self::from_file(file)?, digest))
    }

    fn from_file(file: File) -> Result<Self, String> {
        let mut archive = ZipArchive::new(file).map_err(|_| BACKUP_CORRUPT.to_string())?;
        let mut file_count = 0;
        let mut has_manifest = false;
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index).map_err(|_| BACKUP_CORRUPT.to_string())?;
            let name = entry.name().map_err(|_| BACKUP_CORRUPT.to_string())?;
            if entry.encrypted() {
                return Err(BACKUP_CORRUPT.to_string());
            }
            if name == "manifest.json" {
                has_manifest = true;
            } else if !name.ends_with(['/', '\\']) {
                file_count += 1;
            }
        }
        if !has_manifest {
            return Err(BACKUP_CORRUPT.to_string());
        }
        Ok(Self { file_count })
    }
}

const RETAINED_AUTOMATIC_BACKUPS: usize = 12;

impl BackupService {
    pub fn new(
        source_root: impl AsRef<Path>,
        backup_directory: impl AsRef<Path>,
        documents_root: Option<&Path>,
    ) -> Self {
        let strip = |path: &Path| -> PathBuf {
            let text = path.to_string_lossy();
            let trimmed = text.trim_end_matches(['\\', '/']);
            PathBuf::from(trimmed)
        };
        Self {
            source_root: strip(&normalize_path(source_root.as_ref())),
            backup_directory: strip(&normalize_path(backup_directory.as_ref())),
            documents_root: documents_root.map(|p| strip(&normalize_path(p))),
        }
    }

    pub fn create_manual_backup(&self) -> BackupResult {
        self.create_backup(Utc::now(), BackupKind::Manual)
    }

    pub(crate) fn create_safety_backup(&self) -> BackupResult {
        self.create_backup(Utc::now(), BackupKind::Safety)
    }

    /// Program yedek alırken veya geri yüklerken kapandıysa geride kalan geçici kopyaları
    /// temizler. `-previous-` klasörleri eski kayıtların kendisidir, asla silinmez.
    fn remove_leftovers(&self) {
        let parent = self.source_root.parent().unwrap_or_else(|| Path::new("."));
        let mut leftovers = vec![
            (parent, ".uzlastirma-backup-stage-".to_string(), ""),
            (parent, ".uzlastirma-restore-payload-".to_string(), ""),
            (self.backup_directory.as_path(), ".uzlastirma-".to_string(), ".zip.tmp"),
        ];
        let roots = [Some(&self.source_root), self.documents_root.as_ref()];
        // Klasörlerden biri yerinde değilse yarım işlemin nerede kaldığını bu kopyalar gösterir.
        if roots.iter().flatten().all(|root| root.is_dir()) {
            for root in roots.into_iter().flatten() {
                if let (Some(folder), Some(name)) = (root.parent(), root.file_name()) {
                    leftovers.push((folder, format!(".{}-restore-", name.to_string_lossy()), ""));
                }
            }
        }
        for (folder, prefix, suffix) in leftovers {
            let Ok(entries) = fs::read_dir(folder) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with(&prefix) || !name.ends_with(suffix) {
                    continue;
                }
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => remove_dir_safe(&entry.path()),
                    Ok(kind) if kind.is_file() => {
                        let _ = fs::remove_file(entry.path());
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn create_automatic_backup_if_due(&self, now: DateTime<Utc>) -> Option<BackupResult> {
        self.remove_leftovers();
        if let Err(error) = reject_links(&self.backup_directory) {
            return Some(BackupResult::failure(error));
        }
        if let Err(error) = fs::create_dir_all(&self.backup_directory) {
            return Some(BackupResult::failure(error.to_string()));
        }
        let marker = self.backup_directory.join("last-auto-backup.txt");
        if let Ok(text) = fs::read_to_string(&marker) {
            if let Ok(last) = DateTime::parse_from_rfc3339(text.trim()) {
                // Saat bir ara ileri kalmışsa kayıt gelecekte görünür; o zaman beklenmez.
                let elapsed = now.signed_duration_since(last.with_timezone(&Utc));
                if (Duration::zero()..Duration::days(7)).contains(&elapsed) {
                    return None;
                }
            }
        }
        let result = self.create_backup(now, BackupKind::Automatic);
        if result.succeeded {
            let _ = fs::write(&marker, now.to_rfc3339());
            self.trim_automatic_backups();
        }
        Some(result)
    }

    /// Yedek klasöründeki tek bir `.zip` yedek dosyasını yol ve sembolik bağlantı
    /// denetiminden geçirip kalıcı olarak siler.
    pub fn delete_backup(&self, archive_path: &Path) -> Result<(), String> {
        let target = normalize_path(archive_path);
        if !is_within(&target, &self.backup_directory) {
            return Err("Yalnızca yedek klasöründeki yedek dosyaları silinebilir.".to_string());
        }
        reject_links(&target)?;
        if !target.is_file() {
            return Err("Silinecek yedek dosyası bulunamadı.".to_string());
        }
        let is_zip = target
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        if !is_zip {
            return Err("Yalnızca ZIP yedek dosyaları silinebilir.".to_string());
        }
        fs::remove_file(&target).map_err(|_| {
            "Yedek dosyası silinemedi. Dosya başka bir programda açık olabilir.".to_string()
        })?;
        Ok(())
    }

    pub fn restore(
        &self,
        archive_path: &Path,
        destination: &Path,
        destination_documents_root: Option<&Path>,
    ) -> BackupResult {
        self.restore_validated(archive_path, destination, destination_documents_root, None, |_| Ok(()))
    }

    pub(crate) fn restore_validated(
        &self,
        archive_path: &Path,
        destination: &Path,
        destination_documents_root: Option<&Path>,
        expected_digest: Option<&str>,
        validate: impl FnOnce(&Path) -> Result<(), String>,
    ) -> BackupResult {
        match self.restore_internal(archive_path, destination, destination_documents_root, expected_digest, validate) {
            Ok(()) => BackupResult {
                succeeded: true,
                archive_path: Some(archive_path.to_string_lossy().to_string()),
                errors: Vec::new(),
            },
            Err(message) => BackupResult::failure(message),
        }
    }

    fn create_backup(&self, timestamp: DateTime<Utc>, kind: BackupKind) -> BackupResult {
        let parent = self
            .source_root
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let stage = parent.join(format!(".uzlastirma-backup-stage-{}", Uuid::new_v4().simple()));
        let file_name = format!(
            "uzlastirma-{}-{}{:03}-{}.zip",
            kind.file_tag(),
            timestamp.format("%Y%m%d-%H%M%S"),
            timestamp.timestamp_subsec_millis(),
            Uuid::new_v4().simple()
        );
        let temp_archive = self.backup_directory.join(format!(".{file_name}.tmp"));
        let final_archive = self.backup_directory.join(&file_name);
        let result = (|| -> Result<(), String> {
            reject_links(&self.source_root)?;
            reject_links(&self.backup_directory)?;
            fs::create_dir_all(&self.backup_directory).map_err(|e| e.to_string())?;
            self.copy_source_files(&stage)?;
            let manifest = build_manifest(&stage)?;
            let manifest_text = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
            fs::write(stage.join("manifest.json"), manifest_text).map_err(|e| e.to_string())?;
            write_zip(&stage, &temp_archive)?;
            fs::rename(&temp_archive, &final_archive).map_err(|e| e.to_string())?;
            Ok(())
        })();
        if temp_archive.exists() {
            let _ = fs::remove_file(&temp_archive);
        }
        if stage.exists() {
            remove_dir_safe(&stage);
        }
        match result {
            Ok(()) => BackupResult {
                succeeded: true,
                archive_path: Some(final_archive.to_string_lossy().to_string()),
                errors: Vec::new(),
            },
            Err(message) => BackupResult::failure(message),
        }
    }

    fn copy_source_files(&self, stage: &Path) -> Result<(), String> {
        fs::create_dir_all(stage).map_err(|e| e.to_string())?;
        if !self.source_root.exists() {
            return Ok(());
        }
        let mut stack = vec![self.source_root.clone()];
        while let Some(root) = stack.pop() {
            reject_links(&root)?;
            let entries = fs::read_dir(&root).map_err(|e| e.to_string())?;
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                let path = entry.path();
                if path == self.backup_directory
                    || self.documents_root.as_ref() == Some(&path)
                    || path == self.source_root.join("documents")
                    || path == self.source_root.join("uyap-oturum")
                {
                    continue;
                }
                reject_links(&path)?;
                let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
                if metadata.is_dir() {
                    stack.push(path);
                } else {
                    let relative = path
                        .strip_prefix(&self.source_root)
                        .map_err(|e| e.to_string())?
                        .to_path_buf();
                    if relative
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.eq_ignore_ascii_case("manifest.json"))
                        .unwrap_or(false)
                        && relative.components().count() == 1
                    {
                        return Err("Kök manifest.json yedek metaverisi olarak tanınmadı; dosya korunarak yedekleme durduruldu.".to_string());
                    }
                    let target = stage.join(&relative);
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    fs::copy(&path, &target).map_err(|e| e.to_string())?;
                }
            }
        }
        if let Some(docs) = &self.documents_root {
            if docs.is_dir() {
                copy_tree(docs, &stage.join("documents"), None)?;
            }
        }
        Ok(())
    }

    fn trim_automatic_backups(&self) {
        let Ok(entries) = fs::read_dir(&self.backup_directory) else {
            return;
        };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("uzlastirma-auto-") && n.ends_with(".zip"))
                    .unwrap_or(false)
            })
            .filter_map(|path| {
                let metadata = fs::metadata(&path).ok()?;
                let time = metadata
                    .created()
                    .or_else(|_| metadata.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                Some((time, path))
            })
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, path) in files.into_iter().skip(RETAINED_AUTOMATIC_BACKUPS) {
            let _ = fs::remove_file(path);
        }
    }

    fn restore_internal(
        &self,
        archive_path: &Path,
        destination_directory: &Path,
        destination_documents_root: Option<&Path>,
        expected_digest: Option<&str>,
        validate: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut payload: Option<PathBuf> = None;
        let mut trees: Vec<RestoreTree> = Vec::new();
        let mut published = false;
        let result = (|| -> Result<(), String> {
            let mut file = open_archive_file(archive_path)?;
            if let Some(expected) = expected_digest {
                let actual = sha256_reader(&file).map_err(|_| BACKUP_CORRUPT.to_string())?;
                if actual != expected {
                    return Err(BACKUP_CHANGED.to_string());
                }
                file.rewind().map_err(|_| BACKUP_CORRUPT.to_string())?;
            }
            let destination = trim_separators(&normalize_path(destination_directory));
            reject_links(&destination)?;
            if destination.is_file() {
                return Err("Geri yükleme hedefi bir dosya tarafından kullanılıyor.".to_string());
            }
            let Some(dest_name) = destination.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                return Err("Disk köküne yedek geri yüklenemez.".to_string());
            };
            let parent = destination
                .parent()
                .ok_or_else(|| "Geri yükleme hedefi geçersiz.".to_string())?
                .to_path_buf();
            fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
            let payload_dir = parent.join(format!(".uzlastirma-restore-payload-{}", Uuid::new_v4().simple()));
            payload = Some(payload_dir.clone());
            fs::create_dir_all(&payload_dir).map_err(|e| e.to_string())?;

            // Validate and extract the complete archive before touching the destination.
            // Scoped so the archive file handle is closed before any directory rename on Windows.
            {
                let archive = ZipArchive::new(file).map_err(|_| BACKUP_CORRUPT.to_string())?;
                extract_payload(archive, &payload_dir)?;
            }

            validate(&payload_dir)?;

            let stage = parent.join(format!(".{dest_name}-restore-{}", Uuid::new_v4().simple()));
            trees.push(RestoreTree::new(destination.clone(), stage.clone()));
            fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
            if destination.is_dir() {
                copy_tree(&destination, &stage, None)?;
            }
            copy_tree(
                &payload_dir,
                &stage,
                destination_documents_root.map(|_| "documents"),
            )?;

            if let Some(docs) = destination_documents_root {
                let docs = trim_separators(&normalize_path(docs));
                reject_links(&docs)?;
                if docs == destination || is_within(&destination, &docs) {
                    return Err("Belge geri yükleme hedefi veri klasörünün üstü olamaz.".to_string());
                }
                if docs.is_file() {
                    return Err("Belge geri yükleme hedefi bir dosya tarafından kullanılıyor.".to_string());
                }
                let docs_stage = if is_within(&docs, &destination) {
                    let relative = docs
                        .strip_prefix(&destination)
                        .map_err(|e| e.to_string())?
                        .to_path_buf();
                    stage.join(relative)
                } else {
                    let docs_parent = docs
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| PathBuf::from("."));
                    fs::create_dir_all(&docs_parent).map_err(|e| e.to_string())?;
                    let docs_name = docs
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Dosyalar")
                        .to_string();
                    let docs_stage = docs_parent.join(format!(".{docs_name}-restore-{}", Uuid::new_v4().simple()));
                    trees.push(RestoreTree::new(docs.clone(), docs_stage.clone()));
                    fs::create_dir_all(&docs_stage).map_err(|e| e.to_string())?;
                    if docs.is_dir() {
                        copy_tree(&docs, &docs_stage, None)?;
                    }
                    docs_stage
                };
                let payload_docs = payload_dir.join("documents");
                if payload_docs.is_dir() {
                    fs::create_dir_all(&docs_stage).map_err(|e| e.to_string())?;
                    copy_tree(&payload_docs, &docs_stage, None)?;
                }
            }

            for tree in &mut trees {
                reject_links(&tree.destination)?;
                if tree.destination.is_dir() {
                    let parent = tree
                        .destination
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| PathBuf::from("."));
                    let name = tree
                        .destination
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("veri");
                    let previous = parent.join(format!(".{name}-previous-{}", Uuid::new_v4().simple()));
                    fs::rename(&tree.destination, &previous).map_err(|e| e.to_string())?;
                    tree.previous = Some(previous);
                }
            }
            for tree in &mut trees {
                fs::rename(&tree.stage, &tree.destination).map_err(|e| e.to_string())?;
                tree.published = true;
            }
            published = true;
            Ok(())
        })();

        let result = result.map_err(|error| match undo_restore(&mut trees) {
            Some(note) => format!("{error} {note}"),
            None => error,
        });
        // Eski veri yerine konamadıysa hazır kopyalar kalır; sonraki açılış işlemi onlarla tanır.
        let undone = published || trees.first().is_none_or(|tree| tree.previous.is_none());

        if let Some(payload_dir) = payload {
            remove_dir_safe(&payload_dir);
        }
        for tree in &trees {
            if undone {
                remove_dir_safe(&tree.stage);
            }
            if published {
                if let Some(previous) = &tree.previous {
                    remove_dir_safe(previous);
                }
            }
        }
        result
    }
}

struct RestoreTree {
    destination: PathBuf,
    stage: PathBuf,
    previous: Option<PathBuf>,
    published: bool,
}

impl RestoreTree {
    fn new(destination: PathBuf, stage: PathBuf) -> Self {
        Self {
            destination,
            stage,
            previous: None,
            published: false,
        }
    }
}

/// Geri alınamayan geri yüklemede eski kayıtların yerini bildiren yazının başı.
pub const RESTORE_STRANDED: &str = "Eski kayıtlarınız yerine konamadı; burada duruyor:";

/// Yerine konan yeni klasörleri çeker, eskileri geri koyar. Önce veri klasörü döner; dönemezse
/// belgelere geçilmez ki yeni kayıtlarla eski belgeler bir arada kalmasın.
fn undo_restore(trees: &mut [RestoreTree]) -> Option<String> {
    for tree in trees.iter_mut() {
        if tree.published {
            if rename_patiently(&tree.destination, &tree.stage).is_err() {
                break;
            }
            tree.published = false;
        }
        if let Some(previous) = &tree.previous {
            if rename_patiently(previous, &tree.destination).is_err() {
                break;
            }
            tree.previous = None;
        }
    }
    let stranded: Vec<_> = trees.iter().filter_map(|tree| tree.previous.as_deref()).collect();
    (!stranded.is_empty()).then(|| format!("{RESTORE_STRANDED}{}", path_lines(&stranded)))
}

/// Virüs tarayıcısı gibi kısa süreli kilitlerin geçmesini bekler.
fn rename_patiently(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..4 {
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    fs::rename(from, to)
}

fn path_lines(paths: &[&Path]) -> String {
    paths.iter().map(|path| format!("\n{}", path.display())).collect()
}

/// `folder` ile aynı yerdeki `.<ad>-<tag>-*` klasörleri.
fn restore_siblings(folder: &Path, tag: &str) -> Vec<PathBuf> {
    let (Some(parent), Some(name)) = (folder.parent(), folder.file_name()) else { return Vec::new() };
    let prefix = format!(".{}-{tag}-", name.to_string_lossy());
    let Ok(entries) = fs::read_dir(parent) else { return Vec::new() };
    let mut found: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// Klasörler yeniden adlandırılırken kesilen geri yüklemeyi açılışta geri alır: veri ve belge
/// klasörü birlikte eski hâline döner. Hiçbir klasörü silmez. Hangi kopyanın doğru olduğu
/// belli değilse hiçbir şeye dokunmaz, klasörlerin yerini bildirir.
pub(crate) fn recover_interrupted_restore(data: &Path, documents: &Path) -> Result<(), String> {
    let has_database = |folder: &Path| folder.join("data").join("uzlastirma.db").is_file();
    let documents = (!is_within(documents, data)).then_some(documents);
    let documents_ready = documents.is_none_or(Path::is_dir);
    let data_ready = data.is_dir();
    if has_database(data) && documents_ready {
        return Ok(());
    }
    let old_data = restore_siblings(data, "previous");
    let old_documents = documents.map(|folder| restore_siblings(folder, "previous")).unwrap_or_default();
    if old_data.is_empty() && old_documents.is_empty() {
        return Ok(());
    }
    let places: Vec<_> = old_data.iter().chain(&old_documents).map(PathBuf::as_path).collect();
    let unclear = || {
        format!(
            "Yarıda kalan bir geri yükleme bulundu. Hangi kayıtların geçerli olduğu belirlenemediği için hiçbir klasöre dokunulmadı. Eski kayıtlar burada duruyor:{}",
            path_lines(&places)
        )
    };
    let documents_stage = documents.is_some_and(|folder| !restore_siblings(folder, "restore").is_empty());
    let data_stage = !restore_siblings(data, "restore").is_empty();
    // Yerindeki belgelerin eski kopyası da varsa hangisinin eski kayıtlarla eş olduğu bilinemez.
    let documents_clear = if documents_ready { old_documents.is_empty() } else { old_documents.len() == 1 };
    let move_data_back = match old_data.as_slice() {
        [old] if has_database(old) && documents_clear => {
            // Veriler yerindeyse yenisi olduğu, belgeleri bekleyen hazır kopyadan anlaşılır.
            // Hiç hazır kopya yoksa eski kayıtlar, çok önce tamamlanmış bir işlemden kalmış olabilir.
            let interrupted = if data_ready {
                has_database(data) && documents_stage && !data_stage
            } else {
                data_stage || documents_stage
            };
            if !interrupted {
                return Err(unclear());
            }
            Some(old)
        }
        [] if has_database(data) && documents_clear && !documents_stage => None,
        _ => return Err(unclear()),
    };
    let moved = (|| -> io::Result<()> {
        if move_data_back.is_some() && data_ready {
            let name = data.file_name().unwrap_or_default().to_string_lossy();
            rename_patiently(data, &data.with_file_name(format!(".{name}-yarim-{}", Uuid::new_v4().simple())))?;
        }
        if let (Some(folder), [old]) = (documents, old_documents.as_slice()) {
            rename_patiently(old, folder)?;
        }
        match move_data_back {
            Some(old) => rename_patiently(old, data),
            None => Ok(()),
        }
    })();
    moved.map_err(|_| {
        let left: Vec<_> = places.iter().copied().filter(|path| path.exists()).collect();
        format!(
            "Yarıda kalan geri yükleme geri alınamadı. Açık belge varsa kapatıp yeniden deneyin. Eski kayıtlar burada duruyor:{}",
            path_lines(&left)
        )
    })
}

pub fn trim_separators(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    PathBuf::from(text.trim_end_matches(['\\', '/']))
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_upper(&digest)
}

pub fn sha256_file(path: &Path) -> io::Result<String> {
    sha256_reader(File::open(path)?)
}

fn sha256_reader(mut file: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_upper(&hasher.finalize()))
}

pub fn hex_upper(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02X}");
    }
    output
}

fn collect_files_in_dir(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if metadata.is_dir() && !is_reparse_point(&metadata) {
                stack.push(path);
            } else if metadata.is_file() {
                files.push(path);
            }
        }
    }
    Ok(files)
}

pub fn build_manifest(stage: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut manifest = BTreeMap::new();
    for path in collect_files_in_dir(stage)? {
        let relative = to_slash(path.strip_prefix(stage).map_err(|e| e.to_string())?);
        let hash = sha256_file(&path).map_err(|e| e.to_string())?;
        manifest.insert(relative, hash);
    }
    Ok(manifest)
}

fn open_archive_file(path: &Path) -> Result<File, String> {
    reject_links(path)?;
    File::open(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => "Yedek dosyası bulunamadı.".to_string(),
        _ => "Yedek dosyası açılamadı.".to_string(),
    })
}

/// Diske yazarken çıkan sistem hatası (yer kalmadı, izin yok) yedeğin bozuk olduğu anlamına gelmez.
fn copy_error(error: io::Error) -> String {
    match error.raw_os_error() {
        Some(_) => error.to_string(),
        None => BACKUP_CORRUPT.to_string(),
    }
}

fn remove_dir_safe(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !is_reparse_point(&meta) {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn extract_payload(mut archive: ZipArchive<File>, payload_dir: &Path) -> Result<(), String> {
    let mut entries: HashMap<String, usize> = HashMap::new();
    let mut dir_flags: HashMap<String, bool> = HashMap::new();
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(|_| BACKUP_CORRUPT.to_string())?;
        let raw_name = entry.name().map_err(|_| BACKUP_CORRUPT.to_string())?;
        let name = normalize_archive_path(&raw_name)?;
        if entry.encrypted() {
            return Err(BACKUP_CORRUPT.to_string());
        }
        let is_dir = entry.is_dir();
        if entries.insert(name.clone(), index).is_some() {
            return Err("Yedek içinde geçersiz dosya bulundu.".to_string());
        }
        if entry.unix_mode().map(|mode| mode & 0o170000 == 0o120000).unwrap_or(false) {
            return Err("Yedek içinde geçersiz dosya bulundu.".to_string());
        }
        dir_flags.insert(name, is_dir);
    }
    let Some(&manifest_index) = entries.get("manifest.json") else {
        return Err(BACKUP_CORRUPT.to_string());
    };
    let manifest_text = {
        let mut entry = archive.by_index(manifest_index).map_err(|_| BACKUP_CORRUPT.to_string())?;
        let mut text = String::new();
        entry.read_to_string(&mut text).map_err(|_| BACKUP_CORRUPT.to_string())?;
        text
    };
    let manifest_value: serde_json::Value =
        serde_json::from_str(&manifest_text).map_err(|_| BACKUP_CORRUPT.to_string())?;
    let serde_json::Value::Object(manifest_object) = manifest_value else {
        return Err(BACKUP_CORRUPT.to_string());
    };
    let mut manifest: HashMap<String, String> = HashMap::new();
    for (key, value) in manifest_object {
        let name = normalize_archive_path(&key)?;
        let serde_json::Value::String(hash) = value else {
            return Err(BACKUP_CORRUPT.to_string());
        };
        if name.eq_ignore_ascii_case("manifest.json")
            || hash.len() != 64
            || !hash.chars().all(|c| c.is_ascii_hexdigit())
            || manifest.insert(name.clone(), hash).is_some()
        {
            return Err(BACKUP_CORRUPT.to_string());
        }
    }
    let files: Vec<(String, usize)> = entries
        .iter()
        .filter(|(name, _)| {
            !name.eq_ignore_ascii_case("manifest.json") && !dir_flags.get(*name).copied().unwrap_or(false)
        })
        .map(|(name, index)| (name.clone(), *index))
        .collect();
    if files.len() != manifest.len() || files.iter().any(|(name, _)| !manifest.contains_key(name)) {
        return Err("Yedek içeriği doğrulanamadı.".to_string());
    }
    for (name, index) in &files {
        let target = payload_dir.join(name.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut entry = archive.by_index(*index).map_err(|_| BACKUP_CORRUPT.to_string())?;
        let mut output = File::create(&target).map_err(|e| e.to_string())?;
        io::copy(&mut entry, &mut output).map_err(copy_error)?;
        drop(output);
        let actual = sha256_file(&target).map_err(|_| BACKUP_CORRUPT.to_string())?;
        if !actual.eq_ignore_ascii_case(&manifest[name]) {
            return Err("Yedek içeriği doğrulanamadı.".to_string());
        }
    }
    Ok(())
}

fn write_zip(stage: &Path, target: &Path) -> Result<(), String> {
    let file = File::create(target).map_err(|e| e.to_string())?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let mut files = collect_files_in_dir(stage)?;
    files.sort();
    for path in files {
        let relative = to_slash(path.strip_prefix(stage).map_err(|e| e.to_string())?);
        zip.start_file(relative, options).map_err(|e| e.to_string())?;
        let mut source = File::open(&path).map_err(|e| e.to_string())?;
        io::copy(&mut source, &mut zip).map_err(|e| e.to_string())?;
    }
    let file = zip.finish().map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    Ok(())
}

fn normalize_archive_path(value: &str) -> Result<String, String> {
    let normalized = value.replace('\\', "/");
    let normalized = normalized.trim_end_matches('/');
    if normalized.trim().is_empty() || normalized.starts_with('/') {
        return Err("Yedek içinde geçersiz dosya bulundu.".to_string());
    }
    let invalid_chars = [':', '*', '?', '"', '<', '>', '|', '\0'];
    for segment in normalized.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.ends_with(' ')
            || segment.ends_with('.')
            || segment.chars().any(|c| c.is_control() || invalid_chars.contains(&c))
            || is_reserved_name(segment)
        {
            return Err("Yedek içinde geçersiz dosya bulundu.".to_string());
        }
    }
    Ok(normalized.to_string())
}

fn is_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or("").to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = stem.as_bytes();
    bytes.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && (b'1'..=b'9').contains(&bytes[3])
}

pub fn copy_tree(source: &Path, destination: &Path, excluded_top: Option<&str>) -> Result<(), String> {
    reject_links(source)?;
    reject_links(destination)?;
    fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if let Some(excluded) = excluded_top {
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case(excluded))
                .unwrap_or(false)
            {
                continue;
            }
        }
        let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if is_reparse_point(&metadata) {
            return Err("Geri yükleme hedefinde sembolik bağlantı kullanılamaz.".to_string());
        }
        let target = destination.join(entry.file_name());
        if metadata.is_dir() {
            copy_tree(&path, &target, None)?;
        } else {
            // Windows gizli bir dosyanın üzerine kopyalamaz; hazırlık kopyasındaki eskisi önce silinir.
            if target.is_file() {
                fs::remove_file(&target).map_err(|e| e.to_string())?;
            }
            fs::copy(&path, &target).map_err(|e| e.to_string())?;
            if entry.file_name().to_string_lossy().starts_with(".uzlastirma-") {
                hide(&target);
            }
        }
    }
    Ok(())
}

pub fn try_delete_directory(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(base: &Path, name: &str, content: &str) -> PathBuf {
        let folder = base.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("surum"), content).unwrap();
        folder
    }

    /// Veri klasörü yayımlanmış, belge klasörü yayımlanamamış geri yükleme.
    fn half_published(base: &Path) -> Vec<RestoreTree> {
        ["Veriler", "Dosyalar"]
            .into_iter()
            .map(|name| {
                let mut tree = RestoreTree::new(base.join(name), base.join(format!(".{name}-restore-1")));
                tree.previous = Some(folder(base, &format!(".{name}-previous-1"), "eski"));
                tree.published = name == "Veriler";
                folder(base, if tree.published { name } else { ".Dosyalar-restore-1" }, "yeni");
                tree
            })
            .collect()
    }

    fn version(folder: &Path) -> String {
        fs::read_to_string(folder.join("surum")).unwrap()
    }

    #[test]
    fn geri_alma_iki_klasoru_de_eski_haline_dondurur() {
        let dir = tempfile::tempdir().unwrap();
        let mut trees = half_published(dir.path());
        assert_eq!(undo_restore(&mut trees), None);
        for name in ["Veriler", "Dosyalar"] {
            assert_eq!(version(&dir.path().join(name)), "eski");
            assert_eq!(version(&dir.path().join(format!(".{name}-restore-1"))), "yeni");
        }
    }

    #[cfg(windows)]
    #[test]
    fn geri_alinamayan_kayitlarin_yeri_bildirilir_ve_klasorler_karismaz() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut trees = half_published(base);
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(base.join("Veriler/surum")).unwrap();
        let note = undo_restore(&mut trees).unwrap();
        drop(held);
        assert!(note.starts_with(RESTORE_STRANDED), "{note}");
        assert!(note.contains(".Veriler-previous-1") && note.contains(".Dosyalar-previous-1"), "{note}");
        // Yeni kayıtların yanına eski belgeler konmaz; kalan işi sonraki açılış tamamlar.
        assert!(!base.join("Dosyalar").exists());
        for name in [".Veriler-previous-1", "Veriler"] {
            fs::create_dir_all(base.join(name).join("data")).unwrap();
            fs::write(base.join(name).join("data/uzlastirma.db"), "").unwrap();
        }
        recover_interrupted_restore(&base.join("Veriler"), &base.join("Dosyalar")).unwrap();
        assert_eq!((version(&base.join("Veriler")), version(&base.join("Dosyalar"))), ("eski".into(), "eski".into()));
    }
}

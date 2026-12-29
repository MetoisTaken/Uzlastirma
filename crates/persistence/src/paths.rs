use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::OnceLock;

use serde_json::{Map, Value};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// ManagedPathGuard equivalents
// ---------------------------------------------------------------------------

pub fn normalize_path(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !result.pop() {
                    result.push(component.as_os_str());
                }
            }
            other => result.push(other.as_os_str()),
        }
    }
    if result.as_os_str().is_empty() {
        result.push(".");
    }
    result
}

pub(crate) fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Programın kendi dosyasını veya klasörünü Dosya Gezgini'nde gizler. Salt okunur ortamda
/// gizlenemezse program yine çalışır; bu yüzden hata bildirilmez.
pub fn hide(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        #[link(name = "kernel32")]
        extern "system" {
            fn SetFileAttributesW(path: *const u16, attributes: u32) -> i32;
        }
        let Ok(metadata) = fs::symlink_metadata(path) else {
            return;
        };
        let attributes = metadata.file_attributes();
        if attributes & FILE_ATTRIBUTE_HIDDEN != 0 || is_reparse_point(&metadata) {
            return;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: yol sıfırla biter ve çağrı süresince yaşar.
        unsafe {
            SetFileAttributesW(
                wide.as_ptr(),
                (attributes & !FILE_ATTRIBUTE_NORMAL) | FILE_ATTRIBUTE_HIDDEN,
            );
        }
    }
    #[cfg(not(windows))]
    let _ = path;
}

/// Rejects redirected ancestors before a managed write can follow a junction or symlink.
pub fn reject_links(path: &Path) -> Result<(), String> {
    let full = normalize_path(path);
    for ancestor in full.ancestors() {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if is_reparse_point(&metadata) {
                    return Err(format!(
                        "Kayıt veya belge klasörünün yolunda sembolik bağlantı kullanılamaz. ({})",
                        ancestor.display()
                    ));
                }
            }
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    || error.kind() == io::ErrorKind::NotADirectory => {}
            Err(_) => { /* access errors on ancestors are ignored, like the original */ }
        }
    }
    Ok(())
}

/// Lexical containment check on normalized paths. Case-insensitive on Windows.
pub fn is_within(path: &Path, root: &Path) -> bool {
    let normalized_path = normalize_path(path);
    let normalized_root = normalize_path(root);
    // Component-based containment avoids prefix traps such as "Veriler2".
    let p: Vec<String> = normalized_path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let r: Vec<String> = normalized_root
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    if p.len() <= r.len() {
        return false;
    }
    #[cfg(windows)]
    let equal = |a: &String, b: &String| a.eq_ignore_ascii_case(b);
    #[cfg(not(windows))]
    let equal = |a: &String, b: &String| a == b;
    p.iter().zip(r.iter()).all(|(a, b)| equal(a, b))
}

/// Convert an absolute path to a forward-slash relative path string.
pub fn to_slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

// ---------------------------------------------------------------------------
// CaseDocumentPaths
// ---------------------------------------------------------------------------

/// Stable, portable case folders. Renumbering never moves or strands saved files.
pub struct CaseDocumentPaths;

static MAP_GATE: OnceLock<Mutex<()>> = OnceLock::new();

fn map_gate() -> &'static Mutex<()> {
    MAP_GATE.get_or_init(|| Mutex::new(()))
}

impl CaseDocumentPaths {
    pub const MAPPING_FILE: &'static str = "case-directories.json";

    pub fn get_directory(
        documents_root: &Path,
        case_id: Uuid,
        conciliation_no: Option<&str>,
    ) -> Result<PathBuf, String> {
        if documents_root.as_os_str().is_empty() {
            return Err("Belge kök klasörü boş olamaz.".to_string());
        }
        if case_id == Uuid::nil() {
            return Err("Dosya kimliği boş olamaz.".to_string());
        }
        let root = normalize_path(documents_root);
        let _guard = map_gate().lock().unwrap_or_else(|e| e.into_inner());
        reject_links(&root)?;
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;

        let map_path = root.join(Self::MAPPING_FILE);
        let mut map = Self::load_map(&map_path)?;
        let key = case_id.simple().to_string();
        let folder = if let Some(folder) = map.get(&key) {
            folder.clone()
        } else {
            let mut folder = format!("Uzl.No.{}", sanitize(conciliation_no));
            let stem = folder.clone();
            let mut suffix = 2;
            while occupied(&root, &map, &folder) {
                folder = format!("{stem}-{suffix}");
                suffix += 1;
            }
            map.insert(key, folder.clone());
            Self::save_map(&map_path, &map)?;
            folder
        };

        let directory = root.join(&folder);
        if directory.is_dir() {
            reject_links(&directory)?;
        }
        let interruption = Self::deletion_stage_path(&root, case_id);
        if interruption.is_dir() {
            reject_links(&interruption)?;
            if directory.exists() {
                return Err(format!(
                    "Kesintiden kalan bir belge klasörü var. Belgeler korundu. ({})",
                    interruption.display()
                ));
            }
            fs::rename(&interruption, &directory).map_err(|e| e.to_string())?;
        }
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        Ok(directory)
    }

    pub fn deletion_stage_path(root: &Path, id: Uuid) -> PathBuf {
        normalize_path(&root.join(format!(".case-delete-{}", id.simple())))
    }

    pub fn find_existing_directory(documents_root: &Path, case_id: Uuid) -> Result<Option<PathBuf>, String> {
        if case_id == Uuid::nil() {
            return Err("Dosya kimliği boş olamaz.".to_string());
        }
        let root = normalize_path(documents_root);
        let _guard = map_gate().lock().unwrap_or_else(|e| e.into_inner());
        reject_links(&root)?;
        if !root.is_dir() {
            return Ok(None);
        }
        let map = Self::load_map(&root.join(Self::MAPPING_FILE))?;
        let key = case_id.simple().to_string();
        let Some(name) = map.get(&key) else {
            return Ok(None);
        };
        let path = normalize_path(&root.join(name));
        if !is_within(&path, &root) {
            return Err("Dosya klasörü yönetilen konumun dışında.".to_string());
        }
        reject_links(&path)?;
        Ok(path.is_dir().then_some(path))
    }

    fn load_map(path: &Path) -> Result<HashMap<String, String>, String> {
        if !path.exists() {
            return Ok(HashMap::new());
        }
        reject_links(path)?;
        let text = fs::read_to_string(path)
            .map_err(|_| "Belge klasörü eşlemesi okunamadı; mevcut dosyalar değiştirilmedi.".to_string())?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|_| "Belge klasörü eşlemesi okunamadı; mevcut dosyalar değiştirilmedi.".to_string())?;
        let Value::Object(object) = value else {
            return Err("Belge klasörü eşlemesi geçersiz.".to_string());
        };
        let mut map = HashMap::new();
        let mut directories = std::collections::HashSet::new();
        for (key, value) in object {
            let parsed = Uuid::parse_str(&key).ok().filter(|id| *id != Uuid::nil());
            let Value::String(name) = value else {
                return Err("Belge klasörü eşlemesinde geçersiz veya yinelenen kayıt bulundu.".to_string());
            };
            if parsed.is_none()
                || !valid_folder(&name)
                || !directories.insert(name.to_lowercase())
                || map.contains_key(&key)
            {
                return Err("Belge klasörü eşlemesinde geçersiz veya yinelenen kayıt bulundu.".to_string());
            }
            map.insert(key, name);
        }
        Ok(map)
    }

    fn save_map(path: &Path, map: &HashMap<String, String>) -> Result<(), String> {
        let temporary = path.with_file_name(format!(
            "{}.{}.tmp",
            path.file_name().and_then(|s| s.to_str()).unwrap_or("map"),
            Uuid::new_v4().simple()
        ));
        let mut object = Map::new();
        let mut entries: Vec<(&String, &String)> = map.iter().collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        for (key, value) in entries {
            object.insert(key.clone(), Value::String(value.clone()));
        }
        let text = serde_json::to_string_pretty(&Value::Object(object)).map_err(|e| e.to_string())?;
        let result = fs::write(&temporary, text)
            .and_then(|_| fs::rename(&temporary, path))
            .map_err(|e| e.to_string());
        if temporary.exists() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

fn occupied(root: &Path, map: &HashMap<String, String>, name: &str) -> bool {
    map.values().any(|v| v.eq_ignore_ascii_case(name))
        || root.join(name).exists()
}

fn valid_folder(name: &str) -> bool {
    let length_ok = !name.is_empty() && name.chars().count() <= 200;
    let starts_ok = name.starts_with("Uzl.No.") || (name.len() == 32 && Uuid::parse_str(name).is_ok());
    length_ok
        && !name.contains("..")
        && !name.ends_with('.')
        && !name.ends_with(' ')
        && !name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        && starts_ok
}

fn sanitize(number: Option<&str>) -> String {
    let mut result = String::new();
    for character in number.unwrap_or("").trim().chars() {
        if character.is_alphanumeric() {
            result.push(character);
        } else if !result.is_empty() && !result.ends_with('-') {
            result.push('-');
        }
        if result.chars().count() >= 100 {
            break;
        }
    }
    let trimmed = result.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "Numarasız".to_string()
    } else {
        trimmed
    }
}

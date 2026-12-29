//! Otomatik yedekleme tercihi (`Veriler\.uzlastirma-auto-backup`).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use uuid::Uuid;

use crate::paths::{hide, reject_links};

pub const AUTO_BACKUP_CONFIG_FILE: &str = ".uzlastirma-auto-backup";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoBackupConfig {
    pub enabled: bool,
}

impl Default for AutoBackupConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

pub fn config_path(data_root: &Path) -> PathBuf {
    data_root.join(AUTO_BACKUP_CONFIG_FILE)
}

pub fn load_config(data_root: &Path) -> AutoBackupConfig {
    let path = config_path(data_root);
    if reject_links(&path).is_err() {
        return AutoBackupConfig::default();
    }
    let Ok(text) = fs::read_to_string(&path) else {
        return AutoBackupConfig::default();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return AutoBackupConfig::default();
    };
    let enabled = value
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    AutoBackupConfig { enabled }
}

pub fn save_config(data_root: &Path, config: AutoBackupConfig) -> Result<(), String> {
    let path = config_path(data_root);
    reject_links(&path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Klasör oluşturulamadı ({e})."))?;
    }
    let text = serde_json::to_string_pretty(&json!({
        "enabled": config.enabled,
    }))
    .map_err(|e| format!("Otomatik yedek ayarı hazırlanamadı ({e})."))?;
    let tmp = path.with_extension(format!("tmp-{}", Uuid::new_v4().simple()));
    let write_res = (|| -> Result<(), String> {
        let mut file = File::create(&tmp)
            .map_err(|e| format!("Ayar dosyası oluşturulamadı ({e})."))?;
        file.write_all(text.as_bytes())
            .map_err(|e| format!("Ayar dosyası yazılamadı ({e})."))?;
        file.sync_all()
            .map_err(|e| format!("Ayar dosyası diske eşitlenemedi ({e})."))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Ayar dosyası güncellenemedi ({err})."));
    }
    hide(&path);
    Ok(())
}

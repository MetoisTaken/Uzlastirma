use std::fs;
use std::path::Path;

use chrono::{DateTime, Datelike, Local, NaiveDateTime, Utc};
use uzlastirma_persistence::backup::{BackupArchiveInfo, BackupKind};

use super::{Controller, MessageKind};

#[derive(Debug, Clone)]
pub struct BackupItem {
    pub full_path: String,
    pub file_name: String,
    pub created_at: DateTime<Local>,
    pub created_text: String,
    pub kind: BackupKind,
    pub size_bytes: u64,
    pub size_text: String,
    pub readable: bool,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct RestoreSummary {
    pub created_at: DateTime<Local>,
    pub created_text: String,
    pub file_count: usize,
}

impl RestoreSummary {
    pub fn confirmation_text(&self) -> String {
        format!(
            "{} tarihli yedek · {} dosya\n\nMevcut kayıtlar değiştirilecek. Önce güvenlik yedeği alınacak.",
            self.created_text, self.file_count
        )
    }
}

pub(super) struct PendingRestore {
    path: String,
    digest: String,
}

impl Controller {
    pub fn refresh_backups(&mut self) {
        let directory = self.store.backup_directory();
        let mut items = Vec::new();
        if let Ok(entries) = fs::read_dir(directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                {
                    continue;
                }
                let Ok(metadata) = entry.metadata() else { continue };
                if !metadata.is_file() {
                    continue;
                }
                let file_name = entry.file_name().to_string_lossy().into_owned();
                let created_at = archive_date(&file_name, &metadata);
                let created_text = turkish_date(created_at);
                let kind = BackupKind::from_file_name(&file_name);
                let size_bytes = metadata.len();
                let size_text = super::format_backup_size(size_bytes);
                let readable = BackupArchiveInfo::read(&path).is_ok();
                let kind_text = match kind {
                    BackupKind::Automatic => "Otomatik alındı",
                    BackupKind::Manual => "Elle alındı",
                    BackupKind::Safety => "Güvenlik yedeği",
                };
                let status = if readable { "" } else { " · Okunamadı" };
                let title = format!("{created_text} · {kind_text} · {size_text}{status}");
                items.push(BackupItem {
                    full_path: path.to_string_lossy().into_owned(),
                    file_name,
                    created_at,
                    created_text,
                    kind,
                    size_bytes,
                    size_text,
                    readable,
                    title,
                });
            }
        }
        items.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        self.backup_items = items;
        self.last_automatic_backup = fs::read_to_string(directory.join("last-auto-backup.txt"))
            .ok()
            .and_then(|text| DateTime::parse_from_rfc3339(text.trim()).ok())
            .map(|date| date.with_timezone(&Utc));
    }

    pub fn backup_summary(&self) -> String {
        format!(
            "Haftalık otomatik yedekleme · {} yedek · {}",
            self.backup_items.len(),
            self.store.backup_directory().display()
        )
    }

    pub fn is_auto_backup_enabled(&self) -> bool {
        self.store.auto_backup_config().enabled
    }

    pub fn last_automatic_backup_text(&self) -> String {
        match self.last_automatic_backup {
            Some(last) => format!("Son otomatik yedek: {}", turkish_date(last.with_timezone(&Local))),
            None => "Henüz otomatik yedek alınmadı.".into(),
        }
    }

    pub fn next_automatic_backup_text(&self) -> String {
        if !self.is_auto_backup_enabled() {
            return "Otomatik yedekleme kapalı. İstediğiniz zaman açabilirsiniz.".into();
        }
        match self.last_automatic_backup {
            Some(last) if last + chrono::Duration::days(7) > Utc::now() => format!(
                "Sonraki kontrol: {}",
                turkish_date((last + chrono::Duration::days(7)).with_timezone(&Local)),
            ),
            _ => "Otomatik yedek, uygulama açıkken alınır.".into(),
        }
    }

    pub fn set_auto_backup_enabled(&mut self, enabled: bool) -> Result<(), String> {
        if self.data_error.is_some() {
            return Err("Veritabanı hazır değil.".to_string());
        }
        let cfg = self.store.set_auto_backup_enabled(enabled)?;
        if cfg.enabled {
            if let Some(result) = self.store.create_automatic_backup_if_due(Utc::now()) {
                if !result.succeeded {
                    let error = result.first_error();
                    self.fail("Otomatik yedek", "Otomatik yedek alınamadı", &error);
                    self.refresh_backups();
                    return Ok(());
                }
            }
            self.refresh_backups();
            self.notify_kind(MessageKind::Success, "Otomatik yedekleme açıldı.");
        } else {
            self.refresh_backups();
            self.notify_kind(MessageKind::Info, "Otomatik yedekleme kapatıldı.");
        }
        Ok(())
    }

    pub fn delete_backup(&mut self, archive_path: &str) -> bool {
        match self.store.delete_backup(archive_path) {
            Ok(()) => {
                if self.backup_archive_path == archive_path {
                    self.backup_archive_path.clear();
                    self.cancel_restore_backup();
                }
                self.refresh_backups();
                self.notify_kind(MessageKind::Success, "Yedek dosyası kalıcı olarak silindi.");
                true
            }
            Err(error) => {
                self.fail("Yedek silme", "Yedek dosyası silinemedi", &error);
                false
            }
        }
    }

    pub fn check_automatic_backup(&mut self) {
        self.automatic_backup_step(!self.is_first_run, self.is_backup_visible);
    }

    pub fn run_automatic_backup(&mut self) {
        self.automatic_backup_step(true, false);
    }

    fn automatic_backup_step(&mut self, report_error: bool, refresh_when_idle: bool) {
        if self.data_error.is_some() {
            return;
        }
        match self.store.create_automatic_backup_if_due(Utc::now()) {
            Some(result) if result.succeeded => self.refresh_backups(),
            Some(result) if report_error => {
                let error = result.first_error();
                self.fail("Otomatik yedek", "Otomatik yedek alınamadı", &error);
            }
            None if refresh_when_idle => self.refresh_backups(),
            _ => {}
        }
    }

    pub fn open_backups(&mut self) {
        self.is_case_editor_visible = false;
        self.is_analytics_visible = false;
        if self.profile.is_some() {
            self.is_first_run = false;
        }
        self.is_backup_visible = true;
        self.refresh_backups();
        self.clear_message();
    }

    pub fn manual_backup(&mut self) -> bool {
        if self.data_error.is_some() {
            self.notify_kind(
                MessageKind::Warning,
                "Kayıtlar okunamıyorken yeni yedek oluşturulamaz.",
            );
            return false;
        }
        let result = self.store.create_manual_backup();
        if result.succeeded {
            self.refresh_backups();
            self.notify_kind(MessageKind::Success, "Yedek oluşturuldu.");
        } else {
            let error = result.first_error();
            self.fail("Yedek oluşturma", "Yedek oluşturulamadı", &error);
        }
        result.succeeded
    }

    pub fn set_backup_archive_path(&mut self, path: &str) {
        if self.backup_archive_path != path {
            self.backup_archive_path = path.to_string();
            self.cancel_restore_backup();
        }
    }

    pub fn choose_backup_file(&mut self, path: &str) {
        self.backup_archive_path = path.to_string();
        self.cancel_restore_backup();
    }

    pub fn prepare_restore_backup(&mut self) -> Option<RestoreSummary> {
        self.cancel_restore_backup();
        let path = self.backup_archive_path.trim().trim_matches('"').to_string();
        if path.is_empty() {
            self.notify_kind(MessageKind::Warning, "Geri yüklenecek yedeği seçin.");
            return None;
        }
        let archive = Path::new(&path);
        let metadata = match fs::metadata(archive) {
            Ok(metadata) => metadata,
            Err(error) => {
                self.fail("Yedek okuma", "Yedek dosyası bulunamadı", &error.to_string());
                return None;
            }
        };
        let (info, digest) = match BackupArchiveInfo::for_confirmation(archive) {
            Ok(summary) => summary,
            Err(message) => {
                self.log_failure("Yedek okuma", &message);
                self.message_error(message);
                return None;
            }
        };
        let file_name = archive
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let created_at = archive_date(file_name, &metadata);
        self.restore_confirmation = Some(PendingRestore { path, digest });
        self.clear_message();
        Some(RestoreSummary {
            created_at,
            created_text: turkish_date(created_at),
            file_count: info.file_count,
        })
    }

    pub fn cancel_restore_backup(&mut self) {
        self.restore_confirmation = None;
    }

    pub fn confirm_restore_backup(&mut self) -> bool {
        let Some(approval) = self.restore_confirmation.take() else {
            return false;
        };
        let result = self
            .store
            .restore_backup_checked(&approval.path, Some(&approval.digest));
        if !result.succeeded {
            let message = result.first_error();
            self.log_failure("Yedek geri yükleme", &message);
            let split = message
                .find(uzlastirma_persistence::backup::RESTORE_STRANDED)
                .unwrap_or(message.len());
            let (cause, stranded) = message.split_at(split);
            let mut shown = restore_failure_text(cause.trim_end());
            if !stranded.is_empty() {
                // Kayıtlar yerinde değilken çalışılmaz: kurtarma hemen yeniden denenir, olmazsa
                // kurtarma ekranı kayıtların yerini yazar.
                self.initialize();
                let place = if self.data_error.is_none() {
                    "Eski kayıtlarınız yerine kondu."
                } else {
                    stranded
                };
                shown = format!("{shown}\n{place}");
            }
            self.message_error(shown);
            return false;
        }
        self.current_case = None;
        self.report = None;
        self.parties.clear();
        self.offers.clear();
        self.documents.clear();
        self.refresh_outputs();
        self.reset_party_form();
        self.reset_additional_forms();
        self.is_first_run = false;
        self.is_case_editor_visible = false;
        self.initialize();
        self.is_backup_visible = true;
        self.refresh_backups();
        self.notify_kind(
            MessageKind::Success,
            "Yedek geri yüklendi. Önceki kayıtlar güvenlik yedeğinde.",
        );
        true
    }
}

/// Sistemden gelen teknik iletiyi anlaşılır nedene çevirir; yedeğin kendi iletileri aynen kalır.
fn restore_failure_text(cause: &str) -> String {
    if let Some(text) = crate::errors::explanation(cause) {
        return text.to_string();
    }
    let text = crate::errors::failure_message("Yedek geri yüklenemedi", cause);
    let disk_full = text.contains("Diskte");
    if disk_full {
        text
    } else {
        format!("{text} Açık belge varsa kapatıp yeniden deneyin.")
    }
}

fn archive_date(file_name: &str, metadata: &fs::Metadata) -> DateTime<Local> {
    if let Some(stamp) = file_name
        .strip_prefix("uzlastirma-")
        .and_then(|name| name.split_once('-'))
        .and_then(|(_, stamp)| stamp.get(..18))
    {
        if let Ok(date) = NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S%3f") {
            return date.and_utc().with_timezone(&Local);
        }
    }
    metadata
        .modified()
        .or_else(|_| metadata.created())
        .map(DateTime::<Local>::from)
        .unwrap_or_else(|_| DateTime::UNIX_EPOCH.with_timezone(&Local))
}

fn turkish_date(date: DateTime<Local>) -> String {
    const MONTHS: [&str; 12] = [
        "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran",
        "Temmuz", "Ağustos", "Eylül", "Ekim", "Kasım", "Aralık",
    ];
    format!(
        "{} {} {}, {}",
        date.day(),
        MONTHS[date.month0() as usize],
        date.year(),
        date.format("%H:%M")
    )
}

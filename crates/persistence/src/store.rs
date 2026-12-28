use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, NaiveDate, NaiveTime, SecondsFormat, Utc};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use uuid::Uuid;

use uzlastirma_domain::*;

use crate::auto_backup_config::{load_config, save_config, AutoBackupConfig};
use crate::backup::{recover_interrupted_restore, sha256_file, BackupResult, BackupService, BACKUP_CORRUPT};
use crate::paths::{
    is_reparse_point, is_within, normalize_path, reject_links, to_slash, CaseDocumentPaths,
};
use crate::schema::{migrate, open_connection, sqlite_message};
use crate::storage::{
    PortableStorageProbe, StorageAccessMonitor, DEFAULT_GRACE_PERIOD, DEFAULT_PROBE_TIMEOUT,
    DEFAULT_RETRY_INTERVAL,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseDeletionMode {
    Cancel,
    ApplicationOnly,
    WithOutputs,
}

#[derive(Debug, Clone, Default)]
pub struct CaseDeletionResult {
    pub unremoved_outputs: Option<String>,
}

pub type CasesWithParties = (Vec<CaseFile>, HashMap<Uuid, Vec<Party>>);
pub type CaseDetails = (
    Option<ReportDraft>,
    Vec<Party>,
    Vec<Offer>,
    Vec<GeneratedDocumentRecord>,
);

#[derive(Debug, Clone)]
pub struct OfferGenerationCommit {
    pub case_saved: bool,
    pub report_saved: bool,
    pub report: Option<ReportDraft>,
}

#[derive(Debug, Clone)]
pub struct ReportGenerationCommit {
    pub case: CaseFile,
    pub report: ReportDraft,
}

#[derive(Debug, Clone)]
pub struct CaseDocumentCommit {
    pub case: CaseFile,
    pub report_saved: bool,
    pub report: Option<ReportDraft>,
}

/// Belge yayını sırasında korunması gereken kayıtlı girdi anlık görüntüsü.
/// `expected_case` üretimin kullandığı planlanmış dosyadır; `prior_case` ise
/// hazırlık anında depodaki içeriktir. Yalnız `UpdatedAt` farkı eşit sayılır.
#[derive(Debug, Clone, Copy)]
pub struct GenerationInputs<'a> {
    pub prior_case: Option<&'a CaseFile>,
    pub expected_case: &'a CaseFile,
    pub expected_profile: Option<&'a MediatorProfile>,
    pub expected_parties: &'a [Party],
    /// Doğruysa dosyanın bütün tarafları tam liste olarak karşılaştırılır (rapor).
    /// Yanlışsa yalnız `expected_parties` içindeki hedefli taraflar karşılaştırılır.
    pub all_parties: bool,
}

/// Sadece `updated_at` damgası farklı olan aynı kayıt içerik olarak eşittir.
fn same_case_content(a: &CaseFile, b: &CaseFile) -> bool {
    let mut a = a.clone();
    a.updated_at = b.updated_at;
    a == *b
}

/// Dilekçe üretimi sürerken aynı taslağın henüz etkinleşmeden Ctrl+S ile kaydedilmesi
/// çakışma sayılmaz; gerekçe, gün, tarih veya başka herhangi bir dosya alanı değişirse çakışır.
fn matches_unrecorded_extension_draft(
    latest: &CaseFile,
    prior: &CaseFile,
    expected: &CaseFile,
) -> bool {
    let mut normalized = latest.clone();
    let mut adjusted = false;
    if !prior.extension1_enabled
        && expected.extension1_enabled
        && !latest.extension1_enabled
        && latest.extension1_reason == expected.extension1_reason
        && (latest.extension1_days == 0 || latest.extension1_days == expected.extension1_days)
        && (latest.extension1_date.is_none() || latest.extension1_date == expected.extension1_date)
    {
        normalized.extension1_enabled = expected.extension1_enabled;
        normalized.extension1_date = expected.extension1_date;
        normalized.extension1_days = expected.extension1_days;
        adjusted = true;
    }
    if !prior.extension2_enabled
        && expected.extension2_enabled
        && !latest.extension2_enabled
        && latest.extension2_reason == expected.extension2_reason
        && (latest.extension2_days == 0 || latest.extension2_days == expected.extension2_days)
        && (latest.extension2_date.is_none() || latest.extension2_date == expected.extension2_date)
    {
        normalized.extension2_enabled = expected.extension2_enabled;
        normalized.extension2_date = expected.extension2_date;
        normalized.extension2_days = expected.extension2_days;
        adjusted = true;
    }
    adjusted && same_case_content(&normalized, expected)
}

fn same_profile_content(a: &MediatorProfile, b: &MediatorProfile) -> bool {
    let mut a = a.clone();
    a.created_at = b.created_at;
    a.updated_at = b.updated_at;
    a == *b
}

fn same_party_content(a: &Party, b: &Party) -> bool {
    let mut a = a.clone();
    a.updated_at = b.updated_at;
    a == *b
}

fn shared_report_fields_changed(planned: &CaseFile, prior: Option<&CaseFile>) -> bool {
    prior.is_some_and(|prior| {
        prior.result != planned.result
            || prior.report_date != planned.report_date
            || prior.report_place != planned.report_place
    })
}

fn stale_generation_message(document_kind: &str) -> String {
    if document_kind == "Teklif" {
        "Teklif üretim sırasında değişti. Belgeyi yeniden oluşturun.".to_string()
    } else if document_kind == "Rapor" {
        "Rapor üretim sırasında değişti. Belgeyi yeniden oluşturun.".to_string()
    } else if ExtensionPetition::is_document_kind(document_kind) {
        "Ek süre üretim sırasında değişti. Belgeyi yeniden oluşturun.".to_string()
    } else {
        "Ek belge üretim sırasında değişti. Belgeyi yeniden oluşturun.".to_string()
    }
}

pub(crate) fn uid(text: &str) -> Uuid {
    Uuid::parse_str(text).unwrap_or_default()
}

/// SQLite zamanı için tek ayrıştırma kaynağı (RFC3339).
fn parse_timestamp_text(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

fn ts(text: &str) -> DateTime<Utc> {
    parse_timestamp_text(text).unwrap_or_else(Utc::now)
}

fn ts_opt(text: Option<String>) -> Option<DateTime<Utc>> {
    text.as_deref().and_then(parse_timestamp_text)
}

fn parse_date_text(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()
}

fn date(text: Option<String>) -> Option<NaiveDate> {
    text.and_then(|t| parse_date_text(&t))
}

fn parse_time_text(text: &str) -> Option<NaiveTime> {
    let t = text.trim();
    NaiveTime::parse_from_str(t, "%H:%M:%S%.f")
        .or_else(|_| NaiveTime::parse_from_str(t, "%H:%M:%S"))
        .or_else(|_| NaiveTime::parse_from_str(t, "%H:%M"))
        .ok()
}

fn time_opt(text: Option<String>) -> Option<NaiveTime> {
    text.and_then(|t| parse_time_text(&t))
}

pub(crate) fn rfc3339(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

fn rfc3339_opt(value: Option<DateTime<Utc>>) -> Option<String> {
    value.map(rfc3339)
}

pub struct Store {
    root: PathBuf,
    documents_root: PathBuf,
    backup_directory: PathBuf,
    database_path: PathBuf,
    backup_service: BackupService,
    gate: Mutex<()>,
}

impl Store {
    /// Opens (or creates) a workspace with explicit data root and documents root.
    pub fn new(root: impl AsRef<Path>, documents_root: impl AsRef<Path>) -> Result<Self, String> {
        let store = Self::attach(root, documents_root)?;
        store.prepare()?;
        Ok(store)
    }

    /// Klasörlere bağlanır ama veritabanını açmaz. Veritabanı okunamadığında program yine de
    /// açılıp durumu anlatabilsin ve yedekten geri yükleyebilsin diye [`Self::prepare`]den ayrıdır.
    pub fn attach(root: impl AsRef<Path>, documents_root: impl AsRef<Path>) -> Result<Self, String> {
        let root = normalize_path(root.as_ref());
        let documents_root = normalize_path(documents_root.as_ref());
        reject_links(&root)?;
        reject_links(&documents_root)?;
        let database_path = root.join("data").join("uzlastirma.db");
        reject_links(&database_path)?;
        let backup_directory = root.join("backups");
        let backup_service = BackupService::new(&root, &backup_directory, Some(&documents_root));
        Ok(Self {
            root,
            documents_root,
            backup_directory,
            database_path,
            backup_service,
            gate: Mutex::new(()),
        })
    }

    /// Veritabanını kullanıma hazırlar: ilk kurulumda oluşturur, eskiyse yükseltir ve bütünlüğünü
    /// denetler. Daha önce kullanılmış bir klasörde veritabanı kayıpsa boş bir yenisini
    /// oluşturmaz; aksi hâlde kayıtlar silinmiş gibi görünürdü.
    pub fn prepare(&self) -> Result<(), String> {
        let _guard = self.lock();
        recover_interrupted_restore(&self.root, &self.documents_root)?;
        let home = self.root.parent().unwrap_or(&self.root);
        PortableStorageProbe::prevent_empty_recreation(home, &self.database_path, &self.documents_root)?;
        for folder in [&self.root.join("data"), &self.backup_directory, &self.documents_root] {
            if let Err(error) = fs::create_dir_all(folder) {
                return Err(prepare_folder_error(folder, &error));
            }
        }
        let connection = open_connection(&self.database_path, true)?;
        let check: String = connection
            .query_row("PRAGMA quick_check(1);", [], |row| row.get(0))
            .map_err(sqlite_message)?;
        if !check.eq_ignore_ascii_case("ok") {
            return Err(format!("Kayıt dosyası bozulmuş. ({check})"));
        }
        migrate(&connection)
    }

    /// Taşınabilir (portable) yerleşim: exe yanında `Veriler\` ve `Dosyalar\`.
    pub fn open_portable(base_dir: impl AsRef<Path>) -> Result<Self, String> {
        let store = Self::attach_portable(base_dir)?;
        store.prepare()?;
        Ok(store)
    }

    pub fn attach_portable(base_dir: impl AsRef<Path>) -> Result<Self, String> {
        let base = normalize_path(base_dir.as_ref());
        Self::attach(base.join("Veriler"), base.join("Dosyalar"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn documents_root(&self) -> &Path {
        &self.documents_root
    }

    pub fn backup_directory(&self) -> &Path {
        &self.backup_directory
    }

    pub fn database_path(&self) -> &Path {
        &self.database_path
    }

    /// Creates a read-only storage access monitor for this workspace, using the
    /// production timing (1s probe timeout, 5s grace period, 400ms retry).
    ///
    /// The monitor checks the storage identity marker in the parent folder of
    /// the data root (creating it atomically on first use), the data and
    /// documents folders, and readability of the SQLite database. Polling the
    /// monitor never creates or repairs any of them.
    pub fn create_storage_monitor(&self) -> StorageAccessMonitor {
        self.create_storage_monitor_with_timing(
            DEFAULT_PROBE_TIMEOUT,
            DEFAULT_GRACE_PERIOD,
            DEFAULT_RETRY_INTERVAL,
        )
    }

    /// Same as [`Self::create_storage_monitor`] with explicit probe timing.
    /// Intended for callers that own their scheduling and for tests that cannot
    /// wait for the default cadence.
    pub fn create_storage_monitor_with_timing(
        &self,
        probe_timeout: std::time::Duration,
        grace_period: std::time::Duration,
        retry_interval: std::time::Duration,
    ) -> StorageAccessMonitor {
        let root = std::path::absolute(&self.root).unwrap_or_else(|_| self.root.clone());
        let home = root
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root.clone());
        let probe =
            PortableStorageProbe::new(&home, &root, &self.documents_root, &self.database_path);
        StorageAccessMonitor::with_timeouts(
            move || probe.read_issue(),
            probe_timeout,
            grace_period,
            retry_interval,
        )
    }

    pub(crate) fn with_read<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut conn = open_connection(&self.database_path, false)?;
        f(&mut conn)
    }

    pub(crate) fn with_write<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut conn = open_connection(&self.database_path, false)?;
        f(&mut conn)
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---------------------------------------------------------------------
    // Path mapping (documents/... namespace)
    // ---------------------------------------------------------------------

    pub fn case_folder(&self, case_id: Uuid, conciliation_no: Option<&str>) -> Result<PathBuf, String> {
        CaseDocumentPaths::get_directory(&self.documents_root, case_id, conciliation_no)
    }

    pub fn find_case_folder(&self, case_id: Uuid) -> Result<Option<PathBuf>, String> {
        CaseDocumentPaths::find_existing_directory(&self.documents_root, case_id)
    }

    pub fn store_path(&self, path: Option<&str>) -> Option<String> {
        let value = path?;
        if value.is_empty() {
            return Some(String::new());
        }
        if !Path::new(value).is_absolute() {
            return match self.resolve_path(value) {
                Ok(resolved) => self.store_path(Some(&resolved)),
                Err(_) => Some(value.to_string()),
            };
        }
        let full = normalize_path(Path::new(value));
        if is_within(&full, &self.documents_root) {
            let relative = full.strip_prefix(&self.documents_root).ok()?;
            return Some(format!("documents/{}", to_slash(relative)));
        }
        if is_within(&full, &self.root) {
            let relative = full.strip_prefix(&self.root).ok()?;
            return Some(to_slash(relative));
        }
        Some(value.to_string())
    }

    pub fn resolve_path(&self, path: &str) -> Result<String, String> {
        if path.is_empty() {
            return Ok(String::new());
        }
        let normalized = path.replace('\\', "/");
        if normalized.split('/').any(|segment| segment == "." || segment == "..") {
            return Err("Belge yolu üst klasöre çıkamaz.".to_string());
        }
        let lower = normalized.to_ascii_lowercase();
        if lower.starts_with("documents/") || lower.starts_with("dosyalar/") {
            let rest = &normalized[normalized.find('/').map(|i| i + 1).unwrap_or(0)..];
            let full = normalize_path(&self.documents_root.join(rest));
            if !is_within(&full, &self.documents_root) {
                return Err("Belge yolu Dosyalar klasörü dışına çıkamaz.".to_string());
            }
            reject_links(&full)?;
            return Ok(full.to_string_lossy().to_string());
        }
        if !Path::new(path).is_absolute() {
            let full = normalize_path(&self.root.join(path));
            if !is_within(&full, &self.root) {
                return Err("Belge yolu veri klasörü dışına çıkamaz.".to_string());
            }
            reject_links(&full)?;
            return Ok(full.to_string_lossy().to_string());
        }
        let absolute = normalize_path(Path::new(path));
        if is_within(&absolute, &self.documents_root) {
            reject_links(&absolute)?;
            return Ok(absolute.to_string_lossy().to_string());
        }
        if is_within(&absolute, &self.root) {
            reject_links(&absolute)?;
            return Ok(absolute.to_string_lossy().to_string());
        }
        Ok(path.to_string())
    }

    // ---------------------------------------------------------------------
    // Profile
    // ---------------------------------------------------------------------

    pub fn load_profile(&self) -> Result<Option<MediatorProfile>, String> {
        let _guard = self.lock();
        self.with_read(|connection| Self::read_profile(connection))
    }

    fn profile_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediatorProfile> {
        Ok(MediatorProfile {
            id: uid(&row.get::<_, String>(0)?),
            tc_kimlik_no: row.get(1)?,
            full_name: row.get(2)?,
            registry_no: row.get(3)?,
            phone: row.get(4)?,
            email: row.get(5)?,
            bank_name: row.get(6)?,
            iban: row.get(7)?,
            address: row.get(8)?,
            created_at: ts(&row.get::<_, String>(9)?),
            updated_at: ts(&row.get::<_, String>(10)?),
        })
    }

    pub(crate) fn read_profile(connection: &Connection) -> Result<Option<MediatorProfile>, String> {
        let mut statement = connection
            .prepare(
                "SELECT Id, TcKimlikNo, FullName, RegistryNo, Phone, Email, BankName, Iban, Address, CreatedAt, UpdatedAt \
                 FROM MediatorProfiles ORDER BY UpdatedAt DESC LIMIT 1;",
            )
            .map_err(sqlite_message)?;
        statement
            .query_row([], Self::profile_from_row)
            .optional()
            .map_err(sqlite_message)
    }

    fn read_profile_by_id(connection: &Connection, id: Uuid) -> Result<Option<MediatorProfile>, String> {
        let mut statement = connection
            .prepare(
                "SELECT Id, TcKimlikNo, FullName, RegistryNo, Phone, Email, BankName, Iban, Address, CreatedAt, UpdatedAt \
                 FROM MediatorProfiles WHERE Id = ?1 LIMIT 1;",
            )
            .map_err(sqlite_message)?;
        statement
            .query_row(params![id.to_string()], Self::profile_from_row)
            .optional()
            .map_err(sqlite_message)
    }

    pub fn save_profile(&self, profile: &MediatorProfile) -> Result<(), String> {
        let _guard = self.lock();
        self.with_write(|connection| {
            connection
                .execute(
                    "INSERT INTO MediatorProfiles (Id, TcKimlikNo, FullName, RegistryNo, Phone, Email, BankName, Iban, Address, CreatedAt, UpdatedAt) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
                     ON CONFLICT(Id) DO UPDATE SET TcKimlikNo = excluded.TcKimlikNo, FullName = excluded.FullName, \
                        RegistryNo = excluded.RegistryNo, Phone = excluded.Phone, Email = excluded.Email, BankName = excluded.BankName, \
                        Iban = excluded.Iban, Address = excluded.Address, UpdatedAt = excluded.UpdatedAt;",
                    params![
                        profile.id.to_string(),
                        profile.tc_kimlik_no,
                        profile.full_name,
                        profile.registry_no,
                        profile.phone,
                        profile.email,
                        profile.bank_name,
                        profile.iban,
                        profile.address,
                        rfc3339(profile.created_at),
                        rfc3339(profile.updated_at),
                    ],
                )
                .map_err(sqlite_message)?;
            Ok(())
        })
    }

    // ---------------------------------------------------------------------
    // Case files
    // ---------------------------------------------------------------------

    pub fn list_cases(&self) -> Result<Vec<CaseFile>, String> {
        let _guard = self.lock();
        self.with_read(|connection| Self::read_cases(connection))
    }

    pub fn list_cases_with_parties(&self) -> Result<CasesWithParties, String> {
        let _guard = self.lock();
        self.with_read(|connection| {
            let snapshot = connection.transaction().map_err(sqlite_message)?;
            let cases = Self::read_cases(&snapshot)?;
            let mut by_case = HashMap::<Uuid, Vec<Party>>::new();
            for party in Self::read_parties(&snapshot, None)? {
                by_case.entry(party.case_id).or_default().push(party);
            }
            snapshot.commit().map_err(sqlite_message)?;
            Ok((cases, by_case))
        })
    }

    pub fn load_case_by_id(&self, id: Uuid) -> Result<Option<CaseFile>, String> {
        let _guard = self.lock();
        self.with_read(|connection| Self::read_case_by_id(connection, id))
    }

    /// Üretim öncesi hedefli ön kontrol: dosya, profil ve ilgili taraflar
    /// hâlâ hazırlık anındaki içerikle aynı mı? Tam arşiv taraması yapmaz.
    pub fn generation_inputs_match(&self, inputs: &GenerationInputs<'_>) -> Result<bool, String> {
        let _guard = self.lock();
        self.with_read(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            let matches = validate_generation_inputs(&tx, inputs)?;
            tx.commit().map_err(sqlite_message)?;
            Ok(matches)
        })
    }

    fn read_case_by_id(connection: &Connection, id: Uuid) -> Result<Option<CaseFile>, String> {
        let mut statement = connection
            .prepare(&format!("{CASE_SELECT} WHERE Id = ?1 LIMIT 1;"))
            .map_err(sqlite_message)?;
        statement
            .query_row(params![id.to_string()], case_from_row)
            .optional()
            .map_err(sqlite_message)
    }

    pub(crate) fn read_cases(connection: &Connection) -> Result<Vec<CaseFile>, String> {
        let mut statement = connection
            .prepare(&format!("{CASE_SELECT} ORDER BY CreatedAt DESC;"))
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map([], case_from_row)
            .map_err(sqlite_message)?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row.map_err(sqlite_message)?);
        }
        Ok(result)
    }

    pub fn save_case(&self, file: &CaseFile) -> Result<(), String> {
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            let prev = Self::read_case_by_id(&tx, file.id)?;
            save_case_tx(&tx, file)?;
            record_case_manual_edits(&tx, prev.as_ref(), file)?;
            tx.commit().map_err(sqlite_message)?;
            Ok(())
        })
    }

    /// Dosya ve isteğe bağlı rapor taslağı/edimleri tek SQLite işleminde yazar.
    pub fn save_case_with_report(
        &self,
        file: &CaseFile,
        report: Option<(&Report, &[PerformanceItem])>,
    ) -> Result<(), String> {
        if let Some((report, _)) = report {
            if report.case_id != file.id {
                return Err("Rapor ve dosya aynı kayda ait olmalıdır.".to_string());
            }
        }
        let stored_report = report.map(|(report, items)| (self.stored_report(report), items));
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            let prev = Self::read_case_by_id(&tx, file.id)?;
            save_case_tx(&tx, file)?;
            record_case_manual_edits(&tx, prev.as_ref(), file)?;
            if let Some((report, items)) = &stored_report {
                save_report_tx(&tx, report, items)?;
            }
            tx.commit().map_err(sqlite_message)?;
            Ok(())
        })
    }

    fn delete_case_row(&self, connection: &mut Connection, id: Uuid) -> Result<(), String> {
        if id == Uuid::nil() {
            return Err("Dosya kimliği boş olamaz.".to_string());
        }
        let tx = connection.transaction().map_err(sqlite_message)?;
        let case_text = id.to_string();
        let conflicting: i64 = tx
            .query_row(
                "SELECT EXISTS ( \
                    SELECT 1 FROM Offers o JOIN Parties p ON p.Id=o.RecipientPartyId WHERE p.CaseId=?1 AND o.CaseId<>?1 \
                    UNION ALL \
                    SELECT 1 FROM GeneratedDocuments d JOIN Parties p ON p.Id=d.RecipientPartyId WHERE p.CaseId=?1 AND d.CaseId<>?1 \
                    UNION ALL \
                    SELECT 1 FROM Parties q JOIN Parties p ON p.Id IN (q.LegalRepresentativeId, q.RepresentedPartyId, q.AttorneyClientId) \
                        WHERE p.CaseId=?1 AND q.CaseId<>?1);",
                params![case_text],
                |row| row.get(0),
            )
            .map_err(sqlite_message)?;
        if conflicting != 0 {
            return Err("Bu dosyada başka dosyaya ait bağlantı bulundu; kayıtlar silinmedi.".to_string());
        }
        let changed = tx
            .execute("DELETE FROM CaseFiles WHERE Id=?1;", params![case_text])
            .map_err(sqlite_message)?;
        if changed != 1 {
            return Err("Silinecek dosya bulunamadı.".to_string());
        }
        tx.commit().map_err(sqlite_message)?;
        Ok(())
    }

    pub fn delete_case(&self, id: Uuid, mode: CaseDeletionMode) -> Result<CaseDeletionResult, String> {
        let _guard = self.lock();
        match mode {
            CaseDeletionMode::Cancel => Err("Bir silme seçeneği seçilmeli.".to_string()),
            CaseDeletionMode::ApplicationOnly => {
                self.with_write(|connection| self.delete_case_row(connection, id))?;
                Ok(CaseDeletionResult::default())
            }
            CaseDeletionMode::WithOutputs => {
                let source = self.find_case_folder(id)?;
                let Some(source) = source else {
                    self.with_write(|connection| self.delete_case_row(connection, id))?;
                    return Ok(CaseDeletionResult::default());
                };
                let stage = CaseDocumentPaths::deletion_stage_path(&self.documents_root, id);
                if stage.exists() {
                    return Err("Önceki silme işleminden kalan bir belge klasörü var; belgeler silinmedi. Yalnız kaydı silebilirsiniz.".to_string());
                }
                if !is_within(&source, &self.documents_root) || !is_within(&stage, &self.documents_root) {
                    return Err("Dosya klasörü güvenli sınırın dışında.".to_string());
                }
                reject_links(&stage)?;
                verify_own_tree(&source)?;
                fs::rename(&source, &stage).map_err(|e| e.to_string())?;
                let delete_result = self.with_write(|connection| self.delete_case_row(connection, id));
                if let Err(error) = delete_result {
                    return match fs::rename(&stage, &source) {
                        Ok(()) => Err(error),
                        Err(restore_error) => Err(format!(
                            "Belge klasörünün adı geçici olarak değişti; belgeler silinmedi. Dosyayı yeniden açtığınızda klasör yerine konur. ({}: {restore_error})",
                            stage.display()
                        )),
                    };
                }
                match (|| -> Result<(), String> {
                    verify_own_tree(&stage)?;
                    fs::remove_dir_all(&stage).map_err(|e| e.to_string())
                })() {
                    Ok(()) => Ok(CaseDeletionResult::default()),
                    Err(_) => Ok(CaseDeletionResult {
                        unremoved_outputs: Some(stage.to_string_lossy().to_string()),
                    }),
                }
            }
        }
    }

    // ---------------------------------------------------------------------
    // Parties
    // ---------------------------------------------------------------------

    pub fn list_parties(&self, case_id: Uuid) -> Result<Vec<Party>, String> {
        let _guard = self.lock();
        self.with_read(|connection| Self::read_parties(connection, Some(case_id)))
    }

    pub(crate) fn read_parties(connection: &Connection, case_id: Option<Uuid>) -> Result<Vec<Party>, String> {
        let case_id = case_id.map(|id| id.to_string());
        let sql = if case_id.is_some() {
            format!("{PARTY_SELECT} WHERE CaseId = ?1 ORDER BY CreatedAt, rowid;")
        } else {
            format!("{PARTY_SELECT} ORDER BY CreatedAt, rowid;")
        };
        let mut statement = connection
            .prepare(&sql)
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map(params_from_iter(case_id), party_from_row)
            .map_err(sqlite_message)?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row.map_err(sqlite_message)?);
        }
        Ok(result)
    }

    fn read_parties_by_ids(
        connection: &Connection,
        case_id: Uuid,
        ids: &[Uuid],
    ) -> Result<Vec<Party>, String> {
        let unique: HashSet<Uuid> = ids.iter().copied().collect();
        if unique.is_empty() {
            return Ok(Vec::new());
        }
        let mut ordered: Vec<Uuid> = unique.into_iter().collect();
        ordered.sort_unstable();
        let placeholders: Vec<String> = (0..ordered.len())
            .map(|index| format!("?{}", index + 2))
            .collect();
        let sql = format!(
            "{PARTY_SELECT} WHERE CaseId = ?1 AND Id IN ({}) ORDER BY CreatedAt, rowid;",
            placeholders.join(", ")
        );
        let mut arguments = Vec::with_capacity(ordered.len() + 1);
        arguments.push(case_id.to_string());
        arguments.extend(ordered.into_iter().map(|id| id.to_string()));
        let mut statement = connection.prepare(&sql).map_err(sqlite_message)?;
        let rows = statement
            .query_map(params_from_iter(arguments.iter()), party_from_row)
            .map_err(sqlite_message)?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row.map_err(sqlite_message)?);
        }
        Ok(result)
    }

    pub fn save_party(&self, party: &Party) -> Result<(), String> {
        self.save_parties(std::slice::from_ref(party))
    }

    pub fn save_parties(&self, parties: &[Party]) -> Result<(), String> {
        if parties.is_empty() {
            return Ok(());
        }
        let case_id = parties[0].case_id;
        if case_id == Uuid::nil() {
            return Err("Taraf kimlikleri benzersiz olmalı ve aynı dosyaya ait olmalıdır.".to_string());
        }
        let mut ids = HashSet::new();
        for party in parties {
            if party.id == Uuid::nil() || party.case_id != case_id || !ids.insert(party.id) {
                return Err("Taraf kimlikleri benzersiz olmalı ve aynı dosyaya ait olmalıdır.".to_string());
            }
        }
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            let mut known_roles: HashMap<Uuid, PartyRoleCode> = HashMap::new();
            {
                let mut statement = tx
                    .prepare("SELECT Id, RoleCode FROM Parties WHERE CaseId = ?1;")
                    .map_err(sqlite_message)?;
                let rows = statement
                    .query_map(params![case_id.to_string()], |row| {
                        Ok((uid(&row.get::<_, String>(0)?), PartyRoleCode::from_i32(row.get(1)?)))
                    })
                    .map_err(sqlite_message)?;
                for row in rows {
                    let (id, role) = row.map_err(sqlite_message)?;
                    known_roles.insert(id, role);
                }
            }
            for party in parties {
                known_roles.insert(party.id, party.role_code);
            }
            for party in parties {
                if let Some(client_id) = party.attorney_client_id {
                    if party.role_code != PartyRoleCode::Vekil
                        || client_id == party.id
                        || !known_roles
                            .get(&client_id)
                            .map(|role| *role != PartyRoleCode::Vekil)
                            .unwrap_or(false)
                    {
                        return Err("Vekil başka bir dosyanın tarafına, kendisine veya bir başka vekile bağlanamaz.".to_string());
                    }
                }
                if party.role_code == PartyRoleCode::Vekil
                    && (party.is_legal_representative
                        || party.represented_party_id.is_some()
                        || party.legal_representative_id.is_some())
                {
                    return Err("Vekil, kanuni temsilci bağlantısı kullanamaz.".to_string());
                }
                ensure_existing_id_belongs_to_case(&tx, "Parties", party.id, case_id)?;
                for linked in [party.legal_representative_id, party.represented_party_id].into_iter().flatten() {
                    if linked == party.id || !known_roles.contains_key(&linked) {
                        return Err("Temsilci ve temsil edilen taraf aynı dosyada bulunmalı ve kendisi olmamalıdır.".to_string());
                    }
                }
            }
            let prev_parties: HashMap<Uuid, Party> = Self::read_parties(&tx, Some(case_id))?
                .into_iter()
                .map(|p| (p.id, p))
                .collect();
            for party in parties {
                save_party_tx(&tx, party)?;
                record_party_manual_edits(&tx, prev_parties.get(&party.id), party)?;
            }
            tx.commit().map_err(sqlite_message)?;
            Ok(())
        })
    }

    pub fn delete_party(&self, case_id: Uuid, party_id: Uuid) -> Result<(), String> {
        if case_id == Uuid::nil() || party_id == Uuid::nil() {
            return Err("Dosya ve taraf kimliği boş olamaz.".to_string());
        }
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
        #[derive(Clone)]
        struct Link {
            id: Uuid,
            is_legal_representative: bool,
            legal_representative_id: Option<Uuid>,
            represented_party_id: Option<Uuid>,
        }
        let mut parties: HashMap<Uuid, Link> = HashMap::new();
        {
            let mut statement = tx
                .prepare("SELECT Id, IsLegalRepresentative, LegalRepresentativeId, RepresentedPartyId FROM Parties WHERE CaseId = ?1;")
                .map_err(sqlite_message)?;
            let rows = statement
                .query_map(params![case_id.to_string()], |row| {
                    Ok(Link {
                        id: uid(&row.get::<_, String>(0)?),
                        is_legal_representative: row.get::<_, i64>(1)? != 0,
                        legal_representative_id: row.get::<_, Option<String>>(2)?.map(|s| uid(&s)),
                        represented_party_id: row.get::<_, Option<String>>(3)?.map(|s| uid(&s)),
                    })
                })
                .map_err(sqlite_message)?;
            for row in rows {
                let link = row.map_err(sqlite_message)?;
                parties.insert(link.id, link);
            }
        }
        let Some(selected) = parties.get(&party_id).cloned() else {
            return Err("Silinecek taraf seçilen dosyada bulunamadı.".to_string());
        };
        const INVALID_LINKS: &str =
            "Temsilci bağlantıları tutarsız veya paylaşılıyor; kayıtlar silinmedi. Önce taraf bağlantılarını düzenleyin.";
        let child = if selected.is_legal_representative {
            match (selected.legal_representative_id, selected.represented_party_id) {
                (None, Some(owner_id)) => parties.get(&owner_id).cloned().ok_or(INVALID_LINKS)?,
                _ => return Err(INVALID_LINKS.to_string()),
            }
        } else {
            selected.clone()
        };
        if child.is_legal_representative || child.represented_party_id.is_some() {
            return Err(INVALID_LINKS.to_string());
        }
        let mut ids: Vec<Uuid> = vec![child.id];
        if let Some(representative_id) = child.legal_representative_id {
            let representative = parties.get(&representative_id).ok_or(INVALID_LINKS)?;
            if representative_id == child.id
                || !representative.is_legal_representative
                || representative.represented_party_id != Some(child.id)
                || representative.legal_representative_id.is_some()
            {
                return Err(INVALID_LINKS.to_string());
            }
            ids.push(representative_id);
        }
        let id_set: HashSet<Uuid> = ids.iter().copied().collect();
        if !id_set.contains(&selected.id)
            || parties.values().any(|p| {
                !id_set.contains(&p.id)
                    && (p.legal_representative_id.map(|r| id_set.contains(&r)).unwrap_or(false)
                        || p.represented_party_id.map(|r| id_set.contains(&r)).unwrap_or(false))
            })
        {
            return Err(INVALID_LINKS.to_string());
        }
        let placeholders = vec!["?"; ids.len()].join(",");
        let id_strings: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
        // Cross-case orphan check
        let cross_sql = format!(
            "SELECT EXISTS(SELECT 1 FROM Parties WHERE Id NOT IN ({ph}) AND (LegalRepresentativeId IN ({ph}) OR RepresentedPartyId IN ({ph})));",
            ph = placeholders
        );
        let mut cross_args: Vec<String> = Vec::new();
        cross_args.extend(id_strings.iter().cloned());
        cross_args.extend(id_strings.iter().cloned());
        cross_args.extend(id_strings.iter().cloned());
        let cross: i64 = tx
            .query_row(&cross_sql, params_from_iter(cross_args.iter()), |row| row.get(0))
            .map_err(sqlite_message)?;
        if cross != 0 {
            return Err(INVALID_LINKS.to_string());
        }
        // Refuse destructive transitions when generated documents exist.
        let docs_sql = format!(
            "SELECT EXISTS(SELECT 1 FROM GeneratedDocuments WHERE (CaseId=? AND Kind NOT IN (?, ?)) OR RecipientPartyId IN ({ph})) \
             OR EXISTS(SELECT 1 FROM Reports WHERE CaseId=? AND (COALESCE(DocxPath,'')<>'' OR COALESCE(PdfPath,'')<>'')) \
             OR EXISTS(SELECT 1 FROM Offers WHERE RecipientPartyId IN ({ph}) OR (CaseId=? AND (COALESCE(DocxPath,'')<>'' OR COALESCE(PdfPath,'')<>'')));",
            ph = placeholders
        );
        let mut doc_args: Vec<String> = vec![
            case_id.to_string(),
            ExtensionPetition::FIRST_KIND.to_string(),
            ExtensionPetition::SECOND_KIND.to_string(),
        ];
        doc_args.extend(id_strings.iter().cloned());
        doc_args.push(case_id.to_string());
        doc_args.extend(id_strings.iter().cloned());
        doc_args.push(case_id.to_string());
        let docs: i64 = tx
            .query_row(&docs_sql, params_from_iter(doc_args.iter()), |row| row.get(0))
            .map_err(sqlite_message)?;
        if docs != 0 {
            return Err("Bu dosyada üretilmiş belge veya tarafa ait teklif kaydı var; geçmişi korumak için taraf silinmedi. Taraf bilgilerini düzenleyebilirsiniz.".to_string());
        }
        let update_sql = format!(
            "UPDATE Parties SET AttorneyClientId=NULL WHERE CaseId=? AND AttorneyClientId IN ({ph});",
            ph = placeholders
        );
        let mut update_args: Vec<String> = vec![case_id.to_string()];
        update_args.extend(id_strings.iter().cloned());
        tx.execute(&update_sql, params_from_iter(update_args.iter()))
            .map_err(sqlite_message)?;
        let delete_sql = format!(
            "DELETE FROM Parties WHERE CaseId=? AND Id IN ({ph});",
            ph = placeholders
        );
        let mut delete_args: Vec<String> = vec![case_id.to_string()];
        delete_args.extend(id_strings.iter().cloned());
        tx.execute(&delete_sql, params_from_iter(delete_args.iter()))
            .map_err(sqlite_message)?;
        tx.commit().map_err(sqlite_message)?;
        Ok(())
        })
    }

    // ---------------------------------------------------------------------
    // Reports / offers / documents
    // ---------------------------------------------------------------------

    pub fn load_case_details(&self, case_id: Uuid) -> Result<CaseDetails, String> {
        let _guard = self.lock();
        self.with_read(|connection| {
            let snapshot = connection.transaction().map_err(sqlite_message)?;
            let report = self.read_report(&snapshot, case_id)?;
            let parties = Self::read_parties(&snapshot, Some(case_id))?;
            let offers = self.read_offers(&snapshot, case_id)?;
            let documents = self.read_documents(&snapshot, case_id)?;
            snapshot.commit().map_err(sqlite_message)?;
            Ok((report, parties, offers, documents))
        })
    }

    pub fn load_report(&self, case_id: Uuid) -> Result<Option<ReportDraft>, String> {
        let _guard = self.lock();
        self.with_read(|connection| self.read_report(connection, case_id))
    }

    fn read_report(
        &self,
        connection: &Connection,
        case_id: Uuid,
    ) -> Result<Option<ReportDraft>, String> {
        let mut statement = connection
            .prepare(
                "SELECT Id, CaseId, Type, Narrative, Result, ReportDate, ReportPlace, DocxPath, PdfPath \
                 FROM Reports WHERE CaseId = ?1 ORDER BY rowid DESC LIMIT 1;",
            )
            .map_err(sqlite_message)?;
        let report = statement
            .query_row(params![case_id.to_string()], |row| {
                Ok(Report {
                    id: uid(&row.get::<_, String>(0)?),
                    case_id: uid(&row.get::<_, String>(1)?),
                    report_type: ReportType::from_i32(row.get(2)?),
                    narrative: row.get(3)?,
                    result: row.get(4)?,
                    report_date: date(row.get(5)?),
                    report_place: row.get(6)?,
                    docx_path: row.get::<_, Option<String>>(7)?,
                    pdf_path: row.get::<_, Option<String>>(8)?,
                })
            })
            .optional()
            .map_err(sqlite_message)?;
        let Some(mut report) = report else {
            return Ok(None);
        };
        report.docx_path = report.docx_path.as_deref().and_then(|p| self.resolve_path(p).ok());
        report.pdf_path = report.pdf_path.as_deref().and_then(|p| self.resolve_path(p).ok());
        let mut items = Vec::new();
        let mut item_statement = connection
            .prepare(
                "SELECT Id, ReportId, Description, PerformanceType, AmountOrValue, Recipient, DueDate, DueTime, \
                    InstallmentInfo, Completed, SortOrder FROM PerformanceItems WHERE ReportId = ?1 ORDER BY SortOrder, rowid;",
            )
            .map_err(sqlite_message)?;
        let rows = item_statement
            .query_map(params![report.id.to_string()], |row| {
                Ok(PerformanceItem {
                    id: uid(&row.get::<_, String>(0)?),
                    report_id: uid(&row.get::<_, String>(1)?),
                    description: row.get(2)?,
                    performance_type: row.get(3)?,
                    amount_or_value: row.get(4)?,
                    recipient: row.get(5)?,
                    due_date: date(row.get(6)?),
                    due_time: time_opt(row.get(7)?),
                    installment_info: row.get(8)?,
                    completed: row.get::<_, i64>(9)? != 0,
                    sort_order: row.get(10)?,
                })
            })
            .map_err(sqlite_message)?;
        for row in rows {
            items.push(row.map_err(sqlite_message)?);
        }
        Ok(Some(ReportDraft { report, items }))
    }

    fn stored_report(&self, report: &Report) -> Report {
        let mut stored = report.clone();
        stored.docx_path = self.store_path(report.docx_path.as_deref());
        stored.pdf_path = self.store_path(report.pdf_path.as_deref());
        stored
    }

    pub fn save_report(&self, report: &Report, items: &[PerformanceItem]) -> Result<(), String> {
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            save_report_tx(&tx, &self.stored_report(report), items)?;
            tx.commit().map_err(sqlite_message)?;
            Ok(())
        })
    }

    fn stored_offer(&self, offer: &Offer) -> Offer {
        let mut stored = offer.clone();
        stored.docx_path = self.store_path(offer.docx_path.as_deref());
        stored.pdf_path = self.store_path(offer.pdf_path.as_deref());
        stored
    }

    pub fn save_offer(&self, offer: &Offer) -> Result<(), String> {
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            save_offer_tx(&tx, &self.stored_offer(offer))?;
            tx.commit().map_err(sqlite_message)?;
            Ok(())
        })
    }

    pub fn list_offers(&self, case_id: Uuid) -> Result<Vec<Offer>, String> {
        let _guard = self.lock();
        self.with_read(|connection| self.read_offers(connection, case_id))
    }

    fn read_offers(&self, connection: &Connection, case_id: Uuid) -> Result<Vec<Offer>, String> {
        let mut statement = connection
            .prepare(
                "SELECT Id, CaseId, RecipientPartyId, OfferDate, ResponseDate, Status, SelectedRoleCode, \
                    DocxPath, PdfPath, CreatedAt, UpdatedAt FROM Offers WHERE CaseId = ?1 ORDER BY CreatedAt, rowid;",
            )
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map(params![case_id.to_string()], |row| {
                Ok(Offer {
                    id: uid(&row.get::<_, String>(0)?),
                    case_id: uid(&row.get::<_, String>(1)?),
                    recipient_party_id: uid(&row.get::<_, String>(2)?),
                    offer_date: date(row.get(3)?),
                    response_date: date(row.get(4)?),
                    status: OfferStatus::from_i32(row.get(5)?),
                    selected_role_code: PartyRoleCode::from_i32(row.get(6)?),
                    docx_path: row.get::<_, Option<String>>(7)?,
                    pdf_path: row.get::<_, Option<String>>(8)?,
                    created_at: ts(&row.get::<_, String>(9)?),
                    updated_at: ts(&row.get::<_, String>(10)?),
                })
            })
            .map_err(sqlite_message)?;
        let mut result = Vec::new();
        for row in rows {
            let mut offer = row.map_err(sqlite_message)?;
            offer.docx_path = offer.docx_path.as_deref().and_then(|p| self.resolve_path(p).ok());
            offer.pdf_path = offer.pdf_path.as_deref().and_then(|p| self.resolve_path(p).ok());
            result.push(offer);
        }
        Ok(result)
    }

    fn stored_document(&self, record: &GeneratedDocumentRecord) -> GeneratedDocumentRecord {
        let mut stored = record.clone();
        stored.docx_path = self.store_path(Some(&record.docx_path)).unwrap_or_default();
        stored.pdf_path = self.store_path(record.pdf_path.as_deref());
        stored
    }

    pub fn save_document(&self, record: &GeneratedDocumentRecord) -> Result<(), String> {
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            save_document_tx(&tx, &self.stored_document(record))?;
            tx.commit().map_err(sqlite_message)?;
            Ok(())
        })
    }

    pub fn list_documents(&self, case_id: Uuid) -> Result<Vec<GeneratedDocumentRecord>, String> {
        let _guard = self.lock();
        self.with_read(|connection| self.read_documents(connection, case_id))
    }

    fn read_documents(
        &self,
        connection: &Connection,
        case_id: Uuid,
    ) -> Result<Vec<GeneratedDocumentRecord>, String> {
        let mut statement = connection
            .prepare(
                "SELECT Id, CaseId, RecipientPartyId, Kind, DocxPath, PdfPath, DocxSha256, PdfSha256, CreatedAt \
                 FROM GeneratedDocuments WHERE CaseId = ?1 ORDER BY CreatedAt DESC, rowid DESC;",
            )
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map(params![case_id.to_string()], |row| {
                Ok(GeneratedDocumentRecord {
                    id: uid(&row.get::<_, String>(0)?),
                    case_id: uid(&row.get::<_, String>(1)?),
                    recipient_party_id: row.get::<_, Option<String>>(2)?.map(|s| uid(&s)),
                    kind: row.get(3)?,
                    docx_path: row.get(4)?,
                    pdf_path: row.get(5)?,
                    docx_sha256: row.get(6)?,
                    pdf_sha256: row.get(7)?,
                    created_at: ts(&row.get::<_, String>(8)?),
                })
            })
            .map_err(sqlite_message)?;
        let mut result = Vec::new();
        for row in rows {
            let mut record = row.map_err(sqlite_message)?;
            record.docx_path = self.resolve_path(&record.docx_path).unwrap_or(record.docx_path);
            record.pdf_path = record.pdf_path.as_deref().and_then(|p| self.resolve_path(p).ok());
            result.push(record);
        }
        Ok(result)
    }

    pub fn save_case_document(&self, file: &CaseFile, document: &GeneratedDocumentRecord) -> Result<(), String> {
        let definition = SupplementaryDocuments::catalog()
            .iter()
            .find(|d| d.kind == document.kind);
        let valid_recipient = if ExtensionPetition::is_document_kind(&document.kind) {
            document.recipient_party_id.is_none()
        } else {
            definition
                .map(|d| d.needs_party() == document.recipient_party_id.is_some())
                .unwrap_or(false)
        };
        if file.id != document.case_id || !valid_recipient {
            return Err("Ek belge, dosya türü ve alıcı bilgisi uyuşmuyor.".to_string());
        }
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            if let Some(party) = document.recipient_party_id {
                let exists: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM Parties WHERE Id=?1 AND CaseId=?2;",
                        params![party.to_string(), file.id.to_string()],
                        |row| row.get(0),
                    )
                    .map_err(sqlite_message)?;
                if exists != 1 {
                    return Err("Belgenin alıcısı bu dosyanın tarafı olmalıdır.".to_string());
                }
            }
            save_case_tx(&tx, file)?;
            save_document_tx(&tx, &self.stored_document(document))?;
            tx.commit().map_err(sqlite_message)?;
            Ok(())
        })
    }

    pub fn save_offer_document(&self, offer: &Offer, document: &GeneratedDocumentRecord) -> Result<(), String> {
        if offer.case_id != document.case_id
            || offer.recipient_party_id != document.recipient_party_id.unwrap_or(Uuid::nil())
            || document.recipient_party_id.is_none()
            || document.kind != "Teklif"
        {
            return Err("Teklif ve belge aynı dosya ve alıcıya ait olmalıdır.".to_string());
        }
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            save_offer_tx(&tx, &self.stored_offer(offer))?;
            save_document_tx(&tx, &self.stored_document(document))?;
            tx.commit().map_err(sqlite_message)?;
            Ok(())
        })
    }

    /// Teklif belgesini yayımlarken aynı dosya ve alıcıya ait güncel teklif kaydını
    /// işlem içinde hedefli olarak okur; kimliği, teklif tarihini (boş dahil), yanıtı,
    /// durumu ve oluşturulma zamanını korur. Yeni kayıtta teklif tarihi uydurulmaz.
    /// Dosya/rapor güncellemeleri yalnız beklenen içerik hâlâ geçerliyse aynı işlemde
    /// yazılır; işlem sonucu gerçek kaydı geri döndürür.
    pub fn save_offer_generation_document(
        &self,
        case_update: Option<&CaseFile>,
        prior_case: Option<&CaseFile>,
        prior_report: Option<&ReportDraft>,
        report_update: Option<&ReportDraft>,
        document: &GeneratedDocumentRecord,
        recipient_party_id: Uuid,
        selected_role_code: PartyRoleCode,
    ) -> Result<OfferGenerationCommit, String> {
        self.save_offer_generation_document_inner(
            None,
            case_update,
            prior_case,
            prior_report,
            report_update,
            document,
            recipient_party_id,
            selected_role_code,
        )
    }

    /// Controller'ın hedefli girdi anlık görüntüsüyle teklif yayını. Her alıcı için
    /// yalnız hedef taraflar ve tek dosya satırı okunur; tüm arşiv/parti listesi taranmaz.
    #[allow(clippy::too_many_arguments)]
    pub fn save_offer_generation_document_checked(
        &self,
        inputs: &GenerationInputs<'_>,
        case_update: Option<&CaseFile>,
        prior_report: Option<&ReportDraft>,
        report_update: Option<&ReportDraft>,
        document: &GeneratedDocumentRecord,
        recipient_party_id: Uuid,
        selected_role_code: PartyRoleCode,
    ) -> Result<OfferGenerationCommit, String> {
        self.save_offer_generation_document_inner(
            Some(inputs),
            case_update,
            inputs.prior_case,
            prior_report,
            report_update,
            document,
            recipient_party_id,
            selected_role_code,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn save_offer_generation_document_inner(
        &self,
        inputs: Option<&GenerationInputs<'_>>,
        case_update: Option<&CaseFile>,
        prior_case: Option<&CaseFile>,
        prior_report: Option<&ReportDraft>,
        report_update: Option<&ReportDraft>,
        document: &GeneratedDocumentRecord,
        recipient_party_id: Uuid,
        selected_role_code: PartyRoleCode,
    ) -> Result<OfferGenerationCommit, String> {
        if document.kind != "Teklif"
            || document.recipient_party_id != Some(recipient_party_id)
            || recipient_party_id == Uuid::nil()
        {
            return Err("Teklif ve belge aynı dosya ve alıcıya ait olmalıdır.".to_string());
        }
        if let Some(file) = case_update {
            if file.id != document.case_id {
                return Err("Teklif belgesi ve dosya aynı kayda ait olmalıdır.".to_string());
            }
        }
        if let Some(draft) = report_update {
            if draft.report.case_id != document.case_id {
                return Err("Rapor ve dosya aynı kayda ait olmalıdır.".to_string());
            }
        }
        let stale = stale_generation_message(&document.kind);
        let stored_document = self.stored_document(document);
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            // Bütün uygunluk denetimleri yazmadan önce yapılır; çelişkide tek satır bile yazılmaz.
        if let Some(inputs) = inputs {
            if !validate_generation_inputs(&tx, inputs)? {
                return Err(stale);
            }
        } else if let Some(planned) = case_update {
            let Some(latest) = Self::read_case_by_id(&tx, document.case_id)? else {
                return Err(stale);
            };
            let matches = prior_case.is_some_and(|prior| same_case_content(&latest, prior))
                || same_case_content(&latest, planned);
            if !matches {
                return Err(stale);
            }
        }
        if report_update.is_none() && case_update.is_some_and(|planned| shared_report_fields_changed(planned, prior_case)) {
            return Err("Dosya ve rapor bilgileri birlikte kaydedilmelidir; rapor güncellemesi eksik.".to_string());
        }
        let planned_report = if let Some(planned) = report_update {
            let latest = self.read_report(&tx, document.case_id)?;
            if latest.as_ref() != prior_report && latest.as_ref() != Some(planned) {
                return Err(stale);
            }
            Some(planned)
        } else {
            None
        };
        let mut case_saved = false;
        if let Some(planned) = case_update {
            let mut file = planned.clone();
            if let Some(draft) = planned_report {
                file.result = draft.report.result.clone();
                file.report_date = draft.report.report_date;
                file.report_place = draft.report.report_place.clone();
            }
            file.updated_at = Utc::now();
            save_case_tx(&tx, &file)?;
            case_saved = true;
        }
        let mut report_saved = false;
        let report = if let Some(draft) = planned_report {
            save_report_tx(&tx, &self.stored_report(&draft.report), &draft.items)?;
            tx.execute(
                "UPDATE CaseFiles SET Result=?1, ReportDate=?2, ReportPlace=?3, UpdatedAt=?4 WHERE Id=?5;",
                params![
                    draft.report.result,
                    format_iso_date(draft.report.report_date),
                    draft.report.report_place,
                    rfc3339(Utc::now()),
                    document.case_id.to_string(),
                ],
            )
            .map_err(sqlite_message)?;
            report_saved = true;
            Some(draft.clone())
        } else {
            None
        };
        let mut statement = tx
            .prepare(
                "SELECT Id, CaseId, RecipientPartyId, OfferDate, ResponseDate, Status, SelectedRoleCode, \
                    DocxPath, PdfPath, CreatedAt, UpdatedAt FROM Offers \
                 WHERE CaseId = ?1 AND RecipientPartyId = ?2 ORDER BY CreatedAt, rowid;",
            )
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map(
                params![document.case_id.to_string(), recipient_party_id.to_string()],
                |row| {
                    Ok(Offer {
                        id: uid(&row.get::<_, String>(0)?),
                        case_id: uid(&row.get::<_, String>(1)?),
                        recipient_party_id: uid(&row.get::<_, String>(2)?),
                        offer_date: date(row.get(3)?),
                        response_date: date(row.get(4)?),
                        status: OfferStatus::from_i32(row.get(5)?),
                        selected_role_code: PartyRoleCode::from_i32(row.get(6)?),
                        docx_path: row.get(7)?,
                        pdf_path: row.get(8)?,
                        created_at: ts(&row.get::<_, String>(9)?),
                        updated_at: ts(&row.get::<_, String>(10)?),
                    })
                },
            )
            .map_err(sqlite_message)?;
        let mut current_offer: Option<Offer> = None;
        for row in rows {
            let offer = row.map_err(sqlite_message)?;
            let replace = current_offer
                .as_ref()
                .is_none_or(|best| (offer.updated_at, offer.created_at) >= (best.updated_at, best.created_at));
            if replace {
                current_offer = Some(offer);
            }
        }
        drop(statement);
        let now = Utc::now();
        let mut offer = current_offer.unwrap_or_else(|| Offer {
            // Yeni taslak: gerçek teklif tarihi doğrulanana kadar boş kalır.
            id: Uuid::new_v4(),
            case_id: document.case_id,
            recipient_party_id,
            offer_date: None,
            response_date: None,
            status: OfferStatus::Draft,
            selected_role_code,
            docx_path: None,
            pdf_path: None,
            created_at: now,
            updated_at: now,
        });
        offer.selected_role_code = selected_role_code;
        offer.docx_path = Some(stored_document.docx_path.clone());
        offer.pdf_path = stored_document.pdf_path.clone();
        offer.updated_at = now;
        save_offer_tx(&tx, &offer)?;
        save_document_tx(&tx, &stored_document)?;
        tx.commit().map_err(sqlite_message)?;
        Ok(OfferGenerationCommit { case_saved, report_saved, report })
        })
    }

    pub fn save_report_document(
        &self,
        report: &Report,
        items: &[PerformanceItem],
        document: &GeneratedDocumentRecord,
    ) -> Result<(), String> {
        if report.case_id != document.case_id || document.recipient_party_id.is_some() || document.kind != "Rapor" {
            return Err("Rapor ve belge aynı dosyaya ait olmalıdır.".to_string());
        }
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            save_report_tx(&tx, &self.stored_report(report), items)?;
            save_document_tx(&tx, &self.stored_document(document))?;
            tx.execute(
                "UPDATE CaseFiles SET Result=?1, ReportDate=?2, ReportPlace=?3, UpdatedAt=?4 WHERE Id=?5;",
                params![
                    report.result,
                    format_iso_date(report.report_date),
                    report.report_place,
                    rfc3339(Utc::now()),
                    report.case_id.to_string(),
                ],
            )
            .map_err(sqlite_message)?;
            tx.commit().map_err(sqlite_message)?;
            Ok(())
        })
    }

    /// Rapor üretiminde dosya, profil ve bütün taraf dizisi değişmediyse tek işlemde yazar.
    pub fn save_report_generation_document_checked(
        &self,
        inputs: &GenerationInputs<'_>,
        prior_report: Option<&ReportDraft>,
        planned: &ReportDraft,
        document: &GeneratedDocumentRecord,
    ) -> Result<ReportGenerationCommit, String> {
        let planned_case = inputs.expected_case;
        if document.kind != "Rapor"
            || document.recipient_party_id.is_some()
            || planned.report.case_id != document.case_id
            || planned_case.id != document.case_id
        {
            return Err("Rapor ve belge aynı dosyaya ait olmalıdır.".to_string());
        }
        let stale = stale_generation_message(&document.kind);
        let stored_document = self.stored_document(document);
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            // Denetimler yazmadan önce tamamlanır: dosya, profil, taraflar ve rapor.
        if !validate_generation_inputs(&tx, inputs)? {
            return Err(stale);
        }
        let latest_report = self.read_report(&tx, document.case_id)?;
        if latest_report.as_ref() != prior_report && latest_report.as_ref() != Some(planned) {
            return Err(stale);
        }
        let mut case_file = planned_case.clone();
        case_file.result = planned.report.result.clone();
        case_file.report_date = planned.report.report_date;
        case_file.report_place = planned.report.report_place.clone();
        case_file.updated_at = Utc::now();
        save_case_tx(&tx, &case_file)?;
        let mut draft = planned.clone();
        draft.report.docx_path = Some(document.docx_path.clone());
        draft.report.pdf_path = document.pdf_path.clone();
        for (index, item) in draft.items.iter_mut().enumerate() {
            item.report_id = draft.report.id;
            item.sort_order = (index + 1) as i32;
        }
        save_report_tx(&tx, &self.stored_report(&draft.report), &draft.items)?;
        save_document_tx(&tx, &stored_document)?;
        tx.execute(
            "UPDATE CaseFiles SET Result=?1, ReportDate=?2, ReportPlace=?3, UpdatedAt=?4 WHERE Id=?5;",
            params![
                draft.report.result,
                format_iso_date(draft.report.report_date),
                draft.report.report_place,
                rfc3339(case_file.updated_at),
                draft.report.case_id.to_string(),
            ],
        )
        .map_err(sqlite_message)?;
        tx.commit().map_err(sqlite_message)?;
        Ok(ReportGenerationCommit { case: case_file, report: draft })
        })
    }

    /// Ek süre dilekçesi ve ek belge yayınında dosya + isteğe bağlı rapor taslağı +
    /// belge kaydını tek işlemde yazar. Kayıtlı girdiler değişmişse hiçbir tabloya
    /// yazmadan çakışma hatası döndürür; böylece CaseFiles/Reports ortak alanları
    /// yarım kalmaz.
    pub fn save_generated_case_document(
        &self,
        inputs: &GenerationInputs<'_>,
        prior_report: Option<&ReportDraft>,
        report_update: Option<&ReportDraft>,
        document: &GeneratedDocumentRecord,
    ) -> Result<CaseDocumentCommit, String> {
        let planned_case = inputs.expected_case;
        if planned_case.id != document.case_id {
            return Err("Ek belge, dosya türü ve alıcı bilgisi uyuşmuyor.".to_string());
        }
        let stale = stale_generation_message(&document.kind);
        let stored_document = self.stored_document(document);
        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;
            if !validate_generation_inputs(&tx, inputs)? {
            return Err(stale);
        }
        if report_update.is_none() && shared_report_fields_changed(planned_case, inputs.prior_case) {
            return Err("Dosya ve rapor bilgileri birlikte kaydedilmelidir; rapor güncellemesi eksik.".to_string());
        }
        let planned_report = if let Some(planned) = report_update {
            if planned.report.case_id != document.case_id {
                return Err("Rapor ve dosya aynı kayda ait olmalıdır.".to_string());
            }
            let latest = self.read_report(&tx, document.case_id)?;
            if latest.as_ref() != prior_report && latest.as_ref() != Some(planned) {
                return Err(stale);
            }
            Some(planned)
        } else {
            None
        };
        validate_case_document_tx(&tx, planned_case, document)?;
        let mut file = planned_case.clone();
        if let Some(draft) = planned_report {
            file.result = draft.report.result.clone();
            file.report_date = draft.report.report_date;
            file.report_place = draft.report.report_place.clone();
        }
        file.updated_at = Utc::now();
        save_case_tx(&tx, &file)?;
        let mut report_saved = false;
        let report = if let Some(draft) = planned_report {
            save_report_tx(&tx, &self.stored_report(&draft.report), &draft.items)?;
            tx.execute(
                "UPDATE CaseFiles SET Result=?1, ReportDate=?2, ReportPlace=?3, UpdatedAt=?4 WHERE Id=?5;",
                params![
                    draft.report.result,
                    format_iso_date(draft.report.report_date),
                    draft.report.report_place,
                    rfc3339(file.updated_at),
                    draft.report.case_id.to_string(),
                ],
            )
            .map_err(sqlite_message)?;
            report_saved = true;
            Some(draft.clone())
        } else {
            None
        };
        save_document_tx(&tx, &stored_document)?;
        tx.commit().map_err(sqlite_message)?;
        Ok(CaseDocumentCommit { case: file, report_saved, report })
        })
    }

    // ---------------------------------------------------------------------
    // Backups
    // ---------------------------------------------------------------------

    pub fn create_manual_backup(&self) -> BackupResult {
        let _guard = self.lock();
        self.backup_service.create_manual_backup()
    }

    pub fn auto_backup_config(&self) -> AutoBackupConfig {
        load_config(&self.root)
    }

    pub fn set_auto_backup_enabled(&self, enabled: bool) -> Result<AutoBackupConfig, String> {
        let _guard = self.lock();
        let cfg = AutoBackupConfig { enabled };
        save_config(&self.root, cfg)?;
        Ok(cfg)
    }

    pub fn delete_backup(&self, archive_path: &str) -> Result<(), String> {
        let _guard = self.lock();
        self.backup_service.delete_backup(Path::new(archive_path))
    }

    pub fn create_automatic_backup_if_due(&self, now: DateTime<Utc>) -> Option<BackupResult> {
        let _guard = self.lock();
        if !load_config(&self.root).enabled {
            return None;
        }
        self.backup_service.create_automatic_backup_if_due(now)
    }

    pub fn restore_backup(&self, archive_path: &str) -> BackupResult {
        self.restore_backup_checked(archive_path, None)
    }

    pub fn restore_backup_checked(
        &self,
        archive_path: &str,
        expected_digest: Option<&str>,
    ) -> BackupResult {
        let _guard = self.lock();
        self.backup_service.restore_validated(
            Path::new(archive_path),
            &self.root,
            Some(&self.documents_root),
            expected_digest,
            |payload| {
                validate_backup_database(&payload.join("data").join("uzlastirma.db"))?;
                let safety = self.backup_service.create_safety_backup();
                if !safety.succeeded {
                    return Err("Güvenlik yedeği alınamadı. Geri yükleme durduruldu.".into());
                }
                Ok(())
            },
        )
    }

    pub fn verify_file_hash(path: &Path) -> Result<String, String> {
        sha256_file(path).map_err(|e| e.to_string())
    }
}

const CASE_SELECT: &str = "SELECT Id, AgencyName, ConciliationNo, ProcessType, InvestigationNo, ProsecutionNo, OffenseSummary, \
    AssignmentDate, DocumentsReceivedDate, ProcessStartDate, Extension1Enabled, Extension1Date, Extension1Days, \
    Extension2Enabled, Extension2Date, Extension2Days, Expenses, TurkeyServiceAddress, \
    Result, ReportDate, ReportPlace, Status, CreatedAt, UpdatedAt, ClosedAt, Extension1Reason, Extension2Reason \
 FROM CaseFiles";

const PARTY_SELECT: &str = "SELECT Id, CaseId, FirstName, LastName, TcKimlikNo, FatherName, MotherName, BirthPlace, BirthDate, \
    Phone, TurkeyAddress, RoleCode, RoleDisplayName, OfferRequired, IsLegalRepresentative, \
    LegalRepresentativeId, RepresentedPartyId, CreatedAt, UpdatedAt, AttorneyClientId, BarAssociation, BarRegistrationNo \
 FROM Parties";

fn case_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CaseFile> {
    Ok(CaseFile {
        id: uid(&row.get::<_, String>(0)?),
        agency_name: row.get(1)?,
        conciliation_no: row.get(2)?,
        process_type: ProcessType::from_i32(row.get(3)?),
        investigation_no: row.get(4)?,
        prosecution_no: row.get(5)?,
        offense_summary: row.get(6)?,
        assignment_date: date(row.get(7)?),
        documents_received_date: date(row.get(8)?),
        process_start_date: date(row.get(9)?),
        extension1_enabled: row.get::<_, i64>(10)? != 0,
        extension1_date: date(row.get(11)?),
        extension1_days: row.get(12)?,
        extension2_enabled: row.get::<_, i64>(13)? != 0,
        extension2_date: date(row.get(14)?),
        extension2_days: row.get(15)?,
        expenses: row.get(16)?,
        turkey_service_address: row.get(17)?,
        result: row.get(18)?,
        report_date: date(row.get(19)?),
        report_place: row.get(20)?,
        status: CaseStatus::from_i32(row.get(21)?),
        created_at: ts(&row.get::<_, String>(22)?),
        updated_at: ts(&row.get::<_, String>(23)?),
        closed_at: ts_opt(row.get(24)?),
        extension1_reason: row.get(25)?,
        extension2_reason: row.get(26)?,
    })
}

fn party_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Party> {
    Ok(Party {
        id: uid(&row.get::<_, String>(0)?),
        case_id: uid(&row.get::<_, String>(1)?),
        first_name: row.get(2)?,
        last_name: row.get(3)?,
        tc_kimlik_no: row.get(4)?,
        father_name: row.get(5)?,
        mother_name: row.get(6)?,
        birth_place: row.get(7)?,
        birth_date: date(row.get(8)?),
        phone: row.get(9)?,
        turkey_address: row.get(10)?,
        role_code: PartyRoleCode::from_i32(row.get(11)?),
        role_display_name: row.get(12)?,
        offer_required: row.get::<_, i64>(13)? != 0,
        is_legal_representative: row.get::<_, i64>(14)? != 0,
        legal_representative_id: row.get::<_, Option<String>>(15)?.map(|s| uid(&s)),
        represented_party_id: row.get::<_, Option<String>>(16)?.map(|s| uid(&s)),
        created_at: ts(&row.get::<_, String>(17)?),
        updated_at: ts(&row.get::<_, String>(18)?),
        attorney_client_id: row.get::<_, Option<String>>(19)?.map(|s| uid(&s)),
        bar_association: row.get(20)?,
        bar_registration_no: row.get(21)?,
    })
}

/// Kayıtlı girdilerin üretim başladığı andaki içerikle aynı olup olmadığını
/// yalnız hedefli sorgularla denetler. Timestamp farkı içerik değişikliği sayılmaz.
fn validate_generation_inputs(
    connection: &Connection,
    inputs: &GenerationInputs<'_>,
) -> Result<bool, String> {
    let case_id = inputs.expected_case.id;
    let Some(latest_case) = Store::read_case_by_id(connection, case_id)? else {
        return Ok(false);
    };
    let case_matches = inputs
        .prior_case
        .is_some_and(|prior| {
            same_case_content(&latest_case, prior)
                || matches_unrecorded_extension_draft(&latest_case, prior, inputs.expected_case)
        })
        || same_case_content(&latest_case, inputs.expected_case);
    if !case_matches {
        return Ok(false);
    }
    if let Some(expected_profile) = inputs.expected_profile {
        let Some(latest_profile) = Store::read_profile_by_id(connection, expected_profile.id)? else {
            return Ok(false);
        };
        if !same_profile_content(&latest_profile, expected_profile) {
            return Ok(false);
        }
    }
    if inputs.all_parties {
        let latest = Store::read_parties(connection, Some(case_id))?;
        if latest.len() != inputs.expected_parties.len()
            || !latest
                .iter()
                .zip(inputs.expected_parties.iter())
                .all(|(current, expected)| same_party_content(current, expected))
        {
            return Ok(false);
        }
    } else if !inputs.expected_parties.is_empty() {
        let ids: Vec<Uuid> = inputs.expected_parties.iter().map(|party| party.id).collect();
        let latest = Store::read_parties_by_ids(connection, case_id, &ids)?;
        let unique: HashSet<Uuid> = ids.into_iter().collect();
        if latest.len() != unique.len() {
            return Ok(false);
        }
        for expected in inputs.expected_parties {
            let Some(current) = latest.iter().find(|party| party.id == expected.id) else {
                return Ok(false);
            };
            if !same_party_content(current, expected) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn validate_case_document_tx(
    tx: &rusqlite::Transaction<'_>,
    file: &CaseFile,
    document: &GeneratedDocumentRecord,
) -> Result<(), String> {
    let definition = SupplementaryDocuments::catalog()
        .iter()
        .find(|definition| definition.kind == document.kind);
    let valid_recipient = if ExtensionPetition::is_document_kind(&document.kind) {
        document.recipient_party_id.is_none()
    } else {
        definition
            .map(|definition| definition.needs_party() == document.recipient_party_id.is_some())
            .unwrap_or(false)
    };
    if file.id != document.case_id || !valid_recipient {
        return Err("Ek belge, dosya türü ve alıcı bilgisi uyuşmuyor.".to_string());
    }
    if let Some(party) = document.recipient_party_id {
        let exists: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM Parties WHERE Id=?1 AND CaseId=?2;",
                params![party.to_string(), file.id.to_string()],
                |row| row.get(0),
            )
            .map_err(sqlite_message)?;
        if exists != 1 {
            return Err("Belgenin alıcısı bu dosyanın tarafı olmalıdır.".to_string());
        }
    }
    Ok(())
}

fn validate_backup_database(database: &Path) -> Result<(), String> {
    if !database.is_file() {
        return Err("Yedekte kayıtlar bulunamadı.".into());
    }
    let connection = open_connection(database, false).map_err(|_| BACKUP_CORRUPT.to_string())?;
    let quick: String = connection.query_row("PRAGMA quick_check;", [], |row| row.get(0))
        .map_err(|_| BACKUP_CORRUPT.to_string())?;
    if !quick.eq_ignore_ascii_case("ok") {
        return Err(BACKUP_CORRUPT.into());
    }
    let tables: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('MediatorProfiles','CaseFiles','Parties','Reports','PerformanceItems','Offers');",
        [], |row| row.get(0),
    ).map_err(|_| BACKUP_CORRUPT.to_string())?;
    if tables != 6 {
        return Err("Yedek bu uygulamaya ait değil.".into());
    }
    {
        let mut check = connection.prepare("PRAGMA foreign_key_check;").map_err(|_| BACKUP_CORRUPT.to_string())?;
        let mut rows = check.query([]).map_err(|_| BACKUP_CORRUPT.to_string())?;
        if rows.next().map_err(|_| BACKUP_CORRUPT.to_string())?.is_some() {
            return Err("Yedekteki kayıtlar birbirine uymuyor.".into());
        }
    }
    migrate(&connection).map_err(|_| "Yedekteki kayıtlar bu sürüme uyarlanamadı.".to_string())?;
    validate_backup_dates(&connection)?;
    Ok(())
}

#[derive(Clone, Copy)]
enum BackupDateRule {
    OptionalDate,
    OptionalTime,
    OptionalTimestamp,
    RequiredTimestamp,
}

fn backup_value_error(rule: BackupDateRule, raw: Option<String>) -> Option<String> {
    let text = raw.as_deref().unwrap_or("").trim();
    match rule {
        BackupDateRule::OptionalDate => {
            if text.is_empty() || parse_date_text(text).is_some() {
                None
            } else {
                Some("geçersiz tarih, örnek: 2026-12-31".to_string())
            }
        }
        BackupDateRule::OptionalTime => {
            if text.is_empty() || parse_time_text(text).is_some() {
                None
            } else {
                Some("geçersiz saat, örnek: 14:30".to_string())
            }
        }
        BackupDateRule::OptionalTimestamp => {
            if text.is_empty() || parse_timestamp_text(text).is_some() {
                None
            } else {
                Some("geçersiz zaman, örnek: 2026-12-31T14:30:00Z".to_string())
            }
        }
        BackupDateRule::RequiredTimestamp => {
            if text.is_empty() {
                Some("eksik".to_string())
            } else if parse_timestamp_text(text).is_some() {
                None
            } else {
                Some("geçersiz zaman, örnek: 2026-12-31T14:30:00Z".to_string())
            }
        }
    }
}

/// Ham değer hiçbir zaman hata metnine yazılmaz; ad, numara veya bozuk teknik
/// ayrıntı bildirim/loga sızmasın diye yalnız alan adı ve güvenli biçim örneği verilir.
/// Etiket biçimlendirmesi yalnız hatalı kayıt için yapılır.
fn note_backup_date_error(
    errors: &mut Vec<String>,
    extra: &mut usize,
    prefix: Option<&str>,
    label: &str,
    raw: Option<String>,
    rule: BackupDateRule,
) {
    let Some(value) = backup_value_error(rule, raw) else { return };
    let line = match prefix {
        Some(prefix) => format!("{prefix} · {label}: {value}"),
        None => format!("{label}: {value}"),
    };
    if errors.iter().any(|existing| existing == &line) {
        return;
    }
    if errors.len() < 5 {
        errors.push(line);
    } else {
        *extra += 1;
    }
}

fn validate_backup_dates(connection: &Connection) -> Result<(), String> {
    let mut errors: Vec<String> = Vec::new();
    let mut extra = 0usize;

    {
        let mut statement = connection
            .prepare("SELECT CreatedAt, UpdatedAt FROM MediatorProfiles;")
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map([], |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?)))
            .map_err(sqlite_message)?;
        for row in rows {
            let (created, updated) = row.map_err(sqlite_message)?;
            note_backup_date_error(&mut errors, &mut extra, Some("Uzlaştırmacı profili"), "Oluşturulma zamanı", created, BackupDateRule::RequiredTimestamp);
            note_backup_date_error(&mut errors, &mut extra, Some("Uzlaştırmacı profili"), "Güncellenme zamanı", updated, BackupDateRule::RequiredTimestamp);
        }
    }
    {
        let mut statement = connection
            .prepare(
                "SELECT AssignmentDate, DocumentsReceivedDate, ProcessStartDate, Extension1Date, Extension2Date, ReportDate, \
                    CreatedAt, UpdatedAt, ClosedAt FROM CaseFiles;",
            )
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                ))
            })
            .map_err(sqlite_message)?;
        for row in rows {
            let values = row.map_err(sqlite_message)?;
            get_and_check_dates(
                &mut errors,
                &mut extra,
                "Dosya bilgileri",
                [
                    ("Görevlendirme tarihi", values.0, BackupDateRule::OptionalDate),
                    ("Belgelerin alındığı tarih", values.1, BackupDateRule::OptionalDate),
                    ("Sürecin başlangıcı", values.2, BackupDateRule::OptionalDate),
                    ("Birinci ek süre tarihi", values.3, BackupDateRule::OptionalDate),
                    ("İkinci ek süre tarihi", values.4, BackupDateRule::OptionalDate),
                    ("Rapor tarihi", values.5, BackupDateRule::OptionalDate),
                    ("Oluşturulma zamanı", values.6, BackupDateRule::RequiredTimestamp),
                    ("Güncellenme zamanı", values.7, BackupDateRule::RequiredTimestamp),
                    ("Kapatılma zamanı", values.8, BackupDateRule::OptionalTimestamp),
                ],
            );
        }
    }
    {
        let mut statement = connection
            .prepare("SELECT BirthDate, CreatedAt, UpdatedAt FROM Parties;")
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(sqlite_message)?;
        for row in rows {
            let values = row.map_err(sqlite_message)?;
            get_and_check_dates(
                &mut errors,
                &mut extra,
                "Taraf",
                [
                    ("Doğum tarihi", values.0, BackupDateRule::OptionalDate),
                    ("Oluşturulma zamanı", values.1, BackupDateRule::RequiredTimestamp),
                    ("Güncellenme zamanı", values.2, BackupDateRule::RequiredTimestamp),
                ],
            );
        }
    }
    {
        let mut statement = connection
            .prepare("SELECT OfferDate, ResponseDate, CreatedAt, UpdatedAt FROM Offers;")
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(sqlite_message)?;
        for row in rows {
            let values = row.map_err(sqlite_message)?;
            get_and_check_dates(
                &mut errors,
                &mut extra,
                "Teklif",
                [
                    ("Teklif tarihi", values.0, BackupDateRule::OptionalDate),
                    ("Yanıt tarihi", values.1, BackupDateRule::OptionalDate),
                    ("Oluşturulma zamanı", values.2, BackupDateRule::RequiredTimestamp),
                    ("Güncellenme zamanı", values.3, BackupDateRule::RequiredTimestamp),
                ],
            );
        }
    }
    {
        let mut statement = connection
            .prepare("SELECT ReportDate FROM Reports;")
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map([], |row| Ok(row.get::<_, Option<String>>(0)?))
            .map_err(sqlite_message)?;
        for row in rows {
            let value = row.map_err(sqlite_message)?;
            note_backup_date_error(&mut errors, &mut extra, Some("Rapor"), "Rapor tarihi", value, BackupDateRule::OptionalDate);
        }
    }
    {
        let mut statement = connection
            .prepare("SELECT DueDate, DueTime FROM PerformanceItems;")
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map([], |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?)))
            .map_err(sqlite_message)?;
        for row in rows {
            let (due_date, due_time) = row.map_err(sqlite_message)?;
            note_backup_date_error(&mut errors, &mut extra, Some("Edim"), "Vade tarihi", due_date, BackupDateRule::OptionalDate);
            note_backup_date_error(&mut errors, &mut extra, Some("Edim"), "Vade saati", due_time, BackupDateRule::OptionalTime);
        }
    }
    {
        let mut statement = connection
            .prepare("SELECT CreatedAt FROM GeneratedDocuments;")
            .map_err(sqlite_message)?;
        let rows = statement
            .query_map([], |row| Ok(row.get::<_, Option<String>>(0)?))
            .map_err(sqlite_message)?;
        for row in rows {
            let value = row.map_err(sqlite_message)?;
            note_backup_date_error(&mut errors, &mut extra, Some("Belge"), "Oluşturulma zamanı", value, BackupDateRule::RequiredTimestamp);
        }
    }
    if errors.is_empty() {
        return Ok(());
    }
    let mut detail = errors.join("; ");
    if extra > 0 {
        detail.push_str(&format!("; {extra} alan daha"));
    }
    Err(format!(
        "Yedekteki tarih bilgileri geçersiz. Sorunlu alan: {detail}. Geri yükleme yapılmadı, mevcut kayıtlar değişmedi."
    ))
}

fn get_and_check_dates<const N: usize>(
    errors: &mut Vec<String>,
    extra: &mut usize,
    prefix: &str,
    fields: [(&str, Option<String>, BackupDateRule); N],
) {
    for (label, value, rule) in fields {
        note_backup_date_error(errors, extra, Some(prefix), label, value, rule);
    }
}

// ---------------------------------------------------------------------------
// SQL helpers
// ---------------------------------------------------------------------------

pub(crate) fn save_case_tx(tx: &rusqlite::Transaction<'_>, file: &CaseFile) -> Result<(), String> {
    tx.execute(
        "INSERT INTO CaseFiles (Id, AgencyName, ConciliationNo, ProcessType, InvestigationNo, ProsecutionNo, OffenseSummary, \
            AssignmentDate, DocumentsReceivedDate, ProcessStartDate, Extension1Enabled, Extension1Date, Extension1Days, \
            Extension2Enabled, Extension2Date, Extension2Days, Expenses, TurkeyServiceAddress, Result, ReportDate, ReportPlace, \
            Status, CreatedAt, UpdatedAt, ClosedAt, Extension1Reason, Extension2Reason) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27) \
         ON CONFLICT(Id) DO UPDATE SET \
            AgencyName = excluded.AgencyName, ConciliationNo = excluded.ConciliationNo, ProcessType = excluded.ProcessType, \
            InvestigationNo = excluded.InvestigationNo, ProsecutionNo = excluded.ProsecutionNo, OffenseSummary = excluded.OffenseSummary, \
            AssignmentDate = excluded.AssignmentDate, DocumentsReceivedDate = excluded.DocumentsReceivedDate, ProcessStartDate = excluded.ProcessStartDate, \
            Extension1Enabled = excluded.Extension1Enabled, Extension1Date = excluded.Extension1Date, Extension1Days = excluded.Extension1Days, Extension1Reason = excluded.Extension1Reason, \
            Extension2Enabled = excluded.Extension2Enabled, Extension2Date = excluded.Extension2Date, Extension2Days = excluded.Extension2Days, Extension2Reason = excluded.Extension2Reason, \
            Expenses = excluded.Expenses, TurkeyServiceAddress = excluded.TurkeyServiceAddress, Result = excluded.Result, ReportDate = excluded.ReportDate, ReportPlace = excluded.ReportPlace, \
            Status = excluded.Status, UpdatedAt = excluded.UpdatedAt, ClosedAt = excluded.ClosedAt;",
        params![
            file.id.to_string(),
            file.agency_name,
            file.conciliation_no,
            file.process_type as i32,
            file.investigation_no,
            file.prosecution_no,
            file.offense_summary,
            format_iso_date(file.assignment_date),
            format_iso_date(file.documents_received_date),
            format_iso_date(file.process_start_date),
            file.extension1_enabled as i32,
            format_iso_date(file.extension1_date),
            file.extension1_days,
            file.extension2_enabled as i32,
            format_iso_date(file.extension2_date),
            file.extension2_days,
            file.expenses,
            file.turkey_service_address,
            file.result,
            format_iso_date(file.report_date),
            file.report_place,
            file.status as i32,
            rfc3339(file.created_at),
            rfc3339(file.updated_at),
            rfc3339_opt(file.closed_at),
            file.extension1_reason,
            file.extension2_reason,
        ],
    )
    .map_err(sqlite_message)?;
    Ok(())
}

pub(crate) fn save_party_tx(tx: &rusqlite::Transaction<'_>, party: &Party) -> Result<(), String> {
    tx.execute(
        "INSERT INTO Parties (Id, CaseId, FirstName, LastName, TcKimlikNo, FatherName, MotherName, BirthPlace, BirthDate, \
            Phone, TurkeyAddress, RoleCode, RoleDisplayName, OfferRequired, IsLegalRepresentative, LegalRepresentativeId, \
            RepresentedPartyId, CreatedAt, UpdatedAt, AttorneyClientId, BarAssociation, BarRegistrationNo) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22) \
         ON CONFLICT(Id) DO UPDATE SET \
            FirstName = excluded.FirstName, LastName = excluded.LastName, TcKimlikNo = excluded.TcKimlikNo, FatherName = excluded.FatherName, \
            MotherName = excluded.MotherName, BirthPlace = excluded.BirthPlace, BirthDate = excluded.BirthDate, Phone = excluded.Phone, \
            TurkeyAddress = excluded.TurkeyAddress, RoleCode = excluded.RoleCode, RoleDisplayName = excluded.RoleDisplayName, \
            OfferRequired = excluded.OfferRequired, IsLegalRepresentative = excluded.IsLegalRepresentative, \
            LegalRepresentativeId = excluded.LegalRepresentativeId, RepresentedPartyId = excluded.RepresentedPartyId, \
            AttorneyClientId = excluded.AttorneyClientId, BarAssociation = excluded.BarAssociation, BarRegistrationNo = excluded.BarRegistrationNo, \
            UpdatedAt = excluded.UpdatedAt;",
        params![
            party.id.to_string(),
            party.case_id.to_string(),
            party.first_name,
            party.last_name,
            party.tc_kimlik_no,
            party.father_name,
            party.mother_name,
            party.birth_place,
            format_iso_date(party.birth_date),
            party.phone,
            party.turkey_address,
            party.role_code as i32,
            party.role_display_name,
            party.offer_required as i32,
            party.is_legal_representative as i32,
            party.legal_representative_id.map(|id| id.to_string()),
            party.represented_party_id.map(|id| id.to_string()),
            rfc3339(party.created_at),
            rfc3339(party.updated_at),
            party.attorney_client_id.map(|id| id.to_string()),
            party.bar_association,
            party.bar_registration_no,
        ],
    )
    .map_err(sqlite_message)?;
    Ok(())
}

fn ensure_existing_id_belongs_to_case(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    id: Uuid,
    case_id: Uuid,
) -> Result<(), String> {
    // Table names are constants supplied only by repository code.
    let owner: Option<String> = tx
        .query_row(
            &format!("SELECT CaseId FROM {table} WHERE Id = ?1;"),
            params![id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite_message)?;
    if let Some(owner) = owner {
        if uid(&owner) != case_id {
            return Err("Kayıt başka bir dosyaya taşınamaz.".to_string());
        }
    }
    Ok(())
}

fn ensure_recipient_belongs_to_case(
    tx: &rusqlite::Transaction<'_>,
    recipient_id: Uuid,
    case_id: Uuid,
) -> Result<(), String> {
    let count: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM Parties WHERE Id = ?1 AND CaseId = ?2;",
            params![recipient_id.to_string(), case_id.to_string()],
            |row| row.get(0),
        )
        .map_err(sqlite_message)?;
    if count != 1 {
        return Err("Alıcı, kaydın dosyasına ait bir taraf olmalıdır.".to_string());
    }
    Ok(())
}

fn save_report_tx(
    tx: &rusqlite::Transaction<'_>,
    report: &Report,
    items: &[PerformanceItem],
) -> Result<(), String> {
    if report.id == Uuid::nil() || report.case_id == Uuid::nil() {
        return Err("Her edim benzersiz bir kimlikle kaydedilen rapora ait olmalıdır.".to_string());
    }
    let mut seen = HashSet::new();
    for item in items {
        if item.id == Uuid::nil() || item.report_id != report.id || !seen.insert(item.id) {
            return Err("Her edim benzersiz bir kimlikle kaydedilen rapora ait olmalıdır.".to_string());
        }
    }
    ensure_existing_id_belongs_to_case(tx, "Reports", report.id, report.case_id)?;
    tx.execute(
        "DELETE FROM Reports WHERE CaseId = ?1 AND Id <> ?2;",
        params![report.case_id.to_string(), report.id.to_string()],
    )
    .map_err(sqlite_message)?;
    tx.execute(
        "INSERT INTO Reports (Id, CaseId, Type, Narrative, Result, ReportDate, ReportPlace, DocxPath, PdfPath) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(Id) DO UPDATE SET Type = excluded.Type, Narrative = excluded.Narrative, Result = excluded.Result, \
            ReportDate = excluded.ReportDate, ReportPlace = excluded.ReportPlace, DocxPath = excluded.DocxPath, PdfPath = excluded.PdfPath;",
        params![
            report.id.to_string(),
            report.case_id.to_string(),
            report.report_type as i32,
            report.narrative,
            report.result,
            format_iso_date(report.report_date),
            report.report_place,
            report.docx_path,
            report.pdf_path,
        ],
    )
    .map_err(sqlite_message)?;
    tx.execute(
        "DELETE FROM PerformanceItems WHERE ReportId = ?1;",
        params![report.id.to_string()],
    )
    .map_err(sqlite_message)?;
    for item in items {
        let due_time = item.due_time.map(|t| t.format("%H:%M:%S%.f").to_string());
        tx.execute(
            "INSERT INTO PerformanceItems (Id, ReportId, Description, PerformanceType, AmountOrValue, \
                Recipient, DueDate, DueTime, InstallmentInfo, Completed, SortOrder) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11);",
            params![
                item.id.to_string(),
                report.id.to_string(),
                item.description,
                item.performance_type,
                item.amount_or_value,
                item.recipient,
                format_iso_date(item.due_date),
                due_time,
                item.installment_info,
                item.completed as i32,
                item.sort_order,
            ],
        )
        .map_err(sqlite_message)?;
    }
    Ok(())
}

fn save_offer_tx(tx: &rusqlite::Transaction<'_>, offer: &Offer) -> Result<(), String> {
    if offer.id == Uuid::nil() || offer.case_id == Uuid::nil() || offer.recipient_party_id == Uuid::nil() {
        return Err("Teklif, dosya ve alıcı kimlikleri boş olamaz.".to_string());
    }
    ensure_existing_id_belongs_to_case(tx, "Offers", offer.id, offer.case_id)?;
    ensure_recipient_belongs_to_case(tx, offer.recipient_party_id, offer.case_id)?;
    tx.execute(
        "INSERT INTO Offers (Id, CaseId, RecipientPartyId, OfferDate, ResponseDate, Status, SelectedRoleCode, \
            DocxPath, PdfPath, CreatedAt, UpdatedAt) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
         ON CONFLICT(Id) DO UPDATE SET RecipientPartyId = excluded.RecipientPartyId, OfferDate = excluded.OfferDate, \
            ResponseDate = excluded.ResponseDate, Status = excluded.Status, SelectedRoleCode = excluded.SelectedRoleCode, \
            DocxPath = excluded.DocxPath, PdfPath = excluded.PdfPath, UpdatedAt = excluded.UpdatedAt;",
        params![
            offer.id.to_string(),
            offer.case_id.to_string(),
            offer.recipient_party_id.to_string(),
            format_iso_date(offer.offer_date),
            format_iso_date(offer.response_date),
            offer.status as i32,
            offer.selected_role_code as i32,
            offer.docx_path,
            offer.pdf_path,
            rfc3339(offer.created_at),
            rfc3339(offer.updated_at),
        ],
    )
    .map_err(sqlite_message)?;
    Ok(())
}

fn save_document_tx(tx: &rusqlite::Transaction<'_>, record: &GeneratedDocumentRecord) -> Result<(), String> {
    if record.id == Uuid::nil() || record.case_id == Uuid::nil() {
        return Err("Belge ve dosya kimlikleri boş olamaz.".to_string());
    }
    ensure_existing_id_belongs_to_case(tx, "GeneratedDocuments", record.id, record.case_id)?;
    if let Some(recipient) = record.recipient_party_id {
        ensure_recipient_belongs_to_case(tx, recipient, record.case_id)?;
    }
    tx.execute(
        "INSERT INTO GeneratedDocuments (Id, CaseId, RecipientPartyId, Kind, DocxPath, PdfPath, DocxSha256, PdfSha256, CreatedAt) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(Id) DO UPDATE SET RecipientPartyId = excluded.RecipientPartyId, Kind = excluded.Kind, \
            DocxPath = excluded.DocxPath, PdfPath = excluded.PdfPath, DocxSha256 = excluded.DocxSha256, \
            PdfSha256 = excluded.PdfSha256;",
        params![
            record.id.to_string(),
            record.case_id.to_string(),
            record.recipient_party_id.map(|id| id.to_string()),
            record.kind,
            record.docx_path,
            record.pdf_path,
            record.docx_sha256,
            record.pdf_sha256,
            rfc3339(record.created_at),
        ],
    )
    .map_err(sqlite_message)?;
    Ok(())
}

fn verify_own_tree(path: &Path) -> Result<(), String> {
    reject_links(path)?;
    let mut stack = vec![path.to_path_buf()];
    while let Some(folder) = stack.pop() {
        for entry in fs::read_dir(&folder).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let entry_path = entry.path();
            let metadata = fs::symlink_metadata(&entry_path).map_err(|e| e.to_string())?;
            if is_reparse_point(&metadata) {
                return Err("Belge klasöründe başka bir yere giden bağlantı var; belgeler silinmedi. Yalnız kaydı silebilirsiniz.".to_string());
            }
            if metadata.is_dir() {
                stack.push(entry_path);
            } else if metadata.permissions().readonly() {
                return Err("Belge klasöründe salt okunur bir dosya var. Salt okunur işaretini kaldırıp yeniden deneyin.".to_string());
            }
        }
    }
    Ok(())
}

fn load_manual_edit_set(tx: &Connection, table: &str, id: Uuid) -> Result<HashSet<String>, String> {
    let sql = format!("SELECT ManuallyEditedFields FROM {table} WHERE Id = ?1 LIMIT 1;");
    let raw: Option<String> = tx
        .query_row(&sql, params![id.to_string()], |row| row.get(0))
        .optional()
        .map_err(sqlite_message)?;
    Ok(raw
        .as_deref()
        .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default())
}

fn save_manual_edit_set(
    tx: &Connection,
    table: &str,
    id: Uuid,
    fields: &HashSet<String>,
) -> Result<(), String> {
    let mut sorted: Vec<&String> = fields.iter().collect();
    sorted.sort();
    let json = serde_json::to_string(&sorted).unwrap_or_else(|_| "[]".to_string());
    let sql = format!("UPDATE {table} SET ManuallyEditedFields = ?2 WHERE Id = ?1;");
    tx.execute(&sql, params![id.to_string(), json])
        .map_err(sqlite_message)?;
    Ok(())
}

/// Kullanıcı bir dosyayı elle kaydettiğinde değişen (veya yeni dosyada elle girilen)
/// alanları `ManuallyEditedFields` kümesine yazar; böylece sonraki UYAP eşitlemeleri
/// yalnızca dokunulan alanları korurken diğer alanları (ör. yeni ek süre/taraf) güncellemeye devam eder.
fn record_case_manual_edits(
    tx: &Connection,
    prev: Option<&CaseFile>,
    next: &CaseFile,
) -> Result<(), String> {
    let mut edited = load_manual_edit_set(tx, "CaseFiles", next.id)?;
    let before_len = edited.len();
    match prev {
        Some(old) => {
            if old.agency_name != next.agency_name {
                edited.insert("agency_name".to_string());
            }
            if old.conciliation_no != next.conciliation_no {
                edited.insert("conciliation_no".to_string());
            }
            if old.prosecution_no != next.prosecution_no {
                edited.insert("prosecution_no".to_string());
            }
            if old.assignment_date != next.assignment_date {
                edited.insert("assignment_date".to_string());
            }
            if old.documents_received_date != next.documents_received_date {
                edited.insert("documents_received_date".to_string());
            }
            if old.process_start_date != next.process_start_date {
                edited.insert("process_start_date".to_string());
            }
            if old.result != next.result {
                edited.insert("result".to_string());
            }
            if old.extension1_enabled != next.extension1_enabled
                || old.extension1_days != next.extension1_days
                || old.extension1_date != next.extension1_date
            {
                edited.insert("extension1".to_string());
            }
            if old.extension2_enabled != next.extension2_enabled
                || old.extension2_days != next.extension2_days
                || old.extension2_date != next.extension2_date
            {
                edited.insert("extension2".to_string());
            }
            if old.status != next.status || old.closed_at != next.closed_at {
                edited.insert("status".to_string());
            }
        }
        None => {
            if !next.agency_name.trim().is_empty() {
                edited.insert("agency_name".to_string());
            }
            if !next.conciliation_no.trim().is_empty() {
                edited.insert("conciliation_no".to_string());
            }
            if !next.prosecution_no.trim().is_empty() {
                edited.insert("prosecution_no".to_string());
            }
            if next.assignment_date.is_some() {
                edited.insert("assignment_date".to_string());
            }
            if next.documents_received_date.is_some() {
                edited.insert("documents_received_date".to_string());
            }
            if next.process_start_date.is_some() {
                edited.insert("process_start_date".to_string());
            }
            if !next.result.trim().is_empty() {
                edited.insert("result".to_string());
            }
            if next.extension1_enabled {
                edited.insert("extension1".to_string());
            }
            if next.extension2_enabled {
                edited.insert("extension2".to_string());
            }
            if next.status != CaseStatus::Open {
                edited.insert("status".to_string());
            }
        }
    }
    if edited.len() != before_len {
        save_manual_edit_set(tx, "CaseFiles", next.id, &edited)?;
    }
    Ok(())
}

/// Kullanıcı bir tarafı elle kaydettiğinde değişen (veya yeni tarafta elle girilen)
/// alanları `ManuallyEditedFields` kümesine yazar.
fn record_party_manual_edits(
    tx: &Connection,
    prev: Option<&Party>,
    next: &Party,
) -> Result<(), String> {
    let mut edited = load_manual_edit_set(tx, "Parties", next.id)?;
    let before_len = edited.len();
    match prev {
        Some(old) => {
            if old.first_name != next.first_name {
                edited.insert("first_name".to_string());
            }
            if old.last_name != next.last_name {
                edited.insert("last_name".to_string());
            }
            if old.tc_kimlik_no != next.tc_kimlik_no {
                edited.insert("tc_kimlik_no".to_string());
            }
            if old.phone != next.phone {
                edited.insert("phone".to_string());
            }
            if old.turkey_address != next.turkey_address {
                edited.insert("turkey_address".to_string());
            }
            if old.role_code != next.role_code {
                edited.insert("role_code".to_string());
            }
            if old.legal_representative_id != next.legal_representative_id {
                edited.insert("legal_representative_id".to_string());
            }
            if old.represented_party_id != next.represented_party_id {
                edited.insert("represented_party_id".to_string());
            }
        }
        None => {
            if !next.tc_kimlik_no.trim().is_empty() {
                edited.insert("tc_kimlik_no".to_string());
            }
            if !next.phone.trim().is_empty() {
                edited.insert("phone".to_string());
            }
            if !next.turkey_address.trim().is_empty() {
                edited.insert("turkey_address".to_string());
            }
            if next.legal_representative_id.is_some() {
                edited.insert("legal_representative_id".to_string());
            }
            if next.represented_party_id.is_some() {
                edited.insert("represented_party_id".to_string());
            }
        }
    }
    if edited.len() != before_len {
        save_manual_edit_set(tx, "Parties", next.id, &edited)?;
    }
    Ok(())
}

fn prepare_folder_error(folder: &Path, error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    let display = folder.display();
    match error.kind() {
        ErrorKind::PermissionDenied => format!(
            "Klasöre yazma izni yok: {display}. Klasörün salt okunur veya korumalı olmadığını kontrol edin; gerekirse programı yazma izniniz olan bir klasöre taşıyın."
        ),
        // Windows'ta salt okunur mevcut klasörde create_dir_all os error 183 (AlreadyExists) döndürebilir.
        ErrorKind::AlreadyExists if folder.is_file() => format!(
            "Klasör açılamadı çünkü aynı adda bir dosya var: {display}. Bu dosyayı taşıyıp veya adını değiştirip yeniden deneyin."
        ),
        ErrorKind::AlreadyExists => format!(
            "Klasöre yazma izni yok veya erişilemiyor: {display}. Klasörün salt okunur veya korumalı olmadığını kontrol edin; gerekirse programı yazma izniniz olan bir klasöre taşıyın."
        ),
        _ => format!(
            "Klasör hazırlanamadı: {display}. Disk bağlantısını ve erişim izinlerini kontrol edip yeniden deneyin. ({error})"
        ),
    }
}

#[cfg(test)]
mod prepare_error_tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    #[test]
    fn klasor_izin_hatalari_sade_turkceye_cevrilir() {
        let temp = tempfile::tempdir().unwrap();
        let existing_dir = temp.path().join("Veriler").join("data");
        fs::create_dir_all(&existing_dir).unwrap();
        let conflict_file = temp.path().join("dosya");
        fs::write(&conflict_file, b"x").unwrap();

        let denied = prepare_folder_error(&existing_dir, &Error::from(ErrorKind::PermissionDenied));
        assert!(denied.contains("yazma izni yok"), "{denied}");
        assert!(denied.contains(&existing_dir.display().to_string()), "{denied}");
        assert!(!denied.contains("os error"), "{denied}");

        // Mevcut klasörde Windows os error 183 (AlreadyExists) izin hatası olarak anlaşılır anlatılır.
        let exists_on_dir =
            prepare_folder_error(&existing_dir, &Error::from(ErrorKind::AlreadyExists));
        assert!(exists_on_dir.contains("yazma izni yok"), "{exists_on_dir}");
        assert!(!exists_on_dir.contains("Halen varolan"), "{exists_on_dir}");
        assert!(!exists_on_dir.contains("183"), "{exists_on_dir}");

        // Gerçekten aynı adda bir dosya varsa bunu söyler.
        let exists_on_file =
            prepare_folder_error(&conflict_file, &Error::from(ErrorKind::AlreadyExists));
        assert!(exists_on_file.contains("aynı adda bir dosya var"), "{exists_on_file}");
    }
}

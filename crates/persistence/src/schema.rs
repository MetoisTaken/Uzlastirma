use rusqlite::{Connection, OpenFlags};
use std::path::Path;

pub const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS SchemaVersions (
    Version INTEGER NOT NULL PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS MediatorProfiles (
    Id TEXT NOT NULL PRIMARY KEY,
    TcKimlikNo TEXT NOT NULL,
    FullName TEXT NOT NULL,
    RegistryNo TEXT NOT NULL,
    Phone TEXT NOT NULL,
    Email TEXT NOT NULL,
    BankName TEXT NOT NULL,
    Iban TEXT NOT NULL,
    Address TEXT NOT NULL,
    CreatedAt TEXT NOT NULL,
    UpdatedAt TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS CaseFiles (
    Id TEXT NOT NULL PRIMARY KEY,
    AgencyName TEXT NOT NULL,
    ConciliationNo TEXT NOT NULL,
    ProcessType INTEGER NOT NULL,
    InvestigationNo TEXT NOT NULL,
    ProsecutionNo TEXT NOT NULL,
    OffenseSummary TEXT NOT NULL,
    AssignmentDate TEXT NULL,
    DocumentsReceivedDate TEXT NULL,
    ProcessStartDate TEXT NULL,
    Extension1Enabled INTEGER NOT NULL,
    Extension1Date TEXT NULL,
    Extension1Days INTEGER NOT NULL,
    Extension1Reason TEXT NOT NULL DEFAULT '',
    Extension2Enabled INTEGER NOT NULL,
    Extension2Date TEXT NULL,
    Extension2Days INTEGER NOT NULL,
    Extension2Reason TEXT NOT NULL DEFAULT '',
    Expenses TEXT NOT NULL,
    TurkeyServiceAddress TEXT NOT NULL,
    Result TEXT NOT NULL,
    ReportDate TEXT NULL,
    ReportPlace TEXT NOT NULL,
    Status INTEGER NOT NULL,
    CreatedAt TEXT NOT NULL,
    UpdatedAt TEXT NOT NULL,
    ClosedAt TEXT NULL,
    UyapDosyaId TEXT NULL,
    UyapBirimId TEXT NULL,
    UyapSyncedAt TEXT NULL,
    ManuallyEditedFields TEXT NOT NULL DEFAULT '[]'
);

CREATE TABLE IF NOT EXISTS Parties (
    Id TEXT NOT NULL PRIMARY KEY,
    CaseId TEXT NOT NULL,
    FirstName TEXT NOT NULL,
    LastName TEXT NOT NULL,
    TcKimlikNo TEXT NOT NULL,
    FatherName TEXT NOT NULL,
    MotherName TEXT NOT NULL,
    BirthPlace TEXT NOT NULL,
    BirthDate TEXT NULL,
    Phone TEXT NOT NULL,
    TurkeyAddress TEXT NOT NULL,
    RoleCode INTEGER NOT NULL,
    RoleDisplayName TEXT NOT NULL,
    OfferRequired INTEGER NOT NULL,
    IsLegalRepresentative INTEGER NOT NULL,
    LegalRepresentativeId TEXT NULL,
    RepresentedPartyId TEXT NULL,
    AttorneyClientId TEXT NULL,
    BarAssociation TEXT NOT NULL DEFAULT '',
    BarRegistrationNo TEXT NOT NULL DEFAULT '',
    UyapKisiKurumNo TEXT NULL,
    ManuallyEditedFields TEXT NOT NULL DEFAULT '[]',
    CreatedAt TEXT NOT NULL,
    UpdatedAt TEXT NOT NULL,
    FOREIGN KEY (CaseId) REFERENCES CaseFiles(Id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS Offers (
    Id TEXT NOT NULL PRIMARY KEY,
    CaseId TEXT NOT NULL,
    RecipientPartyId TEXT NOT NULL,
    OfferDate TEXT NULL,
    ResponseDate TEXT NULL,
    Status INTEGER NOT NULL,
    SelectedRoleCode INTEGER NOT NULL,
    DocxPath TEXT NULL,
    PdfPath TEXT NULL,
    CreatedAt TEXT NOT NULL,
    UpdatedAt TEXT NOT NULL,
    FOREIGN KEY (CaseId) REFERENCES CaseFiles(Id) ON DELETE CASCADE,
    FOREIGN KEY (RecipientPartyId) REFERENCES Parties(Id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS Reports (
    Id TEXT NOT NULL PRIMARY KEY,
    CaseId TEXT NOT NULL,
    Type INTEGER NOT NULL,
    Narrative TEXT NOT NULL,
    Result TEXT NOT NULL,
    ReportDate TEXT NULL,
    ReportPlace TEXT NOT NULL,
    DocxPath TEXT NULL,
    PdfPath TEXT NULL,
    FOREIGN KEY (CaseId) REFERENCES CaseFiles(Id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS PerformanceItems (
    Id TEXT NOT NULL PRIMARY KEY,
    ReportId TEXT NOT NULL,
    Description TEXT NOT NULL,
    PerformanceType TEXT NOT NULL,
    AmountOrValue TEXT NOT NULL,
    Recipient TEXT NOT NULL,
    DueDate TEXT NULL,
    DueTime TEXT NULL,
    InstallmentInfo TEXT NOT NULL,
    Completed INTEGER NOT NULL,
    SortOrder INTEGER NOT NULL,
    FOREIGN KEY (ReportId) REFERENCES Reports(Id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS GeneratedDocuments (
    Id TEXT NOT NULL PRIMARY KEY,
    CaseId TEXT NOT NULL,
    RecipientPartyId TEXT NULL,
    Kind TEXT NOT NULL,
    DocxPath TEXT NOT NULL,
    PdfPath TEXT NULL,
    DocxSha256 TEXT NOT NULL,
    PdfSha256 TEXT NULL,
    CreatedAt TEXT NOT NULL,
    FOREIGN KEY (CaseId) REFERENCES CaseFiles(Id) ON DELETE CASCADE,
    FOREIGN KEY (RecipientPartyId) REFERENCES Parties(Id) ON DELETE SET NULL
);

CREATE TABLE IF NOT EXISTS UyapDisbursements (
    DedupKey TEXT NOT NULL PRIMARY KEY,
    AgencyName TEXT NOT NULL,
    UnitName TEXT NOT NULL,
    DosyaNo TEXT NOT NULL,
    PeriodYear INTEGER NOT NULL,
    FeeKurus INTEGER NOT NULL,
    ExpenseKurus INTEGER NOT NULL,
    GrossKurus INTEGER NOT NULL,
    IncomeTaxKurus INTEGER NOT NULL,
    StampTaxKurus INTEGER NOT NULL,
    NetKurus INTEGER NOT NULL,
    StatusText TEXT NOT NULL,
    SyncedAt TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS IX_Parties_CaseId ON Parties(CaseId);
CREATE INDEX IF NOT EXISTS IX_Parties_CaseId_UyapKisiKurumNo ON Parties(CaseId, UyapKisiKurumNo);
CREATE INDEX IF NOT EXISTS IX_CaseFiles_UyapDosyaId ON CaseFiles(UyapDosyaId);
CREATE INDEX IF NOT EXISTS IX_GeneratedDocuments_CaseId ON GeneratedDocuments(CaseId);
CREATE INDEX IF NOT EXISTS IX_Offers_CaseId_CreatedAt ON Offers(CaseId, CreatedAt);
CREATE INDEX IF NOT EXISTS IX_Offers_CaseId_RecipientPartyId_CreatedAt ON Offers(CaseId, RecipientPartyId, CreatedAt);
CREATE INDEX IF NOT EXISTS IX_Reports_CaseId ON Reports(CaseId);
CREATE INDEX IF NOT EXISTS IX_PerformanceItems_ReportId ON PerformanceItems(ReportId);
CREATE INDEX IF NOT EXISTS IX_UyapDisbursements_Year ON UyapDisbursements(PeriodYear);
CREATE INDEX IF NOT EXISTS IX_UyapDisbursements_DosyaNo ON UyapDisbursements(DosyaNo);

INSERT OR IGNORE INTO SchemaVersions (Version) VALUES (1);
"#;

/// Veritabanı hatasını kullanıcının anlayacağı dile çevirir; asıl ileti ayraç içinde kalır.
pub(crate) fn sqlite_message(error: rusqlite::Error) -> String {
    use rusqlite::ErrorCode;
    let text = match error.sqlite_error_code() {
        Some(ErrorCode::NotADatabase) => "Kayıt dosyası bozulmuş veya başka bir dosyayla değişmiş.",
        Some(ErrorCode::DatabaseCorrupt) => "Kayıt dosyası bozulmuş.",
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "Kayıt dosyasını başka bir program kullanıyor.",
        Some(ErrorCode::CannotOpen) => "Kayıt dosyası açılamadı.",
        Some(ErrorCode::ReadOnly | ErrorCode::PermissionDenied) => "Kayıt dosyasına yazma izni yok.",
        Some(ErrorCode::DiskFull) => "Diskte yer kalmadı.",
        Some(ErrorCode::SystemIoFailure) => "Disk okunamadı veya diske yazılamadı.",
        _ => return error.to_string(),
    };
    format!("{text} ({error})")
}

pub fn open_connection(path: &Path, allow_create: bool) -> Result<Connection, String> {
    if allow_create {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let flags = if allow_create {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX
    };
    let connection = Connection::open_with_flags(path, flags).map_err(sqlite_message)?;
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .map_err(sqlite_message)?;
    connection
        .pragma_update(None, "busy_timeout", 5000)
        .map_err(sqlite_message)?;
    connection
        .pragma_update(None, "temp_store", "MEMORY")
        .map_err(sqlite_message)?;
    Ok(connection)
}

/// Uygulama şemasını (tablolar ve indeksler) tek seferde, tekrarlanabilir biçimde kurar.
pub fn migrate(connection: &Connection) -> Result<(), String> {
    connection.execute_batch(SCHEMA_SQL).map_err(sqlite_message)?;
    Ok(())
}

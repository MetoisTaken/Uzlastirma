//! SQLite persistence, portable case folders and backup/restore.

pub mod auto_backup_config;
pub mod backup;
pub mod paths;
pub mod schema;
pub mod storage;
pub mod store;
mod uyap_sync;

pub use auto_backup_config::AutoBackupConfig;
pub use backup::{BackupResult, BackupService};
pub use paths::{hide, is_within, normalize_path, reject_links, CaseDocumentPaths};
pub use storage::{
    PortableStorageProbe, StorageAccessMonitor, APP_FOLDER_ISSUE, DATABASE_ISSUE,
    DATABASE_RECREATION_ISSUE, DATA_FOLDER_ISSUE, DEFAULT_GRACE_PERIOD, DEFAULT_PROBE_TIMEOUT,
    DEFAULT_RETRY_INTERVAL, DOCUMENT_FOLDER_ISSUE, DOCUMENT_RECREATION_ISSUE,
    INVALID_STORAGE_IDENTITY_ISSUE, NO_RESPONSE_ISSUE, STORAGE_MARKER_NAME, VOLUME_ISSUE,
    WRONG_STORAGE_ISSUE,
};
pub use store::{
    CaseDeletionMode, CaseDeletionResult, CaseDocumentCommit, GenerationInputs,
    OfferGenerationCommit, ReportGenerationCommit, Store,
};

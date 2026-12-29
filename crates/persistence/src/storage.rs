//! Portable storage identity probe and read-only access monitor.
//!
//! A marker file next to the data root binds an installation to its storage
//! location, and a single read-only background probe with a grace period turns
//! a sustained access failure into a user-visible warning without surfacing
//! brief disconnects.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::paths::{hide, reject_links};

/// Marker file kept in the parent folder of the data root.
pub const STORAGE_MARKER_NAME: &str = ".uzlastirma-storage-id";

pub const DATA_FOLDER_ISSUE: &str = "Veri klasörüne erişilemiyor.";
pub const DOCUMENT_FOLDER_ISSUE: &str = "Belge klasörüne erişilemiyor.";
pub const WRONG_STORAGE_ISSUE: &str = "Beklenen veri konumu doğrulanamadı.";
pub const VOLUME_ISSUE: &str = "Diske erişilemiyor.";
pub const APP_FOLDER_ISSUE: &str = "Uygulama klasörüne erişilemiyor.";
pub const DATABASE_ISSUE: &str = "Veritabanına erişilemiyor.";
pub const DATABASE_RECREATION_ISSUE: &str =
    "Veri klasöründeki veritabanına erişilemiyor. Yeni bir veritabanı oluşturulmadı.";
pub const DOCUMENT_RECREATION_ISSUE: &str =
    "Belge klasörüne erişilemiyor. Boş belge klasörü oluşturulmadı. Klasörü bilerek sildiyseniz aynı yerde Dosyalar adıyla boş bir klasör açıp yeniden deneyin.";
pub const INVALID_STORAGE_IDENTITY_ISSUE: &str = "Veri konumu kimliği geçersiz.";
pub const NO_RESPONSE_ISSUE: &str = "Depolama konumundan yanıt alınamıyor.";

/// Default cadence: 1s probe timeout, 5s grace period and 400ms retry interval.
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(1);
pub const DEFAULT_GRACE_PERIOD: Duration = Duration::from_secs(5);
pub const DEFAULT_RETRY_INTERVAL: Duration = Duration::from_millis(400);

// ---------------------------------------------------------------------------
// PortableStorageProbe
// ---------------------------------------------------------------------------

/// Binds a workspace to its storage location through `.uzlastirma-storage-id`
/// in the parent folder of the data root and classifies read-only access issues.
#[derive(Debug, Clone)]
pub struct PortableStorageProbe {
    home: PathBuf,
    data: PathBuf,
    documents: PathBuf,
    database: PathBuf,
    marker: PathBuf,
    identity: Option<String>,
}

impl PortableStorageProbe {
    /// Captures the storage identity, creating the marker atomically with a
    /// 32-character GUID hex value when it is missing. Construction itself never
    /// fails; an identity that cannot be created or read is reported as
    /// [`WRONG_STORAGE_ISSUE`] by [`Self::read_issue`].
    pub fn new(
        home: impl AsRef<Path>,
        data: impl AsRef<Path>,
        documents: impl AsRef<Path>,
        database: impl AsRef<Path>,
    ) -> Self {
        let home = absolute(home.as_ref());
        let data = absolute(data.as_ref());
        let documents = absolute(documents.as_ref());
        let database = absolute(database.as_ref());
        let marker = Self::marker_path(&home);
        let identity = ensure_identity(&marker);
        Self {
            home,
            data,
            documents,
            database,
            marker,
            identity,
        }
    }

    /// Marker path for a given home folder (the parent of the data root).
    pub fn marker_path(home: &Path) -> PathBuf {
        home.join(STORAGE_MARKER_NAME)
    }

    pub fn marker(&self) -> &Path {
        &self.marker
    }

    /// Identity captured at construction, or `None` when the marker could not
    /// be created or did not contain a valid 32-character GUID hex value.
    pub fn identity(&self) -> Option<&str> {
        self.identity.as_deref()
    }

    /// Returns the user-visible warning for the current storage state, or
    /// `None` when the workspace is reachable and unchanged. Read-only: it
    /// never creates or repairs folders, the database or the marker.
    pub fn read_issue(&self) -> Option<String> {
        let home_volume = volume_root(&self.home);
        let document_volume = volume_root(&self.documents);
        if !is_directory(&home_volume)
            || (home_volume != document_volume && !is_directory(&document_volume))
        {
            return Some(VOLUME_ISSUE.to_string());
        }
        if !is_directory(&self.home) {
            return Some(APP_FOLDER_ISSUE.to_string());
        }
        let current_identity = if reject_links(&self.marker).is_ok() {
            read_identity(&self.marker).ok()
        } else {
            None
        };
        match (&self.identity, &current_identity) {
            (Some(expected), Some(actual)) if expected == actual => {}
            _ => return Some(WRONG_STORAGE_ISSUE.to_string()),
        }
        if !can_read_directory(&self.data) {
            return Some(DATA_FOLDER_ISSUE.to_string());
        }
        if !can_read_directory(&self.documents) {
            return Some(DOCUMENT_FOLDER_ISSUE.to_string());
        }
        // Re-test the volume after a failed open: a disconnect may have
        // happened between checking the directory and opening the file.
        match check_database(&self.database) {
            Ok(true) => None,
            Ok(false) => Some(DATABASE_ISSUE.to_string()),
            Err(()) => Some(if is_directory(&home_volume) {
                DATABASE_ISSUE.to_string()
            } else {
                VOLUME_ISSUE.to_string()
            }),
        }
    }

    /// Once an installation has been initialized (marker present), a missing
    /// database or documents folder is a storage error, not a request for a new
    /// empty workspace. Returns `Ok(true)` for an initialized, readable
    /// workspace, `Ok(false)` when the marker does not exist yet (fresh setup)
    /// and `Err(message)` when empty recreation must be refused.
    pub fn prevent_empty_recreation(
        home: &Path,
        database: &Path,
        documents: &Path,
    ) -> Result<bool, String> {
        let marker = Self::marker_path(home);
        reject_links(&marker)?;
        if !marker.is_file() {
            return Ok(false);
        }
        read_identity(&marker)
            .map_err(|_| INVALID_STORAGE_IDENTITY_ISSUE.to_string())?;
        if !database.is_file() {
            return Err(DATABASE_RECREATION_ISSUE.to_string());
        }
        if !can_read_directory(documents) {
            return Err(DOCUMENT_RECREATION_ISSUE.to_string());
        }
        Ok(true)
    }
}

fn ensure_identity(marker: &Path) -> Option<String> {
    if reject_links(marker).is_err() {
        return None;
    }
    if !fs::metadata(marker).map(|metadata| metadata.is_file()).unwrap_or(false) {
        match OpenOptions::new().write(true).create_new(true).open(marker) {
            Ok(mut file) => {
                let identity = Uuid::new_v4().simple().to_string();
                // The marker keeps whatever was written even if flushing fails;
                // a partial file is rejected as an invalid identity below.
                let _ = file.write_all(identity.as_bytes()).and_then(|_| file.sync_all());
                hide(marker);
            }
            // Another initializer owns the marker; read its identity instead.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => {}
        }
    }
    read_identity(marker).ok()
}

fn read_identity(marker: &Path) -> io::Result<String> {
    let file = fs::File::open(marker)?;
    let mut bytes = Vec::with_capacity(33);
    file.take(33).read_to_end(&mut bytes)?;
    if bytes.len() != 32 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            INVALID_STORAGE_IDENTITY_ISSUE,
        ));
    }
    // Only ASCII hex digits were accepted above.
    String::from_utf8(bytes).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, INVALID_STORAGE_IDENTITY_ISSUE)
    })
}

fn check_database(database: &Path) -> Result<bool, ()> {
    reject_links(database).map_err(|_| ())?;
    let mut file = fs::File::open(database).map_err(|_| ())?;
    let mut byte = [0u8; 1];
    let read = file.read(&mut byte).map_err(|_| ())?;
    Ok(read > 0)
}

fn can_read_directory(path: &Path) -> bool {
    if reject_links(path).is_err() {
        return false;
    }
    match fs::read_dir(path) {
        Ok(mut entries) => match entries.next() {
            Some(Ok(_)) => true,
            Some(Err(_)) => false,
            None => true,
        },
        Err(_) => false,
    }
}

fn is_directory(path: &Path) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn volume_root(path: &Path) -> PathBuf {
    let absolute = absolute(path);
    let mut volume = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => volume.push(component.as_os_str()),
            _ => break,
        }
    }
    if volume.as_os_str().is_empty() {
        absolute
    } else {
        volume
    }
}

// ---------------------------------------------------------------------------
// StorageAccessMonitor
// ---------------------------------------------------------------------------

struct MonitorState {
    worker: Option<mpsc::Sender<()>>,
    results: Option<mpsc::Receiver<Option<String>>>,
    in_flight: bool,
    started: Instant,
    failed_since: Option<Instant>,
}

/// One read-only background probe at a time; a sustained issue becomes visible
/// after the grace period. A hung probe is never duplicated: following polls
/// keep observing the same in-flight probe until it completes, and report
/// [`NO_RESPONSE_ISSUE`] once the probe timeout expires.
pub struct StorageAccessMonitor {
    probe: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    probe_timeout: Duration,
    grace_period: Duration,
    retry_interval: Duration,
    state: Mutex<MonitorState>,
    warning: Mutex<Option<String>>,
}

impl StorageAccessMonitor {
    /// Creates a monitor with the production probe timeout and retry interval.
    /// `grace` controls how long an issue must persist before it is exposed.
    pub fn new(
        probe: impl Fn() -> Option<String> + Send + Sync + 'static,
        grace: Duration,
    ) -> Self {
        Self::with_timeouts(probe, DEFAULT_PROBE_TIMEOUT, grace, DEFAULT_RETRY_INTERVAL)
    }

    pub fn with_timeouts(
        probe: impl Fn() -> Option<String> + Send + Sync + 'static,
        probe_timeout: Duration,
        grace_period: Duration,
        retry_interval: Duration,
    ) -> Self {
        Self {
            probe: Arc::new(probe),
            probe_timeout,
            grace_period,
            retry_interval,
            state: Mutex::new(MonitorState {
                worker: None,
                results: None,
                in_flight: false,
                started: Instant::now(),
                failed_since: None,
            }),
            warning: Mutex::new(None),
        }
    }

    /// Current warning, if a sustained storage issue has passed the grace period.
    pub fn warning(&self) -> Option<String> {
        self.warning
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn spawn_worker(&self, state: &mut MonitorState) -> bool {
        let (req_tx, req_rx) = mpsc::channel::<()>();
        let (res_tx, res_rx) = mpsc::channel::<Option<String>>();
        let probe = Arc::clone(&self.probe);
        let spawned = std::thread::Builder::new()
            .name("uzlastirma-storage-probe".to_string())
            .spawn(move || {
                while req_rx.recv().is_ok() {
                    let issue =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| probe()))
                            .unwrap_or_else(|_| Some(NO_RESPONSE_ISSUE.to_string()));
                    if res_tx.send(issue).is_err() {
                        break;
                    }
                }
            });
        match spawned {
            Ok(_handle) => {
                state.worker = Some(req_tx);
                state.results = Some(res_rx);
                true
            }
            Err(_) => {
                state.worker = None;
                state.results = None;
                false
            }
        }
    }

    /// Runs (or continues observing) the single read-only probe and returns
    /// `true` when the storage is healthy. Failures stay silent until they have
    /// lasted for the grace period; recovery clears the warning immediately.
    pub fn poll(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.in_flight {
            state.started = Instant::now();
            if state.worker.is_none() && !self.spawn_worker(&mut state) {
                return self.record_poll_outcome(&mut state, Some(NO_RESPONSE_ISSUE.to_string()));
            }
            let sent = state
                .worker
                .as_ref()
                .is_some_and(|tx| tx.send(()).is_ok());
            if !sent {
                state.worker = None;
                state.results = None;
                if !self.spawn_worker(&mut state)
                    || !state.worker.as_ref().is_some_and(|tx| tx.send(()).is_ok())
                {
                    return self
                        .record_poll_outcome(&mut state, Some(NO_RESPONSE_ISSUE.to_string()));
                }
            }
            state.in_flight = true;
        }
        let issue = match state
            .results
            .as_ref()
            .map(|rx| rx.recv_timeout(self.probe_timeout))
        {
            Some(Ok(issue)) => {
                state.in_flight = false;
                issue
            }
            Some(Err(RecvTimeoutError::Timeout)) => {
                // A hung OS operation may outlive this call, but we never
                // start another touching the same destination until it ends.
                Some(NO_RESPONSE_ISSUE.to_string())
            }
            Some(Err(RecvTimeoutError::Disconnected)) | None => {
                state.in_flight = false;
                state.worker = None;
                state.results = None;
                Some(NO_RESPONSE_ISSUE.to_string())
            }
        };
        self.record_poll_outcome(&mut state, issue)
    }

    fn record_poll_outcome(&self, state: &mut MonitorState, issue: Option<String>) -> bool {
        let mut warning = self.warning.lock().unwrap_or_else(|e| e.into_inner());
        match issue {
            None => {
                state.failed_since = None;
                *warning = None;
                true
            }
            Some(issue) => {
                let started = state.started;
                let failed_since = *state.failed_since.get_or_insert(started);
                if failed_since.elapsed() >= self.grace_period {
                    *warning = Some(issue);
                }
                false
            }
        }
    }

    /// Polls until the storage is healthy. Returns `false` as soon as a warning
    /// is visible; brief issues that stay within the grace period keep waiting.
    pub fn wait_until_ready(&self) -> bool {
        loop {
            if self.poll() {
                return true;
            }
            if self.warning().is_some() {
                return false;
            }
            std::thread::sleep(self.retry_interval);
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture {
        _dir: tempfile::TempDir,
        home: PathBuf,
        data: PathBuf,
        documents: PathBuf,
        database: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let data = home.join("Veriler");
        let documents = home.join("Dosyalar");
        fs::create_dir_all(data.join("data")).unwrap();
        fs::create_dir_all(&documents).unwrap();
        let database = data.join("data").join("uzlastirma.db");
        fs::write(&database, b"SQLite format 3\0").unwrap();
        Fixture {
            _dir: dir,
            home,
            data,
            documents,
            database,
        }
    }

    #[test]
    fn marker_is_created_atomically_with_32_hex_identity_and_preserved() {
        let f = fixture();
        let probe = PortableStorageProbe::new(&f.home, &f.data, &f.documents, &f.database);
        let marker = PortableStorageProbe::marker_path(&f.home);
        assert_eq!(marker, f.home.join(".uzlastirma-storage-id"));
        let content = fs::read_to_string(&marker).unwrap();
        assert_eq!(content.len(), 32);
        assert!(content.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(probe.identity(), Some(content.as_str()));
        assert_eq!(probe.read_issue(), None);

        // A second probe (restart / second window) reuses the same identity.
        let second = PortableStorageProbe::new(&f.home, &f.data, &f.documents, &f.database);
        assert_eq!(second.identity(), probe.identity());
        assert_eq!(fs::read_to_string(&marker).unwrap(), content);
        assert_eq!(second.read_issue(), None);
    }

    #[test]
    fn identity_mismatch_or_invalid_marker_reports_wrong_storage() {
        let f = fixture();
        let probe = PortableStorageProbe::new(&f.home, &f.data, &f.documents, &f.database);
        let marker = PortableStorageProbe::marker_path(&f.home);
        let original = fs::read_to_string(&marker).unwrap();

        fs::write(&marker, Uuid::new_v4().simple().to_string()).unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(WRONG_STORAGE_ISSUE));

        fs::write(&marker, b"kisa").unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(WRONG_STORAGE_ISSUE));

        fs::write(&marker, &original).unwrap();
        assert_eq!(probe.read_issue(), None);

        // A marker that is already invalid at startup is not overwritten and is
        // reported as the wrong storage instead of being trusted.
        fs::write(&marker, b"not-a-guid").unwrap();
        let invalid = PortableStorageProbe::new(&f.home, &f.data, &f.documents, &f.database);
        assert_eq!(invalid.identity(), None);
        assert_eq!(invalid.read_issue().as_deref(), Some(WRONG_STORAGE_ISSUE));
        assert_eq!(fs::read(&marker).unwrap(), b"not-a-guid");

        // A marker replaced by a directory cannot be read as an identity.
        fs::remove_file(&marker).unwrap();
        fs::create_dir(&marker).unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(WRONG_STORAGE_ISSUE));
    }

    #[test]
    fn missing_marker_after_startup_reports_wrong_storage_and_is_not_recreated_by_probe() {
        let f = fixture();
        let probe = PortableStorageProbe::new(&f.home, &f.data, &f.documents, &f.database);
        let marker = PortableStorageProbe::marker_path(&f.home);
        fs::remove_file(&marker).unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(WRONG_STORAGE_ISSUE));
        assert!(!marker.exists());

        // A probe on a brand-new folder creates it once.
        let fresh_home = f.home.join("yeni");
        fs::create_dir_all(&fresh_home).unwrap();
        let fresh = PortableStorageProbe::new(&fresh_home, &f.data, &f.documents, &f.database);
        assert!(fresh.identity().is_some());
        assert!(PortableStorageProbe::marker_path(&fresh_home).is_file());
    }

    #[test]
    fn missing_data_or_document_folder_and_unreadable_database_are_classified() {
        let f = fixture();
        let probe = PortableStorageProbe::new(&f.home, &f.data, &f.documents, &f.database);
        assert_eq!(probe.read_issue(), None);

        let docs_aside = f.home.join("Dosyalar-aside");
        fs::rename(&f.documents, &docs_aside).unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(DOCUMENT_FOLDER_ISSUE));
        assert!(!f.documents.exists());
        fs::rename(&docs_aside, &f.documents).unwrap();
        assert_eq!(probe.read_issue(), None);

        let data_aside = f.home.join("Veriler-aside");
        fs::rename(&f.data, &data_aside).unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(DATA_FOLDER_ISSUE));
        assert!(!f.data.exists());
        fs::rename(&data_aside, &f.data).unwrap();
        assert_eq!(probe.read_issue(), None);

        // Missing database while the data folder exists.
        let db_aside = f.database.with_extension("db-aside");
        fs::rename(&f.database, &db_aside).unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(DATABASE_ISSUE));
        assert!(!f.database.exists());
        // Empty database: open succeeds but there is nothing to read.
        fs::write(&f.database, b"").unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(DATABASE_ISSUE));
        // Unreadable database path (directory instead of file).
        fs::remove_file(&f.database).unwrap();
        fs::create_dir(&f.database).unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(DATABASE_ISSUE));
        fs::remove_dir(&f.database).unwrap();
        fs::rename(&db_aside, &f.database).unwrap();
        assert_eq!(probe.read_issue(), None);

        // Missing application folder.
        fs::remove_dir_all(&f.home).unwrap();
        assert_eq!(probe.read_issue().as_deref(), Some(APP_FOLDER_ISSUE));
    }

    #[test]
    fn prevent_empty_recreation_refuses_missing_database_and_documents() {
        let f = fixture();
        // No marker yet: a fresh workspace may be initialized, nothing is created.
        assert_eq!(
            PortableStorageProbe::prevent_empty_recreation(&f.home, &f.database, &f.documents),
            Ok(false)
        );
        assert!(!PortableStorageProbe::marker_path(&f.home).exists());

        let _probe = PortableStorageProbe::new(&f.home, &f.data, &f.documents, &f.database);
        assert_eq!(
            PortableStorageProbe::prevent_empty_recreation(&f.home, &f.database, &f.documents),
            Ok(true)
        );

        let db_aside = f.database.with_extension("db-aside");
        fs::rename(&f.database, &db_aside).unwrap();
        assert_eq!(
            PortableStorageProbe::prevent_empty_recreation(&f.home, &f.database, &f.documents),
            Err(DATABASE_RECREATION_ISSUE.to_string())
        );
        assert!(!f.database.exists());
        fs::rename(&db_aside, &f.database).unwrap();

        let docs_aside = f.home.join("Dosyalar-aside");
        fs::rename(&f.documents, &docs_aside).unwrap();
        assert_eq!(
            PortableStorageProbe::prevent_empty_recreation(&f.home, &f.database, &f.documents),
            Err(DOCUMENT_RECREATION_ISSUE.to_string())
        );
        assert!(!f.documents.exists());
        fs::rename(&docs_aside, &f.documents).unwrap();
        assert_eq!(
            PortableStorageProbe::prevent_empty_recreation(&f.home, &f.database, &f.documents),
            Ok(true)
        );

        // A present but invalid identity also blocks initialization.
        fs::write(PortableStorageProbe::marker_path(&f.home), b"bozuk").unwrap();
        assert_eq!(
            PortableStorageProbe::prevent_empty_recreation(&f.home, &f.database, &f.documents),
            Err(INVALID_STORAGE_IDENTITY_ISSUE.to_string())
        );
    }

    #[test]
    fn grace_period_delays_warning_and_recovery_clears_it() {
        let issue = Arc::new(Mutex::new(Some(DATA_FOLDER_ISSUE.to_string())));
        let monitor = {
            let issue = Arc::clone(&issue);
            StorageAccessMonitor::new(
                move || issue.lock().unwrap().clone(),
                Duration::from_millis(200),
            )
        };
        assert_eq!(monitor.warning(), None);
        assert!(!monitor.poll());
        // A brief failure stays silent.
        assert_eq!(monitor.warning(), None);

        std::thread::sleep(Duration::from_millis(250));
        assert!(!monitor.poll());
        assert_eq!(monitor.warning().as_deref(), Some(DATA_FOLDER_ISSUE));

        *issue.lock().unwrap() = None;
        assert!(monitor.poll());
        assert_eq!(monitor.warning(), None);

        // A new outage starts a new grace period instead of warning immediately.
        *issue.lock().unwrap() = Some(VOLUME_ISSUE.to_string());
        assert!(!monitor.poll());
        assert_eq!(monitor.warning(), None);
        std::thread::sleep(Duration::from_millis(250));
        assert!(!monitor.poll());
        assert_eq!(monitor.warning().as_deref(), Some(VOLUME_ISSUE));
    }

    #[test]
    fn zero_grace_period_warns_on_first_failure() {
        let issue = Arc::new(Mutex::new(Some(DOCUMENT_FOLDER_ISSUE.to_string())));
        let monitor = {
            let issue = Arc::clone(&issue);
            StorageAccessMonitor::new(
                move || issue.lock().unwrap().clone(),
                Duration::ZERO,
            )
        };
        assert!(!monitor.poll());
        assert_eq!(monitor.warning().as_deref(), Some(DOCUMENT_FOLDER_ISSUE));
        *issue.lock().unwrap() = None;
        assert!(monitor.poll());
        assert_eq!(monitor.warning(), None);
    }

    #[test]
    fn hung_probe_times_out_without_starting_duplicates_and_recovers() {
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let started_tx = Mutex::new(started_tx);
        let calls = Arc::new(AtomicUsize::new(0));
        let monitor = {
            let calls = Arc::clone(&calls);
            let release_rx = Arc::clone(&release_rx);
            StorageAccessMonitor::with_timeouts(
                move || {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let _ = started_tx.lock().unwrap().send(());
                    let _ = release_rx.lock().unwrap().recv();
                    None
                },
                Duration::from_millis(80),
                Duration::from_millis(200),
                Duration::from_millis(5),
            )
        };

        assert!(!monitor.poll());
        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(monitor.warning(), None);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        std::thread::sleep(Duration::from_millis(160));
        // The first probe is still hung: this poll waits on the same in-flight
        // probe, never starts a second one, and now reports NoResponse.
        assert!(!monitor.poll());
        assert_eq!(monitor.warning().as_deref(), Some(NO_RESPONSE_ISSUE));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        release_tx.send(()).unwrap();
        let mut ready = false;
        for _ in 0..50 {
            if monitor.poll() {
                ready = true;
                break;
            }
        }
        assert!(ready);
        assert_eq!(monitor.warning(), None);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn wait_until_ready_stops_on_visible_warning_and_survives_brief_issues() {
        let issue = Arc::new(Mutex::new(Some(DOCUMENT_FOLDER_ISSUE.to_string())));
        let monitor = {
            let issue = Arc::clone(&issue);
            StorageAccessMonitor::with_timeouts(
                move || issue.lock().unwrap().clone(),
                Duration::from_millis(200),
                Duration::from_millis(20),
                Duration::from_millis(5),
            )
        };
        assert!(!monitor.wait_until_ready());
        assert_eq!(monitor.warning().as_deref(), Some(DOCUMENT_FOLDER_ISSUE));
        *issue.lock().unwrap() = None;
        assert!(monitor.wait_until_ready());
        assert_eq!(monitor.warning(), None);

        // A brief failure that recovers inside the grace period never surfaces.
        let issue = Arc::new(Mutex::new(Some(DOCUMENT_FOLDER_ISSUE.to_string())));
        let brief_monitor = {
            let issue = Arc::clone(&issue);
            StorageAccessMonitor::with_timeouts(
                move || issue.lock().unwrap().clone(),
                Duration::from_millis(200),
                Duration::from_secs(5),
                Duration::from_millis(5),
            )
        };
        let issue_for_thread = Arc::clone(&issue);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(25));
            *issue_for_thread.lock().unwrap() = None;
        });
        assert!(brief_monitor.wait_until_ready());
        assert_eq!(brief_monitor.warning(), None);
    }

    #[test]
    fn repeated_polls_reuse_single_worker_thread() {
        let seen = Arc::new(Mutex::new(Vec::<std::thread::ThreadId>::new()));
        let monitor = {
            let seen = Arc::clone(&seen);
            StorageAccessMonitor::new(
                move || {
                    seen.lock().unwrap().push(std::thread::current().id());
                    None
                },
                Duration::from_secs(5),
            )
        };
        for _ in 0..20 {
            assert!(monitor.poll());
        }
        let ids = seen.lock().unwrap();
        assert_eq!(ids.len(), 20);
        assert!(ids.iter().all(|id| *id == ids[0]));
    }
}

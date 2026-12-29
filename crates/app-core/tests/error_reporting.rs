use std::fs;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tempfile::TempDir;
use uzlastirma_app_core::Controller;
use uzlastirma_persistence::Store;

fn templates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}

struct Workspace {
    dir: TempDir,
    base: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("app");
        let store = Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap();
        let mut c = Controller::new(Arc::new(store), templates_dir());
        c.profile_form.full_name = "Deneme Uzlaştırmacı".into();
        c.profile_form.tc_kimlik_no = "10000000146".into();
        c.profile_form.registry_no = "12345".into();
        c.profile_form.phone = "05321112233".into();
        c.profile_form.iban = "TR330006100519786457841326".into();
        assert!(c.save_profile(), "{}", c.message);
        Self { dir, base }
    }

    fn start(&self) -> Controller {
        Controller::new(Arc::new(Store::attach_portable(&self.base).unwrap()), templates_dir())
    }

    fn log_text(&self) -> String {
        fs::read_to_string(self.base.join("hata-gunlugu.txt")).unwrap_or_default()
    }

    fn _keep(&self) -> &TempDir {
        &self.dir
    }
}

#[test]
fn salt_okunur_veritabaninda_neden_ekranda_ve_gunlukte_gorunur() {
    let workspace = Workspace::new();
    let db = workspace.base.join("Veriler").join("data").join("uzlastirma.db");
    let mut permissions = fs::metadata(&db).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&db, permissions).unwrap();

    let mut c = workspace.start();
    c.profile_form.full_name = "Gizli Kişi".into();
    c.profile_form.tc_kimlik_no = "10000000146".into();
    c.profile_form.registry_no = "12345".into();
    c.profile_form.phone = "05321112233".into();
    c.profile_form.iban = "TR330006100519786457841326".into();
    assert!(!c.save_profile());
    let message = c.message.clone();

    let mut permissions = fs::metadata(&db).unwrap().permissions();
    permissions.set_readonly(false);
    fs::set_permissions(&db, permissions).unwrap();

    assert!(message.contains("Uzlaştırmacı bilgileri kaydedilemedi."), "message={message}");
    assert!(
        message.contains("yazma izni") || message.contains("salt okunur"),
        "message={message}"
    );
    let log = workspace.log_text();
    assert!(log.contains("Profil kaydetme"), "log={log}");
    assert!(log.contains("yazma izni") || log.contains("salt okunur"), "log={log}");
    assert!(!log.contains("Gizli"), "log kişi adı içermemeli: {log}");
    assert!(!log.contains("10000000146"), "log T.C. içermemeli: {log}");
    assert!(!log.contains("TR330006100519786457841326"), "log IBAN içermemeli: {log}");
    assert!(!log.contains("05321112233"), "log telefon içermemeli: {log}");
    let _ = workspace._keep();
}

#[cfg(windows)]
#[test]
fn kilitli_belgede_neden_ekranda_ve_gunlukte_gorunur() {
    let workspace = Workspace::new();
    let mut c = workspace.start();
    c.new_case();
    c.case_form.agency_name = "Küçükçekmece".into();
    c.case_form.conciliation_no = "2026/001".into();
    c.case_form.investigation_no = "2026/100".into();
    c.case_form.offense_summary = "Örnek suç".into();
    c.case_form.process_start_date_text = "11.11.2026".into();
    assert!(c.save_case(), "{}", c.message);
    c.reset_party_form();
    c.party_form.first_name = "Gizli".into();
    c.party_form.last_name = "Kişi".into();
    c.party_form.tc_kimlik_no = "10000000008".into();
    assert!(c.add_party(), "{}", c.message);
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Küçükçekmece".into();
    c.report_form.narrative = "Taraflarla görüşmeler yapılmıştır.".into();
    assert!(c.generate_report(), "{}", c.message);

    let path = PathBuf::from(c.report.as_ref().unwrap().docx_path.clone().unwrap());
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    c.report_form.narrative = "Değişen rapor".into();
    c.confirm_overwrite = true;
    assert!(!c.generate_report());
    let screen = c.last_document_result.clone().unwrap_or_default();
    let message = c.message.clone();
    drop(locked);

    assert!(
        screen.contains("başka bir programda açık") || message.contains("başka bir programda açık"),
        "screen={screen} message={message}"
    );
    assert!(
        screen.contains("Dosya kaydedilemedi.") || message.contains("Dosya kaydedilemedi."),
        "screen={screen} message={message}"
    );
    let log = workspace.log_text();
    assert!(log.contains("Belge yayımlama"), "log={log}");
    assert!(log.contains("başka bir programda açık"), "log={log}");
    assert!(!log.contains("Gizli"), "log kişi adı içermemeli: {log}");
    assert!(!log.contains("10000000008"), "log T.C. içermemeli: {log}");
    let _ = workspace._keep();
}

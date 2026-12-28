//! Veri kaybı senaryoları: yazılan bilgi, üretilen belge ve okunamayan veritabanı.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tempfile::TempDir;
use uuid::Uuid;

use uzlastirma_app_core::*;
use uzlastirma_persistence::Store;

fn templates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}

struct Workspace {
    dir: TempDir,
}

impl Workspace {
    fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap() }
    }

    fn base(&self) -> PathBuf {
        self.dir.path().join("app")
    }

    fn database(&self) -> PathBuf {
        self.base().join("Veriler").join("data").join("uzlastirma.db")
    }

    /// Programın açılışıyla aynı yol: veritabanı açılamasa da denetleyici oluşur.
    fn start(&self) -> Controller {
        Controller::new(Arc::new(Store::attach_portable(self.base()).unwrap()), templates_dir())
    }
}

fn with_profile(workspace: &Workspace) -> Controller {
    let mut c = workspace.start();
    c.profile_form.full_name = "Ayşe Uzlaştırmacı".into();
    c.profile_form.tc_kimlik_no = "01234567890".into();
    c.profile_form.registry_no = "12345".into();
    assert!(c.save_profile(), "{}", c.message);
    c
}

fn with_case(c: &mut Controller) -> Uuid {
    c.new_case();
    c.case_form.agency_name = "Küçükçekmece".into();
    c.case_form.conciliation_no = "2026/001".into();
    c.case_form.investigation_no = "2026/100".into();
    c.case_form.offense_summary = "Örnek suç".into();
    c.case_form.process_start_date_text = "11.11.2026".into();
    assert!(c.save_case(), "{}", c.message);
    c.current_case.as_ref().unwrap().id
}

fn add_party(c: &mut Controller, first: &str, last: &str) -> Uuid {
    c.reset_party_form();
    c.party_form.first_name = first.into();
    c.party_form.last_name = last.into();
    c.party_form.tc_kimlik_no = "10000000008".into();
    assert!(c.add_party(), "{}", c.message);
    c.parties.iter().find(|p| p.first_name == first).unwrap().id
}

fn fill_report(c: &mut Controller) {
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Küçükçekmece".into();
}

#[test]
fn a_new_party_that_was_typed_but_not_added_counts_as_unsaved() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    with_case(&mut c);
    assert!(!c.has_unsaved_work());
    c.set_party_role_index(3);
    assert!(!c.has_unsaved_work(), "yalnız rol seçmek uyarı çıkarmamalı");
    c.party_form.phone = "0532".into();
    assert!(c.party_form_dirty());
    assert!(c.has_unsaved_work());
    c.party_form.phone = "   ".into();
    assert!(!c.has_unsaved_work());
}

#[test]
fn every_typed_field_of_the_editor_counts_as_unsaved() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    for saved in [false, true] {
        if saved {
            with_case(&mut c);
        } else {
            c.new_case();
        }
        let edits: [(&str, fn(&mut Controller)); 12] = [
            ("kurum", |c| c.case_form.agency_name.push('x')),
            ("kovuşturma no", |c| c.case_form.prosecution_no.push('1')),
            ("görevlendirme tarihi", |c| c.case_form.assignment_date_text = "01.10.2026".into()),
            ("teslim tarihi", |c| c.case_form.documents_received_date_text = "02.10.2026".into()),
            ("başlangıç tarihi", |c| c.case_form.process_start_date_text = "03.10.2026".into()),
            ("ek süre günü", |c| c.set_petition_days_text("7")),
            ("ek süre tarihi", |c| c.set_petition_date_text("04.10.2026")),
            ("ek süre gerekçesi", |c| c.set_petition_reason("Gerekçe")),
            ("rapor metni", |c| c.report_form.narrative.push_str(" ek")),
            ("rapor sonucu", |c| c.case_form.report_result = "Özel sonuç".into()),
            ("rapor tarihi", |c| c.case_form.report_date_text = "05.10.2026".into()),
            ("rapor yeri", |c| c.case_form.report_place = "Ankara".into()),
        ];
        for (name, edit) in edits {
            let (case_form, report_form) = (c.case_form.clone(), c.report_form.clone());
            edit(&mut c);
            assert!(c.has_unsaved_work(), "saved={saved}: {name}");
            c.case_form = case_form;
            c.report_form = report_form;
            assert!(!c.has_unsaved_work(), "saved={saved}: {name} geri alındı");
        }
    }
}

#[test]
fn saving_unsaved_work_stores_the_party_form_and_the_case() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    let case_id = with_case(&mut c);
    c.case_form.offense_summary = "Yeni suç".into();
    c.party_form.first_name = "Deniz".into();
    c.party_form.last_name = "Yılmaz".into();
    c.party_form.tc_kimlik_no = "10000000008".into();
    c.report_form.narrative = "Yazılmış rapor".into();
    assert!(c.save_unsaved_work(), "{}", c.message);
    assert!(!c.has_unsaved_work());

    let mut reopened = workspace.start();
    assert!(reopened.open_case(case_id));
    assert_eq!(reopened.case_form.offense_summary, "Yeni suç");
    assert_eq!(reopened.report_form.narrative, "Yazılmış rapor");
    assert_eq!(reopened.parties.len(), 1);
    assert!(!reopened.has_unsaved_work());
}

#[test]
fn incomplete_work_is_not_saved_and_stays_on_screen() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    with_case(&mut c);
    c.party_form.first_name = "Yalnız ad".into();
    assert!(!c.save_unsaved_work());
    assert_eq!(c.party_form.first_name, "Yalnız ad");
    assert!(c.has_unsaved_work());
    assert!(!c.message.is_empty());
}

#[test]
fn profile_changes_count_as_unsaved_only_on_the_profile_screen() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    c.edit_profile();
    assert!(!c.has_unsaved_work());
    c.profile_form.phone = "05321234567".into();
    assert!(c.has_unsaved_work());
    assert!(c.save_unsaved_work(), "{}", c.message);
    assert!(!c.has_unsaved_work());
    assert_eq!(workspace.start().profile.unwrap().phone, "05321234567");
}

#[test]
fn saving_the_case_keeps_the_party_form_and_says_it_was_not_added() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    with_case(&mut c);
    c.party_form.first_name = "Ece".into();
    assert!(c.save_case());
    assert_eq!(c.party_form.first_name, "Ece");
    assert!(c.message.contains("henüz eklenmedi"), "{}", c.message);
}

#[test]
fn deleting_another_party_keeps_the_form_being_typed() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    with_case(&mut c);
    let first = add_party(&mut c, "Ali", "Kaya");
    let second = add_party(&mut c, "Ece", "Demir");
    c.party_form.first_name = "Yazılıyor".into();
    c.party_form.attorney_client_id = Some(first);
    c.request_delete_party(first);
    assert!(c.confirm_delete_party());
    assert_eq!(c.party_form.first_name, "Yazılıyor");
    assert_eq!(c.party_form.attorney_client_id, None);

    // Düzenlenen kişinin kendisi silinirse form da kapanır.
    c.edit_party(second);
    c.request_delete_party(second);
    assert!(c.confirm_delete_party());
    assert!(c.editing_party.is_none());
    assert!(!c.party_form_dirty());
}

#[test]
fn removing_an_extension_does_not_mark_other_edits_as_saved() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    with_case(&mut c);
    c.set_petition_reason("Gerekçe");
    assert!(c.generate_extension_petition(), "{}", c.message);
    assert!(!c.has_unsaved_work());
    c.case_form.offense_summary = "Kaydedilmedi".into();
    assert!(c.remove_recorded_extension());
    assert_eq!(c.case_form.offense_summary, "Kaydedilmedi");
    assert!(c.has_unsaved_work());
}

#[cfg(windows)]
#[test]
fn a_report_open_in_word_is_reported_and_kept() {
    use std::os::windows::fs::OpenOptionsExt;
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    with_case(&mut c);
    add_party(&mut c, "Ali", "Kaya");
    fill_report(&mut c);
    assert!(c.generate_report(), "{}", c.message);
    let path = PathBuf::from(c.report.as_ref().unwrap().docx_path.clone().unwrap());
    let before = fs::read(&path).unwrap();

    let word = fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
    c.report_form.narrative = "Değişen rapor".into();
    c.confirm_overwrite = true;
    assert!(!c.generate_report());
    drop(word);
    let text = c.last_document_result.clone().unwrap();
    assert!(text.contains("yeniden deneyin"), "{text}");
    assert!(!text.contains("DOCX hazır"), "{text}");
    assert_eq!(fs::read(&path).unwrap(), before);
    let leftovers = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().starts_with('.'))
        .count();
    assert_eq!(leftovers, 0);

    c.confirm_overwrite = true;
    assert!(c.generate_report(), "{}", c.message);
    assert_ne!(fs::read(&path).unwrap(), before);
}

#[test]
fn a_report_edited_between_the_question_and_the_answer_is_not_overwritten() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    with_case(&mut c);
    add_party(&mut c, "Ali", "Kaya");
    fill_report(&mut c);
    assert!(c.generate_report(), "{}", c.message);
    let path = PathBuf::from(c.report.as_ref().unwrap().docx_path.clone().unwrap());
    assert!(!c.generate_report());
    assert!(c.take_overwrite_prompt().is_some());
    fs::write(&path, "Word'de elle düzeltildi").unwrap();
    c.confirm_overwrite = true;
    assert!(!c.generate_report());
    assert_eq!(fs::read_to_string(&path).unwrap(), "Word'de elle düzeltildi");
    assert!(c.last_document_result.as_deref().unwrap().contains("onaydan sonra değişti"));
}

#[test]
fn an_unreadable_database_is_not_shown_as_a_first_run() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    with_case(&mut c);
    c.manual_backup();
    let backup = fs::read_dir(c.store.backup_directory())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.file_name().unwrap().to_string_lossy().contains("manual"))
        .unwrap();
    drop(c);
    let healthy = fs::read(workspace.database()).unwrap();
    let broken = b"bu bir veritabani degil, bozulmus icerik".repeat(200);
    fs::write(workspace.database(), &broken).unwrap();

    let mut c = workspace.start();
    assert!(c.data_error.is_some());
    assert!(c.is_data_error_visible());
    assert!(!c.is_first_run && !c.is_profile_visible() && !c.is_dashboard_visible());
    c.new_case();
    c.edit_profile();
    c.cancel_case();
    assert!(c.is_data_error_visible(), "hiçbir düğme boş kayıt ekranına götürmemeli");
    assert!(!c.retry_data());
    assert_eq!(fs::read(workspace.database()).unwrap(), broken, "bozuk dosyaya dokunulmaz");

    // Sorun geçiciyse yeniden denemek yeterlidir.
    fs::write(workspace.database(), &healthy).unwrap();
    assert!(c.retry_data(), "{:?}", c.data_error);
    assert!(c.is_dashboard_visible());
    assert_eq!(c.dashboard().rows.len(), 1);

    // Kalıcıysa aynı ekrandan yedek geri yüklenir.
    fs::write(workspace.database(), &broken).unwrap();
    let mut c = workspace.start();
    c.open_backups();
    assert!(c.is_backup_visible);
    c.choose_backup_file(&backup.to_string_lossy());
    assert!(c.prepare_restore_backup().is_some());
    assert!(c.confirm_restore_backup(), "{}", c.message);
    assert!(c.data_error.is_none());
    c.cancel_case();
    assert!(c.is_dashboard_visible());
    assert_eq!(c.dashboard().rows.len(), 1);
}

#[test]
fn a_missing_database_is_never_replaced_by_an_empty_one() {
    let workspace = Workspace::new();
    let mut c = with_profile(&workspace);
    with_case(&mut c);
    drop(c);
    let moved = workspace.dir.path().join("tasindi.db");
    fs::rename(workspace.database(), &moved).unwrap();
    let mut c = workspace.start();
    assert!(c.is_data_error_visible());
    assert!(!workspace.database().exists());
    fs::rename(&moved, workspace.database()).unwrap();
    assert!(c.retry_data());
    assert_eq!(c.dashboard().rows.len(), 1);
}

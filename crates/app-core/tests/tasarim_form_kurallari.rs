use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{Datelike, Local};
use uzlastirma_app_core::*;
use uzlastirma_domain::*;
use uzlastirma_persistence::{CaseDeletionMode, Store};

fn templates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}

fn new_controller() -> (tempfile::TempDir, Arc<Store>, Controller) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Arc::new(Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap());
    let controller = Controller::new(store.clone(), templates_dir());
    (dir, store, controller)
}

fn save_profile(c: &mut Controller) {
    c.profile_form.full_name = "Deneme Uzlaştırmacı".into();
    c.profile_form.tc_kimlik_no = "10000000146".into();
    c.profile_form.registry_no = "34567".into();
    c.profile_form.phone = "0532 111 22 33".into();
    c.profile_form.email = "deneme@ornek.com".into();
    c.profile_form.bank_name = "Örnek Bank".into();
    c.profile_form.iban = "TR33 0006 1005 1978 6457 8413 26".into();
    c.profile_form.address = "Örnek adres".into();
    assert!(c.save_profile(), "{}", c.message);
}

fn today_text() -> String {
    let today = Local::now().date_naive();
    format!("{:02}.{:02}.{:04}", today.day(), today.month(), today.year())
}

fn fill_case(c: &mut Controller) {
    c.new_case();
    c.case_form.agency_name = "Küçükçekmece".into();
    c.case_form.conciliation_no = "2026/501".into();
    c.case_form.process_type_index = 0;
    c.case_form.set_active_process_no("2026/501");
    c.case_form.offense_summary = "Basit yaralama".into();
    c.case_form.process_start_date_text = today_text();
}

fn add_party(c: &mut Controller) {
    c.reset_party_form();
    c.set_party_role_index(PartyRoleCode::Supheli as usize);
    c.party_form.first_name = "Ali".into();
    c.party_form.last_name = "Deneme".into();
    c.party_form.tc_kimlik_no = "10000000008".into();
    c.party_form.phone = "0532 000 00 00".into();
    c.party_form.birth_date_text = "01.01.1990".into();
    assert!(c.add_party(), "{}", c.message);
}

fn closed_case() -> (tempfile::TempDir, Arc<Store>, Controller, uuid::Uuid) {
    let (dir, store, mut c) = new_controller();
    save_profile(&mut c);
    fill_case(&mut c);
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c);
    c.case_form.report_result = "UZLAŞMA SAĞLANAMAMIŞTIR.".into();
    c.case_form.report_date_text = today_text();
    c.case_form.report_place = "Küçükçekmece".into();
    c.report_form.narrative = "Taraflarla görüşme yapıldı.".into();
    assert!(c.close_case(), "{}", c.message);
    assert!(c.is_case_closed());
    let id = c.current_case.as_ref().unwrap().id;
    (dir, store, c, id)
}

#[test]
fn kapali_dosyada_duzenleme_ve_uretim_controllerda_reddedilir() {
    let (_dir, store, mut c, case_id) = closed_case();
    let before = store
        .list_cases()
        .unwrap()
        .into_iter()
        .find(|file| file.id == case_id)
        .unwrap();
    let before_parties = store.list_parties(case_id).unwrap();
    let before_documents = store.list_documents(case_id).unwrap();
    assert_eq!(before.status, CaseStatus::Closed);
    assert_eq!(c.additional_document_disabled_reason(), Some(CASE_CLOSED_REASON));
    assert!(!c.can_generate_additional_document());

    // Alanları değiştirip kaydetmek veritabanına yazmaz.
    c.case_form.offense_summary = "Değiştirildi".into();
    c.case_form.conciliation_no = "2026/999".into();
    c.case_form.process_start_date_text = "01.01.2020".into();
    assert!(!c.save_case());
    assert_eq!(c.message, CASE_CLOSED_REASON);
    let stored = store
        .list_cases()
        .unwrap()
        .into_iter()
        .find(|file| file.id == case_id)
        .unwrap();
    assert_eq!(stored.offense_summary, before.offense_summary);
    assert_eq!(stored.conciliation_no, before.conciliation_no);
    assert_eq!(stored.process_start_date, before.process_start_date);

    // Canlı düzenleme da kapalı dosyada değeri değiştirmez.
    let start_before = c.case_form.process_start_date_text.clone();
    let outcome = c.live_edit(LiveField::CaseProcessStartDate, "01.01.2020");
    assert_eq!(outcome.value, start_before);
    assert_eq!(c.case_form.process_start_date_text, start_before);
    let phone_before = c.party_form.phone.clone();
    let outcome = c.live_edit(LiveField::PartyPhone, "0533 000 00 00");
    assert_eq!(outcome.value, phone_before);
    assert_eq!(c.party_form.phone, phone_before);

    // Taraf ekleme, silme ve ek süre kaldırma reddedilir.
    c.party_form.first_name = "Yeni".into();
    c.party_form.last_name = "Kişi".into();
    c.party_form.tc_kimlik_no = "10000000008".into();
    c.party_form.phone = "0532 000 00 00".into();
    assert!(!c.add_party());
    assert_eq!(c.message, CASE_CLOSED_REASON);
    assert_eq!(store.list_parties(case_id).unwrap().len(), before_parties.len());

    let party_id = before_parties[0].id;
    c.request_delete_party(party_id);
    assert!(!c.confirm_delete_party());
    assert_eq!(c.message, CASE_CLOSED_REASON);
    assert_eq!(store.list_parties(case_id).unwrap().len(), before_parties.len());
    c.cancel_delete_party();

    c.petition_type_index = 0;
    assert!(!c.remove_recorded_extension());
    assert_eq!(c.message, CASE_CLOSED_REASON);

    // Belge üretme reddedilir; yeni belge kaydı oluşmaz.
    assert!(!c.generate_offers());
    assert!(!c.generate_report());
    assert!(!c.generate_additional_document());
    assert_eq!(store.list_documents(case_id).unwrap().len(), before_documents.len());

    // Yeniden açılınca düzenleme ve kaydetme yeniden çalışır.
    assert!(c.reopen_case());
    assert!(!c.is_case_closed());
    c.case_form.offense_summary = "Yeniden açıldı".into();
    assert!(c.save_case(), "{}", c.message);
    let stored = store
        .list_cases()
        .unwrap()
        .into_iter()
        .find(|file| file.id == case_id)
        .unwrap();
    assert_eq!(stored.offense_summary, "Yeniden açıldı");
}

/// Kapalı dosya, yeniden açmak gerekmeden silinebilir (ekranda ayrıca onay sorulur).
#[test]
fn kapali_dosya_yeniden_acilmadan_silinebilir() {
    let (_dir, store, mut c, case_id) = closed_case();
    assert!(c.delete_current_case(CaseDeletionMode::ApplicationOnly), "{}", c.message);
    assert!(store.list_cases().unwrap().iter().all(|file| file.id != case_id));
}

#[test]
fn rapor_metni_dosyayi_kaydet_ile_kaydedilir() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    fill_case(&mut c);
    assert!(c.save_case(), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    let narrative = "Taraflar iki oturumda görüştü; uzlaşma sağlanamadı.";
    c.report_form.narrative = narrative.into();
    c.case_form.report_result = "UZLAŞMA SAĞLANAMAMIŞTIR.".into();
    c.case_form.report_date_text = today_text();
    c.case_form.report_place = "Küçükçekmece".into();
    assert!(c.save_case(), "{}", c.message);
    let draft = store.load_report(case_id).unwrap().expect("rapor taslağı yazılmalı");
    assert_eq!(draft.report.narrative, narrative);
    assert_eq!(draft.report.result, "UZLAŞMA SAĞLANAMAMIŞTIR.");
    assert_eq!(draft.report.report_place, "Küçükçekmece");
    assert_eq!(draft.report.report_date, Some(Local::now().date_naive()));
    assert!(!c.has_unsaved_changes());
}

#[test]
fn profil_yuklenirken_telefon_ve_iban_bicimlenir_diskteki_deger_degismez() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Arc::new(Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap());
    let stored_profile = MediatorProfile {
        full_name: "Deneme Uzlaştırmacı".into(),
        tc_kimlik_no: "10000000146".into(),
        registry_no: "34567".into(),
        phone: "05320000000".into(),
        email: "deneme@ornek.com".into(),
        bank_name: "Örnek Bank".into(),
        iban: "TR000000000000000000000000".into(),
        address: "Örnek adres".into(),
        ..MediatorProfile::default()
    };
    store.save_profile(&stored_profile).unwrap();
    let mut c = Controller::new(store.clone(), templates_dir());
    assert_eq!(c.profile_form.phone, "0532 000 00 00");
    assert_eq!(c.profile_form.iban, "TR00 0000 0000 0000 0000 0000 00");
    assert!(!c.profile_form_dirty());
    let disk = store.load_profile().unwrap().unwrap();
    assert_eq!(disk.phone, "05320000000");
    assert_eq!(disk.iban, "TR000000000000000000000000");

    c.edit_profile();
    assert_eq!(c.profile_form.phone, "0532 000 00 00");
    assert_eq!(c.profile_form.iban, "TR00 0000 0000 0000 0000 0000 00");
    assert!(!c.profile_form_dirty());
    assert!(!c.has_unsaved_work());
    let disk = store.load_profile().unwrap().unwrap();
    assert_eq!(disk.phone, "05320000000");
    assert_eq!(disk.iban, "TR000000000000000000000000");
}

#[test]
fn ilk_hatali_alan_ve_tum_isaretler_duzeltilince_kalkar() {
    let (_dir, _store, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    assert!(!c.save_case());
    let target = c.first_invalid_target().expect("ilk hatalı alan olmalı");
    assert_eq!((target.field, target.tab), ("AgencyName", 0));
    assert_eq!(c.selected_tab, 0);
    for (field, message) in [
        ("AgencyName", "Adli kurum seçin."),
        ("ConciliationNo", "Uzlaştırma numarasını girin."),
        ("ActiveProcessNo", "Soruşturma numarasını girin."),
        ("OffenseSummary", "Suç / suçlar alanını doldurun."),
    ] {
        assert_eq!(c.error(field), message);
    }
    assert!(c.errors.len() >= 4);

    // İlk alan düzeltilince işareti kalkar, sıradaki alan ilk hedef olur; diğerleri işaretli kalır.
    c.case_form.agency_name = "Küçükçekmece".into();
    assert!(!c.save_case());
    assert_eq!(c.error("AgencyName"), "");
    assert!(!c.error("ConciliationNo").is_empty());
    assert!(!c.error("ActiveProcessNo").is_empty());
    assert!(!c.error("OffenseSummary").is_empty());
    assert_eq!(c.first_invalid_target().unwrap().field, "ConciliationNo");

    c.case_form.conciliation_no = "2026/501".into();
    c.case_form.set_active_process_no("2026/501");
    c.case_form.offense_summary = "Basit yaralama".into();
    c.case_form.process_start_date_text = today_text();
    assert!(c.save_case(), "{}", c.message);
    assert!(c.first_invalid_target().is_none());
    assert!(c.errors.is_empty());
}

#[test]
fn ek_sure_hatasi_ekrandaki_alanlari_isaretler_ve_duzeltince_kalkar() {
    let (_dir, _store, mut c) = new_controller();
    save_profile(&mut c);
    fill_case(&mut c);
    c.case_form.extension1_enabled = true;
    c.case_form.extension1_days_text = "21".into();
    c.case_form.extension1_date_text = today_text();
    assert!(!c.save_case());
    assert_eq!(c.selected_tab, 3);
    assert_eq!(c.first_invalid_target().unwrap().field, "Extension1DaysText");
    assert_eq!(c.error("PetitionDaysText"), "Ek süre 1-20 gün arasında olmalıdır.");
    assert_eq!(c.error("Extension1DaysText"), "Ek süre 1-20 gün arasında olmalıdır.");
    let outcome = c.live_edit(LiveField::PetitionDays, "20");
    assert_eq!(outcome.value, "20");
    assert!(outcome.error.is_empty());
    assert_eq!(c.error("PetitionDaysText"), "");
    assert_eq!(c.error("Extension1DaysText"), "");
    assert!(c.first_invalid_target().is_none());
}

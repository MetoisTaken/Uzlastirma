use std::path::{Path, PathBuf};
use std::sync::Arc;

use tempfile::TempDir;

use uzlastirma_app_core::*;
use uzlastirma_domain::*;
use uzlastirma_persistence::{CaseDeletionMode, Store};

fn templates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}

fn new_controller() -> (TempDir, Controller) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Arc::new(Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap());
    let controller = Controller::new(store, templates_dir());
    (dir, controller)
}

fn save_profile(controller: &mut Controller) {
    controller.profile_form.full_name = "Ayşe Uzlaştırmacı".into();
    controller.profile_form.tc_kimlik_no = "01234567890".into();
    controller.profile_form.registry_no = "12345".into();
    controller.profile_form.phone = "05321234567".into();
    controller.profile_form.address = "Örnek adres".into();
    controller.profile_form.iban = "TR000000000000000000000000".into();
    controller.profile_form.bank_name = "Örnek Bank".into();
    assert!(controller.save_profile(), "message={}", controller.message);
}

fn fill_case(controller: &mut Controller) {
    controller.case_form.agency_name = "Küçükçekmece".into();
    controller.case_form.conciliation_no = "2026/001".into();
    controller.case_form.process_type_index = 0;
    controller.case_form.investigation_no = "2026/100".into();
    controller.case_form.offense_summary = "Örnek açık dosya".into();
    controller.case_form.assignment_date_text = "01.11.2026".into();
    controller.case_form.documents_received_date_text = "05.11.2026".into();
    controller.case_form.process_start_date_text = "11.11.2026".into();
}

fn add_party(controller: &mut Controller, role_index: usize, first: &str, last: &str, tckn: &str) {
    controller.reset_party_form();
    controller.party_form.role_index = role_index;
    controller.party_form.first_name = first.into();
    controller.party_form.last_name = last.into();
    controller.party_form.tc_kimlik_no = tckn.into();
    controller.party_form.address = "Örnek Mahalle, İstanbul".into();
    assert!(controller.add_party(), "message={} errors={:?}", controller.message, controller.errors);
}

#[test]
fn profile_is_required_then_dashboard_flow_works() {
    let (_dir, mut c) = new_controller();
    assert!(c.is_first_run);
    assert!(c.is_profile_visible());
    // Empty profile is rejected with inline field error and all-fields notification.
    assert!(!c.save_profile());
    assert!(c.error("FullName").contains("Ad ve soyad girin"));
    assert!(c.message.contains("işaretli alanları kontrol edin"));
    save_profile(&mut c);
    assert!(!c.is_first_run);
    assert!(c.is_dashboard_visible());
    assert_eq!(
        c.message,
        "Uzlaştırmacı bilgileri kaydedildi. Kontrol basamağı uyuşmuyor, yine de kaydedilebilir."
    );
    assert_eq!(c.message_kind, MessageKind::Warning);

    c.new_case();
    fill_case(&mut c);
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
    assert_eq!(c.message, "Dosya kaydedildi.");
    let id = c.current_case.as_ref().unwrap().id;
    c.cancel_case();
    assert!(c.is_dashboard_visible());
    let dash = c.dashboard();
    assert_eq!(dash.rows.len(), 1);
    assert!(dash.rows[0].is_open);
    assert!(dash.rows[0].remaining_days_text.contains("gün"));
    c.set_search_text("zzzz");
    assert!(c.dashboard().rows.is_empty());
    c.set_search_text("örnek");
    assert_eq!(c.dashboard().rows.len(), 1);
    c.set_search_text("");
    assert!(c.open_case(id));
    assert!(c.is_case_editor_visible);
    assert_eq!(c.case_form.conciliation_no, "2026/001");
}

#[test]
fn validation_blocks_missing_required_case_fields() {
    let (_dir, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    c.case_form.process_start_date_text = "11.11.2026".into();
    assert!(!c.save_case());
    assert!(!c.error("AgencyName").is_empty());
    assert!(!c.error("ConciliationNo").is_empty());
    assert!(!c.error("ActiveProcessNo").is_empty());
    assert!(!c.error("OffenseSummary").is_empty());
    assert_eq!(c.selected_tab, 0);
    assert!(c.dashboard().rows.is_empty());
}

#[test]
fn party_guardian_pair_offer_recipients_and_documents() {
    let (_dir, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_case(&mut c);
    assert!(c.save_case());
    // Child (Adli Süreçteki Çocuk = 3) with embedded guardian fields.
    c.reset_party_form();
    c.set_party_role_index(PartyRoleCode::AdliSurectekiCocuk as usize);
    c.party_form.first_name = "Deniz".into();
    c.party_form.last_name = "Yılmaz".into();
    c.party_form.tc_kimlik_no = "01234567890".into();
    c.party_form.guardian_first_name = "Veli".into();
    c.party_form.guardian_last_name = "Yılmaz".into();
    c.party_form.guardian_tc_kimlik_no = "01234567891".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    assert_eq!(c.parties.len(), 2);
    assert!(c.parties.iter().any(|p| p.role_display_name == "Adli Süreçteki Çocuk"));
    assert!(c.parties.iter().any(|p| p.role_display_name == "Adli Süreçteki Çocuğun Kanuni Temsilcisi"));

    // Offer generation: only the representative (guardian) is a recipient.
    assert!(c.generate_offers(), "message={}", c.message);
    assert!(c.message.contains("1 teklif Word belgesi"), "message={}", c.message);
    let offers = c.offers.clone();
    assert_eq!(offers.len(), 1);
    let offer_doc = PathBuf::from(offers[0].docx_path.as_ref().unwrap());
    assert!(offer_doc.is_file());
    assert!(offer_doc.starts_with(c.store.documents_root()));
    let docs = c.store.list_documents(c.current_case.as_ref().unwrap().id).unwrap();
    assert!(docs.iter().any(|d| d.kind == "Teklif"));
    assert!(docs.iter().all(|d| d.docx_sha256.len() == 64));
    let offer_row = c.offer_documents.iter().find(|d| d.record.kind == "Teklif").unwrap();
    assert!(offer_row.display_name.starts_with("Teklif formu"), "{}", offer_row.display_name);
    assert!(offer_row.display_name.contains("Veli Yılmaz"), "{}", offer_row.display_name);
    assert!(offer_row.file_name.starts_with("Teklif-Formu-"));
    // Offers are visible in history; filename contains the offer label.
    let text = std::fs::read_to_string(offer_doc.with_extension("")).unwrap_or_default();
    let _ = text;
}

#[test]
fn report_petition_and_supplementary_documents_are_generated() {
    let (_dir, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_case(&mut c);
    assert!(c.save_case());
    add_party(&mut c, PartyRoleCode::Musteki as usize, "Deniz", "Yılmaz", "01234567890");
    add_party(&mut c, PartyRoleCode::Supheli as usize, "Ece", "Kaya", "01234567891");

    // Report draft + final report
    c.report_form.narrative = "Taraflarla görüşmeler gerçekleştirilmiştir.".into();
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Küçükçekmece".into();
    assert!(c.save_report_draft(), "message={} errors={:?}", c.message, c.errors);
    assert_eq!(c.message, "Rapor taslağı kaydedildi.");
    assert!(c.generate_report(), "message={}", c.message);
    assert!(c.message.contains("Uzlaştırma raporu Word"), "message={}", c.message);
    let docs = c.store.list_documents(c.current_case.as_ref().unwrap().id).unwrap();
    let report_doc = docs.iter().find(|d| d.kind == "Rapor").unwrap();
    assert!(Path::new(&report_doc.docx_path).is_file());
    let report_row = c.report_documents.iter().find(|d| d.record.kind == "Rapor").unwrap();
    assert_eq!(report_row.display_name, "Uzlaştırma Raporu");
    assert_eq!(report_row.file_name, "Uzlastirma_Raporu.docx");

    // First extension petition
    c.additional_type_index = 0;
    c.petition_type_index = 0;
    c.set_petition_days_text("20");
    c.set_petition_date_text("11.12.2026");
    c.set_petition_reason("Ortak görüşme tarihi belirlenemedi");
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(c.message.contains("Birinci ek süre dilekçesi Word"), "message={}", c.message);
    assert!(c.case_form.extension1_enabled);
    // Second extension now allowed
    c.petition_type_index = 1;
    c.set_petition_days_text("10");
    c.set_petition_date_text("21.12.2026");
    c.set_petition_reason("İkinci talep");
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(c.case_form.extension2_enabled);
    // Removing first while second exists is refused.
    c.petition_type_index = 0;
    assert!(!c.remove_recorded_extension());
    assert!(c.message.contains("önce ikinci ek süreyi kaldırın"));
    c.petition_type_index = 1;
    assert!(c.remove_recorded_extension());
    assert_eq!(c.message, "İkinci ek süre kaldırıldı. Mevcut dilekçeler korundu.");

    // Supplementary documents
    c.current_case = Some(c.store.list_cases().unwrap().into_iter().find(|x| x.id == c.current_case.as_ref().unwrap().id).unwrap());
    c.additional_type_index = 1; // Muhtıra mektubu
    c.supplementary_party_id = Some(c.parties[0].id);
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(c.message.contains("Muhtıra mektubu Word"), "message={}", c.message);
    c.additional_type_index = 4; // Tebligat talebi, multi-party
    c.service_selected = c.parties.iter().map(|p| p.id).collect();
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(c.message.contains("Tebligat talebi Word"), "message={}", c.message);
    assert!(!c.additional_documents.is_empty());
    let names: Vec<&str> = c.additional_documents.iter().map(|row| row.display_name.as_str()).collect();
    assert!(names.contains(&"1. Ek Süre Talebi"), "names={names:?}");
    assert!(names.contains(&"2. Ek Süre Talebi"), "names={names:?}");
    assert!(names.contains(&"Muhtıra Mektubu"), "names={names:?}");
    assert!(names.contains(&"Tebligat Talebi"), "names={names:?}");
    assert!(c.additional_documents.iter().any(|row| row.file_name == "1-Ek-Sure-Talep-Dilekcesi.docx"));
    assert!(c.additional_documents.iter().any(|row| row.display_name == "Muhtıra Mektubu" && row.file_name.starts_with("Muhtira-Mektubu-")));
    assert!(c.additional_documents.iter().any(|row| row.display_name == "Tebligat Talebi" && row.file_name.starts_with("Tebligat-Talebi")));
}

#[test]
fn close_reopen_delete_and_backup_restore_flow() {
    let (_dir, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_case(&mut c);
    assert!(c.save_case());
    // Closing without final outcome fields is blocked.
    assert!(!c.close_case());
    assert!(!c.error("ReportResult").is_empty());
    c.report_form.narrative = "Rapor metni".into();
    c.case_form.report_result = "UZLAŞMA SAĞLANAMAMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Küçükçekmece".into();
    assert!(c.close_case(), "message={} errors={:?}", c.message, c.errors);
    assert!(c.is_case_closed());
    assert_eq!(c.message, "Dosya kapatıldı. Düzenlemek için yeniden açın.");
    assert!(c.reopen_case());
    assert!(!c.is_case_closed());

    c.manual_backup();
    assert_eq!(c.message, "Yedek oluşturuldu.");
    let archive = c.backup_items.first().unwrap().full_path.clone();

    // Mutate after backup then restore with two-step confirmation.
    c.case_form.conciliation_no = "2026/777".into();
    assert!(c.save_case());
    c.set_backup_archive_path(&archive);
    assert!(c.prepare_restore_backup().unwrap().file_count > 0);
    assert!(c.message.is_empty());
    assert!(c.confirm_restore_backup(), "message={}", c.message);
    assert!(c.message.contains("Yedek geri yüklendi"));
    let cases = c.store.list_cases().unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].conciliation_no, "2026/001");

    // Permanent deletion paths
    c.cancel_case();
    let id = c.store.list_cases().unwrap()[0].id;
    assert!(c.open_case(id));
    assert!(c.delete_current_case(CaseDeletionMode::ApplicationOnly));
    assert!(c.store.list_cases().unwrap().is_empty());
}

#[test]
fn overwrite_confirmation_blocks_repeated_offers_and_report() {
    let (_dir, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_case(&mut c);
    assert!(c.save_case());
    add_party(&mut c, PartyRoleCode::Musteki as usize, "Deniz", "Yılmaz", "01234567890");
    add_party(&mut c, PartyRoleCode::Supheli as usize, "Ece", "Kaya", "01234567891");

    // Offers: the first run writes the file, the second must ask before overwriting.
    assert!(c.generate_offers(), "message={}", c.message);
    assert!(c.overwrite_prompt.is_none());
    assert!(c.take_overwrite_prompt().is_none());
    let offer_doc = PathBuf::from(c.offers[0].docx_path.as_ref().unwrap());
    let offer_bytes = std::fs::read(&offer_doc).unwrap();

    assert!(!c.generate_offers(), "second offer run must wait for confirmation");
    let prompt = c.take_overwrite_prompt().expect("offer overwrite prompt expected");
    assert!(prompt.contains("Belge zaten var"), "prompt={prompt}");
    assert!(prompt.contains("Teklif-Formu-Deniz-Yılmaz.docx"), "prompt={prompt}");
    assert!(c.message.is_empty(), "message={}", c.message);
    assert_eq!(std::fs::read(&offer_doc).unwrap(), offer_bytes, "existing offer must be preserved");
    assert!(!c.confirm_overwrite, "confirmation flag must be consumed");

    // Explicit confirmation rewrites the same target and resets the flag again.
    c.confirm_overwrite = true;
    assert!(c.generate_offers(), "message={}", c.message);
    assert!(c.overwrite_prompt.is_none());
    assert!(!c.confirm_overwrite);
    assert_eq!(
        PathBuf::from(c.offers[0].docx_path.as_ref().unwrap()),
        offer_doc
    );
    assert!(offer_doc.is_file());
    // Without a fresh confirmation the next attempt is blocked again.
    assert!(!c.generate_offers());
    assert!(c.take_overwrite_prompt().is_some());
    assert!(offer_doc.is_file());

    // Report: same confirmation flow.
    c.report_form.narrative = "Taraflarla görüşmeler gerçekleştirilmiştir.".into();
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Küçükçekmece".into();
    assert!(c.generate_report(), "message={} errors={:?}", c.message, c.errors);
    let report_doc = c
        .documents
        .iter()
        .find(|d| d.kind == "Rapor")
        .map(|d| PathBuf::from(&d.docx_path))
        .expect("report document record");
    assert!(report_doc.is_file());
    let report_bytes = std::fs::read(&report_doc).unwrap();

    assert!(!c.generate_report(), "second report run must wait for confirmation");
    let prompt = c.take_overwrite_prompt().expect("report overwrite prompt expected");
    assert!(prompt.contains("Belge zaten var"), "prompt={prompt}");
    assert!(prompt.contains("Uzlastirma_Raporu.docx"), "prompt={prompt}");
    assert!(c.message.is_empty(), "message={}", c.message);
    assert_eq!(std::fs::read(&report_doc).unwrap(), report_bytes, "existing report must be preserved");

    c.confirm_overwrite = true;
    assert!(c.generate_report(), "message={} errors={:?}", c.message, c.errors);
    assert!(c.overwrite_prompt.is_none());
    assert!(!c.confirm_overwrite);
    let report_doc_after = c
        .documents
        .iter()
        .find(|d| d.kind == "Rapor")
        .map(|d| PathBuf::from(&d.docx_path))
        .expect("report document record");
    assert_eq!(report_doc_after, report_doc);
    assert!(report_doc.is_file());
}

#[test]
fn overwrite_confirmation_blocks_repeated_petition_and_supplementary() {
    let (_dir, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_case(&mut c);
    assert!(c.save_case());
    add_party(&mut c, PartyRoleCode::Musteki as usize, "Deniz", "Yılmaz", "01234567890");
    add_party(&mut c, PartyRoleCode::Supheli as usize, "Ece", "Kaya", "01234567891");

    // First extension petition.
    c.additional_type_index = 0;
    c.petition_type_index = 0;
    c.set_petition_days_text("20");
    c.set_petition_date_text("11.12.2026");
    c.set_petition_reason("Ortak görüşme tarihi belirlenemedi");
    assert!(c.generate_additional_document(), "message={}", c.message);
    let petition = c
        .documents
        .iter()
        .find(|d| d.kind == ExtensionPetition::FIRST_KIND)
        .map(|d| PathBuf::from(&d.docx_path))
        .expect("petition document record");
    assert!(petition.is_file());
    let petition_bytes = std::fs::read(&petition).unwrap();

    assert!(!c.generate_additional_document(), "second petition run must wait for confirmation");
    let prompt = c.take_overwrite_prompt().expect("petition overwrite prompt expected");
    assert!(prompt.contains("Belge zaten var"), "prompt={prompt}");
    assert!(prompt.contains("1-Ek-Sure-Talep-Dilekcesi.docx"), "prompt={prompt}");
    assert!(c.message.is_empty(), "message={}", c.message);
    assert_eq!(std::fs::read(&petition).unwrap(), petition_bytes, "existing petition must be preserved");

    c.confirm_overwrite = true;
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(c.overwrite_prompt.is_none());
    assert!(!c.confirm_overwrite);
    assert!(petition.is_file());
    assert!(c.message.contains("Birinci ek süre dilekçesi Word"), "message={}", c.message);

    // The second extension has no existing file yet, so it needs no confirmation.
    c.petition_type_index = 1;
    c.set_petition_days_text("10");
    c.set_petition_date_text("21.12.2026");
    c.set_petition_reason("İkinci talep");
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(c.message.contains("İkinci ek süre dilekçesi Word"), "message={}", c.message);

    // Supplementary: Muhtıra mektubu for the first party.
    c.additional_type_index = 1;
    c.supplementary_party_id = Some(c.parties[0].id);
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(c.message.contains("Muhtıra mektubu Word"), "message={}", c.message);
    let notice = c
        .documents
        .iter()
        .find(|d| d.kind == "MuhtiraMektup" && d.recipient_party_id == Some(c.parties[0].id))
        .map(|d| PathBuf::from(&d.docx_path))
        .expect("notice document record");
    assert!(notice.is_file());
    let notice_bytes = std::fs::read(&notice).unwrap();

    assert!(!c.generate_additional_document(), "second notice run must wait for confirmation");
    let prompt = c.take_overwrite_prompt().expect("notice overwrite prompt expected");
    assert!(prompt.contains("Belge zaten var"), "prompt={prompt}");
    assert!(prompt.contains("Muhtira-Mektubu-Deniz-Yılmaz.docx"), "prompt={prompt}");
    assert!(c.message.is_empty(), "message={}", c.message);
    assert_eq!(std::fs::read(&notice).unwrap(), notice_bytes, "existing notice must be preserved");

    c.confirm_overwrite = true;
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(c.overwrite_prompt.is_none());
    assert!(!c.confirm_overwrite);
    let notice_after = c
        .documents
        .iter()
        .find(|d| d.kind == "MuhtiraMektup" && d.recipient_party_id == Some(c.parties[0].id))
        .map(|d| PathBuf::from(&d.docx_path))
        .expect("notice document record");
    assert_eq!(notice_after, notice);
    assert!(notice.is_file());
    // Document result details are available for the detailed result dialog.
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("Muhtıra mektubu Word"));
    assert!(c.document_result_folder.as_deref().map(|f| Path::new(f).is_dir()).unwrap_or(false));
}

#[test]
fn backup_path_keeps_outputs_on_application_only_delete() {
    let (_dir, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_case(&mut c);
    assert!(c.save_case());
    let id = c.current_case.as_ref().unwrap().id;
    let folder = c.store.case_folder(id, Some("2026/001")).unwrap();
    std::fs::write(folder.join("x.txt"), b"x").unwrap();
    assert!(c.delete_current_case(CaseDeletionMode::ApplicationOnly));
    assert!(folder.exists());
    assert!(c.store.list_cases().unwrap().is_empty());
}

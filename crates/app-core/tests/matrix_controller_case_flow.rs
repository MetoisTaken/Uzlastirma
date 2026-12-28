use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::NaiveDate;
use tempfile::TempDir;
use uuid::Uuid;

use uzlastirma_app_core::*;
use uzlastirma_domain::*;
use uzlastirma_persistence::{CaseDeletionMode, Store};

fn templates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}

fn new_controller() -> (TempDir, Arc<Store>, Controller) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Arc::new(Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap());
    let controller = Controller::new(store.clone(), templates_dir());
    (dir, store, controller)
}

fn save_profile(c: &mut Controller) {
    c.profile_form.full_name = "Ayşe Uzlaştırmacı".into();
    c.profile_form.tc_kimlik_no = "01234567890".into();
    c.profile_form.registry_no = "12345".into();
    c.profile_form.phone = "05321234567".into();
    c.profile_form.address = "Örnek adres".into();
    c.profile_form.iban = "TR000000000000000000000000".into();
    c.profile_form.bank_name = "Örnek Bank".into();
    assert!(c.save_profile(), "message={} errors={:?}", c.message, c.errors);
}

fn fill_case_form(c: &mut Controller) {
    c.case_form.agency_name = "Küçükçekmece".into();
    c.case_form.conciliation_no = "2026/001".into();
    c.case_form.process_type_index = 0;
    c.case_form.investigation_no = "2026/100".into();
    c.case_form.offense_summary = "Örnek suç".into();
    c.case_form.assignment_date_text = "01.11.2026".into();
    c.case_form.documents_received_date_text = "05.11.2026".into();
    c.case_form.process_start_date_text = "11.11.2026".into();
}

fn add_valid_case(c: &mut Controller) -> Uuid {
    c.new_case();
    fill_case_form(c);
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
    c.current_case.as_ref().unwrap().id
}

fn add_party(c: &mut Controller, role: PartyRoleCode, first: &str, last: &str) -> Uuid {
    c.reset_party_form();
    c.set_party_role_index(role as usize);
    c.party_form.first_name = first.into();
    c.party_form.last_name = last.into();
    c.party_form.tc_kimlik_no = "10000000008".into();
    c.party_form.address = "Adres".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    c.parties.iter().find(|p| p.first_name == first).unwrap().id
}

fn set_report_fields(c: &mut Controller) {
    c.report_form.narrative = "Taraflarla görüşmeler yapılmıştır.".into();
    c.case_form.report_result = "UZLAŞMA SAĞLANAMAMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Küçükçekmece".into();
}

#[test]
fn new_case_requires_profile_and_initializes_defaults() {
    let (_dir, store, mut c) = new_controller();
    c.new_case();
    assert!(c.is_first_run);
    assert!(!c.is_case_editor_visible);
    assert_eq!(c.message, "Önce uzlaştırmacı profilini kaydedin.");
    assert!(c.current_case.is_none());
    assert_eq!(c.selected_tab, 0);
    assert!(store.list_cases().unwrap().is_empty());

    save_profile(&mut c);
    c.case_form.agency_name = "Eski".into();
    c.report_form.narrative = "Eski anlatım".into();
    c.selected_tab = 3;
    c.new_case();
    assert!(c.is_case_editor_visible);
    assert!(!c.is_dashboard_visible());
    assert!(c.current_case.is_none());
    assert!(c.report.is_none());
    assert_eq!(c.selected_tab, 0);
    assert_eq!(c.case_form.process_start_date_text, "", "yasal sürenin başlangıcı kendiliğinden dolmaz");
    assert_eq!(c.case_form.agency_name, "");
    assert_eq!(c.case_form.conciliation_no, "");
    assert_eq!(c.case_form.extension1_days_text, "20");
    assert_eq!(c.case_form.extension2_days_text, "20");
    assert_eq!(c.report_form.type_index, 0);
    assert_eq!(c.report_form.narrative, report_narrative_preset(0));
    assert!(c.parties.is_empty());
    assert!(c.offers.is_empty());
    assert!(c.documents.is_empty());
    assert!(c.case_folder_path.is_empty());
    assert!(c.current_case_folder().is_none());
    assert_eq!(c.message, "");
    assert!(c.errors.is_empty());
    assert!(c.pending_delete_party.is_none());
    assert_eq!(c.additional_type_index, 0);
    assert_eq!(c.petition_type_index, 0);

    // A second new_case resets everything again.
    c.case_form.agency_name = "Dolduruldu".into();
    c.case_form.process_start_date_text = "01.01.2000".into();
    c.case_form.extension1_enabled = true;
    c.new_case();
    assert_eq!(c.case_form.agency_name, "");
    assert_eq!(c.case_form.process_start_date_text, "");
    assert!(!c.case_form.extension1_enabled);
}

#[test]
fn save_case_validates_required_fields_dates_and_trims_values() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    assert!(!c.save_case());
    assert_eq!(
        c.errors.keys().cloned().collect::<std::collections::BTreeSet<_>>(),
        ["AgencyName", "ConciliationNo", "ActiveProcessNo", "OffenseSummary", "ProcessStartDateText"]
            .into_iter()
            .map(String::from)
            .collect()
    );
    assert_eq!(c.error("AgencyName"), "Adli kurum seçin.");
    assert_eq!(c.error("ConciliationNo"), "Uzlaştırma numarasını girin.");
    assert_eq!(c.error("ActiveProcessNo"), "Soruşturma numarasını girin.");
    assert_eq!(c.error("OffenseSummary"), "Suç / suçlar alanını doldurun.");
    assert_eq!(c.selected_tab, 0);
    assert_eq!(c.first_invalid_field, "AgencyName");
    assert_eq!(c.error("ProcessStartDateText"), "Tarih girin (GG.AA.YYYY).");
    assert_eq!(
        c.message,
        "Adli kurum seçin. Düzeltilmesi gereken 5 alan var; işaretli alanları kontrol edin."
    );
    assert!(store.list_cases().unwrap().is_empty());

    // Tek eksik sürecin başlangıcı olsa da dosya kaydedilmez, kapatılmaz ve imleç o alana gider.
    fill_case_form(&mut c);
    c.case_form.process_start_date_text.clear();
    for attempt in [Controller::save_case, Controller::save_report_draft] {
        assert!(!attempt(&mut c));
        assert_eq!(c.first_invalid_field, "ProcessStartDateText");
        assert_eq!(c.selected_tab, 0);
        assert!(store.list_cases().unwrap().is_empty());
    }

    // Invalid optional dates block the save and attach errors to their fields.
    fill_case_form(&mut c);
    for (field, value) in [
        ("AssignmentDateText", "31.02.2026"),
        ("DocumentsReceivedDateText", "abc"),
        ("ProcessStartDateText", "31.02.2026"),
        ("ReportDateText", "31.02.2026"),
    ] {
        c.case_form.assignment_date_text = "01.11.2026".into();
        c.case_form.documents_received_date_text = "05.11.2026".into();
        c.case_form.process_start_date_text = "11.11.2026".into();
        c.case_form.report_date_text = "".into();
        match field {
            "AssignmentDateText" => c.case_form.assignment_date_text = value.into(),
            "DocumentsReceivedDateText" => c.case_form.documents_received_date_text = value.into(),
            "ProcessStartDateText" => c.case_form.process_start_date_text = value.into(),
            "ReportDateText" => c.case_form.report_date_text = value.into(),
            _ => unreachable!(),
        }
        // Avoid the report date being considered valid before checking the intended field.
        assert!(!c.save_case(), "{field} should fail validation");
        assert!(
            !c.error(field).is_empty(),
            "field={field} errors={:?} message={}",
            c.errors,
            c.message
        );
        assert!(c.error(field).contains("Geçerli bir tarih"), "field={field} got {}", c.error(field));
        assert_eq!(c.selected_tab, if field == "ReportDateText" { 4 } else { 0 });
        assert!(store.list_cases().unwrap().is_empty());
    }

    // Valid values with surrounding whitespace are trimmed before persisting.
    c.case_form.agency_name = "  Küçükçekmece  ".into();
    c.case_form.conciliation_no = " 2026/001 ".into();
    c.case_form.investigation_no = " 2026/100 ".into();
    c.case_form.offense_summary = " Örnek suç ".into();
    c.case_form.assignment_date_text = "01.11.2026".into();
    c.case_form.documents_received_date_text = "05.11.2026".into();
    c.case_form.process_start_date_text = "11.11.2026".into();
    c.case_form.report_date_text = "".into();
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
    assert_eq!(c.message, "Dosya kaydedildi.");
    assert!(c.errors.is_empty());
    let cases = store.list_cases().unwrap();
    assert_eq!(cases.len(), 1);
    let stored = &cases[0];
    assert_eq!(stored.agency_name, "Küçükçekmece");
    assert_eq!(stored.conciliation_no, "2026/001");
    assert_eq!(stored.investigation_no, "2026/100");
    assert_eq!(stored.offense_summary, "Örnek suç");
    assert_eq!(stored.assignment_date, Some(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()));
    assert_eq!(stored.documents_received_date, Some(NaiveDate::from_ymd_opt(2026, 11, 5).unwrap()));
    assert_eq!(stored.process_start_date, Some(NaiveDate::from_ymd_opt(2026, 11, 11).unwrap()));
    assert_eq!(stored.process_type, ProcessType::Investigation);
    assert_eq!(stored.status, CaseStatus::Open);
    assert!(stored.closed_at.is_none());
    // Default narrative equals preset and no report metadata was entered: no report draft row.
    assert!(store.load_report(stored.id).unwrap().is_none());
    assert_eq!(c.current_case.as_ref().map(|f| f.id), Some(stored.id));
    assert!(!c.case_folder_path.is_empty());
    assert!(Path::new(&c.case_folder_path).is_dir());
    assert_eq!(
        c.current_case_folder().as_deref().map(PathBuf::from),
        Some(PathBuf::from(&c.case_folder_path))
    );

    // Re-saving preserves the same case id and updates the row in place.
    c.case_form.offense_summary = "Güncel suç".into();
    assert!(c.save_case());
    let cases = store.list_cases().unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].id, stored.id);
    assert_eq!(cases[0].offense_summary, "Güncel suç");

    // Re-opening loads the saved values into trimmed formatted form fields.
    c.new_case();
    assert!(c.current_case_folder().is_none());
    assert!(c.open_case(stored.id));
    assert_eq!(c.case_form.agency_name, "Küçükçekmece");
    assert_eq!(c.case_form.assignment_date_text, "01.11.2026");
    assert_eq!(c.case_form.documents_received_date_text, "05.11.2026");
    assert_eq!(c.case_form.process_start_date_text, "11.11.2026");
    assert_eq!(c.case_form.offense_summary, "Güncel suç");
    assert_eq!(c.case_form.extension1_days_text, "20");
    assert_eq!(c.case_form.extension2_days_text, "20");
    assert_eq!(c.selected_tab, 0);
    assert!(!c.case_folder_path.is_empty());
    assert!(Path::new(&c.case_folder_path).is_dir());

    // A failed update leaves the stored row untouched.
    c.case_form.offense_summary = "Kaydedilmemeli".into();
    c.case_form.report_date_text = "31.02.2026".into();
    assert!(!c.save_case());
    assert_eq!(c.error("ReportDateText"), "Geçerli bir tarih girin (GG.AA.YYYY).");
    assert_eq!(store.list_cases().unwrap()[0].offense_summary, "Güncel suç");
    assert_eq!(store.list_cases().unwrap().len(), 1);
    // Fixing the date saves the update and persists the report metadata.
    c.case_form.report_date_text = "19.11.2026".into();
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
    let updated = &store.list_cases().unwrap()[0];
    assert_eq!(updated.offense_summary, "Kaydedilmemeli");
    assert_eq!(updated.report_date, Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()));
    let draft = store.load_report(updated.id).unwrap().unwrap();
    assert_eq!(draft.report.report_date, Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()));
}

#[test]
fn prosecution_case_uses_prosecution_number_and_keeps_both_numbers() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_case_form(&mut c);
    c.case_form.process_type_index = 1;
    c.case_form.prosecution_no.clear();
    assert!(!c.save_case());
    assert_eq!(c.error("ActiveProcessNo"), "Mahkeme adını ve esasını girin.");
    assert_eq!(c.case_form.case_number_label(), "Mahkeme Adı ve Esası");
    assert_eq!(c.case_form.approval_authority(), "Hakim");
    assert!(store.list_cases().unwrap().is_empty());

    c.case_form.prosecution_no = "2026/55".into();
    assert_eq!(c.case_form.active_process_no(), "2026/55");
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
    let stored = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(stored.process_type, ProcessType::Prosecution);
    assert_eq!(stored.investigation_no, "2026/100");
    assert_eq!(stored.prosecution_no, "2026/55");

    // Switching the process type keeps both numbers and changes only the active one.
    assert!(c.open_case(stored.id));
    assert_eq!(c.case_form.process_type_index, 1);
    c.case_form.process_type_index = 0;
    assert_eq!(c.case_form.active_process_no(), "2026/100");
    assert_eq!(c.case_form.case_number_label(), "C. Başsavcılığı Soruşturma No");
    assert_eq!(c.case_form.approval_authority(), "Cumhuriyet Savcısı");
    assert!(c.save_case());
    let stored = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(stored.process_type, ProcessType::Investigation);
    assert_eq!(stored.investigation_no, "2026/100");
    assert_eq!(stored.prosecution_no, "2026/55");
}

#[test]
fn save_case_extension_validation_dates_and_ordering() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_case_form(&mut c);

    // Invalid extension day count is attached to the field and switches to the Ek Belgeler tab.
    c.case_form.extension1_enabled = true;
    c.case_form.extension1_days_text = "21".into();
    assert!(!c.save_case());
    assert_eq!(c.selected_tab, 3);
    assert_eq!(
        c.error("Extension1DaysText"),
        "Ek süre 1-20 gün arasında olmalıdır."
    );
    assert_eq!(
        c.message,
        "Ek süre 1-20 gün arasında olmalıdır. İşaretli alanı kontrol edin."
    );
    assert!(store.list_cases().unwrap().is_empty());

    // Invalid extension date format.
    c.case_form.extension1_days_text = "20".into();
    c.case_form.extension1_date_text = "31.02.2026".into();
    assert!(!c.save_case());
    assert_eq!(c.selected_tab, 3);
    assert!(c.error("Extension1DateText").contains("Geçerli bir tarih"));
    assert_eq!(c.error("Extension1DaysText"), "");
    assert!(store.list_cases().unwrap().is_empty());

    // Extension date before process start is rejected with the dedicated message.
    c.case_form.extension1_date_text = "31.10.2026".into();
    assert!(!c.save_case());
    assert_eq!(c.selected_tab, 3);
    assert_eq!(
        c.message,
        "Ek süre tarihleri başlangıçtan ve önceki ek süreden önce olamaz."
    );
    assert_eq!(c.additional_type_index, 0);
    assert_eq!(c.petition_type_index, 0);
    assert!(store.list_cases().unwrap().is_empty());

    // Second extension without first extension is rejected.
    c.case_form.extension1_enabled = false;
    c.case_form.extension1_date_text.clear();
    c.case_form.extension1_days_text = "20".into();
    c.case_form.extension2_enabled = true;
    c.case_form.extension2_days_text = "10".into();
    assert!(!c.save_case());
    assert_eq!(c.selected_tab, 3);
    assert_eq!(
        c.message,
        "İkinci ek süre için önce verilmiş birinci ek süreyi kaydedin."
    );
    assert_eq!(c.additional_type_index, 0);
    assert_eq!(c.petition_type_index, 0);
    assert!(store.list_cases().unwrap().is_empty());

    // Second extension before first extension date is rejected; petition index points at second.
    c.case_form.extension1_enabled = true;
    c.case_form.extension1_date_text = "15.12.2026".into();
    c.case_form.extension1_days_text = "10".into();
    c.case_form.extension2_enabled = true;
    c.case_form.extension2_date_text = "01.12.2026".into();
    c.case_form.extension2_days_text = "5".into();
    assert!(!c.save_case());
    assert_eq!(c.selected_tab, 3);
    assert_eq!(
        c.message,
        "Ek süre tarihleri başlangıçtan ve önceki ek süreden önce olamaz."
    );
    assert_eq!(c.petition_type_index, 1);
    assert!(store.list_cases().unwrap().is_empty());

    // Invalid second extension days.
    c.case_form.extension2_date_text = "20.12.2026".into();
    c.case_form.extension2_days_text = "0".into();
    c.case_form.extension1_reason = "Birinci gerekçe".into();
    c.case_form.extension2_reason = "İkinci gerekçe".into();
    assert!(!c.save_case());
    assert_eq!(c.selected_tab, 3);
    assert_eq!(
        c.error("Extension2DaysText"),
        "Ek süre 1-20 gün arasında olmalıdır."
    );
    assert!(store.list_cases().unwrap().is_empty());

    // Valid extension data is persisted with reasons and dates.
    c.case_form.extension2_days_text = "5".into();
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
    let stored = store.list_cases().unwrap().into_iter().next().unwrap();
    assert!(stored.extension1_enabled);
    assert_eq!(stored.extension1_date, Some(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()));
    assert_eq!(stored.extension1_days, 10);
    assert_eq!(stored.extension1_reason, "Birinci gerekçe");
    assert!(stored.extension2_enabled);
    assert_eq!(stored.extension2_date, Some(NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()));
    assert_eq!(stored.extension2_days, 5);
    assert_eq!(stored.extension2_reason, "İkinci gerekçe");

    // When extension dates are left blank they default to calculated reference dates.
    c.new_case();
    fill_case_form(&mut c);
    c.case_form.extension1_enabled = true;
    c.case_form.extension1_days_text = "20".into();
    c.case_form.extension1_reason = "Birinci".into();
    c.case_form.extension2_enabled = true;
    c.case_form.extension2_days_text = "10".into();
    c.case_form.extension2_reason = "İkinci".into();
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
    let cases = store.list_cases().unwrap();
    let auto = cases.iter().find(|f| f.conciliation_no == "2026/001" && f.id != stored.id).unwrap();
    assert!(auto.extension1_enabled && auto.extension2_enabled);
    // Start 11.11.2026 + 30 days = 11.12.2026; second = + first 20 days = 31.12.2026.
    assert_eq!(auto.extension1_date, Some(NaiveDate::from_ymd_opt(2026, 12, 11).unwrap()));
    assert_eq!(auto.extension2_date, Some(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()));
    assert_eq!(auto.extension1_days, 20);
    assert_eq!(auto.extension2_days, 10);
    assert_eq!(auto.extension1_reason, "Birinci");
    assert_eq!(auto.extension2_reason, "İkinci");
}

#[test]
fn open_case_loads_extension_form_values_and_report_draft() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = Uuid::new_v4();
    let stored_case = CaseFile {
        id: case_id,
        agency_name: "İstanbul".into(),
        conciliation_no: "2026/444".into(),
        process_type: ProcessType::Prosecution,
        investigation_no: "2026/11".into(),
        prosecution_no: "2026/22".into(),
        offense_summary: "Suç".into(),
        assignment_date: Some(NaiveDate::from_ymd_opt(2026, 10, 30).unwrap()),
        documents_received_date: Some(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()),
        process_start_date: Some(NaiveDate::from_ymd_opt(2026, 11, 2).unwrap()),
        extension1_enabled: false,
        extension1_days: 0,
        extension1_reason: "Birinci taslak gerekçe".into(),
        extension2_enabled: true,
        extension2_date: Some(NaiveDate::from_ymd_opt(2027, 1, 5).unwrap()),
        extension2_days: 12,
        extension2_reason: "İkinci gerekçe".into(),
        result: "Rapor sonucu".into(),
        report_place: "Kadıköy".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 20).unwrap()),
        ..Default::default()
    };
    store.save_case(&stored_case).unwrap();
    let report = Report {
        case_id,
        report_type: ReportType::WithPerformance,
        narrative: "Taslak anlatı".into(),
        result: "Rapor sonucu".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 20).unwrap()),
        report_place: "Kadıköy".into(),
        ..Default::default()
    };
    let item = PerformanceItem {
        report_id: report.id,
        description: "Edim".into(),
        sort_order: 1,
        ..Default::default()
    };
    store.save_report(&report, &[item.clone()]).unwrap();
    let party = Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: "Ali".into(),
        last_name: "Veli".into(),
        role_code: PartyRoleCode::Musteki,
        role_display_name: "Müşteki".into(),
        offer_required: true,
        ..Default::default()
    };
    store.save_party(&party).unwrap();
    c.reload_cases();

    assert!(c.open_case(case_id));
    assert!(c.is_case_editor_visible);
    assert_eq!(c.selected_tab, 0);
    assert_eq!(c.current_case.as_ref().unwrap().id, case_id);
    assert_eq!(c.case_form.agency_name, "İstanbul");
    assert_eq!(c.case_form.conciliation_no, "2026/444");
    assert_eq!(c.case_form.process_type_index, 1);
    assert_eq!(c.case_form.investigation_no, "2026/11");
    assert_eq!(c.case_form.prosecution_no, "2026/22");
    assert_eq!(c.case_form.offense_summary, "Suç");
    assert_eq!(c.case_form.assignment_date_text, "30.10.2026");
    assert_eq!(c.case_form.documents_received_date_text, "01.11.2026");
    assert_eq!(c.case_form.process_start_date_text, "02.11.2026");
    assert!(!c.case_form.extension1_enabled);
    assert_eq!(c.case_form.extension1_days_text, "20", "zero stored days fall back to default");
    assert_eq!(c.case_form.extension1_date_text, "");
    assert_eq!(c.case_form.extension1_reason, "Birinci taslak gerekçe");
    assert!(c.case_form.extension2_enabled);
    assert_eq!(c.case_form.extension2_days_text, "12");
    assert_eq!(c.case_form.extension2_date_text, "05.01.2027");
    assert_eq!(c.case_form.extension2_reason, "İkinci gerekçe");
    assert_eq!(c.case_form.report_result, "Rapor sonucu");
    assert_eq!(c.case_form.report_date_text, "20.11.2026");
    assert_eq!(c.case_form.report_place, "Kadıköy");
    assert_eq!(c.report_form.type_index, ReportType::WithPerformance as usize);
    assert_eq!(c.report_form.narrative, "Taslak anlatı");
    assert_eq!(c.report.as_ref().map(|r| r.id), Some(report.id));
    assert_eq!(c.report_items.len(), 1);
    assert_eq!(c.report_items[0].id, item.id);
    assert_eq!(c.parties.len(), 1);
    assert_eq!(c.offers.len(), 0);
    assert_eq!(c.documents.len(), 0);
    assert!(!c.case_folder_path.is_empty());
    assert!(Path::new(&c.case_folder_path).is_dir());
    assert_eq!(c.message, "");

    // Case result on the case is loaded; report draft is attached afterwards.
    let mut with_case_result = stored_case.clone();
    with_case_result.result = "Dosya sonucu".into();
    with_case_result.report_date = Some(NaiveDate::from_ymd_opt(2026, 11, 20).unwrap());
    with_case_result.report_place = "Kadıköy".into();
    store.save_case(&with_case_result).unwrap();
    c.reload_cases();
    assert!(c.open_case(case_id));
    assert_eq!(c.case_form.report_result, "Dosya sonucu");
    assert_eq!(c.case_form.report_date_text, "20.11.2026");
    assert_eq!(c.case_form.report_place, "Kadıköy");
    // When the case has no place, opening from a clean buffer uses the report place.
    let mut with_empty_place = with_case_result.clone();
    with_empty_place.report_place.clear();
    store.save_case(&with_empty_place).unwrap();
    let (_dir2, _store2, mut clean) = new_controller();
    clean.store.save_profile(&{
        let mut p = MediatorProfile::default();
        p.full_name = "Ayşe Uzlaştırmacı".into();
        p.registry_no = "12345".into();
        p
    }).unwrap();
    clean.store.save_case(&with_empty_place).unwrap();
    let report_without_place = Report {
        report_place: "Rapor yeri".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 20).unwrap()),
        result: "Rapor sonucu".into(),
        ..report.clone()
    };
    clean.store.save_report(&report_without_place, &[]).unwrap();
    clean.reload_cases();
    assert!(clean.open_case(case_id));
    assert_eq!(clean.report_items.len(), 0);
    // Report narrative is always read from the loaded draft.
    assert_eq!(clean.report_form.type_index, ReportType::WithPerformance as usize);
    assert_eq!(clean.report_form.narrative, "Taslak anlatı");

    // Unknown case id fails without opening the editor.
    c.cancel_case();
    assert!(!c.is_case_editor_visible);
    assert!(!c.open_case(Uuid::new_v4()));
    assert_eq!(c.message, "Dosya bulunamadı.");
    assert!(!c.is_case_editor_visible);

    // Trashed cases cannot be opened; message directs to restore first.
    let mut trashed = stored_case.clone();
    trashed.id = Uuid::new_v4();
    trashed.conciliation_no = "2026/555".into();
    trashed.status = CaseStatus::TrashedOpen;
    store.save_case(&trashed).unwrap();
    c.reload_cases();
    assert!(!c.open_case(trashed.id));
    assert_eq!(c.message, "Dosyayı açmak için önce Silinenler'den geri yükleyin.");
    assert!(!c.is_case_editor_visible);
}

#[test]
fn close_case_requires_report_fields_and_dirty_party_form() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);

    assert!(!c.close_case());
    assert_eq!(c.error("ReportResult"), "Uzlaştırma sonucu seçin.");
    assert_eq!(c.error("ReportDateText"), "Tarih girin (GG.AA.YYYY).");
    assert_eq!(c.error("ReportPlace"), "Rapor yerini girin.");
    assert_eq!(c.first_invalid_field, "ReportResult");
    assert_eq!(c.selected_tab, 4);
    assert_eq!(c.first_invalid_target().unwrap().tab, 4);
    assert_eq!(
        c.message,
        "Uzlaştırma sonucu seçin. Düzeltilmesi gereken 3 alan var; işaretli alanları kontrol edin."
    );
    let stored = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored.status, CaseStatus::Open);
    assert!(stored.closed_at.is_none());

    // Invalid report date.
    set_report_fields(&mut c);
    c.case_form.report_date_text = "31.02.2026".into();
    assert!(!c.close_case());
    assert_eq!(c.error("ReportDateText"), "Geçerli bir tarih girin (GG.AA.YYYY).");
    assert_eq!(
        store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap().status,
        CaseStatus::Open
    );

    // Invalid case field after report fields are valid.
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.agency_name = "  ".into();
    assert!(!c.close_case());
    assert_eq!(c.selected_tab, 0);
    assert_eq!(c.error("AgencyName"), "Adli kurum seçin.");
    assert_eq!(
        store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap().status,
        CaseStatus::Open
    );
    c.case_form.agency_name = "Küçükçekmece".into();

    // A dirty party edit blocks closing and switches to the Parties tab.
    let party_id = add_party(&mut c, PartyRoleCode::Musteki, "Deniz", "Yılmaz");
    c.edit_party(party_id);
    c.party_form.first_name = "Değişti".into();
    assert!(c.has_unsaved_changes());
    assert!(!c.close_case());
    assert_eq!(c.selected_tab, 1);
    assert_eq!(
        c.message,
        "Önce taraf formunu kaydedin veya düzenlemeden vazgeçin."
    );
    assert_eq!(
        store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap().status,
        CaseStatus::Open
    );
    c.reset_party_form();
    assert!(!c.party_form_dirty());

    // Valid closure changes status, sets closed_at, persists report draft, reloads dashboard.
    set_report_fields(&mut c);
    assert!(c.close_case(), "message={} errors={:?}", c.message, c.errors);
    assert_eq!(
        c.message,
        "Dosya kapatıldı. Düzenlemek için yeniden açın."
    );
    assert!(c.is_case_closed());
    assert!(c.can_delete_current_case());
    assert!(c.errors.is_empty());
    let closed = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(closed.status, CaseStatus::Closed);
    assert!(closed.closed_at.is_some());
    assert_eq!(closed.result, "UZLAŞMA SAĞLANAMAMIŞTIR.");
    assert_eq!(closed.report_date, Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()));
    assert_eq!(closed.report_place, "Küçükçekmece");
    let draft = store.load_report(case_id).unwrap().unwrap();
    assert_eq!(draft.report.narrative, "Taraflarla görüşmeler yapılmıştır.");
    assert_eq!(draft.report.result, "UZLAŞMA SAĞLANAMAMIŞTIR.");
    assert_eq!(draft.report.report_date, Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()));
    assert_eq!(draft.report.report_place, "Küçükçekmece");
    let dash = c.dashboard();
    assert_eq!(dash.rows.len(), 0, "open filter must hide the closed case");
    c.set_case_filter_index(1);
    let dash = c.dashboard();
    assert_eq!(dash.rows.len(), 1);
    assert_eq!(dash.rows[0].status_text, "Kapalı");
    assert_eq!(dash.rows[0].remaining_days_text, "Tamamlandı");
}

#[test]
fn closed_case_is_read_only_and_reopen_resets_status() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    assert!(!c.reopen_case());
    let case_id = add_valid_case(&mut c);
    assert!(!c.reopen_case(), "open case cannot be reopened");
    set_report_fields(&mut c);
    assert!(c.close_case(), "message={} errors={:?}", c.message, c.errors);
    let closed_at = store.list_cases().unwrap()[0].closed_at;
    assert!(closed_at.is_some());
    let closed_stored = store.list_cases().unwrap().into_iter().next().unwrap();
    let closed_draft = store.load_report(case_id).unwrap().unwrap();

    // Kapalı dosyada kaydetme ve taslak kaydetme reddedilir; kayıt ve rapor değişmez.
    c.case_form.offense_summary = "Düzenlenmiş suç".into();
    c.case_form.report_result = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "20.11.2026".into();
    c.case_form.report_place = "Ankara".into();
    c.report_form.narrative = "Düzenlenmiş anlatım".into();
    assert!(!c.save_case());
    assert_eq!(c.message, CASE_CLOSED_REASON);
    assert!(!c.save_report_draft());
    assert_eq!(c.message, CASE_CLOSED_REASON);
    let stored = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(stored.id, case_id);
    assert_eq!(stored.status, CaseStatus::Closed);
    assert_eq!(stored.closed_at, closed_at);
    assert_eq!(stored.offense_summary, closed_stored.offense_summary);
    assert_eq!(stored.result, closed_stored.result);
    assert_eq!(stored.report_date, closed_stored.report_date);
    assert_eq!(stored.report_place, closed_stored.report_place);
    let draft = store.load_report(case_id).unwrap().unwrap();
    assert_eq!(draft.report.narrative, closed_draft.report.narrative);
    assert_eq!(draft.report.result, closed_draft.report.result);

    // Reopen clears the closed timestamp and restores open status.
    c.report_form.narrative = "Taraflarla görüşmeler yapılmıştır.".into();
    c.case_form.report_result = "UZLAŞMA SAĞLANAMAMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Küçükçekmece".into();
    assert!(c.reopen_case());
    assert_eq!(c.message, "Dosya yeniden açıldı.");
    assert!(!c.is_case_closed());
    let stored = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(stored.status, CaseStatus::Open);
    assert!(stored.closed_at.is_none());

    // Invalid report date after reopen preserves the previous draft and case metadata.
    c.case_form.report_date_text = "31.02.2026".into();
    c.report_form.narrative = "Kaydedilmemeli".into();
    c.case_form.report_result = "Değişmemeli".into();
    assert!(!c.save_report_draft());
    assert_eq!(c.error("ReportDateText"), "Geçerli bir tarih girin (GG.AA.YYYY).");
    assert_eq!(c.message, "Geçerli bir tarih girin (GG.AA.YYYY). İşaretli alanı kontrol edin.");
    let stored = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(stored.status, CaseStatus::Open);
    assert_eq!(stored.result, closed_stored.result);
    assert_eq!(stored.report_date, closed_stored.report_date);
    let draft = store.load_report(case_id).unwrap().unwrap();
    assert_eq!(draft.report.narrative, closed_draft.report.narrative);
    assert_eq!(draft.report.result, closed_draft.report.result);

    // Saving the draft and the case works again after reopen.
    c.case_form.report_date_text = "21.11.2026".into();
    c.case_form.report_place = "İzmir".into();
    c.case_form.report_result = "KISMİ UZLAŞMA SAĞLANMIŞTIR.".into();
    c.report_form.narrative = "Yeni taslak".into();
    assert!(c.save_report_draft(), "message={} errors={:?}", c.message, c.errors);
    assert_eq!(c.message, "Rapor taslağı kaydedildi.");
    let stored = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(stored.status, CaseStatus::Open);
    assert!(stored.closed_at.is_none());
    assert_eq!(stored.report_date, Some(NaiveDate::from_ymd_opt(2026, 11, 21).unwrap()));
    assert_eq!(stored.report_place, "İzmir");
    let draft = store.load_report(case_id).unwrap().unwrap();
    assert_eq!(draft.report.narrative, "Yeni taslak");
    assert_eq!(draft.report.result, "KISMİ UZLAŞMA SAĞLANMIŞTIR.");
    assert_eq!(draft.report.report_date, Some(NaiveDate::from_ymd_opt(2026, 11, 21).unwrap()));
    assert_eq!(draft.report.report_place, "İzmir");
    assert_eq!(draft.report.id, c.report.as_ref().unwrap().id, "report id is stable");
    c.case_form.offense_summary = "Düzenlenmiş suç".into();
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
    let stored = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(stored.offense_summary, "Düzenlenmiş suç");
    assert_eq!(stored.status, CaseStatus::Open);

    let dash = c.dashboard();
    assert_eq!(dash.rows.len(), 1);
    assert_eq!(dash.rows[0].status_text, "Açık");
    assert!(!c.reopen_case(), "already open case cannot be reopened");
}

#[test]
fn delete_current_case_modes_restore_deleted_and_cleanup_state() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    assert!(!c.delete_current_case(CaseDeletionMode::ApplicationOnly));
    let case_id = add_valid_case(&mut c);
    add_party(&mut c, PartyRoleCode::Musteki, "Deniz", "Yılmaz");
    let folder = PathBuf::from(&c.case_folder_path);
    fs::write(folder.join("belge.txt"), b"veri").unwrap();
    assert_eq!(
        c.current_case_folder().as_deref().map(PathBuf::from),
        Some(folder.clone())
    );

    // Cancel mode does nothing.
    assert!(!c.delete_current_case(CaseDeletionMode::Cancel));
    assert!(c.current_case.is_some());
    assert_eq!(store.list_cases().unwrap().len(), 1);

    // Read-only output aborts deletion with an error message and no state change.
    let readonly = folder.join("salt-okunur.txt");
    fs::write(&readonly, b"x").unwrap();
    let mut permissions = fs::metadata(&readonly).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&readonly, permissions).unwrap();
    assert!(!c.delete_current_case(CaseDeletionMode::WithOutputs));
    assert!(c.message.starts_with("Dosya silinemedi."), "message={}", c.message);
    assert_eq!(store.list_cases().unwrap().len(), 1);
    assert!(c.current_case.is_some());
    assert!(folder.exists());
    let mut permissions = fs::metadata(&readonly).unwrap().permissions();
    permissions.set_readonly(false);
    fs::set_permissions(&readonly, permissions).unwrap();
    fs::remove_file(&readonly).unwrap();

    // ApplicationOnly removes the row, keeps the output folder and resets editor state.
    assert!(c.delete_current_case(CaseDeletionMode::ApplicationOnly));
    assert!(c.current_case.is_none());
    assert!(c.parties.is_empty());
    assert!(c.offers.is_empty());
    assert!(c.documents.is_empty());
    assert!(!c.is_case_editor_visible);
    assert_is_dashboard(&c);
    assert!(c.message.contains("Kayıt uygulamadan silindi. Belge klasörü korundu:"), "{}", c.message);
    assert!(c.message.contains(&folder.to_string_lossy().to_string()));
    assert!(store.list_cases().unwrap().is_empty());
    assert!(folder.exists());
    assert_eq!(fs::read(folder.join("belge.txt")).unwrap(), b"veri");

    // WithOutputs removes both the row and the folder.
    let second_id = add_valid_case(&mut c);
    let second_folder = PathBuf::from(&c.case_folder_path);
    fs::write(second_folder.join("belge.txt"), b"veri").unwrap();
    assert!(c.delete_current_case(CaseDeletionMode::WithOutputs));
    assert_eq!(c.message, "Kayıt ve belge klasörü silindi.");
    assert!(store.list_cases().unwrap().is_empty());
    assert!(!second_folder.exists());
    assert!(c.current_case.is_none());
    let _ = (case_id, second_id);

    // Restore deleted cases returns them to their previous non-trashed status.
    let trashed_open = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "2026/801".into(),
        offense_summary: "Suç".into(),
        status: CaseStatus::TrashedOpen,
        ..Default::default()
    };
    let mut trashed_closed = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "2026/802".into(),
        offense_summary: "Suç".into(),
        status: CaseStatus::TrashedClosed,
        closed_at: Some(chrono::Utc::now()),
        ..Default::default()
    };
    let mut trashed_archived = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "2026/803".into(),
        offense_summary: "Suç".into(),
        status: CaseStatus::TrashedArchived,
        ..Default::default()
    };
    for file in [&trashed_open, &trashed_closed, &trashed_archived] {
        store.save_case(file).unwrap();
    }
    c.reload_cases();
    assert_eq!(c.dashboard().filter_options.last().map(String::as_str), Some("Silinenler"));
    c.set_case_filter_index(3);
    assert_eq!(c.dashboard().rows.len(), 3);
    assert!(!c.restore_deleted_case(Uuid::new_v4()));
    // Restore the trashed open case while the filter is on Silinenler; options remain
    // while other trashed cases exist.
    assert!(c.restore_deleted_case(trashed_open.id));
    assert_eq!(c.message, "2026/801 numaralı dosya geri yüklendi.");
    let restored = store.list_cases().unwrap().into_iter().find(|x| x.id == trashed_open.id).unwrap();
    assert_eq!(restored.status, CaseStatus::Open);
    assert!(restored.closed_at.is_none());
    assert_eq!(c.dashboard().filter_options.last().map(String::as_str), Some("Silinenler"));

    // Restore closed and archived preserve their base states; once the trash is empty
    // the filter option disappears and the filter index resets to Açık.
    assert!(c.restore_deleted_case(trashed_closed.id));
    let closed = store.list_cases().unwrap().into_iter().find(|x| x.id == trashed_closed.id).unwrap();
    assert_eq!(closed.status, CaseStatus::Closed);
    assert!(closed.closed_at.is_some());
    assert!(c.restore_deleted_case(trashed_archived.id));
    let archived = store.list_cases().unwrap().into_iter().find(|x| x.id == trashed_archived.id).unwrap();
    assert_eq!(archived.status, CaseStatus::Archived);
    assert!(c.dashboard().filter_options.iter().all(|f| f != "Silinenler"));
    assert_eq!(c.case_filter_index(), 0);
    // Non-trashed cases cannot be restored again.
    assert!(!c.restore_deleted_case(trashed_closed.id));
    trashed_closed.status = CaseStatus::Closed;
    trashed_archived.status = CaseStatus::Archived;
    store.save_case(&trashed_closed).unwrap();
    store.save_case(&trashed_archived).unwrap();
    c.reload_cases();
    assert!(!c.restore_deleted_case(trashed_closed.id));
    assert!(!c.restore_deleted_case(trashed_archived.id));
    // Restored cases can be opened normally.
    assert!(c.open_case(trashed_open.id));
    assert!(c.is_case_editor_visible);
    let _ = (second_id, case_id);
}

fn assert_is_dashboard(c: &Controller) {
    assert!(!c.is_first_run);
    assert!(!c.is_case_editor_visible);
    assert!(!c.is_backup_visible);
}

#[test]
fn cancel_case_restores_profile_edit_context() {
    let (_dir, _store, mut c) = new_controller();
    // On first run without profile, cancel leaves first-run state intact.
    c.cancel_case();
    assert!(c.is_first_run);
    assert!(c.is_profile_visible());
    assert!(!c.is_case_editor_visible);

    save_profile(&mut c);
    c.edit_profile();
    assert!(c.is_first_run);
    c.new_case();
    assert!(c.is_case_editor_visible);
    c.case_form.agency_name = "Geçici".into();
    c.set_message("Geçici mesaj");
    c.cancel_case();
    assert!(!c.is_first_run, "cancel while editing profile returns to dashboard");
    assert!(!c.is_case_editor_visible);
    assert!(!c.is_backup_visible);
    assert_eq!(c.message, "");
    assert_eq!(c.profile_form.full_name, "Ayşe Uzlaştırmacı");
    assert!(c.is_dashboard_visible());

    // Normal cancel from editor clears message and keeps profile.
    c.new_case();
    c.set_message("Mesaj");
    c.cancel_case();
    assert!(!c.is_case_editor_visible);
    assert_eq!(c.message, "");
    assert!(c.is_dashboard_visible());
}

#[test]
fn has_unsaved_changes_tracks_case_report_and_party_forms() {
    let (_dir, _store, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    assert!(!c.has_unsaved_changes());
    c.case_form.agency_name = "Kurum".into();
    assert!(c.has_unsaved_changes());
    c.new_case();
    assert!(!c.has_unsaved_changes());
    c.case_form.conciliation_no = "2026/1".into();
    assert!(c.has_unsaved_changes());
    c.new_case();
    c.case_form.set_active_process_no("2026/1");
    assert!(c.has_unsaved_changes());
    c.new_case();
    c.case_form.offense_summary = "Suç".into();
    assert!(c.has_unsaved_changes());
    c.new_case();
    c.case_form.report_result = "Sonuç".into();
    assert!(c.has_unsaved_changes());
    c.new_case();
    assert!(!c.has_unsaved_changes());

    // Saved case is clean until form fields or report narrative diverge.
    let case_id = add_valid_case(&mut c);
    assert!(!c.has_unsaved_changes());
    c.case_form.offense_summary = "Değişti".into();
    assert!(c.has_unsaved_changes());
    c.case_form.offense_summary = "Örnek suç".into();
    assert!(!c.has_unsaved_changes());
    c.case_form.assignment_date_text = "02.11.2026".into();
    assert!(c.has_unsaved_changes());
    c.case_form.assignment_date_text = "01.11.2026".into();
    assert!(!c.has_unsaved_changes());
    c.case_form.process_type_index = 1;
    assert!(c.has_unsaved_changes());
    c.case_form.process_type_index = 0;
    assert!(!c.has_unsaved_changes());
    c.report_form.narrative = "Yeni rapor anlatımı".into();
    assert!(c.has_unsaved_changes());
    c.report_form.narrative = report_narrative_preset(0).to_string();
    assert!(!c.has_unsaved_changes());
    // Saving the custom narrative persists it and returns to a clean state.
    c.report_form.narrative = "Yeni rapor anlatımı".into();
    assert!(c.save_case());
    assert!(!c.has_unsaved_changes());
    assert_eq!(store_report_narrative(&c, case_id), "Yeni rapor anlatımı");

    // Dirty party edit blocks clean state until saved or reset.
    let party_id = add_party(&mut c, PartyRoleCode::Musteki, "Deniz", "Yılmaz");
    assert!(!c.has_unsaved_changes());
    c.edit_party(party_id);
    assert!(!c.party_form_dirty());
    assert!(!c.has_unsaved_changes());
    c.party_form.last_name = "Kaya".into();
    assert!(c.party_form_dirty());
    assert!(c.has_unsaved_changes());
    c.reset_party_form();
    assert!(!c.has_unsaved_changes());

    // Closing the case with valid report fields also leaves a clean snapshot.
    set_report_fields(&mut c);
    assert!(c.has_unsaved_changes());
    assert!(c.close_case(), "message={} errors={:?}", c.message, c.errors);
    assert!(!c.has_unsaved_changes());
}

fn store_report_narrative(c: &Controller, case_id: Uuid) -> String {
    c.store.load_report(case_id).unwrap().unwrap().report.narrative
}

//! Ignored tests documenting V30 parity gaps found while porting the matrix.
//! Each test states the V30 invariant; failures here are known production gaps,
//! not harness problems. See the subagent report for details.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tempfile::TempDir;
use uuid::Uuid;

use uzlastirma_app_core::*;
use uzlastirma_domain::*;
use uzlastirma_persistence::Store;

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
    assert!(c.save_profile(), "message={} errors={:?}", c.message, c.errors);
}

fn fill_case_form(c: &mut Controller) {
    c.case_form.agency_name = "Küçükçekmece".into();
    c.case_form.conciliation_no = "2026/001".into();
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

fn add_party(c: &mut Controller, first: &str, last: &str) -> Uuid {
    c.reset_party_form();
    c.set_party_role_index(PartyRoleCode::Musteki as usize);
    c.party_form.first_name = first.into();
    c.party_form.last_name = last.into();
    c.party_form.tc_kimlik_no = "10000000008".into();
    c.party_form.address = "Adres".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    c.parties
        .iter()
        .rev()
        .find(|p| p.first_name == first && p.last_name == last)
        .unwrap()
        .id
}

/// V30 FilenameV9Tests:
/// - `Same_names_use_numeric_suffixes_and_cannot_cross_overwrite_each_other`
/// - `Very_long_Unicode_names_are_bounded_and_distinct_after_truncation`
///
/// `Controller::generate_offers` allocates all batch targets before writing any
/// file, and `allocate_word_path` only checks files on disk plus historical
/// records. Two recipients whose sanitized name stems collide (identical names
/// or identical 64-character truncated prefixes) therefore receive the same
/// target path in one batch; the second publish overwrites the first file.
#[test]
fn generate_offers_same_named_recipients_get_distinct_paths_in_one_batch() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);
    add_party(&mut c, "Ali", "Kaya");
    add_party(&mut c, "Ali", "Kaya");
    add_party(&mut c, "Ali", "Kaya");
    assert!(c.generate_offers(), "message={}", c.message);
    let records = store.list_documents(case_id).unwrap();
    assert_eq!(records.len(), 3);
    let paths: std::collections::HashSet<&str> =
        records.iter().map(|r| r.docx_path.as_str()).collect();
    assert_eq!(paths.len(), 3, "each recipient must get a distinct file: {paths:?}");
    let names: std::collections::HashSet<String> = records
        .iter()
        .map(|r| {
            Path::new(&r.docx_path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string()
        })
        .collect();
    assert_eq!(
        names,
        ["Teklif-Formu-Ali-Kaya.docx", "Teklif-Formu-Ali-Kaya-2.docx", "Teklif-Formu-Ali-Kaya-3.docx"]
            .into_iter()
            .map(String::from)
            .collect()
    );
    for record in &records {
        assert!(Path::new(&record.docx_path).is_file());
    }
}

/// V30 ReleaseFinalV27Tests:
/// `Supplementary_commits_edited_case_only_when_new_document_is_published`.
///
/// The Rust controller builds supplementary documents from the stored
/// `current_case` snapshot instead of the edited case form, and saves
/// recipient-addressed supplementary records with `save_document` rather than
/// `save_case_document`, so edited case fields are neither rendered nor
/// committed when the new document is published.
#[test]
fn supplementary_commits_edited_case_only_when_new_document_is_published() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);
    let party_id = add_party(&mut c, "Deniz", "Yılmaz");
    c.reload_cases();
    assert!(c.open_case(case_id));
    c.set_additional_type_index(1);
    c.supplementary_party_id = Some(party_id);
    c.case_form.offense_summary = "Güncel suç türü".into();
    assert!(c.generate_additional_document(), "message={}", c.message);
    let stored = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored.offense_summary, "Güncel suç türü");

    // A refused overwrite must not commit the edited case.
    c.case_form.offense_summary = "Kaydedilmemesi gereken değişiklik".into();
    c.confirm_overwrite = false;
    assert!(!c.generate_additional_document());
    assert!(c.overwrite_prompt.is_some());
    let stored = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored.offense_summary, "Güncel suç türü");
}

/// V30 Persistence/Workflow behavior: opening a case uses the saved report
/// draft's `result`, `report_date` and `report_place` as fallbacks when the
/// case row's own fields are empty. `Controller::open_case` currently builds
/// `case_form` from `current_case`/`self.report` before loading the draft into
/// `self.report`, so on a clean buffer the fallbacks are skipped (and on a
/// dirty buffer the previous case's report can leak into the form).
#[test]
fn open_case_uses_report_draft_fallback_when_case_metadata_is_empty() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = Uuid::new_v4();
    let case = CaseFile {
        id: case_id,
        agency_name: "İstanbul".into(),
        conciliation_no: "2026/501".into(),
        investigation_no: "2026/100".into(),
        offense_summary: "Suç".into(),
        process_start_date: Some(chrono::NaiveDate::from_ymd_opt(2026, 11, 2).unwrap()),
        ..Default::default()
    };
    store.save_case(&case).unwrap();
    let report = Report {
        case_id,
        report_type: ReportType::WithPerformance,
        narrative: "Taslak anlatı".into(),
        result: "Rapor sonucu".into(),
        report_date: Some(chrono::NaiveDate::from_ymd_opt(2026, 11, 20).unwrap()),
        report_place: "Kadıköy".into(),
        ..Default::default()
    };
    store.save_report(&report, &[]).unwrap();
    c.reload_cases();
    assert!(c.open_case(case_id));
    assert_eq!(c.report_form.narrative, "Taslak anlatı");
    assert_eq!(c.case_form.report_result, "Rapor sonucu");
    assert_eq!(c.case_form.report_date_text, "20.11.2026");
    assert_eq!(c.case_form.report_place, "Kadıköy");
}

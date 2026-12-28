use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{Duration, NaiveDate, Utc};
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
    c.parties
        .iter()
        .rev()
        .find(|p| p.first_name == first.trim() && p.last_name == last.trim())
        .unwrap()
        .id
}

fn open_saved(c: &mut Controller, case_id: Uuid) {
    c.reload_cases();
    assert!(c.open_case(case_id), "message={}", c.message);
}

fn party(case_id: Uuid, first: &str, last: &str, role: PartyRoleCode, offer: bool) -> Party {
    Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: first.into(),
        last_name: last.into(),
        tc_kimlik_no: "10000000016".into(),
        role_code: role,
        role_display_name: role.label().into(),
        offer_required: offer,
        is_legal_representative: PartyRoles::is_legal_representative(role),
        ..Default::default()
    }
}

fn assert_docx_record_valid(store: &Store, record: &GeneratedDocumentRecord) {
    let path = Path::new(&record.docx_path);
    assert!(path.is_file(), "missing docx {}", path.display());
    assert!(
        PathBuf::from(&record.docx_path).starts_with(store.documents_root()),
        "record outside docs root: {}",
        record.docx_path
    );
    assert_eq!(record.docx_sha256.len(), 64);
    assert_eq!(
        record.docx_sha256,
        Store::verify_file_hash(path).unwrap(),
        "sha mismatch for {}",
        record.docx_path
    );
    if let Some(pdf) = &record.pdf_path {
        let pdf_path = Path::new(pdf);
        assert!(pdf_path.is_file(), "missing pdf {pdf}");
        assert!(PathBuf::from(pdf).starts_with(store.documents_root()));
        assert_eq!(
            record.pdf_sha256.as_deref(),
            Some(Store::verify_file_hash(pdf_path).unwrap().as_str())
        );
    } else {
        assert!(record.pdf_sha256.is_none());
    }
}

fn set_valid_report(c: &mut Controller, narrative: &str) {
    c.report_form.narrative = narrative.into();
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Küçükçekmece".into();
}

#[test]
fn generate_offers_filters_recipients_reports_missing_attorney_and_writes_details() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);

    // No parties: clear message and no document.
    assert!(!c.generate_offers());
    assert_eq!(c.message, "Teklif için uzlaştırmacı ve en az bir teklif alıcısı gereklidir.");
    assert!(c.last_document_result.is_none());
    assert!(c.overwrite_prompt.is_none());
    assert!(store.list_documents(case_id).unwrap().is_empty());

    // Child (offer off) with guardian (offer off): no recipients under the offer flag.
    let mut child = party(case_id, "Deniz", "Yılmaz", PartyRoleCode::AdliSurectekiCocuk, false);
    let mut guardian = party(
        case_id,
        "Veli",
        "Yılmaz",
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        false,
    );
    child.legal_representative_id = Some(guardian.id);
    guardian.represented_party_id = Some(child.id);
    store.save_parties(&[child.clone(), guardian.clone()]).unwrap();
    open_saved(&mut c, case_id);
    assert!(!c.generate_offers());
    assert_eq!(c.message, "Teklif için uzlaştırmacı ve en az bir teklif alıcısı gereklidir.");
    assert!(store.list_documents(case_id).unwrap().is_empty());

    // Child requires an offer: only the representative is a recipient.
    child.offer_required = true;
    store.save_party(&child).unwrap();
    open_saved(&mut c, case_id);
    assert!(c.generate_offers(), "message={}", c.message);
    assert!(c.message.contains("1 teklif Word belgesi"), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 1);
    let record = &docs[0];
    assert_eq!(record.kind, "Teklif");
    assert_eq!(record.recipient_party_id, Some(guardian.id));
    assert_eq!(
        Path::new(&record.docx_path).file_name().and_then(|n| n.to_str()),
        Some("Teklif-Formu-Veli-Yılmaz.docx")
    );
    assert_docx_record_valid(&store, record);
    assert!(Path::new(&record.docx_path).starts_with(store.documents_root().join(
        Path::new(&record.docx_path)
            .strip_prefix(store.documents_root())
            .unwrap()
            .components()
            .next()
            .unwrap()
            .as_os_str()
    )));
    let offers = store.list_offers(case_id).unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].recipient_party_id, guardian.id);
    assert_eq!(offers[0].docx_path.as_deref(), Some(record.docx_path.as_str()));
    assert_eq!(offers[0].status, OfferStatus::Draft);
    assert!(offers[0].offer_date.is_none(), "yeni belge taslağı teklif tarihi uydurmamalı");
    assert_eq!(offers[0].pdf_path, record.pdf_path);
    assert_eq!(c.offers.len(), 1);
    assert_eq!(c.documents.len(), 1);
    assert_eq!(c.overwrite_prompt, None);
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("1 teklif Word belgesi"));
    let case_folder = PathBuf::from(&c.case_folder_path);
    assert_eq!(c.document_result_folder.as_deref().map(PathBuf::from), Some(case_folder.clone()));

    // Another batch: one non-required party is skipped, one required is included,
    // and an attorney with missing client data is reported without blocking others.
    let skipped = party(case_id, "Atlanan", "Kişi", PartyRoleCode::Magdur, false);
    let included = party(case_id, "Ece", "Kaya", PartyRoleCode::Supheli, true);
    let mut attorney = party(case_id, "Avukat", "Kerem", PartyRoleCode::Vekil, true);
    attorney.tc_kimlik_no = "10000000024".into();
    attorney.offer_required = true;
    assert!(attorney.attorney_client_id.is_none());
    store.save_parties(&[skipped.clone(), included.clone(), attorney.clone()]).unwrap();
    open_saved(&mut c, case_id);
    // Confirm overwrite of the existing guardian offer so generation proceeds for all.
    c.confirm_overwrite = true;
    assert!(c.generate_offers(), "message={}", c.message);
    assert!(!c.confirm_overwrite, "confirmation flag must be consumed");
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 2);
    assert!(docs.iter().any(|d| d.recipient_party_id == Some(guardian.id)));
    assert!(docs.iter().any(|d| d.recipient_party_id == Some(included.id)));
    assert!(docs.iter().all(|d| d.recipient_party_id != Some(skipped.id)));
    assert!(docs.iter().all(|d| d.recipient_party_id != Some(attorney.id)));
    for record in &docs {
        assert_docx_record_valid(&store, record);
    }
    let offers = store.list_offers(case_id).unwrap();
    assert_eq!(offers.len(), 2);
    assert!(offers.iter().any(|o| o.recipient_party_id == included.id));
    assert!(offers.iter().all(|o| o.recipient_party_id != attorney.id));
    assert_eq!(offers.iter().find(|o| o.recipient_party_id == guardian.id).unwrap().id, c.offers.iter().find(|o| o.recipient_party_id == guardian.id).unwrap().id);
    assert!(c.message.contains("2 teklif Word belgesi"), "message={}", c.message);
    let detail = c.last_document_result.as_deref().unwrap_or("");
    assert!(
        detail.contains("Vekil Avukat Kerem: dosyadan temsil edilen kişiyi seçin."),
        "detail={detail}"
    );
    // Detail log is written in the case folder because there is an action note.
    let log = case_folder.join("Belge_Uretim_Ayrintilari.txt");
    let log_text = fs::read_to_string(&log).expect("Belge_Uretim_Ayrintilari.txt missing");
    assert!(log_text.contains("Vekil Avukat Kerem"), "log={log_text}");
}

#[test]
fn generate_offers_sanitizes_bounds_names_and_avoids_manual_collisions() {
    // Manual .docx and .pdf name collisions force suffix -3 without touching manual files.
    {
        let (_dir, store, mut c) = new_controller();
        save_profile(&mut c);
        let case_id = add_valid_case(&mut c);
        let add = add_party(&mut c, PartyRoleCode::Musteki, "Can", "Demir");
        let case_folder = PathBuf::from(&c.case_folder_path);
        let folder = case_folder.join("Teklifler");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Teklif-Formu-Can-Demir.docx"), b"manual-docx").unwrap();
        fs::write(folder.join("Teklif-Formu-Can-Demir-2.pdf"), b"manual-pdf").unwrap();
        open_saved(&mut c, case_id);
        assert!(c.generate_offers(), "message={}", c.message);
        let record = store.list_documents(case_id).unwrap().into_iter().next().unwrap();
        assert_eq!(record.recipient_party_id, Some(add));
        assert_eq!(
            Path::new(&record.docx_path).file_name().and_then(|n| n.to_str()),
            Some("Teklif-Formu-Can-Demir-3.docx")
        );
        assert_eq!(fs::read(folder.join("Teklif-Formu-Can-Demir.docx")).unwrap(), b"manual-docx");
        assert_eq!(fs::read(folder.join("Teklif-Formu-Can-Demir-2.pdf")).unwrap(), b"manual-pdf");
        assert_docx_record_valid(&store, &record);
        assert!(c.overwrite_prompt.is_none());
    }

    // Special characters are sanitized into readable names; long names stay bounded and distinct.
    {
        let (_dir, store, mut c) = new_controller();
        save_profile(&mut c);
        let case_id = add_valid_case(&mut c);
        let first = add_party(&mut c, PartyRoleCode::Musteki, "  Ayşe /:*?  ", "Yılmaz\\<>|\". ");
        let long_a = party(case_id, &"A".repeat(150), "Soyad", PartyRoleCode::Supheli, true);
        let long_b = party(case_id, &"B".repeat(150), "Soyad", PartyRoleCode::Magdur, true);
        store.save_parties(&[long_a.clone(), long_b.clone()]).unwrap();
        open_saved(&mut c, case_id);
        assert!(c.generate_offers(), "message={}", c.message);
        let records = store.list_documents(case_id).unwrap();
        assert_eq!(records.len(), 3);
        let special = records.iter().find(|r| r.recipient_party_id == Some(first)).unwrap();
        assert_eq!(
            Path::new(&special.docx_path).file_name().and_then(|n| n.to_str()),
            Some("Teklif-Formu-Ayşe-Yılmaz.docx")
        );
        let long_records: Vec<&GeneratedDocumentRecord> = records
            .iter()
            .filter(|r| {
                r.recipient_party_id == Some(long_a.id) || r.recipient_party_id == Some(long_b.id)
            })
            .collect();
        assert_eq!(long_records.len(), 2);
        let names: HashSet<String> = long_records
            .iter()
            .map(|r| Path::new(&r.docx_path).file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names.len(), 2, "long names must remain distinct: {names:?}");
        for name in &names {
            assert!(name.starts_with("Teklif-Formu-"), "{name}");
            assert!(name.len() <= 180, "name too long ({}): {name}", name.len());
        }
        for record in &records {
            assert_docx_record_valid(&store, record);
        }
    }
}

#[test]
fn generate_offers_overwrite_confirmation_batch_and_flag_consumption() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);
    let first_party = add_party(&mut c, PartyRoleCode::Musteki, "Deniz", "Yılmaz");
    let second_party = add_party(&mut c, PartyRoleCode::Supheli, "Ece", "Kaya");

    assert!(c.generate_offers(), "message={}", c.message);
    let initial_docs = store.list_documents(case_id).unwrap();
    assert_eq!(initial_docs.len(), 2);
    let initial_offers = store.list_offers(case_id).unwrap();
    assert_eq!(initial_offers.len(), 2);
    let initial_bytes: Vec<(String, Vec<u8>)> = initial_docs
        .iter()
        .map(|d| (d.docx_path.clone(), fs::read(&d.docx_path).unwrap()))
        .collect();
    assert!(c.overwrite_prompt.is_none());

    // Mutation without confirmation is blocked and preserves existing documents.
    c.case_form.offense_summary = "Değişen suç".into();
    assert!(!c.generate_offers());
    let prompt = c.take_overwrite_prompt().expect("overwrite prompt expected");
    assert!(prompt.starts_with("Belge zaten var:"), "prompt={prompt}");
    assert!(prompt.contains("Teklif-Formu-Deniz-Yılmaz.docx"), "prompt={prompt}");
    assert!(prompt.contains("Teklif-Formu-Ece-Kaya.docx"), "prompt={prompt}");
    assert!(c.take_overwrite_prompt().is_none(), "prompt must be consumed");
    assert!(c.message.is_empty());
    assert!(!c.confirm_overwrite);
    assert!(c.last_document_result.is_none());
    assert_docs_unchanged(&store, case_id, &initial_docs, &initial_bytes);
    assert_eq!(store.list_offers(case_id).unwrap().len(), 2);
    assert_eq!(c.offers.len(), 2);
    assert_eq!(c.documents.len(), 2);

    // Confirmation flag is consumed even when validation fails before overwrite check.
    c.confirm_overwrite = true;
    c.case_form.agency_name = "  ".into();
    assert!(!c.generate_offers());
    assert!(!c.confirm_overwrite, "confirmation flag must be consumed on failure");
    assert_eq!(c.error("AgencyName"), "Adli kurum seçin.");
    assert!(c.overwrite_prompt.is_none());
    c.case_form.agency_name = "Küçükçekmece".into();
    assert!(!c.generate_offers(), "fresh attempt still needs confirmation");
    assert!(c.take_overwrite_prompt().is_some());
    assert_eq!(c.docs_bytes_unchanged(&initial_bytes), true);

    // Adding a new recipient and confirming regenerates all recipients in one batch.
    c.case_form.offense_summary = "İkinci sürüm".into();
    let third_party = add_party(&mut c, PartyRoleCode::Magdur, "Can", "Demir");
    c.confirm_overwrite = true;
    assert!(c.generate_offers(), "message={}", c.message);
    assert!(c.overwrite_prompt.is_none());
    assert!(!c.confirm_overwrite);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 3);
    for original in &initial_docs {
        let current = docs.iter().find(|d| d.recipient_party_id == original.recipient_party_id).unwrap();
        assert_eq!(current.id, original.id);
        assert_eq!(current.docx_path, original.docx_path);
        assert_docx_record_valid(&store, current);
    }
    let new_record = docs.iter().find(|d| d.recipient_party_id == Some(third_party)).unwrap();
    assert_eq!(new_record.kind, "Teklif");
    assert_docx_record_valid(&store, new_record);
    let offers = store.list_offers(case_id).unwrap();
    assert_eq!(offers.len(), 3);
    for original in &initial_offers {
        let current = offers.iter().find(|o| o.recipient_party_id == original.recipient_party_id).unwrap();
        assert_eq!(current.id, original.id);
        assert_eq!(current.docx_path, original.docx_path);
    }
    assert!(offers.iter().any(|o| o.recipient_party_id == third_party));
    assert!(c.message.contains("3 teklif Word belgesi"), "message={}", c.message);
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("3 teklif Word belgesi"));
    let _ = (first_party, second_party);

    // A subsequent run without confirmation prompts for all three filing targets.
    assert!(!c.generate_offers());
    let prompt = c.take_overwrite_prompt().expect("second prompt expected");
    assert!(prompt.contains("Teklif-Formu-Deniz-Yılmaz.docx"), "{prompt}");
    assert!(prompt.contains("Teklif-Formu-Ece-Kaya.docx"), "{prompt}");
    assert!(prompt.contains("Teklif-Formu-Can-Demir.docx"), "{prompt}");
}

trait DocsBytesHelper {
    fn docs_bytes_unchanged(&self, expected: &[(String, Vec<u8>)]) -> bool;
}
impl DocsBytesHelper for Controller {
    fn docs_bytes_unchanged(&self, expected: &[(String, Vec<u8>)]) -> bool {
        expected.iter().all(|(path, bytes)| {
            fs::read(path).map(|current| current == *bytes).unwrap_or(false)
        })
    }
}

fn assert_docs_unchanged(
    store: &Store,
    case_id: Uuid,
    before: &[GeneratedDocumentRecord],
    bytes: &[(String, Vec<u8>)],
) {
    let current = store.list_documents(case_id).unwrap();
    assert_eq!(current.len(), before.len());
    for old in before {
        let new = current.iter().find(|d| d.id == old.id).unwrap();
        assert_eq!(new.docx_path, old.docx_path);
        assert_eq!(new.docx_sha256, old.docx_sha256);
        assert_eq!(new.pdf_path, old.pdf_path);
    }
    for (path, expected) in bytes {
        assert_eq!(&fs::read(path).unwrap(), expected, "bytes changed for {path}");
    }
}

#[test]
fn generate_report_validation_metadata_overwrite_and_detail_folder() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);

    // Missing report fields are validated before the party requirement.
    assert!(!c.generate_report());
    assert_eq!(c.error("ReportResult"), "Uzlaştırma sonucu seçin.");
    assert_eq!(c.error("ReportDateText"), "Tarih girin (GG.AA.YYYY).");
    assert_eq!(c.error("ReportPlace"), "Rapor yerini girin.");
    assert_eq!(c.selected_tab, 4);
    assert_eq!(c.first_invalid_target().unwrap().tab, 4);
    assert!(store.list_documents(case_id).unwrap().is_empty());
    assert!(c.last_document_result.is_none());

    // Valid report fields but no parties.
    set_valid_report(&mut c, "Taraflarla görüşmeler yapılmıştır.");
    assert!(!c.generate_report());
    assert_eq!(
        c.message,
        "Rapor için uzlaştırmacı ve en az bir taraf gereklidir."
    );
    assert!(store.list_documents(case_id).unwrap().is_empty());

    let _party = add_party(&mut c, PartyRoleCode::Musteki, "Deniz", "Yılmaz");
    open_saved(&mut c, case_id);
    set_valid_report(&mut c, "Taraflarla görüşmeler yapılmıştır.");
    assert!(c.generate_report(), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 1);
    let first_record = docs[0].clone();
    assert_eq!(first_record.kind, "Rapor");
    assert!(first_record.recipient_party_id.is_none());
    assert_eq!(
        Path::new(&first_record.docx_path).file_name().and_then(|n| n.to_str()),
        Some("Uzlastirma_Raporu.docx")
    );
    assert!(PathBuf::from(&first_record.docx_path)
        .parent()
        .unwrap()
        .ends_with("Rapor"));
    assert_docx_record_valid(&store, &first_record);
    assert!(
        c.message.contains("Uzlaştırma raporu Word") && c.message.contains("oluşturuldu."),
        "message={}",
        c.message
    );
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("Uzlaştırma raporu Word"));
    assert_eq!(
        c.document_result_folder.as_deref().map(PathBuf::from),
        Some(PathBuf::from(&c.case_folder_path))
    );
    assert!(c.overwrite_prompt.is_none());
    assert!(!c.confirm_overwrite);

    // Case metadata and report draft are synchronized with the generated report.
    let stored_case = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored_case.result, "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.");
    assert_eq!(stored_case.report_date, Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()));
    assert_eq!(stored_case.report_place, "Küçükçekmece");
    let draft = store.load_report(case_id).unwrap().unwrap();
    let report_id = draft.report.id;
    assert_eq!(draft.report.narrative, "Taraflarla görüşmeler yapılmıştır.");
    assert_eq!(draft.report.report_type, ReportType::WithoutPerformance);
    assert_eq!(draft.report.docx_path.as_deref(), Some(first_record.docx_path.as_str()));
    assert_eq!(draft.report.pdf_path, first_record.pdf_path);
    assert_eq!(draft.report.result, "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.");
    assert_eq!(c.report.as_ref().map(|r| r.id), Some(report_id));
    let first_bytes = fs::read(&first_record.docx_path).unwrap();

    // Invalid report date blocks generation before persisting either the draft or report file.
    c.case_form.report_date_text = "31.02.2026".into();
    c.report_form.narrative = "Kaydedilmemeli".into();
    assert!(!c.generate_report());
    assert_eq!(c.error("ReportDateText"), "Geçerli bir tarih girin (GG.AA.YYYY).");
    assert_eq!(fs::read(&first_record.docx_path).unwrap(), first_bytes);
    assert_eq!(store.list_documents(case_id).unwrap().len(), 1);
    assert_eq!(store.load_report(case_id).unwrap().unwrap().report.narrative, "Taraflarla görüşmeler yapılmıştır.");

    // Blank narrative is rejected and switches to the report tab.
    c.case_form.report_date_text = "19.11.2026".into();
    c.report_form.narrative = "   ".into();
    assert!(!c.generate_report());
    assert_eq!(c.selected_tab, 4);
    assert_eq!(c.message, "Rapor metnini girin. İşaretli alanı kontrol edin.");
    assert_eq!(fs::read(&first_record.docx_path).unwrap(), first_bytes);

    // Existing report without confirmation is not overwritten and history is preserved.
    c.reload_cases();
    assert!(c.open_case(case_id));
    set_valid_report(&mut c, "Güncellenmiş rapor anlatımı");
    assert!(!c.generate_report());
    let prompt = c.take_overwrite_prompt().expect("report overwrite prompt expected");
    assert!(prompt.contains("Uzlastirma_Raporu.docx"), "prompt={prompt}");
    assert!(c.message.is_empty());
    assert_eq!(fs::read(&first_record.docx_path).unwrap(), first_bytes);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].id, first_record.id);
    assert_eq!(docs[0].docx_sha256, first_record.docx_sha256);
    assert!(!c.confirm_overwrite);

    // Confirmed refresh reuses the document id, report id and path.
    c.confirm_overwrite = true;
    assert!(c.generate_report(), "message={}", c.message);
    assert!(c.overwrite_prompt.is_none());
    assert!(!c.confirm_overwrite);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 1);
    let refreshed = &docs[0];
    assert_eq!(refreshed.id, first_record.id);
    assert_eq!(refreshed.docx_path, first_record.docx_path);
    assert_docx_record_valid(&store, refreshed);
    let draft = store.load_report(case_id).unwrap().unwrap();
    assert_eq!(draft.report.id, report_id);
    assert_eq!(draft.report.narrative, "Güncellenmiş rapor anlatımı");
    assert_eq!(draft.report.docx_path.as_deref(), Some(refreshed.docx_path.as_str()));
    assert!(
        c.message.contains("Uzlaştırma raporu Word") && c.message.contains("oluşturuldu."),
        "message={}",
        c.message
    );
}

#[test]
fn extension_petition_validations_first_and_second_flow_updates_case_and_records() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);
    open_saved(&mut c, case_id);

    // Defaults and computed reference date.
    assert_eq!(c.additional_type_index, 0);
    assert_eq!(c.petition_type_index, 0);
    assert_eq!(c.petition_days_text(), "20");
    assert_eq!(c.petition_date_text(), "11.12.2026");
    assert_eq!(c.petition_deadline_label(), "Esas alınan son gün: 11.12.2026");
    assert_eq!(c.petition_reason(), "");
    assert!(c.can_work_with_petition());
    assert!(!c.is_petition_recorded(false));
    assert!(!c.is_petition_recorded(true));
    assert!(!c.show_remove_extension_action());
    assert!(!c.show_remove_first_extension_hint());

    // Second petition before the first is recorded.
    c.petition_type_index = 1;
    c.set_petition_days_text("10");
    c.set_petition_reason("İkinci gerekçe");
    assert!(!c.can_work_with_petition());
    assert!(!c.can_generate_additional_document());
    assert_eq!(c.additional_document_disabled_reason(), Some(ExtensionPetition::FIRST_REQUIRED));
    assert_eq!(c.petition_days_text(), "10");
    assert_eq!(c.petition_reason(), "İkinci gerekçe");
    assert!(!c.generate_additional_document());
    let detail = c.last_document_result.as_deref().unwrap_or("");
    assert!(detail.contains(ExtensionPetition::FIRST_REQUIRED), "detail={detail}");
    assert!(store.list_documents(case_id).unwrap().is_empty());
    assert_eq!(store.list_cases().unwrap()[0].extension1_enabled, false);

    // Invalid day counts and blank reason.
    c.petition_type_index = 0;
    c.set_petition_reason("Taraflara ulaşılamaması");
    c.set_petition_days_text("21");
    assert!(!c.generate_additional_document());
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("1-20"));
    c.set_petition_days_text("0");
    assert!(!c.generate_additional_document());
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("1-20"));
    c.set_petition_days_text("20");
    c.set_petition_reason("   ");
    assert!(!c.generate_additional_document());
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("gerekçesini"));
    assert!(store.list_documents(case_id).unwrap().is_empty());

    // First petition commits an edited case together with the document.
    c.set_petition_reason("Taraflara ulaşılamaması");
    c.case_form.offense_summary = "Güncel suç tanımı".into();
    assert!(c.generate_additional_document(), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 1);
    let first = docs[0].clone();
    assert_eq!(first.kind, ExtensionPetition::FIRST_KIND);
    assert!(first.recipient_party_id.is_none());
    assert_eq!(
        Path::new(&first.docx_path).file_name().and_then(|n| n.to_str()),
        Some("1-Ek-Sure-Talep-Dilekcesi.docx")
    );
    assert!(PathBuf::from(&first.docx_path)
        .parent()
        .unwrap()
        .ends_with("Ek Süre Dilekçeleri"));
    assert_docx_record_valid(&store, &first);
    assert!(
        c.message.contains("Birinci ek süre dilekçesi Word") && c.message.contains("oluşturuldu."),
        "message={}",
        c.message
    );
    let detail = c.last_document_result.as_deref().unwrap_or("");
    assert!(detail.contains("Birinci ek süre dilekçesi Word"), "detail={detail}");
    assert!(detail.contains("oluşturuldu."), "detail={detail}");
    assert!(detail.contains("Ek süre dosyanın süre hesabına işlendi."), "detail={detail}");
    let stored_case = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert!(stored_case.extension1_enabled);
    assert_eq!(stored_case.extension1_date, Some(NaiveDate::from_ymd_opt(2026, 12, 11).unwrap()));
    assert_eq!(stored_case.extension1_days, 20);
    assert_eq!(stored_case.extension1_reason, "Taraflara ulaşılamaması");
    assert!(!stored_case.extension2_enabled);
    assert_eq!(stored_case.offense_summary, "Güncel suç tanımı");
    assert!(c.case_form.extension1_enabled);
    assert!(c.is_petition_recorded(false));
    assert!(c.show_remove_extension_action());
    assert_eq!(
        c.document_result_folder.as_deref().map(PathBuf::from),
        Some(PathBuf::from(&c.case_folder_path))
    );
    let log = PathBuf::from(&c.case_folder_path).join("Belge_Uretim_Ayrintilari.txt");
    let log_text = fs::read_to_string(&log).expect("detail log missing");
    assert!(log_text.contains("Ek süre dosyanın süre hesabına işlendi."), "log={log_text}");
    let first_bytes = fs::read(&first.docx_path).unwrap();

    // Second petition uses the recorded first duration for its date and does not touch the first file.
    c.petition_type_index = 1;
    assert!(c.can_work_with_petition());
    assert_eq!(c.petition_date_text(), "31.12.2026");
    assert_eq!(c.petition_deadline_label(), "Esas alınan son gün: 31.12.2026");
    // extension2_days_text was written earlier while testing the blocked second petition.
    assert_eq!(c.petition_days_text(), "10");
    c.set_petition_days_text("10");
    c.set_petition_reason("İkinci gerekçe");
    assert!(c.generate_additional_document(), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 2);
    let second = docs.iter().find(|d| d.kind == ExtensionPetition::SECOND_KIND).unwrap().clone();
    assert_eq!(
        Path::new(&second.docx_path).file_name().and_then(|n| n.to_str()),
        Some("2-Ek-Sure-Talep-Dilekcesi.docx")
    );
    assert_docx_record_valid(&store, &second);
    assert_eq!(fs::read(&first.docx_path).unwrap(), first_bytes);
    assert!(
        c.message.contains("İkinci ek süre dilekçesi Word") && c.message.contains("oluşturuldu."),
        "message={}",
        c.message
    );
    let stored_case = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert!(stored_case.extension2_enabled);
    assert_eq!(stored_case.extension2_date, Some(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()));
    assert_eq!(stored_case.extension2_days, 10);
    assert_eq!(stored_case.extension2_reason, "İkinci gerekçe");
    assert_eq!(stored_case.extension1_days, 20);
    assert!(c.case_form.extension2_enabled);
    assert!(c.show_remove_extension_action());
    assert!(!c.show_remove_first_extension_hint());
    c.petition_type_index = 0;
    assert!(!c.show_remove_extension_action(), "first cannot be removed while second exists");
    assert!(c.show_remove_first_extension_hint());
}

#[test]
fn extension_petition_overwrite_corrections_and_removal_order() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);
    open_saved(&mut c, case_id);
    c.additional_type_index = 0;
    c.petition_type_index = 0;
    c.set_petition_days_text("20");
    c.set_petition_reason("İlk gerekçe");
    assert!(c.generate_additional_document(), "message={}", c.message);
    let first = store.list_documents(case_id).unwrap().into_iter().next().unwrap();
    let first_bytes = fs::read(&first.docx_path).unwrap();

    // Correcting the recorded first extension asks for overwrite confirmation and
    // a refusal leaves the stored period and document untouched.
    c.set_petition_days_text("15");
    c.set_petition_reason("Düzeltilmiş gerekçe");
    assert!(!c.generate_additional_document());
    let prompt = c.take_overwrite_prompt().expect("petition overwrite prompt expected");
    assert!(prompt.contains("1-Ek-Sure-Talep-Dilekcesi.docx"), "prompt={prompt}");
    assert!(c.message.is_empty());
    assert!(c.last_document_result.is_none());
    assert!(!c.confirm_overwrite);
    assert_eq!(fs::read(&first.docx_path).unwrap(), first_bytes);
    let stored_case = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored_case.extension1_days, 20);
    assert_eq!(stored_case.extension1_reason, "İlk gerekçe");
    assert_eq!(store.list_documents(case_id).unwrap().len(), 1);

    // Confirmed correction reuses the record id/path and commits updated case fields.
    c.confirm_overwrite = true;
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(!c.confirm_overwrite);
    assert!(c.overwrite_prompt.is_none());
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 1);
    let corrected = docs[0].clone();
    assert_eq!(corrected.id, first.id);
    assert_eq!(corrected.docx_path, first.docx_path);
    assert_docx_record_valid(&store, &corrected);
    let stored_case = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored_case.extension1_days, 15);
    assert_eq!(stored_case.extension1_reason, "Düzeltilmiş gerekçe");
    assert_eq!(stored_case.extension1_date, Some(NaiveDate::from_ymd_opt(2026, 12, 11).unwrap()));
    let corrected_bytes = fs::read(&corrected.docx_path).unwrap();

    // Second petition uses the unsaved in-form first duration for its reference date.
    c.petition_type_index = 1;
    assert_eq!(c.petition_date_text(), "26.12.2026");
    c.set_petition_days_text("10");
    c.set_petition_reason("İkinci gerekçe");
    assert!(c.generate_additional_document(), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 2);
    let second = docs.iter().find(|d| d.kind == ExtensionPetition::SECOND_KIND).unwrap().clone();
    assert_docx_record_valid(&store, &second);
    assert_eq!(fs::read(&corrected.docx_path).unwrap(), corrected_bytes);
    let stored_case = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored_case.extension1_days, 15);
    assert!(stored_case.extension2_enabled);
    assert_eq!(stored_case.extension2_date, Some(NaiveDate::from_ymd_opt(2026, 12, 26).unwrap()));
    assert_eq!(stored_case.extension2_days, 10);
    assert_eq!(stored_case.extension2_reason, "İkinci gerekçe");
    let second_bytes = fs::read(&second.docx_path).unwrap();

    // Correcting the second extension also honors overwrite confirmation.
    c.set_petition_days_text("7");
    c.set_petition_reason("İkinci düzeltme");
    assert!(!c.generate_additional_document());
    let prompt = c.take_overwrite_prompt().expect("second overwrite prompt expected");
    assert!(prompt.contains("2-Ek-Sure-Talep-Dilekcesi.docx"), "prompt={prompt}");
    assert_eq!(fs::read(&second.docx_path).unwrap(), second_bytes);
    assert_eq!(
        store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap().extension2_days,
        10
    );
    c.confirm_overwrite = true;
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(!c.confirm_overwrite);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 2);
    let second_updated = docs.iter().find(|d| d.kind == ExtensionPetition::SECOND_KIND).unwrap();
    assert_eq!(second_updated.id, second.id);
    assert_eq!(second_updated.docx_path, second.docx_path);
    assert_docx_record_valid(&store, second_updated);
    assert_eq!(fs::read(&corrected.docx_path).unwrap(), corrected_bytes);
    let stored_case = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored_case.extension2_days, 7);
    assert_eq!(stored_case.extension2_reason, "İkinci düzeltme");
    assert_eq!(stored_case.extension2_date, Some(NaiveDate::from_ymd_opt(2026, 12, 26).unwrap()));
    let second_bytes = fs::read(&second.docx_path).unwrap();

    // Removing the first while the second exists is refused without changes.
    c.petition_type_index = 0;
    assert!(!c.remove_recorded_extension());
    assert_eq!(
        c.message,
        "Birinci ek süreyi kaldırmadan önce ikinci ek süreyi kaldırın."
    );
    assert_eq!(store.list_cases().unwrap()[0].extension1_enabled, true);

    // Removing the second resets only second-extension fields and preserves documents.
    c.petition_type_index = 1;
    assert!(c.remove_recorded_extension());
    assert_eq!(c.message, "İkinci ek süre kaldırıldı. Mevcut dilekçeler korundu.");
    let stored_case = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert!(stored_case.extension1_enabled);
    assert!(!stored_case.extension2_enabled);
    assert!(stored_case.extension2_date.is_none());
    assert_eq!(stored_case.extension2_days, ExtensionPetition::DEFAULT_DAYS);
    assert!(stored_case.extension2_reason.is_empty());
    assert!(!c.case_form.extension2_enabled);
    assert_eq!(c.case_form.extension2_days_text, "20");
    assert!(c.case_form.extension2_date_text.is_empty());
    assert!(c.case_form.extension2_reason.is_empty());
    assert_eq!(store.list_documents(case_id).unwrap().len(), 2);
    assert!(
        fs::read(&second.docx_path).unwrap() == second_bytes,
        "second document file changed on removal"
    );
    c.petition_type_index = 0;
    assert!(c.show_remove_extension_action());
    assert!(!c.show_remove_first_extension_hint());

    // Removing the first resets its form fields, keeps documents intact and cannot repeat.
    assert!(c.remove_recorded_extension());
    assert_eq!(c.message, "Birinci ek süre kaldırıldı. Mevcut dilekçeler korundu.");
    let stored_case = store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert!(!stored_case.extension1_enabled);
    assert!(stored_case.extension1_date.is_none());
    assert_eq!(stored_case.extension1_days, ExtensionPetition::DEFAULT_DAYS);
    assert!(stored_case.extension1_reason.is_empty());
    assert!(!c.case_form.extension1_enabled);
    assert_eq!(c.case_form.extension1_days_text, "20");
    assert!(c.case_form.extension1_date_text.is_empty());
    assert!(c.case_form.extension1_reason.is_empty());
    assert!(!c.remove_recorded_extension());
    assert!(!c.show_remove_extension_action());
    assert!(c.can_work_with_petition() && c.petition_type_index == 0);
    c.petition_type_index = 1;
    assert!(!c.can_work_with_petition(), "second requires recorded first after removal");
    assert_eq!(store.list_documents(case_id).unwrap().len(), 2);
}

#[test]
fn supplementary_index_helpers_validation_and_document_generation_flow() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);
    open_saved(&mut c, case_id);

    // Index mapping and clamping.
    assert_eq!(c.current_supplementary_type(), SupplementaryDocumentType::Notice);
    assert!(!c.is_supplementary_service());
    c.set_additional_type_index(1);
    assert_eq!(c.current_supplementary_type(), SupplementaryDocumentType::Notice);
    assert!(!c.is_supplementary_service());
    c.set_additional_type_index(2);
    assert_eq!(c.current_supplementary_type(), SupplementaryDocumentType::Segbis);
    c.set_additional_type_index(3);
    assert_eq!(c.current_supplementary_type(), SupplementaryDocumentType::Rogatory);
    c.set_additional_type_index(4);
    assert_eq!(c.current_supplementary_type(), SupplementaryDocumentType::Service);
    assert!(c.is_supplementary_service());
    c.set_additional_type_index(9);
    assert_eq!(c.additional_type_index, 4, "out-of-range index ignored");
    assert_eq!(EXTRA_DOC_TYPES.len(), 5);
    assert_eq!(c.supplementary_service_summary(), "Bu dosyada henüz taraf yok.");
    c.set_additional_type_index(0);
    assert!(!c.is_supplementary_service());

    // Add two same-named parties through the controller.
    add_party(&mut c, PartyRoleCode::Musteki, "Ali", "Veli");
    add_party(&mut c, PartyRoleCode::Magdur, "Ali", "Veli");
    assert_eq!(c.parties.len(), 2);
    let first_party = c.parties[0].clone();
    let second_party = c.parties[1].clone();
    assert_eq!(first_party.first_name, "Ali");
    assert_eq!(second_party.first_name, "Ali");

    // Service selection summary ignores foreign ids.
    c.set_additional_type_index(4);
    assert_eq!(c.supplementary_service_summary(), "Tebligatta yer alacak tarafları seçin.");
    c.service_selected.insert(first_party.id);
    c.service_selected.insert(Uuid::new_v4());
    assert_eq!(c.supplementary_service_summary(), "1 taraf seçildi. Adresleri tek dilekçede yer alacak.");
    c.service_selected.insert(second_party.id);
    assert_eq!(c.supplementary_service_summary(), "2 taraf seçildi. Adresleri tek dilekçede yer alacak.");

    // can_generate_additional_document gates each document type and explains why.
    c.set_additional_type_index(0);
    assert!(c.can_generate_additional_document());
    assert_eq!(c.additional_document_disabled_reason(), None);
    c.set_additional_type_index(1);
    c.supplementary_party_id = None;
    assert!(!c.can_generate_additional_document());
    assert_eq!(c.additional_document_disabled_reason(), Some("Önce taraf seçin."));
    c.supplementary_party_id = Some(first_party.id);
    assert!(c.can_generate_additional_document());
    c.set_additional_type_index(4);
    c.service_selected.clear();
    assert!(!c.can_generate_additional_document());
    assert_eq!(c.additional_document_disabled_reason(), Some("Önce taraf seçin."));
    c.service_selected.insert(Uuid::new_v4());
    assert!(!c.can_generate_additional_document());
    assert_eq!(c.additional_document_disabled_reason(), Some("Önce taraf seçin."));
    c.service_selected.insert(first_party.id);
    assert!(c.can_generate_additional_document());
    assert_eq!(c.additional_document_disabled_reason(), None);

    // Validation failures produce actionable details and no documents.
    c.set_additional_type_index(1);
    c.supplementary_party_id = None;
    assert!(!c.generate_additional_document());
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("Bu dosyadan bir taraf seçin."));
    c.supplementary_party_id = Some(Uuid::new_v4());
    assert!(!c.generate_additional_document());
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("Bu dosyadan bir taraf seçin."));
    c.set_additional_type_index(4);
    c.service_selected.clear();
    assert!(!c.generate_additional_document());
    assert!(c.last_document_result.as_deref().unwrap_or("").contains("Tebligat için en az bir taraf seçin."));
    c.service_selected.insert(Uuid::new_v4());
    assert!(!c.generate_additional_document());
    assert!(store.list_documents(case_id).unwrap().is_empty());

    // Notice for the first party.
    c.set_additional_type_index(1);
    c.supplementary_party_id = Some(first_party.id);
    c.supplementary_prison = "Silivri Cezaevi".into();
    c.supplementary_authority = "Ankara".into();
    assert!(c.generate_additional_document(), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 1);
    let first_doc = docs[0].clone();
    assert_eq!(first_doc.kind, "MuhtiraMektup");
    assert_eq!(first_doc.recipient_party_id, Some(first_party.id));
    assert_eq!(
        Path::new(&first_doc.docx_path).file_name().and_then(|n| n.to_str()),
        Some("Muhtira-Mektubu-Ali-Veli.docx")
    );
    assert!(PathBuf::from(&first_doc.docx_path).parent().unwrap().ends_with("Ek Belgeler"));
    assert_docx_record_valid(&store, &first_doc);
    assert!(
        c.message.contains("Muhtıra mektubu Word") && c.message.contains("oluşturuldu."),
        "message={}",
        c.message
    );
    assert_eq!(
        c.document_result_folder.as_deref().map(PathBuf::from),
        Some(PathBuf::from(&c.case_folder_path))
    );
    assert!(c.overwrite_prompt.is_none());
    let first_doc_bytes = fs::read(&first_doc.docx_path).unwrap();

    // Same-named second party gets a suffixed file without prompting or touching the first.
    c.supplementary_party_id = Some(second_party.id);
    assert!(c.generate_additional_document(), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 2);
    let second_doc = docs
        .iter()
        .find(|d| d.recipient_party_id == Some(second_party.id))
        .unwrap()
        .clone();
    assert_eq!(second_doc.kind, "MuhtiraMektup");
    assert_eq!(
        Path::new(&second_doc.docx_path).file_name().and_then(|n| n.to_str()),
        Some("Muhtira-Mektubu-Ali-Veli-2.docx")
    );
    assert_docx_record_valid(&store, &second_doc);
    assert_eq!(fs::read(&first_doc.docx_path).unwrap(), first_doc_bytes);
    assert!(c.overwrite_prompt.is_none());
    let second_doc_bytes = fs::read(&second_doc.docx_path).unwrap();

    // Regenerating the first party asks for confirmation; refusal preserves both files.
    c.supplementary_party_id = Some(first_party.id);
    c.case_form.offense_summary = "Değişti".into();
    assert!(!c.generate_additional_document());
    let prompt = c.take_overwrite_prompt().expect("notice overwrite prompt expected");
    assert!(prompt.contains("Muhtira-Mektubu-Ali-Veli.docx"), "prompt={prompt}");
    assert_eq!(fs::read(&first_doc.docx_path).unwrap(), first_doc_bytes);
    assert_eq!(fs::read(&second_doc.docx_path).unwrap(), second_doc_bytes);
    assert_eq!(store.list_documents(case_id).unwrap().len(), 2);
    assert!(!c.confirm_overwrite);
    c.confirm_overwrite = true;
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(!c.confirm_overwrite);
    assert!(c.overwrite_prompt.is_none());
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 2);
    let refreshed = docs.iter().find(|d| d.recipient_party_id == Some(first_party.id)).unwrap();
    assert_eq!(refreshed.id, first_doc.id);
    assert_eq!(refreshed.docx_path, first_doc.docx_path);
    assert_docx_record_valid(&store, refreshed);
    assert_eq!(fs::read(&second_doc.docx_path).unwrap(), second_doc_bytes);

    // SEGBİS and İstinabe petitions for both parties.
    c.set_additional_type_index(2);
    c.supplementary_party_id = Some(first_party.id);
    assert!(c.generate_additional_document(), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    let segbis = docs.iter().find(|d| d.kind == "SegbisDilekce").unwrap().clone();
    assert_eq!(segbis.recipient_party_id, Some(first_party.id));
    assert_eq!(
        Path::new(&segbis.docx_path).file_name().and_then(|n| n.to_str()),
        Some("SEGBIS-Dilekcesi-Ali-Veli.docx")
    );
    assert_docx_record_valid(&store, &segbis);
    assert!(
        c.message.contains("SEGBİS dilekçesi Word") && c.message.contains("oluşturuldu."),
        "message={}",
        c.message
    );

    c.set_additional_type_index(3);
    c.supplementary_party_id = Some(second_party.id);
    assert!(c.generate_additional_document(), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    let rogatory = docs.iter().find(|d| d.kind == "IstinabeDilekcesi").unwrap().clone();
    assert_eq!(rogatory.recipient_party_id, Some(second_party.id));
    assert_eq!(
        Path::new(&rogatory.docx_path).file_name().and_then(|n| n.to_str()),
        Some("Istinabe-Dilekcesi-Ali-Veli.docx")
    );
    assert_docx_record_valid(&store, &rogatory);
    assert!(
        c.message.contains("İstinabe dilekçesi Word") && c.message.contains("oluşturuldu."),
        "message={}",
        c.message
    );

    // Service request for both selected parties is a single recipient-less record.
    c.set_additional_type_index(4);
    c.service_selected.clear();
    c.service_selected.insert(first_party.id);
    c.service_selected.insert(second_party.id);
    assert!(c.generate_additional_document(), "message={}", c.message);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 5);
    let service_doc = docs.iter().find(|d| d.kind == "TebligatTalebi").unwrap().clone();
    assert!(service_doc.recipient_party_id.is_none());
    assert_eq!(
        Path::new(&service_doc.docx_path).file_name().and_then(|n| n.to_str()),
        Some("Tebligat-Talebi.docx")
    );
    assert_docx_record_valid(&store, &service_doc);
    assert!(
        c.message.contains("Tebligat talebi Word") && c.message.contains("oluşturuldu."),
        "message={}",
        c.message
    );
    let service_bytes = fs::read(&service_doc.docx_path).unwrap();

    // Service regeneration obeys overwrite confirmation and reuses the record.
    assert!(!c.generate_additional_document());
    let prompt = c.take_overwrite_prompt().expect("service overwrite prompt expected");
    assert!(prompt.contains("Tebligat-Talebi.docx"), "prompt={prompt}");
    assert_eq!(fs::read(&service_doc.docx_path).unwrap(), service_bytes);
    c.confirm_overwrite = true;
    assert!(c.generate_additional_document(), "message={}", c.message);
    assert!(!c.confirm_overwrite);
    let docs = store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 5);
    let refreshed_service = docs.iter().find(|d| d.kind == "TebligatTalebi").unwrap();
    assert_eq!(refreshed_service.id, service_doc.id);
    assert_eq!(refreshed_service.docx_path, service_doc.docx_path);
    assert_docx_record_valid(&store, refreshed_service);
    assert!(c.can_generate_additional_document());
    assert_eq!(c.current_supplementary_type(), SupplementaryDocumentType::Service);
}

#[test]
fn backup_controller_manual_automatic_restore_confirmation_and_failures() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    let case_id = add_valid_case(&mut c);
    let _party = add_party(&mut c, PartyRoleCode::Musteki, "Deniz", "Yılmaz");
    let folder = PathBuf::from(&c.case_folder_path);
    fs::write(folder.join("belge.txt"), b"ilk").unwrap();

    // Backup view state.
    c.open_backups();
    assert!(c.is_backup_visible);
    assert!(!c.is_case_editor_visible);
    assert!(!c.is_dashboard_visible());
    assert_eq!(c.current_location(), "Yedekleme");
    assert_eq!(c.message, "");
    let existing_zips = count_zips(store.backup_directory());
    assert_eq!(c.backup_items.len(), existing_zips);

    // Marker text behavior with old, missing and invalid markers.
    let marker = store.backup_directory().join("last-auto-backup.txt");
    fs::write(&marker, (Utc::now() - Duration::days(8)).to_rfc3339()).unwrap();
    c.refresh_backups();
    assert!(c.last_automatic_backup.is_some());
    assert!(c.last_automatic_backup_text().starts_with("Son otomatik yedek: "));
    assert_eq!(c.next_automatic_backup_text(), "Otomatik yedek, uygulama açıkken alınır.");
    fs::remove_file(&marker).unwrap();
    c.refresh_backups();
    assert!(c.last_automatic_backup.is_none());
    assert_eq!(c.last_automatic_backup_text(), "Henüz otomatik yedek alınmadı.");
    assert_eq!(
        c.next_automatic_backup_text(),
        "Otomatik yedek, uygulama açıkken alınır."
    );
    fs::write(&marker, "bozuk").unwrap();
    c.refresh_backups();
    assert!(c.last_automatic_backup.is_none());

    // Manual backups create unique archives and refresh the list/summary.
    let before_manual = count_zips(store.backup_directory());
    c.manual_backup();
    assert_eq!(c.message, "Yedek oluşturuldu.");
    assert_eq!(c.message_kind, MessageKind::Success);
    let first_archive = c.backup_items.iter().find(|item| item.kind == uzlastirma_persistence::backup::BackupKind::Manual).unwrap().full_path.clone();
    assert!(Path::new(&first_archive).is_file());
    assert_eq!(count_zips(store.backup_directory()), before_manual + 1);
    assert_eq!(c.backup_items.len(), before_manual + 1);
    c.manual_backup();
    assert_eq!(count_zips(store.backup_directory()), before_manual + 2);
    let second_archive = c.backup_items.iter().find(|item| {
        item.kind == uzlastirma_persistence::backup::BackupKind::Manual && item.full_path != first_archive
    }).unwrap().full_path.clone();
    assert_ne!(first_archive, second_archive);
    assert!(c.backup_items.iter().all(|item| !item.file_name.is_empty()));
    assert!(c.backup_items.iter().all(|item| item.size_text.ends_with(" KB") || item.size_text.ends_with(" MB") || item.size_text.ends_with(" B")));
    assert!(c.backup_items.iter().all(|item| item.created_text.len() >= 10));
    let summary = c.backup_summary();
    assert!(summary.contains("Haftalık otomatik yedekleme"));
    assert!(summary.contains(&format!("{} yedek", c.backup_items.len())));
    assert!(summary.contains(&store.backup_directory().to_string_lossy().to_string()));

    // Automatic backup: removing the marker makes the controller due; a second call is a no-op.
    fs::remove_file(&marker).unwrap();
    let before_auto = count_zips(store.backup_directory());
    c.run_automatic_backup();
    assert_eq!(count_zips(store.backup_directory()), before_auto + 1);
    assert!(marker.is_file());
    assert!(c.last_automatic_backup.is_some());
    assert!(c.last_automatic_backup_text().starts_with("Son otomatik yedek: "));
    assert!(c.next_automatic_backup_text().starts_with("Sonraki kontrol: "), "{}", c.next_automatic_backup_text());
    let after_auto = count_zips(store.backup_directory());
    let items_after_auto = c.backup_items.len();
    c.run_automatic_backup();
    assert_eq!(count_zips(store.backup_directory()), after_auto);
    assert_eq!(c.backup_items.len(), items_after_auto);
    assert!(c.last_automatic_backup.is_some());

    // Restore validation: missing path gives a message without asking for confirmation.
    c.set_backup_archive_path(&store.backup_directory().join("olmayan.zip").to_string_lossy());
    assert!(c.prepare_restore_backup().is_none());
    assert_eq!(c.message, "Yedek dosyası bulunamadı.");
    c.set_backup_archive_path("");
    assert!(c.prepare_restore_backup().is_none());
    assert_eq!(c.message, "Geri yüklenecek yedeği seçin.");

    // Bozuk yedek için onay açılmaz ve mevcut durum korunur.
    let corrupt = store.backup_directory().join("bozuk-yedek.zip");
    fs::write(&corrupt, b"not a zip").unwrap();
    c.set_backup_archive_path(&corrupt.to_string_lossy());
    assert!(c.prepare_restore_backup().is_none());
    assert!(!c.confirm_restore_backup());
    assert_eq!(c.message, "Yedek dosyası bozuk veya eksik.");
    assert!(c.current_case.is_some());
    assert_eq!(store.list_cases().unwrap().len(), 1);
    fs::remove_file(&corrupt).unwrap();

    // Successful two-step restore (quoted path accepted) restores data, creates a safety
    // backup, clears editor state and reloads the profile.
    c.case_form.conciliation_no = "2026/999".into();
    assert!(c.save_case());
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/999");
    c.set_backup_archive_path(&format!("\"{}\"", first_archive));
    let preview = c.prepare_restore_backup().unwrap();
    assert!(preview.file_count >= 2);
    assert!(preview.confirmation_text().contains("Önce güvenlik yedeği alınacak."));
    assert!(c.message.is_empty());
    // Setting the same path again does not reset the pending confirmation.
    c.set_backup_archive_path(&format!("\"{}\"", first_archive));
    let before_restore_zips = count_zips(store.backup_directory());
    assert!(c.confirm_restore_backup(), "message={}", c.message);
    assert_eq!(c.message, "Yedek geri yüklendi. Önceki kayıtlar güvenlik yedeğinde.");
    assert_eq!(count_zips(store.backup_directory()), before_restore_zips + 1);
    assert!(c.backup_items.iter().any(|item| item.kind == uzlastirma_persistence::backup::BackupKind::Safety));
    assert!(c.is_backup_visible);
    assert!(!c.is_case_editor_visible);
    assert!(!c.is_first_run);
    assert_eq!(c.current_location(), "Yedekleme");
    assert!(c.current_case.is_none());
    assert!(c.report.is_none());
    assert!(c.parties.is_empty());
    assert!(c.offers.is_empty());
    assert!(c.documents.is_empty());
    assert_eq!(c.profile.as_ref().map(|p| p.full_name.as_str()), Some("Ayşe Uzlaştırmacı"));
    assert_eq!(c.profile_form.full_name, "Ayşe Uzlaştırmacı");
    assert_eq!(store.list_cases().unwrap().len(), 1);
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/001");
    assert_eq!(store.list_parties(store.list_cases().unwrap()[0].id).unwrap().len(), 1);
    assert!(c.backup_items.len() >= 2);

    // A fresh backup of a mutated state is used to verify confirmation reset rules.
    let restored_case = store.list_cases().unwrap()[0].clone();
    let mut mutated = restored_case.clone();
    mutated.conciliation_no = "2026/600".into();
    store.save_case(&mutated).unwrap();
    let mutated_archive = store.create_manual_backup().archive_path.unwrap();

    // Changing the archive path resets a pending confirmation.
    c.set_backup_archive_path(&mutated_archive);
    assert!(c.prepare_restore_backup().is_some());
    c.set_backup_archive_path(&first_archive);
    assert!(!c.confirm_restore_backup(), "path change must require a fresh confirmation");
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/600");
    // Choosing a backup file also resets pending confirmation even for the same path.
    assert!(c.prepare_restore_backup().is_some());
    c.choose_backup_file(&first_archive);
    assert_eq!(c.backup_archive_path, first_archive);
    assert!(!c.confirm_restore_backup(), "choose_backup_file must reset confirmation");
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/600");
    // Confirming now executes the restore.
    assert!(c.prepare_restore_backup().is_some());
    assert!(c.confirm_restore_backup(), "message={}", c.message);
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/001");

    // Confirmation is bound to the archive hash: swapping the file behind the same path
    // invalidates the approval and asks again without touching the live data.
    let mut hash_state = store.list_cases().unwrap()[0].clone();
    hash_state.conciliation_no = "2026/777".into();
    store.save_case(&hash_state).unwrap();
    let hash_path = store.backup_directory().join("hash-test.zip");
    fs::copy(&mutated_archive, &hash_path).unwrap();
    c.set_backup_archive_path(&hash_path.to_string_lossy());
    assert!(c.prepare_restore_backup().is_some());
    // Overwrite the archive content with a different valid backup before confirming.
    fs::copy(&first_archive, &hash_path).unwrap();
    assert!(!c.confirm_restore_backup(), "changed archive bytes must invalidate confirmation");
    assert_eq!(c.message, "Yedek değişti. Geri yükleme özetini yeniden açın.");
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/777");
    assert!(c.prepare_restore_backup().is_some());
    assert!(c.confirm_restore_backup(), "message={}", c.message);
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/001");
    let _ = (second_archive, second_copy_placeholder(), case_id);
}

fn second_copy_placeholder() {}

fn count_zips(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("zip"))
                .count()
        })
        .unwrap_or(0)
}

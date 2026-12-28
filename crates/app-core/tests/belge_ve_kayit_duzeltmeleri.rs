//! Teklif yenileme, rapor türü ve tek işlem kayıt regresyonları.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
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

fn workspace() -> (TempDir, Controller) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Arc::new(Store::attach_portable(&base).unwrap());
    let mut c = Controller::new(store, templates_dir());
    assert!(c.data_error.is_none(), "{:?}", c.data_error);
    c.profile_form.full_name = "Örnek Uzlaştırmacı".into();
    c.profile_form.tc_kimlik_no = "01234567890".into();
    c.profile_form.registry_no = "12345".into();
    assert!(c.save_profile(), "{}", c.message);
    (dir, c)
}

fn fill_case(c: &mut Controller, number: &str) {
    c.new_case();
    c.case_form.agency_name = "Örnek Kurum".into();
    c.case_form.conciliation_no = number.into();
    c.case_form.investigation_no = "2026/100".into();
    c.case_form.offense_summary = "Örnek suç".into();
    c.case_form.process_start_date_text = "11.11.2026".into();
}

fn add_party(c: &mut Controller, first: &str, tc: &str) {
    c.reset_party_form();
    c.party_form.first_name = first.into();
    c.party_form.last_name = "Örnek".into();
    c.party_form.tc_kimlik_no = tc.into();
    assert!(c.add_party(), "{}", c.message);
}

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

fn docx_text(path: &Path) -> String {
    let bytes = fs::read(path).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    archive
        .by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    let mut out = String::new();
    let mut i = 0usize;
    while i < xml.len() {
        let Some(rel_start) = xml[i..].find('<') else { break };
        let start = i + rel_start;
        let Some(rel_end) = xml[start..].find('>') else { break };
        let end = start + rel_end + 1;
        let tag = &xml[start..end];
        if tag.starts_with("</w:p") {
            out.push('\n');
        }
        if (tag.starts_with("<w:t>") || tag.starts_with("<w:t ")) && !tag.ends_with("/>") {
            if let Some(close) = xml[end..].find("</w:t>") {
                let raw = &xml[end..end + close];
                let decoded = raw
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&");
                out.push_str(&decoded);
                i = end + close + 6;
                continue;
            }
        }
        i = end;
    }
    out
}

fn pdf_text(path: &Path) -> Option<String> {
    let output = Command::new("pdftotext")
        .args(["-enc", "UTF-8", path.to_str()?, "-"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).replace('\u{feff}', ""))
}

#[test]
fn teklif_yeniden_uretimi_alanlari_korur_ve_uretim_sirasindaki_yaniti_ezmez() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/704");
    assert!(c.save_case(), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    add_party(&mut c, "Deniz", "10000000008");
    add_party(&mut c, "Ece", "10000000016");
    add_party(&mut c, "Can", "10000000024");
    let parties = c.parties.clone();
    assert!(c.generate_offers(), "{}", c.message);
    let docs_before = c.documents.clone();
    let first_doc_id = docs_before
        .iter()
        .find(|d| d.recipient_party_id == Some(parties[0].id))
        .unwrap()
        .id;
    let initial = c.store.list_offers(case_id).unwrap();
    assert_eq!(initial.len(), 3);
    assert!(initial.iter().all(|offer| offer.offer_date.is_none()), "yeni teklif tarihi uydurulmamalı");

    let created = Utc::now() - Duration::minutes(30);
    let mut first = initial.iter().find(|o| o.recipient_party_id == parties[0].id).unwrap().clone();
    first.offer_date = Some(date(2026, 11, 11));
    first.response_date = Some(date(2026, 11, 13));
    first.status = OfferStatus::Accepted;
    first.updated_at = created + Duration::minutes(5);
    c.store.save_offer(&first).unwrap();

    let mut second = initial.iter().find(|o| o.recipient_party_id == parties[1].id).unwrap().clone();
    second.offer_date = None;
    second.response_date = Some(date(2026, 11, 12));
    second.status = OfferStatus::Rejected;
    second.updated_at = created + Duration::minutes(6);
    c.store.save_offer(&second).unwrap();

    let mut third = initial.iter().find(|o| o.recipient_party_id == parties[2].id).unwrap().clone();
    third.offer_date = Some(date(2026, 11, 14));
    third.response_date = None;
    third.status = OfferStatus::NoResponse;
    third.updated_at = created + Duration::minutes(7);
    c.store.save_offer(&third).unwrap();

    // Aynı alıcı için daha eski ikinci bir teklif satırı son seçimi karıştırmamalı.
    let older_duplicate = Offer {
        id: Uuid::new_v4(),
        case_id,
        recipient_party_id: parties[0].id,
        offer_date: Some(date(2026, 10, 1)),
        response_date: None,
        status: OfferStatus::Draft,
        selected_role_code: parties[0].role_code,
        docx_path: None,
        pdf_path: None,
        created_at: created - Duration::days(10),
        updated_at: created - Duration::days(10),
        ..Default::default()
    };
    c.store.save_offer(&older_duplicate).unwrap();
    c.reload_cases();
    assert!(c.open_case(case_id));

    // Hazırlıktan sonra gelen güncel yanıtı ve boş teklif tarihini üretim ezmemeli.
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap_or_else(|| panic!("{}", c.message));
    let mut changed_first = first.clone();
    changed_first.response_date = Some(date(2026, 11, 20));
    changed_first.status = OfferStatus::Accepted;
    changed_first.updated_at = Utc::now();
    c.store.save_offer(&changed_first).unwrap();
    let mut changed_second = second.clone();
    changed_second.response_date = Some(date(2026, 11, 21));
    changed_second.status = OfferStatus::Accepted;
    changed_second.updated_at = Utc::now();
    c.store.save_offer(&changed_second).unwrap();

    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    assert!(c.finish_generation(result, &cancelled), "{}", c.message);

    let after = c.store.list_offers(case_id).unwrap();
    let after_first = after.iter().find(|o| o.id == first.id).unwrap();
    assert_eq!(after_first.offer_date, Some(date(2026, 11, 11)));
    assert_eq!(after_first.response_date, Some(date(2026, 11, 20)), "üretim sırasındaki yeni yanıt korunmalı");
    assert_eq!(after_first.status, OfferStatus::Accepted);
    assert_eq!(after_first.created_at, first.created_at);
    assert_eq!(after.iter().filter(|o| o.recipient_party_id == parties[0].id).count(), 2);
    assert_eq!(after.iter().find(|o| o.id == older_duplicate.id).unwrap().offer_date, Some(date(2026, 10, 1)));

    let after_second = after.iter().find(|o| o.id == second.id).unwrap();
    assert_eq!(after_second.offer_date, None, "boş teklif tarihi korunmalı");
    assert_eq!(after_second.response_date, Some(date(2026, 11, 21)));
    assert_eq!(after_second.status, OfferStatus::Accepted);
    assert_eq!(after_second.created_at, second.created_at);

    let after_third = after.iter().find(|o| o.id == third.id).unwrap();
    assert_eq!(after_third.offer_date, Some(date(2026, 11, 14)));
    assert_eq!(after_third.response_date, None);
    assert_eq!(after_third.status, OfferStatus::NoResponse);
    assert_eq!(after_third.created_at, third.created_at);

    for party in &parties {
        let offer = after
            .iter()
            .filter(|o| o.recipient_party_id == party.id)
            .max_by_key(|o| (o.updated_at, o.created_at))
            .unwrap();
        assert_eq!(offer.selected_role_code, party.role_code);
        assert!(offer.docx_path.as_deref().is_some_and(|path| Path::new(path).is_file()));
        assert!(offer.pdf_path.as_deref().is_some_and(|path| Path::new(path).is_file()));
    }
    let docs_after = c.store.list_documents(case_id).unwrap();
    assert_eq!(docs_after.len(), 3);
    assert!(docs_after.iter().any(|d| d.id == first_doc_id && d.kind == "Teklif"));
    assert_eq!(docs_after.iter().find(|d| d.id == first_doc_id).unwrap().recipient_party_id, Some(parties[0].id));
}

#[test]
fn rapor_turu_edimli_edimsiz_kismi_ozel_metin_ve_hazir_anlatim_tek_kaynaktan_gelir() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/705");
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Örnek Rapor Yeri".into();
    assert!(c.save_case(), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    add_party(&mut c, "Deniz", "10000000008");

    c.set_report_result_from_form("UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into());
    assert_eq!(c.report_form.type_index, ReportType::WithPerformance as usize);
    assert_eq!(c.report_form.narrative, report_narrative_preset(1));
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::WithPerformance);
    assert_eq!(stored.report.result, "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.");
    assert_eq!(stored.report.narrative, report_narrative_preset(1));

    c.cancel_case();
    c.reload_cases();
    assert!(c.open_case(case_id));
    assert_eq!(c.report_form.type_index, ReportType::WithPerformance as usize);
    assert_eq!(c.case_form.report_result, "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.");

    c.set_report_result_from_form("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into());
    assert_eq!(c.report_form.type_index, ReportType::WithoutPerformance as usize);
    assert_eq!(c.report_form.narrative, report_narrative_preset(0));
    assert!(c.save_case(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::WithoutPerformance);

    // Özel anlatım sonuç değişince korunur; ret türü doğru eşlenir.
    c.report_form.narrative = "Kullanıcının özel anlatımı korunur.".into();
    c.set_report_result_from_form("UZLAŞMA TEKLİF AŞAMASINDA SONLANDIRILMIŞTIR.".into());
    assert_eq!(c.report_form.type_index, ReportType::OfferStageEnded as usize);
    assert_eq!(c.report_form.narrative, "Kullanıcının özel anlatımı korunur.");
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::OfferStageEnded);
    assert_eq!(stored.report.narrative, "Kullanıcının özel anlatımı korunur.");

    c.cancel_case();
    c.reload_cases();
    assert!(c.open_case(case_id));
    assert_eq!(c.report_form.type_index, ReportType::OfferStageEnded as usize);
    assert_eq!(c.report_form.narrative, "Kullanıcının özel anlatımı korunur.");

    // Doğrudan form alanı değişse de kayıt yolu aynı eşlemeyi kullanır.
    c.report_form.type_index = 0;
    c.case_form.report_result = "UZLAŞMA SAĞLANAMAMIŞTIR.".into();
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::NoAgreement);
    assert_eq!(stored.report.narrative, "Kullanıcının özel anlatımı korunur.");

    // Kısmi sonuç edim yokken edimsiz, edim varken edimli türüne eşlenir.
    c.case_form.report_result = "KISMİ UZLAŞMA SAĞLANMIŞTIR.".into();
    c.report_items.clear();
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::WithoutPerformance);
    assert_eq!(stored.report.result, "KISMİ UZLAŞMA SAĞLANMIŞTIR.");
    let report_id = stored.report.id;
    c.report_items.push(PerformanceItem {
        report_id,
        description: "Örnek edim".into(),
        sort_order: 1,
        ..Default::default()
    });
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::WithPerformance);
    assert_eq!(stored.items.len(), 1);

    // Eski özel metin ve kayıtlı türü açılınca korunur.
    c.cancel_case();
    let custom_case = CaseFile {
        id: Uuid::new_v4(),
        agency_name: "Örnek Kurum".into(),
        conciliation_no: "2026/706".into(),
        investigation_no: "2026/106".into(),
        offense_summary: "Özel metin".into(),
        process_start_date: Some(date(2026, 11, 11)),
        result: "Eski özel uzlaşma sonucu".into(),
        report_date: Some(date(2026, 11, 19)),
        report_place: "Örnek Yer".into(),
        ..Default::default()
    };
    c.store.save_case(&custom_case).unwrap();
    c.store
        .save_report(
            &Report {
                case_id: custom_case.id,
                report_type: ReportType::NoAgreement,
                narrative: "Eski anlatım".into(),
                result: "Eski özel uzlaşma sonucu".into(),
                report_date: Some(date(2026, 11, 19)),
                report_place: "Örnek Yer".into(),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    c.store.save_party(&Party {
        case_id: custom_case.id,
        first_name: "Ece".into(),
        last_name: "Örnek".into(),
        tc_kimlik_no: "10000000016".into(),
        role_code: PartyRoleCode::Musteki,
        role_display_name: "Müşteki".into(),
        offer_required: true,
        ..Default::default()
    }).unwrap();
    c.reload_cases();
    assert!(c.open_case(custom_case.id));
    assert_eq!(c.report_form.type_index, ReportType::NoAgreement as usize);
    assert_eq!(c.report_form.narrative, "Eski anlatım");
    c.set_report_result_from_form("Eski özel uzlaşma sonucu".into());
    assert_eq!(c.report_form.type_index, ReportType::NoAgreement as usize);
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(custom_case.id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::NoAgreement);
    assert_eq!(stored.report.result, "Eski özel uzlaşma sonucu");
    assert_eq!(stored.report.narrative, "Eski anlatım");

    // Kapatma ve belge üretimi de aynı kaynağı kullanır.
    c.case_form.report_result = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Örnek Yer".into();
    c.report_form.narrative = "Üretim anlatımı".into();
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(custom_case.id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::WithPerformance);
    assert!(c.close_case(), "{} {:?}", c.message, c.errors);
    let closed = c.store.list_cases().unwrap().into_iter().find(|x| x.id == custom_case.id).unwrap();
    assert_eq!(closed.status, CaseStatus::Closed);
    let stored = c.store.load_report(custom_case.id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::WithPerformance);
    assert_eq!(stored.report.result, "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.");
}

fn execute_sql(store: &Store, sql: &str) {
    let connection = rusqlite::Connection::open(store.database_path()).unwrap();
    connection.execute_batch(sql).unwrap();
}

#[test]
fn kismi_kayit_hatasi_tek_islemde_geri_alinir_ve_yeniden_denenir() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/710");
    assert!(c.save_case(), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    add_party(&mut c, "Deniz", "10000000008");

    // Önce var olan bir rapor taslağı ve bir edim oluştur.
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Örnek Yer".into();
    c.report_form.narrative = "İlk anlatım".into();
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let report_id = c.report.as_ref().unwrap().id;
    c.report_items.push(PerformanceItem {
        report_id,
        description: "İlk edim".into(),
        sort_order: 1,
        ..Default::default()
    });
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let original_case = c.current_case.as_ref().unwrap().clone();
    let original_report = c.store.load_report(case_id).unwrap().unwrap();

    // Reports UPDATE hatası: dosya, rapor, edimler, bellek ve önbellek birlikte eski kalır.
    execute_sql(
        &c.store,
        "CREATE TRIGGER test_reports_update BEFORE UPDATE ON Reports BEGIN SELECT RAISE(ABORT, 'test'); END;",
    );
    c.case_form.offense_summary = "Kaydedilmemeli suç".into();
    c.report_form.narrative = "Kaydedilmemeli anlatım".into();
    c.case_form.report_result = "UZLAŞMA SAĞLANAMAMIŞTIR.".into();
    assert!(!c.save_case(), "rapor hatasında dosya tek başına kaydedilmemeli");
    assert_eq!(c.case_form.offense_summary, "Kaydedilmemeli suç");
    assert_eq!(c.report_form.narrative, "Kaydedilmemeli anlatım");
    assert_eq!(c.case_form.report_result, "UZLAŞMA SAĞLANAMAMIŞTIR.");
    assert_eq!(c.current_case.as_ref().unwrap().offense_summary, "Örnek suç");
    assert_eq!(c.current_case.as_ref().unwrap().result, "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.");
    assert!(c.has_unsaved_work());
    let stored_case = c.store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored_case.offense_summary, "Örnek suç");
    assert_eq!(stored_case.result, "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.");
    assert_eq!(stored_case, original_case);
    let stored_report = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored_report.report.narrative, "İlk anlatım");
    assert_eq!(stored_report.report.result, "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.");
    assert_eq!(stored_report.report, original_report.report);
    assert_eq!(stored_report.items, original_report.items);
    assert_eq!(c.dashboard().rows[0].offense_summary, "Örnek suç");

    // Hata kalkınca aynı kayıt her şeyi birlikte günceller; ikinci kayıt oluşmaz.
    execute_sql(&c.store, "DROP TRIGGER test_reports_update;");
    assert!(c.save_case(), "{} {:?}", c.message, c.errors);
    let stored_case = c.store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored_case.offense_summary, "Kaydedilmemeli suç");
    assert_eq!(stored_case.result, "UZLAŞMA SAĞLANAMAMIŞTIR.");
    let stored_report = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored_report.report.narrative, "Kaydedilmemeli anlatım");
    assert_eq!(stored_report.report.report_type, ReportType::NoAgreement);
    assert_eq!(stored_report.report.id, report_id);
    assert_eq!(stored_report.items.len(), 1);
    assert_eq!(c.store.load_report(case_id).unwrap().unwrap().report.id, report_id);
    assert_eq!(c.dashboard().rows[0].offense_summary, "Kaydedilmemeli suç");
    assert!(!c.has_unsaved_work());

    // Yeni raporda INSERT hatası da dosya değişikliğini geri alır.
    fill_case(&mut c, "2026/711");
    assert!(c.save_case(), "{}", c.message);
    let insert_case_id = c.current_case.as_ref().unwrap().id;
    add_party(&mut c, "Ece", "10000000016");
    execute_sql(
        &c.store,
        "CREATE TRIGGER test_reports_insert BEFORE INSERT ON Reports BEGIN SELECT RAISE(ABORT, 'test-insert'); END;",
    );
    c.case_form.offense_summary = "Raporla birlikte kaydedilmemeli".into();
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Örnek Yer".into();
    c.report_form.narrative = "Yeni rapor anlatımı".into();
    assert!(!c.save_report_draft());
    let stored = c.store.list_cases().unwrap().into_iter().find(|x| x.id == insert_case_id).unwrap();
    assert_eq!(stored.offense_summary, "Örnek suç");
    assert_eq!(stored.result, "");
    assert!(c.store.load_report(insert_case_id).unwrap().is_none());
    assert_eq!(c.current_case.as_ref().unwrap().offense_summary, "Örnek suç");
    assert_eq!(c.case_form.offense_summary, "Raporla birlikte kaydedilmemeli");
    assert_eq!(c.report_form.narrative, "Yeni rapor anlatımı");
    execute_sql(&c.store, "DROP TRIGGER test_reports_insert;");
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    assert_eq!(c.store.list_cases().unwrap().into_iter().find(|x| x.id == insert_case_id).unwrap().offense_summary, "Raporla birlikte kaydedilmemeli");
    assert_eq!(c.store.load_report(insert_case_id).unwrap().unwrap().report.narrative, "Yeni rapor anlatımı");

    // Kapatma hatasında durum, rapor ve edimler geri alınır; tekrar deneme çalışır.
    let insert_report_id = c.report.as_ref().unwrap().id;
    c.report_items.push(PerformanceItem {
        report_id: insert_report_id,
        description: "İlk edim".into(),
        sort_order: 1,
        ..Default::default()
    });
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    c.case_form.report_result = "UZLAŞMA SAĞLANAMAMIŞTIR.".into();
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Örnek Yer".into();
    c.report_form.narrative = "Kapatma anlatımı".into();
    execute_sql(
        &c.store,
        "CREATE TRIGGER test_close_fail BEFORE UPDATE ON CaseFiles WHEN NEW.Status = 1 BEGIN SELECT RAISE(ABORT, 'test-close'); END;",
    );
    assert!(!c.close_case());
    assert!(!c.is_case_closed());
    assert!(c.message.contains("Dosya kapatılamadı"), "{}", c.message);
    assert!(c.case_form.report_result == "UZLAŞMA SAĞLANAMAMIŞTIR.");
    assert!(c.report_form.narrative == "Kapatma anlatımı");
    let stored = c.store.list_cases().unwrap().into_iter().find(|x| x.id == insert_case_id).unwrap();
    assert_eq!(stored.status, CaseStatus::Open);
    assert!(stored.closed_at.is_none());
    assert_eq!(stored.result, "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.");
    let stored_report = c.store.load_report(insert_case_id).unwrap().unwrap();
    assert_eq!(stored_report.report.narrative, "Yeni rapor anlatımı");
    assert_eq!(stored_report.report.result, "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.");
    execute_sql(&c.store, "DROP TRIGGER test_close_fail;");
    assert!(c.close_case(), "{} {:?}", c.message, c.errors);
    let stored = c.store.list_cases().unwrap().into_iter().find(|x| x.id == insert_case_id).unwrap();
    assert_eq!(stored.status, CaseStatus::Closed);
    assert!(stored.closed_at.is_some());
    assert_eq!(stored.result, "UZLAŞMA SAĞLANAMAMIŞTIR.");
    let stored_report = c.store.load_report(insert_case_id).unwrap().unwrap();
    assert_eq!(stored_report.report.narrative, "Kapatma anlatımı");
    assert_eq!(stored_report.report.report_type, ReportType::NoAgreement);
    assert!(
        !c.dashboard().rows.iter().any(|row| row.id == insert_case_id),
        "kapatılan dosya açık listeden çıkar"
    );

    // İkinci edim INSERT hatası: rapor ve ilk edim eski hâlinde kalır, tekrar denemede ikisi de yazılır.
    c.reopen_case();
    assert_eq!(c.report_items.len(), 1);
    let report_id = c.report.as_ref().unwrap().id;
    c.report_items.push(PerformanceItem {
        report_id,
        description: "İkinci edim".into(),
        sort_order: 2,
        ..Default::default()
    });
    execute_sql(
        &c.store,
        "CREATE TRIGGER test_item_fail BEFORE INSERT ON PerformanceItems WHEN NEW.SortOrder = 2 BEGIN SELECT RAISE(ABORT, 'test-item'); END;",
    );
    c.report_form.narrative = "İki edimli yeni anlatım".into();
    assert!(!c.save_report_draft());
    let stored_report = c.store.load_report(insert_case_id).unwrap().unwrap();
    assert_eq!(stored_report.items.len(), 1);
    assert_eq!(stored_report.items[0].description, "İlk edim");
    assert_eq!(stored_report.report.narrative, "Kapatma anlatımı");
    assert_eq!(c.report_form.narrative, "İki edimli yeni anlatım");
    assert_eq!(c.report_items.len(), 2);
    assert!(c.has_unsaved_work());
    execute_sql(&c.store, "DROP TRIGGER test_item_fail;");
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let stored_report = c.store.load_report(insert_case_id).unwrap().unwrap();
    assert_eq!(stored_report.items.len(), 2);
    assert_eq!(
        stored_report.items.iter().map(|item| item.description.as_str()).collect::<Vec<_>>(),
        vec!["İlk edim", "İkinci edim"]
    );
    assert_eq!(stored_report.report.narrative, "İki edimli yeni anlatım");
    assert!(!c.has_unsaved_work());

    // Rapor üretimi sırasında ikinci edim hatası eski belgeyi ve kayıtları korur; tekrar denenir.
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Örnek Yer".into();
    c.case_form.report_result = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into();
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let old_record = c.documents.iter().find(|d| d.kind == "Rapor").unwrap().clone();
    let old_docx = fs::read(&old_record.docx_path).unwrap();
    let old_pdf = fs::read(old_record.pdf_path.as_ref().unwrap()).unwrap();
    let old_report = c.store.load_report(insert_case_id).unwrap().unwrap();
    execute_sql(
        &c.store,
        "CREATE TRIGGER test_item_fail_gen BEFORE INSERT ON PerformanceItems WHEN NEW.SortOrder = 2 BEGIN SELECT RAISE(ABORT, 'test-item-gen'); END;",
    );
    c.report_form.narrative = "Üretimde hata anlatımı".into();
    c.confirm_overwrite = true;
    assert!(!c.generate_report());
    assert_eq!(fs::read(&old_record.docx_path).unwrap(), old_docx);
    assert_eq!(fs::read(old_record.pdf_path.as_ref().unwrap()).unwrap(), old_pdf);
    let stored_report = c.store.load_report(insert_case_id).unwrap().unwrap();
    assert_eq!(stored_report.report.narrative, old_report.report.narrative);
    assert_eq!(stored_report.items, old_report.items);
    assert_eq!(c.report_form.narrative, "Üretimde hata anlatımı");
    assert_eq!(c.documents.iter().find(|d| d.kind == "Rapor").unwrap().id, old_record.id);
    execute_sql(&c.store, "DROP TRIGGER test_item_fail_gen;");
    c.confirm_overwrite = true;
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let stored_report = c.store.load_report(insert_case_id).unwrap().unwrap();
    assert_eq!(stored_report.report.narrative, "Üretimde hata anlatımı");
    assert_eq!(stored_report.items.len(), 2);
    assert_ne!(fs::read(&old_record.docx_path).unwrap(), old_docx);
    assert_eq!(stored_report.report.docx_path.as_deref(), Some(old_record.docx_path.as_str()));
    let generated_text = docx_text(Path::new(&old_record.docx_path));
    assert!(generated_text.contains("Uzlaştırma Kapsamında Belirlenen Edimler"), "{generated_text}");
    assert!(generated_text.contains("1. Açıklama: İlk edim"), "{generated_text}");
    assert!(generated_text.contains("2. Açıklama: İkinci edim"), "{generated_text}");
    assert!(generated_text.contains("Üretimde hata anlatımı"), "{generated_text}");
    if let Some(pdf) = pdf_text(Path::new(old_record.pdf_path.as_ref().unwrap())) {
        let flat = pdf.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("Uzlaştırma Kapsamında Belirlenen Edimler"), "{flat}");
        assert!(flat.contains("İlk edim"), "{flat}");
        assert!(flat.contains("İkinci edim"), "{flat}");
    }
}

#[test]
fn teklif_uretiminde_kayit_hatasi_yeni_yaniti_ve_eski_belgeyi_korur() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/720");
    assert!(c.save_case(), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    add_party(&mut c, "Deniz", "10000000008");
    assert!(c.generate_offers(), "{}", c.message);
    let old_doc = c.documents.iter().find(|d| d.kind == "Teklif").unwrap().clone();
    let old_offer = c.store.list_offers(case_id).unwrap().into_iter().next().unwrap();
    assert_eq!(old_offer.offer_date, None);
    let mut responded = old_offer.clone();
    responded.response_date = Some(date(2026, 11, 22));
    responded.status = OfferStatus::Accepted;
    responded.updated_at = Utc::now();
    c.store.save_offer(&responded).unwrap();
    let old_docx = fs::read(&old_doc.docx_path).unwrap();
    let old_pdf = fs::read(old_doc.pdf_path.as_ref().unwrap()).unwrap();
    let old_case = c.current_case.as_ref().unwrap().clone();

    execute_sql(
        &c.store,
        "CREATE TRIGGER test_offer_doc BEFORE UPDATE ON GeneratedDocuments BEGIN SELECT RAISE(ABORT, 'test-offer'); END;",
    );
    c.case_form.offense_summary = "Teklifle birlikte kaydedilmemeli".into();
    c.confirm_overwrite = true;
    assert!(!c.generate_offers());
    assert_eq!(fs::read(&old_doc.docx_path).unwrap(), old_docx);
    assert_eq!(fs::read(old_doc.pdf_path.as_ref().unwrap()).unwrap(), old_pdf);
    let stored_case = c.store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored_case.offense_summary, old_case.offense_summary);
    let stored_offer = c.store.list_offers(case_id).unwrap().into_iter().next().unwrap();
    assert_eq!(stored_offer.offer_date, None);
    assert_eq!(stored_offer.response_date, Some(date(2026, 11, 22)));
    assert_eq!(stored_offer.status, OfferStatus::Accepted);
    assert_eq!(stored_offer.created_at, old_offer.created_at);
    assert_eq!(stored_offer.docx_path.as_deref(), Some(old_doc.docx_path.as_str()));
    assert_eq!(c.case_form.offense_summary, "Teklifle birlikte kaydedilmemeli");
    assert!(c.has_unsaved_work());
    assert_eq!(c.documents.iter().find(|d| d.kind == "Teklif").unwrap().id, old_doc.id);
    let leftovers = fs::read_dir(Path::new(&old_doc.docx_path).parent().unwrap())
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().starts_with('.'))
        .count();
    assert_eq!(leftovers, 0, "sahnelenen klasör temizlenmeli");

    execute_sql(&c.store, "DROP TRIGGER test_offer_doc;");
    c.confirm_overwrite = true;
    assert!(c.generate_offers(), "{}", c.message);
    let stored_case = c.store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(stored_case.offense_summary, "Teklifle birlikte kaydedilmemeli");
    let stored_offer = c.store.list_offers(case_id).unwrap().into_iter().next().unwrap();
    assert_eq!(stored_offer.id, old_offer.id);
    assert_eq!(stored_offer.offer_date, None);
    assert_eq!(stored_offer.response_date, Some(date(2026, 11, 22)));
    assert_eq!(stored_offer.status, OfferStatus::Accepted);
    assert_eq!(stored_offer.created_at, old_offer.created_at);
    assert!(stored_offer.docx_path.as_deref().is_some_and(|path| Path::new(path).is_file()));
    assert_ne!(fs::read(&old_doc.docx_path).unwrap(), old_docx);
}

#[test]
fn ucuncu_sayfaya_tasan_rapor_kendiliginden_iki_sayfaya_iner_ve_bildirilir() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/881");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "12345678901");
    add_party(&mut c, "Ece", "12345678902");
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
    c.case_form.report_date_text = "15.12.2026".into();
    c.case_form.report_place = "Kocaeli".into();
    let paragraph = "Taraflarla ayrı ayrı görüşülmüş, uzlaştırmanın mahiyeti ile hukukî sonuçları anlatılmıştır. "
        .repeat(5);
    let long_text = |count: usize| vec![paragraph.trim_end(); count].join("\n\n");
    let mut tightened = false;
    for count in [2, 6, 7, 8, 9, 40] {
        c.report_form.narrative = long_text(count);
        c.confirm_overwrite = true;
        assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
        let result = c.last_document_result.clone().unwrap();
        match count {
            2 => assert!(!result.contains("iki sayfa"), "{result}"),
            40 => assert!(result.contains("Rapor iki sayfayı aşıyor"), "{result}"),
            _ => tightened |= result.contains("boşluklar daraltıldı"),
        }
    }
    assert!(tightened, "taşan raporlardan en az biri daraltılmalıydı");
}

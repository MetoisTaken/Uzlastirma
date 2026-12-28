//! Üçüncü inceleme turu: eski girdilerle yayın, ortak dosya/rapor alanları ve hedefli kontroller.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use chrono::NaiveDate;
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
    c.party_form.role_index = PartyRoleCode::Musteki as usize;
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
    archive.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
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

fn execute_sql(store: &Store, sql: &str) {
    let connection = rusqlite::Connection::open(store.database_path()).unwrap();
    connection.execute_batch(sql).unwrap();
}

fn setup_report_case() -> (TempDir, Controller, Uuid, Uuid) {
    let (dir, mut c) = workspace();
    fill_case(&mut c, "2026/931");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    c.case_form.report_place = "ONCEKIYER".into();
    c.case_form.report_date_text = "12.11.2026".into();
    c.set_report_result_from_form("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into());
    c.report_form.narrative = "ONCEKIANLATIM".into();
    assert!(c.save_case(), "{} {:?}", c.message, c.errors);
    let case_id = c.current_case.as_ref().unwrap().id;
    let party_id = c.parties[0].id;
    (dir, c, case_id, party_id)
}

#[test]
fn rapor_uretiminde_taraf_ve_profil_degisirse_eski_belge_korunur_ve_yeniden_denenir() {
    let (_dir, mut c, case_id, party_id) = setup_report_case();
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let old_doc = c.documents.iter().find(|d| d.kind == "Rapor").unwrap().clone();
    let old_docx = fs::read(&old_doc.docx_path).unwrap();
    let old_pdf = fs::read(old_doc.pdf_path.as_ref().unwrap()).unwrap();

    // Taraf adı değiştir + yeni taraf ekle: üretim eski PDF'i yayımlamamalı.
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Report).unwrap_or_else(|| panic!("{}", c.message));
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    c.edit_party(party_id);
    c.party_form.first_name = "KISIYENI".into();
    assert!(c.add_party(), "{}", c.message);
    add_party(&mut c, "Ece", "10000000016");
    assert!(!c.finish_generation(result, &cancelled), "{}", c.message);
    assert!(c.message.contains("Rapor üretim sırasında değişti"), "{}", c.message);
    assert!(c.message.contains("yeniden oluşturun"), "{}", c.message);
    assert_eq!(fs::read(&old_doc.docx_path).unwrap(), old_docx);
    assert_eq!(fs::read(old_doc.pdf_path.as_ref().unwrap()).unwrap(), old_pdf);
    let documents = c.store.list_documents(case_id).unwrap();
    assert_eq!(documents.len(), 1);
    assert_eq!(documents[0].id, old_doc.id);
    assert_eq!(documents[0].docx_sha256, old_doc.docx_sha256);
    let stored_case = c.store.load_case_by_id(case_id).unwrap().unwrap();
    assert_eq!(stored_case.report_place, "ONCEKIYER");
    let stored_report = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored_report.report.narrative, "ONCEKIANLATIM");
    let names: Vec<String> = c.store.list_parties(case_id).unwrap().into_iter().map(|p| p.first_name).collect();
    assert_eq!(names, vec!["KISIYENI", "Ece"]);

    // Yeniden deneme güncel taraflarla yeni çıktı üretir.
    c.confirm_overwrite = true;
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let refreshed = c.store.list_documents(case_id).unwrap().into_iter().find(|d| d.kind == "Rapor").unwrap();
    let text = docx_text(Path::new(&refreshed.docx_path));
    assert!(text.contains("KISIYENI"), "{text}");
    assert!(text.contains("Ece"), "{text}");
    assert_ne!(fs::read(&refreshed.docx_path).unwrap(), old_docx);

    // Profil adı değişimi de raporu eski adla yayımlatmaz.
    let (_dir2, mut c, case_id, _) = setup_report_case();
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let old_doc = c.documents.iter().find(|d| d.kind == "Rapor").unwrap().clone();
    let old_bytes = fs::read(&old_doc.docx_path).unwrap();
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Report).unwrap_or_else(|| panic!("{}", c.message));
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    c.profile_form.full_name = "Profil Yenilendi".into();
    assert!(c.save_profile(), "{}", c.message);
    assert!(!c.finish_generation(result, &cancelled), "{}", c.message);
    assert!(c.message.contains("Rapor üretim sırasında değişti"), "{}", c.message);
    assert_eq!(fs::read(&old_doc.docx_path).unwrap(), old_bytes);
    assert_eq!(c.store.list_documents(case_id).unwrap().len(), 1);
    c.confirm_overwrite = true;
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let text = docx_text(Path::new(&old_doc.docx_path));
    assert!(text.contains("Profil Yenilendi"), "{text}");
}

#[test]
fn teklif_uretiminde_taraf_kurum_degisimi_reddedilir_yanit_degisimi_kabul_edilir() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/932");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    let case_id = c.current_case.as_ref().unwrap().id;
    let party_id = c.parties[0].id;
    assert!(c.generate_offers(), "{}", c.message);
    let old_doc = c.documents.iter().find(|d| d.kind == "Teklif").unwrap().clone();
    let old_docx = fs::read(&old_doc.docx_path).unwrap();
    let old_pdf = fs::read(old_doc.pdf_path.as_ref().unwrap()).unwrap();

    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap_or_else(|| panic!("{}", c.message));
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    c.edit_party(party_id);
    c.party_form.first_name = "KISIYENI".into();
    assert!(c.add_party(), "{}", c.message);
    add_party(&mut c, "Ece", "10000000016");
    assert!(!c.finish_generation(result, &cancelled), "{}", c.message);
    assert!(c.message.contains("Teklif üretim sırasında değişti"), "{}", c.message);
    assert_eq!(fs::read(&old_doc.docx_path).unwrap(), old_docx);
    assert_eq!(fs::read(old_doc.pdf_path.as_ref().unwrap()).unwrap(), old_pdf);
    let docs = c.store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].id, old_doc.id);
    assert_eq!(docs[0].docx_sha256, old_doc.docx_sha256);
    c.confirm_overwrite = true;
    assert!(c.generate_offers(), "{}", c.message);
    let docs = c.store.list_documents(case_id).unwrap();
    assert_eq!(docs.iter().filter(|d| d.kind == "Teklif").count(), 2);
    let deniz_doc = docs.iter().find(|d| d.recipient_party_id == Some(party_id)).unwrap();
    assert!(docx_text(Path::new(&deniz_doc.docx_path)).contains("KISIYENI"));
    assert!(docs.iter().any(|d| d.recipient_party_id != Some(party_id)));

    // Kayıtlı dosya kurumu üretim sırasında değişirse eski teklif yayımlanmaz.
    let (_dir2, mut c) = workspace();
    fill_case(&mut c, "2026/933");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    assert!(c.generate_offers(), "{}", c.message);
    let old_doc = c.documents.iter().find(|d| d.kind == "Teklif").unwrap().clone();
    let old_bytes = fs::read(&old_doc.docx_path).unwrap();
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap_or_else(|| panic!("{}", c.message));
    let result = plan.run(&cancelled, |_| {});
    c.case_form.agency_name = "YENIKURUM".into();
    assert!(c.save_case(), "{} {:?}", c.message, c.errors);
    assert!(!c.finish_generation(result, &cancelled), "{}", c.message);
    assert!(c.message.contains("Teklif üretim sırasında değişti"), "{}", c.message);
    assert_eq!(fs::read(&old_doc.docx_path).unwrap(), old_bytes);
    let stored_case = c.store.list_cases().unwrap()[0].clone();
    assert_eq!(stored_case.agency_name, "YENIKURUM");
    c.confirm_overwrite = true;
    assert!(c.generate_offers(), "{}", c.message);
    let text = docx_text(Path::new(&old_doc.docx_path));
    assert!(text.contains("YENIKURUM"), "{text}");

    // Sadece teklif yanıtı/statüsü değişirse yayın sürer ve en güncel yanıt korunur.
    let (_dir3, mut c) = workspace();
    fill_case(&mut c, "2026/934");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    assert!(c.generate_offers(), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    let old_doc = c.documents.iter().find(|d| d.kind == "Teklif").unwrap().clone();
    let old_text = docx_text(Path::new(&old_doc.docx_path));
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap_or_else(|| panic!("{}", c.message));
    let result = plan.run(&cancelled, |_| {});
    let mut offer = c.store.list_offers(case_id).unwrap().into_iter().next().unwrap();
    offer.response_date = Some(date(2026, 11, 20));
    offer.status = OfferStatus::Accepted;
    offer.updated_at = chrono::Utc::now();
    c.store.save_offer(&offer).unwrap();
    assert!(c.finish_generation(result, &cancelled), "{}", c.message);
    let stored_offer = c.store.list_offers(case_id).unwrap().into_iter().next().unwrap();
    assert_eq!(stored_offer.response_date, Some(date(2026, 11, 20)));
    assert_eq!(stored_offer.status, OfferStatus::Accepted);
    let refreshed = c.store.list_documents(case_id).unwrap().into_iter().find(|d| d.kind == "Teklif").unwrap();
    assert_eq!(refreshed.id, old_doc.id);
    assert!(Path::new(&refreshed.docx_path).is_file());
    assert_eq!(refreshed.recipient_party_id, old_doc.recipient_party_id);
    assert_eq!(docx_text(Path::new(&refreshed.docx_path)), old_text);
}

#[test]
fn ek_belge_ve_dilekce_uretiminde_profil_ve_taraf_degisimi_eski_ciktiyi_korur() {
    // Ek belge: ilgili taraf değişirse eski çıktı korunur.
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/935");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    let case_id = c.current_case.as_ref().unwrap().id;
    let party_id = c.parties[0].id;
    c.set_additional_type_index(1);
    c.supplementary_party_id = Some(party_id);
    assert!(c.generate_additional_document(), "{}", c.message);
    let old_doc = c.documents.iter().find(|d| d.kind == "MuhtiraMektup").unwrap().clone();
    let old_bytes = fs::read(&old_doc.docx_path).unwrap();
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Supplementary).unwrap_or_else(|| panic!("{}", c.message));
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    c.edit_party(party_id);
    c.party_form.first_name = "KISIYENI".into();
    assert!(c.add_party(), "{}", c.message);
    assert!(!c.finish_generation(result, &cancelled), "{}", c.message);
    assert!(c.message.contains("Ek belge üretim sırasında değişti"), "{}", c.message);
    assert_eq!(fs::read(&old_doc.docx_path).unwrap(), old_bytes);
    assert_eq!(c.store.list_documents(case_id).unwrap().len(), 1);
    c.confirm_overwrite = true;
    assert!(c.generate_additional_document(), "{}", c.message);
    assert!(docx_text(Path::new(&old_doc.docx_path)).contains("KISIYENI"));

    // Dilekçe: profil adı değişirse eski dilekçe yayımlanmaz.
    let (_dir2, mut c) = workspace();
    fill_case(&mut c, "2026/936");
    assert!(c.save_case(), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    c.set_petition_days_text("20");
    c.set_petition_date_text("09.12.2026");
    c.set_petition_reason("Örnek gerekçe");
    assert!(c.generate_extension_petition(), "{}", c.message);
    let old_doc = c.documents.iter().find(|d| d.kind == ExtensionPetition::FIRST_KIND).unwrap().clone();
    let old_bytes = fs::read(&old_doc.docx_path).unwrap();
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Extension).unwrap_or_else(|| panic!("{}", c.message));
    let result = plan.run(&cancelled, |_| {});
    c.profile_form.full_name = "Profil Yenilendi".into();
    assert!(c.save_profile(), "{}", c.message);
    assert!(!c.finish_generation(result, &cancelled), "{}", c.message);
    assert!(c.message.contains("Ek süre üretim sırasında değişti"), "{}", c.message);
    assert_eq!(fs::read(&old_doc.docx_path).unwrap(), old_bytes);
    assert_eq!(c.store.list_documents(case_id).unwrap().len(), 1);
    c.confirm_overwrite = true;
    assert!(c.generate_extension_petition(), "{}", c.message);
    assert!(docx_text(Path::new(&old_doc.docx_path)).contains("Profil Yenilendi"));
}

#[test]
fn ortak_rapor_alanlari_dilekce_ek_belge_ve_teklifte_atomik_kalir() {
    let (_dir, mut c, case_id, _) = setup_report_case();
    // Dilekçe üretimi sırasında formdaki rapor yeri değişikliği her iki tabloya da yazılır.
    c.case_form.report_place = "PLANLANANYER".into();
    c.set_petition_days_text("20");
    c.set_petition_date_text("09.12.2026");
    c.set_petition_reason("Örnek gerekçe");
    assert!(c.generate_extension_petition(), "{} {:?}", c.message, c.errors);
    let stored_case = c.store.load_case_by_id(case_id).unwrap().unwrap();
    let stored_report = c.store.load_report(case_id).unwrap().unwrap().report;
    assert_eq!(stored_case.report_place, "PLANLANANYER");
    assert_eq!(stored_report.report_place, "PLANLANANYER");
    assert_eq!(stored_case.result, stored_report.result);
    assert_eq!(stored_case.report_date, stored_report.report_date);
    assert_eq!(stored_report.narrative, "ONCEKIANLATIM");
    assert!(!c.has_unsaved_changes(), "kaydedilen ortak alanlar temiz olmalı");

    // Ek belgede hem yer hem anlatım değişikliği tutarlı yazılır.
    c.case_form.report_place = "PLAN2".into();
    c.report_form.narrative = "YENIANLATIM".into();
    c.set_additional_type_index(1);
    c.supplementary_party_id = Some(c.parties[0].id);
    assert!(c.generate_additional_document(), "{} {:?}", c.message, c.errors);
    let stored_case = c.store.load_case_by_id(case_id).unwrap().unwrap();
    let stored_report = c.store.load_report(case_id).unwrap().unwrap().report;
    assert_eq!(stored_case.report_place, "PLAN2");
    assert_eq!(stored_report.report_place, "PLAN2");
    assert_eq!(stored_report.narrative, "YENIANLATIM");
    assert_eq!(stored_case.result, stored_report.result);
    assert_eq!(stored_case.report_date, stored_report.report_date);
    assert!(!c.has_unsaved_changes());

    // Rapor tetikleyicisi hata verirse dosya, rapor, belge kaydı ve form değişiklikleri korunur.
    let (_dir2, mut c, case_id, _) = setup_report_case();
    c.case_form.report_place = "HATA_YER".into();
    c.report_form.narrative = "HATA_ANLATIM".into();
    c.set_petition_days_text("20");
    c.set_petition_date_text("09.12.2026");
    c.set_petition_reason("Örnek gerekçe");
    execute_sql(
        &c.store,
        "CREATE TRIGGER test_extension_report_fail BEFORE UPDATE ON Reports BEGIN SELECT RAISE(ABORT, 'rapor'); END;",
    );
    assert!(!c.generate_extension_petition());
    let stored_case = c.store.load_case_by_id(case_id).unwrap().unwrap();
    let stored_report = c.store.load_report(case_id).unwrap().unwrap().report;
    assert_eq!(stored_case.report_place, "ONCEKIYER");
    assert_eq!(stored_report.report_place, "ONCEKIYER");
    assert_eq!(stored_report.narrative, "ONCEKIANLATIM");
    assert!(c.store.list_documents(case_id).unwrap().is_empty());
    assert_eq!(c.case_form.report_place, "HATA_YER");
    assert_eq!(c.report_form.narrative, "HATA_ANLATIM");
    assert!(c.has_unsaved_changes());
    execute_sql(&c.store, "DROP TRIGGER test_extension_report_fail;");
    assert!(c.generate_extension_petition(), "{} {:?}", c.message, c.errors);
    let stored_case = c.store.load_case_by_id(case_id).unwrap().unwrap();
    let stored_report = c.store.load_report(case_id).unwrap().unwrap().report;
    assert_eq!(stored_case.report_place, "HATA_YER");
    assert_eq!(stored_report.report_place, "HATA_YER");
    assert_eq!(stored_report.narrative, "HATA_ANLATIM");
    assert_eq!(c.store.list_documents(case_id).unwrap().len(), 1);

    // Teklif üretimi sırasında DB raporu ayrı değişirse kısmi yazım olmaz; çakışma açıkça bildirilir.
    let (_dir3, mut c, case_id, _) = setup_report_case();
    c.case_form.report_place = "PLANLANANYER".into();
    c.report_form.narrative = "PLANLANANANLATIM".into();
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap_or_else(|| panic!("{}", c.message));
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    let mut draft = c.store.load_report(case_id).unwrap().unwrap();
    draft.report.narrative = "DAHAYENI".into();
    c.store.save_report(&draft.report, &draft.items).unwrap();
    assert!(!c.finish_generation(result, &cancelled), "{}", c.message);
    assert!(c.message.contains("Teklif üretim sırasında değişti"), "{}", c.message);
    let stored_case = c.store.load_case_by_id(case_id).unwrap().unwrap();
    let stored_report = c.store.load_report(case_id).unwrap().unwrap().report;
    assert_eq!(stored_case.report_place, "ONCEKIYER", "eski form yeni raporla karışmamalı");
    assert_eq!(stored_report.report_place, "ONCEKIYER");
    assert_eq!(stored_report.narrative, "DAHAYENI");
    assert!(c.store.list_documents(case_id).unwrap().is_empty());
    assert_eq!(c.case_form.report_place, "PLANLANANYER");
    assert_eq!(c.report_form.narrative, "PLANLANANANLATIM");
    assert!(c.has_unsaved_changes());
    assert!(c.generate_offers(), "{} {:?}", c.message, c.errors);
    let stored_case = c.store.load_case_by_id(case_id).unwrap().unwrap();
    let stored_report = c.store.load_report(case_id).unwrap().unwrap().report;
    assert_eq!(stored_case.report_place, "PLANLANANYER");
    assert_eq!(stored_report.report_place, "PLANLANANYER");
    assert_eq!(stored_report.narrative, "PLANLANANANLATIM");
    assert_eq!(stored_case.result, stored_report.result);
    assert_eq!(stored_case.report_date, stored_report.report_date);
    assert!(!c.has_unsaved_changes());
}

#[test]
fn ayni_icerik_sadece_updated_at_degisirse_yeniden_uretim_reddedilmez() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/937");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    let party_id = c.parties[0].id;
    assert!(c.generate_offers(), "{}", c.message);
    let old_doc = c.documents.iter().find(|d| d.kind == "Teklif").unwrap().clone();
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap_or_else(|| panic!("{}", c.message));
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    // Aynı değerlerle kaydet: yalnız UpdatedAt değişir.
    c.edit_party(party_id);
    assert!(c.add_party(), "{}", c.message);
    assert!(c.save_profile(), "{}", c.message);
    assert!(c.save_case(), "{} {:?}", c.message, c.errors);
    assert!(c.finish_generation(result, &cancelled), "{}", c.message);
    let refreshed = c.store.list_documents(c.current_case.as_ref().unwrap().id)
        .unwrap()
        .into_iter()
        .find(|d| d.kind == "Teklif")
        .unwrap();
    assert_eq!(refreshed.id, old_doc.id);
    assert_eq!(refreshed.docx_path, old_doc.docx_path);
}

#[test]
fn formun_uretim_sirasindaki_kaydedilmemis_degisikligi_silinmez() {
    let (_dir, mut c, _, _) = setup_report_case();
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Report).unwrap_or_else(|| panic!("{}", c.message));
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    c.report_form.narrative = "Üretim sırasında yazılan kaydedilmemiş anlatım".into();
    assert!(c.finish_generation(result, &cancelled), "{}", c.message);
    assert_eq!(c.report_form.narrative, "Üretim sırasında yazılan kaydedilmemiş anlatım");
    assert!(c.has_unsaved_changes());
    let stored = c.store.load_report(c.current_case.as_ref().unwrap().id).unwrap().unwrap();
    assert_eq!(stored.report.narrative, "ONCEKIANLATIM");
}

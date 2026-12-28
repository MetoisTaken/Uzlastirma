//! İkinci inceleme turu A-E bulgularının kalıcı regresyon testleri.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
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

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn execute_sql(store: &Store, sql: &str) {
    let connection = rusqlite::Connection::open(store.database_path()).unwrap();
    connection.execute_batch(sql).unwrap();
}

#[test]
fn rapor_genel_sonuclari_sebep_uydurmaz_ve_eski_kodlari_korur() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/910");
    assert!(c.save_case(), "{}", c.message);
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Örnek Yer".into();

    c.set_report_result_from_form("UZLAŞMA SAĞLANAMAMIŞTIR.".into());
    assert_eq!(c.report_form.type_index, ReportType::NoAgreement as usize);
    assert_eq!(c.report_form.narrative, report_narrative_preset(ReportType::NoAgreement as usize));
    assert!(!c.report_form.narrative.contains("ulaşılamadığından"));
    assert!(c.report_form.narrative.contains("sağlanamamıştır"));
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let case_id = c.current_case.as_ref().unwrap().id;
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::NoAgreement);
    assert_eq!(stored.report.result, "UZLAŞMA SAĞLANAMAMIŞTIR.");

    c.set_report_result_from_form("UZLAŞMA TEKLİF AŞAMASINDA SONLANDIRILMIŞTIR.".into());
    assert_eq!(c.report_form.type_index, ReportType::OfferStageEnded as usize);
    assert_eq!(c.report_form.narrative, report_narrative_preset(ReportType::OfferStageEnded as usize));
    assert!(!c.report_form.narrative.contains("reddetmiştir"));
    assert!(c.report_form.narrative.contains("teklif aşamasında"));
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::OfferStageEnded);
    assert_eq!(stored.report.result, "UZLAŞMA TEKLİF AŞAMASINDA SONLANDIRILMIŞTIR.");

    // El ile yazılmış anlatım sonuç değişiminde ezilmez.
    c.report_form.narrative = "Kullanıcının el ile yazdığı anlatım.".into();
    c.set_report_result_from_form("KISMİ UZLAŞMA SAĞLANMIŞTIR.".into());
    assert_eq!(c.report_form.type_index, ReportType::WithoutPerformance as usize);
    assert_eq!(c.report_form.narrative, "Kullanıcının el ile yazdığı anlatım.");
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);

    // Özel sonuç metni ve anlatım açılıp kaydedilince korunur.
    for (number, kind, result) in [
        ("2026/911", ReportType::OfferStageEnded, "UZLAŞMA TEKLİF AŞAMASINDA SONLANDIRILMIŞTIR."),
        ("2026/912", ReportType::NoAgreement, "UZLAŞMA SAĞLANAMAMIŞTIR."),
        ("2026/913", ReportType::NoAgreement, "Özel uzlaşma sonucu"),
    ] {
        let old = CaseFile {
            id: Uuid::new_v4(),
            agency_name: "Örnek Kurum".into(),
            conciliation_no: number.into(),
            investigation_no: "2026/113".into(),
            offense_summary: "Eski kayıt".into(),
            process_start_date: Some(date(2026, 11, 11)),
            result: result.into(),
            report_date: Some(date(2026, 11, 19)),
            report_place: "Eski Yer".into(),
            ..Default::default()
        };
        c.store.save_case(&old).unwrap();
        c.store
            .save_report(
                &Report {
                    case_id: old.id,
                    report_type: kind,
                    narrative: "Eski özel anlatım".into(),
                    result: result.into(),
                    report_date: Some(date(2026, 11, 19)),
                    report_place: "Eski Yer".into(),
                    ..Default::default()
                },
                &[],
            )
            .unwrap();
        c.reload_cases();
        assert!(c.open_case(old.id));
        assert_eq!(c.report_form.type_index, kind as usize, "{number}");
        assert_eq!(c.report_form.narrative, "Eski özel anlatım", "{number}");
        assert!(c.save_report_draft(), "{number}: {} {:?}", c.message, c.errors);
        let stored = c.store.load_report(old.id).unwrap().unwrap();
        assert_eq!(stored.report.report_type, kind, "{number}");
        assert_eq!(stored.report.result, result, "{number}");
        assert_eq!(stored.report.narrative, "Eski özel anlatım", "{number}");
    }
}

#[test]
fn bos_edim_sayilmaz_ve_edimsiz_sonuc_edimleri_silmeden_cikarir() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/914");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    c.case_form.report_date_text = "15.11.2026".into();
    c.case_form.report_place = "SALON".into();

    c.report_items = vec![PerformanceItem::default()];
    c.set_report_result_from_form("KISMİ UZLAŞMA SAĞLANMIŞTIR.".into());
    assert_eq!(c.report_form.type_index, ReportType::WithoutPerformance as usize);
    assert!(c.report_item_lines().is_empty());
    assert_eq!(c.report_items_notice(), "");

    c.report_items.clear();
    c.set_report_result_from_form("UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into());
    c.report_form.narrative = "Elle yazılmış anlatım".into();
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let report_id = c.report.as_ref().unwrap().id;
    c.report_items.push(PerformanceItem {
        report_id,
        description: "GIZLIEDIM".into(),
        sort_order: 1,
        ..Default::default()
    });
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);

    c.set_report_result_from_form("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into());
    assert_eq!(c.report_form.type_index, ReportType::WithoutPerformance as usize);
    assert_eq!(c.report_form.narrative, "Elle yazılmış anlatım");
    assert!(c.report_items_notice().contains("1 edim"), "{}", c.report_items_notice());
    assert!(c.report_items_notice().contains("silinmez"), "{}", c.report_items_notice());
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let case_id = c.current_case.as_ref().unwrap().id;
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_type, ReportType::WithoutPerformance);
    assert_eq!(stored.items.len(), 1, "kayıtlı eski edim satırı silinmez");
    assert_eq!(stored.items[0].description, "GIZLIEDIM");

    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    assert!(c.message.contains("rapora eklenmedi"), "{}", c.message);
    assert!(c.message.contains("silinmedi"), "{}", c.message);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.items.len(), 1);
    assert_eq!(stored.report.result, "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.");
    let doc = c.documents.iter().find(|d| d.kind == "Rapor").unwrap().clone();
    let text = docx_text(Path::new(&doc.docx_path));
    assert!(text.contains("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR."), "{text}");
    assert!(text.contains("Elle yazılmış anlatım"), "{text}");
    assert!(!text.contains("GIZLIEDIM"), "{text}");
    assert!(!text.contains("Uzlaştırma Kapsamında Belirlenen Edimler"), "{text}");
    if let Some(pdf) = pdf_text(Path::new(doc.pdf_path.as_ref().unwrap())) {
        let pdf = flat(&pdf);
        assert!(pdf.contains("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR."), "{pdf}");
        assert!(!pdf.contains("GIZLIEDIM"), "{pdf}");
        assert!(!pdf.contains("Uzlaştırma Kapsamında Belirlenen Edimler"), "{pdf}");
    }
    assert!(!c.has_unsaved_changes());

    // EDİMLİ'ye dönünce silinmeyen kayıt yeniden çıktıya girer; özel anlatım korunur.
    c.set_report_result_from_form("UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into());
    assert_eq!(c.report_form.narrative, "Elle yazılmış anlatım");
    c.confirm_overwrite = true;
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let text = docx_text(Path::new(&doc.docx_path));
    assert_eq!(text.matches("Uzlaştırma Kapsamında Belirlenen Edimler").count(), 1, "{text}");
    assert!(text.contains("1. Açıklama: GIZLIEDIM"), "{text}");
    assert!(text.contains("Elle yazılmış anlatım"), "{text}");
}

#[test]
fn rapor_girdisi_degisirse_eski_cikti_baglanmaz_ve_degismeyen_saat_reddedilmez() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/915");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    c.case_form.report_date_text = "12.11.2026".into();
    c.case_form.report_place = "ONCEKIYER".into();
    c.set_report_result_from_form("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into());
    c.report_form.narrative = "ONCEKIANLATIM".into();
    assert!(c.save_case(), "{} {:?}", c.message, c.errors);
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let old_doc = c.documents.iter().find(|d| d.kind == "Rapor").unwrap().clone();
    let old_docx = fs::read(&old_doc.docx_path).unwrap();
    let old_pdf = fs::read(old_doc.pdf_path.as_ref().unwrap()).unwrap();
    let old_count = c.documents.len();

    // Üretim A ile hazırlanır; bitmeden B kaydedilir.
    c.case_form.report_place = "HAZIRLANANYER".into();
    c.report_form.narrative = "HAZIRLANANANLATIM".into();
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Report).unwrap_or_else(|| panic!("{}", c.message));
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    c.case_form.report_place = "YENIYER".into();
    c.report_form.narrative = "YENIANLATIM".into();
    assert!(c.save_case(), "{} {:?}", c.message, c.errors);
    let case_id = c.current_case.as_ref().unwrap().id;
    assert!(!c.finish_generation(result, &cancelled), "{}", c.message);
    assert!(c.message.contains("Rapor üretim sırasında değişti"), "{}", c.message);
    assert!(c.message.contains("yeniden oluşturun"), "{}", c.message);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_place, "YENIYER");
    assert_eq!(stored.report.narrative, "YENIANLATIM");
    assert_eq!(stored.report.docx_path.as_deref(), Some(old_doc.docx_path.as_str()));
    assert_eq!(fs::read(&old_doc.docx_path).unwrap(), old_docx);
    assert_eq!(fs::read(old_doc.pdf_path.as_ref().unwrap()).unwrap(), old_pdf);
    let docs = c.store.list_documents(case_id).unwrap();
    assert_eq!(docs.len(), old_count);
    assert_eq!(docs.iter().find(|d| d.kind == "Rapor").unwrap().id, old_doc.id);
    let leftovers = fs::read_dir(Path::new(&old_doc.docx_path).parent().unwrap()).unwrap()
        .filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().starts_with('.'))
        .count();
    assert_eq!(leftovers, 0);

    // Yeniden deneme yeni B içeriğiyle aynı kaydı günceller.
    c.confirm_overwrite = true;
    assert!(c.generate_report(), "{} {:?}", c.message, c.errors);
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_place, "YENIYER");
    assert_eq!(stored.report.narrative, "YENIANLATIM");
    let refreshed = c.store.list_documents(case_id).unwrap().into_iter().find(|d| d.kind == "Rapor").unwrap();
    assert_eq!(refreshed.id, old_doc.id);
    let text = docx_text(Path::new(&refreshed.docx_path));
    assert!(text.contains("YENIYER"), "{text}");
    assert!(text.contains("YENIANLATIM"), "{text}");

    // Yalnız zaman damgası değişen aynı kayıt gereksiz reddedilmez.
    let (_dir2, mut c) = workspace();
    fill_case(&mut c, "2026/916");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    c.case_form.report_date_text = "12.11.2026".into();
    c.case_form.report_place = "AYNIYER".into();
    c.set_report_result_from_form("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into());
    c.report_form.narrative = "AYNIANLATIM".into();
    assert!(c.save_report_draft(), "{} {:?}", c.message, c.errors);
    let plan = c.prepare_generation(GenerationKind::Report).unwrap_or_else(|| panic!("{}", c.message));
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    let before_save = c.current_case.as_ref().unwrap().updated_at;
    std::thread::sleep(std::time::Duration::from_millis(3));
    assert!(c.save_case(), "{} {:?}", c.message, c.errors);
    assert_ne!(c.current_case.as_ref().unwrap().updated_at, before_save, "yalnız saat damgası değişmeli");
    assert!(c.finish_generation(result, &cancelled), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.narrative, "AYNIANLATIM");
    assert!(stored.report.docx_path.as_deref().is_some_and(|path| Path::new(path).is_file()));
    assert!(!c.has_unsaved_changes());
}

#[test]
fn teklif_uretilince_kaydedilen_rapor_temizlenir_ve_yeni_duzenleme_korunur() {
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/917");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    c.case_form.report_date_text = "19.11.2026".into();
    c.case_form.report_place = "Burası".into();
    c.set_report_result_from_form("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into());
    c.report_form.narrative = "Kaydedilecek anlatım".into();
    assert!(c.generate_offers(), "{}", c.message);
    assert!(!c.has_unsaved_changes(), "teklif üretimi kaydettiği raporu kirli bırakmamalı");
    let case_id = c.current_case.as_ref().unwrap().id;
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.report_place, "Burası");
    assert_eq!(stored.report.narrative, "Kaydedilecek anlatım");
    assert_eq!(stored.report.report_type, ReportType::WithoutPerformance);
    assert_eq!(stored.report.report_date, Some(date(2026, 11, 19)));
    let case = c.store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(case.report_place, "Burası");
    assert_eq!(case.report_date, stored.report.report_date);
    assert_eq!(case.result, stored.report.result);
    assert_eq!(c.store.list_documents(case_id).unwrap().iter().filter(|d| d.kind == "Teklif").count(), 1);

    // Üretim sırasında yeni yazılan kaydedilmemiş anlatım ezilmez.
    let (_dir2, mut c) = workspace();
    fill_case(&mut c, "2026/918");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    c.case_form.report_place = "A Yer".into();
    c.report_form.narrative = "A Anlatım".into();
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap_or_else(|| panic!("{}", c.message));
    c.report_form.narrative = "Üretim sırasında yazılan".into();
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    assert!(c.finish_generation(result, &cancelled), "{}", c.message);
    assert_eq!(c.report_form.narrative, "Üretim sırasında yazılan");
    assert!(c.has_unsaved_changes());
    let case_id = c.current_case.as_ref().unwrap().id;
    let stored = c.store.load_report(case_id).unwrap().unwrap();
    assert_eq!(stored.report.narrative, "A Anlatım");
    assert_eq!(stored.report.report_place, "A Yer");
    let case = c.store.list_cases().unwrap().into_iter().find(|x| x.id == case_id).unwrap();
    assert_eq!(case.report_place, "A Yer");
}

#[test]
fn yedek_ham_ozel_metin_bildirim_ve_loga_sizmaz() {
    let (dir, mut c) = workspace();
    fill_case(&mut c, "2026/920");
    assert!(c.save_case(), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    execute_sql(
        &c.store,
        &format!(
            "UPDATE CaseFiles SET ProcessStartDate = 'Ayşe Yılmaz 12345678901' WHERE Id = '{case_id}';"
        ),
    );
    assert!(c.manual_backup(), "{}", c.message);
    let archive = c.backup_items.first().expect("yedek listelenmeli").full_path.clone();
    c.set_backup_archive_path(&archive);
    assert!(c.prepare_restore_backup().is_some(), "{}", c.message);
    assert!(!c.confirm_restore_backup());
    let message = c.message.clone();
    assert!(message.contains("Dosya bilgileri · Sürecin başlangıcı"), "{message}");
    assert!(message.contains("örnek: 2026-12-31"), "{message}");
    let log_path = c.store.root().parent().unwrap_or(c.store.root()).join("hata-gunlugu.txt");
    let log = fs::read_to_string(&log_path).unwrap_or_default();
    assert!(log.contains("Yedek geri yükleme"), "log kaydı okunmalı: {log_path:?} {log}");
    for secret in ["Ayşe", "Yılmaz", "12345678901"] {
        assert!(!message.contains(secret), "bildirimde ham değer: {message}");
        assert!(!log.contains(secret), "günlükte ham değer: {log}");
    }
    let _ = dir;
}

#[test]
fn kayit_hatasinda_teklif_ve_rapor_yeni_yaniti_ve_temiz_durumu_korur() {
    // Bu senaryo teklif transaction'ının gerçek sonuç döndürdüğünü ve hata halinde
    // raporun kirli bırakılmadığını doğrular.
    let (_dir, mut c) = workspace();
    fill_case(&mut c, "2026/919");
    assert!(c.save_case(), "{}", c.message);
    add_party(&mut c, "Deniz", "10000000008");
    c.case_form.report_place = "YER".into();
    c.report_form.narrative = "ANLATIM".into();
    execute_sql(
        &c.store,
        "CREATE TRIGGER test_offer_report_fail BEFORE INSERT ON Reports BEGIN SELECT RAISE(ABORT, 'rapor-test'); END;",
    );
    assert!(!c.generate_offers());
    assert!(c.has_unsaved_changes());
    assert!(c.store.list_offers(c.current_case.as_ref().unwrap().id).unwrap().is_empty());
    assert!(c.store.load_report(c.current_case.as_ref().unwrap().id).unwrap().is_none());
    let stored = c.store.list_cases().unwrap()[0].clone();
    assert_eq!(stored.report_place, "");
    execute_sql(&c.store, "DROP TRIGGER test_offer_report_fail;");
    c.confirm_overwrite = true;
    assert!(c.generate_offers(), "{}", c.message);
    assert!(!c.has_unsaved_changes());
    let stored = c.store.load_report(c.current_case.as_ref().unwrap().id).unwrap().unwrap();
    assert_eq!(stored.report.report_place, "YER");
    assert_eq!(stored.report.narrative, "ANLATIM");
}

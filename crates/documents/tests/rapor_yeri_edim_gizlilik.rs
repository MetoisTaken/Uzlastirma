//! Rapor yeri, kayıtlı edimler ve Word gizliliği regresyonları.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use chrono::{NaiveDate, NaiveTime};
use uuid::Uuid;
use uzlastirma_documents::*;
use uzlastirma_domain::*;

fn template(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../templates")
        .join(name)
}

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

fn sample_case(agency: &str, place: &str) -> CaseFile {
    CaseFile {
        id: Uuid::new_v4(),
        agency_name: agency.into(),
        conciliation_no: "2026/801".into(),
        process_type: ProcessType::Investigation,
        investigation_no: "2026/108".into(),
        offense_summary: "Örnek suç".into(),
        process_start_date: Some(date(2026, 11, 11)),
        result: "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into(),
        report_date: Some(date(2026, 11, 19)),
        report_place: place.into(),
        ..Default::default()
    }
}

fn sample_report(case: &CaseFile) -> Report {
    Report {
        case_id: case.id,
        report_type: ReportType::WithoutPerformance,
        narrative: "Mevcut özel anlatım korunur.".into(),
        result: case.result.clone(),
        report_date: case.report_date,
        report_place: case.report_place.clone(),
        ..Default::default()
    }
}

fn sample_mediator() -> MediatorProfile {
    MediatorProfile {
        full_name: "Örnek Uzlaştırmacı".into(),
        tc_kimlik_no: "01234567890".into(),
        registry_no: "12345".into(),
        phone: "05321234567".into(),
        bank_name: "Örnek Bank".into(),
        iban: "TR000000000000000000000000".into(),
        ..Default::default()
    }
}

fn sample_party(case: &CaseFile, role: PartyRoleCode, first: &str, last: &str) -> Party {
    Party {
        id: Uuid::new_v4(),
        case_id: case.id,
        first_name: first.into(),
        last_name: last.into(),
        tc_kimlik_no: "01234567890".into(),
        father_name: "Baba".into(),
        mother_name: "Anne".into(),
        birth_place: "İstanbul".into(),
        birth_date: Some(date(1990, 1, 2)),
        phone: "05321234567".into(),
        turkey_address: "Örnek Mahalle, İstanbul".into(),
        role_code: role,
        role_display_name: role.label().into(),
        offer_required: true,
        is_legal_representative: PartyRoles::is_legal_representative(role),
        ..Default::default()
    }
}

fn document_xml(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#
    )
}

fn para(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

fn write_package(path: &Path, parts: &[(&str, &str)]) {
    let file = fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in parts {
        zip.start_file(*name, options).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn write_report_template(path: &Path, body: &str) {
    write_package(path, &[("word/document.xml", &document_xml(body))]);
}

fn output_part(path: &Path, part: &str) -> Vec<u8> {
    let bytes = fs::read(path).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut entry = archive.by_name(part).unwrap();
    let mut data = Vec::new();
    entry.read_to_end(&mut data).unwrap();
    data
}

fn output_part_string(path: &Path, part: &str) -> String {
    String::from_utf8(output_part(path, part)).unwrap()
}

fn output_text(path: &Path) -> String {
    let xml = output_part_string(path, "word/document.xml");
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

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn convert_pdf(docx: &Path) -> PathBuf {
    let result = PdfConverter::embedded_only().convert(docx, docx.parent().unwrap());
    assert!(result.succeeded, "PDF üretilemedi: {:?}", result.errors);
    PathBuf::from(result.output_path.unwrap())
}

fn line_with<'a>(text: &'a str, needle: &str) -> &'a str {
    text.lines()
        .find(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("satır bulunamadı: {needle}\n{text}"))
}

#[test]
fn rapor_yeri_ayri_alan_kurum_basligi_korunur_ve_eski_sablon_guvenle_eslenir() {
    let case = sample_case("Örnek Kurum", "Örnek Rapor Yeri");
    let report = sample_report(&case);
    let parties = vec![sample_party(&case, PartyRoleCode::Musteki, "Deniz", "Kaya")];
    let dir = tempfile::tempdir().unwrap();

    // Güncel standart şablon: rapor yeri yalnız yer satırında, başlık değişmez.
    let standard_output = dir.path().join("standart.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &sample_mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &standard_output,
        &[],
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let text = output_text(&standard_output);
    let place_line = line_with(&text, "Raporun düzenlendiği yer ve tarihi:");
    assert!(place_line.contains("Örnek Rapor Yeri"), "{place_line}");
    assert!(place_line.contains("19.11.2026"), "{place_line}");
    assert!(!place_line.contains("Cumhuriyet Başsavcılığı"), "{place_line}");
    assert!(!place_line.contains("Örnek Kurum"), "{place_line}");
    assert!(text.contains("Uzlaştırma No: 2026/801"), "{text}");
    assert!(text.contains("Cumhuriyet Başsavcılığı Soruşturma No: 2026/108"), "{text}");
    assert!(text.contains("UZLAŞTIRMA RAPORU"), "{text}");
    let standard_pdf = convert_pdf(&standard_output);
    if let Some(pdf) = pdf_text(&standard_pdf) {
        let flat = collapse_ws(&pdf).replace(" :", ":");
        assert!(flat.contains("Örnek Rapor Yeri 19.11.2026"), "{flat}");
        assert!(flat.contains("Cumhuriyet Başsavcılığı Soruşturma No"), "{flat}");
        assert!(!flat.contains("Örnek Kurum cumhuriyet"), "{}", flat.to_lowercase());
        assert!(!flat.contains("Örnek Kurum Cumhuriyet"), "{flat}");
        assert!(!flat.contains("Cumhuriyet Başsavcılığı 19.11.2026"), "{flat}");
    }

    // Yeni {{rapor.yeri}} alanı başlıkta da kullanılırsa sessizce yanlış belge üretilmez.
    let twice_template = dir.path().join("iki-yer.docx");
    write_report_template(
        &twice_template,
        &format!(
            "{}{}",
            para("{{rapor.yeri}} Başlığı"),
            para("Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}} {{rapor.tarihi}}")
        ),
    );
    let existing = dir.path().join("mevcut.docx");
    fs::write(&existing, b"eski-belge").unwrap();
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &sample_mediator(),
        &twice_template,
        &existing,
        &[],
    );
    assert!(!result.succeeded);
    assert!(result.errors.iter().any(|e| e.contains("{{rapor.yeri}} alanı yalnız rapor yeri satırında")), "{:?}", result.errors);
    assert_eq!(fs::read(&existing).unwrap(), b"eski-belge");

    // Özelleştirilmiş satırda {{rapor.yeri}} yoksa eyleme dönük hata ve eski çıktı korunur.
    let custom_template = dir.path().join("ozel.docx");
    let custom_body = format!(
        "{}{}",
        para("Raporun düzenlendiği yer ve tarihi: {{adliye.ad}} Adliyesi {{rapor.tarihi}}"),
        para("{{rapor.anlatim}}")
    );
    write_report_template(&custom_template, &custom_body);
    let custom_bytes = fs::read(&custom_template).unwrap();
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &sample_mediator(),
        &custom_template,
        &existing,
        &[],
    );
    assert!(!result.succeeded);
    assert!(result.errors.iter().any(|e| e.contains("{{rapor.yeri}}")), "{:?}", result.errors);
    assert!(result.errors.iter().any(|e| e.contains("Şablonu kontrol edin")), "{:?}", result.errors);
    assert_eq!(fs::read(&existing).unwrap(), b"eski-belge");
    assert_eq!(fs::read(&custom_template).unwrap(), custom_bytes);

    // Yer satırı hiç yoksa da güvenli hata verilir.
    let missing_template = dir.path().join("yersiz.docx");
    write_report_template(&missing_template, &format!("{}{}", para("{{adliye.ad}}"), para("{{rapor.anlatim}}")));
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &sample_mediator(),
        &missing_template,
        &existing,
        &[],
    );
    assert!(!result.succeeded);
    assert!(result.errors.iter().any(|e| e.contains("rapor yeri satırı tanınamadı")), "{:?}", result.errors);
    assert_eq!(fs::read(&existing).unwrap(), b"eski-belge");
}

#[test]
fn edimler_rapor_word_ve_pdf_metnine_bir_kez_ve_duzgun_aktarilir() {
    let mut case = sample_case("Örnek Kurum", "Örnek Rapor Yeri");
    case.result = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into();
    let mut report = sample_report(&case);
    report.report_type = ReportType::WithPerformance;
    let client = sample_party(&case, PartyRoleCode::Musteki, "Deniz", "Kaya");
    let mut attorney = sample_party(&case, PartyRoleCode::Vekil, "Veli", "Avukat");
    attorney.attorney_client_id = Some(client.id);
    attorney.bar_association = "Örnek Baro".into();
    attorney.bar_registration_no = "98765".into();
    let long_text = "Uzun açıklama: tarafların üzerinde anlaştığı ödeme planı kapsamında örnek metin devam ediyor ve satır sonunda taşmadan sonraki cümle de korunuyor. ".repeat(3);
    let items = vec![
        PerformanceItem {
            description: "İkinci edim: ödeme <Özel> & \"tırnak\" $Taraf_Ad".into(),
            performance_type: "Maddi".into(),
            amount_or_value: "12.500,50 TL".into(),
            recipient: "Deniz Kaya".into(),
            due_date: Some(date(2026, 11, 19)),
            due_time: Some(NaiveTime::from_hms_opt(14, 30, 0).unwrap()),
            installment_info: "2 taksit".into(),
            completed: true,
            sort_order: 2,
            ..Default::default()
        },
        PerformanceItem {
            sort_order: 3,
            ..Default::default()
        },
        PerformanceItem {
            description: long_text.clone(),
            performance_type: "Parasız edim".into(),
            amount_or_value: "Bir adet örnek".into(),
            recipient: "Deniz Kaya".into(),
            sort_order: 4,
            ..Default::default()
        },
        PerformanceItem {
            description: "Özür dileme".into(),
            performance_type: "Manevi".into(),
            recipient: "Deniz Kaya".into(),
            sort_order: 1,
            ..Default::default()
        },
    ];
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("edimli-rapor.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &[client.clone(), attorney.clone()],
        &sample_mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &output,
        &items,
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let text = output_text(&output);
    let heading = "Uzlaştırma Kapsamında Belirlenen Edimler";
    assert_eq!(text.matches(heading).count(), 1, "başlık bir kez olmalı:\n{text}");
    assert_eq!(text.matches("Mevcut özel anlatım korunur.").count(), 1, "{text}");
    assert!(text.find("Mevcut özel anlatım korunur.").unwrap() < text.find(heading).unwrap());
    assert!(text.find(heading).unwrap() < text.find("İmzalar").unwrap(), "edimler imzalardan önce gelmeli:\n{text}");

    let first_item = line_with(&text, "1. Açıklama: Özür dileme");
    assert!(first_item.contains("Edim türü: Manevi"), "{first_item}");
    assert!(first_item.contains("Alıcı: Deniz Kaya"), "{first_item}");
    assert!(!first_item.contains("Tutar/Değer"), "boş alan etiketi basılmamalı: {first_item}");
    assert!(!first_item.contains("Tarih/Saat"), "{first_item}");
    assert!(!first_item.contains("Taksit"), "{first_item}");
    assert!(!first_item.contains("Durum"), "{first_item}");

    let second_item = line_with(&text, "2. Açıklama: İkinci edim");
    assert!(second_item.contains("ödeme <Özel> & \"tırnak\" $Taraf_Ad"), "{second_item}");
    assert!(second_item.contains("Edim türü: Maddi"), "{second_item}");
    assert!(second_item.contains("Alıcı: Deniz Kaya"), "{second_item}");
    assert!(second_item.contains("Tutar/Değer: 12.500,50 TL"), "{second_item}");
    assert!(second_item.contains("Tarih/Saat: 19.11.2026 14:30"), "{second_item}");
    assert!(second_item.contains("Taksit: 2 taksit"), "{second_item}");
    assert!(second_item.contains("Durum: Tamamlandı"), "{second_item}");

    let third_item = line_with(&text, "3. Açıklama: Uzun açıklama:");
    assert!(third_item.contains(long_text.trim()), "uzun metin tam olmalı: {third_item}");
    assert!(third_item.contains("Edim türü: Parasız edim"), "{third_item}");
    assert!(third_item.contains("Tutar/Değer: Bir adet örnek"), "{third_item}");
    assert!(!text.lines().any(|line| line.starts_with("4. ")), "boş edim numaralanmamalı:\n{text}");

    assert_eq!(text.matches("Özür dileme").count(), 1, "edim bir kez yazılmalı:\n{text}");
    assert_eq!(text.matches("İkinci edim:").count(), 1, "{text}");
    assert_eq!(text.lines().filter(|line| line.starts_with("3. Açıklama: Uzun açıklama:")).count(), 1, "{text}");
    assert_eq!(text.matches("3. Açıklama:").count(), 1, "{text}");

    // Vekil, müvekkilinin hemen ardından imza bölümünde kalır.
    let signature_part = &text[text.find("İmzalar").unwrap()..];
    let client_pos = signature_part.find("Deniz").unwrap();
    let attorney_pos = signature_part.find("Veli").unwrap();
    assert!(client_pos < attorney_pos, "vekil müvekkilinden sonra gelmeli:\n{signature_part}");

    let pdf = convert_pdf(&output);
    if let Some(pdf) = pdf_text(&pdf) {
        let flat = collapse_ws(&pdf);
        assert_eq!(flat.matches(heading).count(), 1, "{flat}");
        assert!(flat.contains("1. Açıklama: Özür dileme"), "{flat}");
        assert!(flat.contains("2. Açıklama: İkinci edim"), "{flat}");
        assert!(flat.contains("ödeme <Özel> & \"tırnak\" $Taraf_Ad"), "{flat}");
        assert!(flat.contains("12.500,50 TL"), "{flat}");
        assert!(flat.contains("19.11.2026 14:30"), "{flat}");
        assert!(flat.contains("2 taksit"), "{flat}");
        assert!(flat.contains("3. Açıklama: Uzun açıklama:"), "{flat}");
        assert_eq!(flat.matches("Özür dileme").count(), 1, "{flat}");
        assert_eq!(flat.matches("İkinci edim:").count(), 1, "{flat}");
    }
}

#[test]
fn edim_yoksa_bos_baslik_basilmaz_ve_eski_sablon_uyumu_korunur() {
    let case = sample_case("Örnek Kurum", "Örnek Rapor Yeri");
    let report = sample_report(&case);
    let parties = vec![sample_party(&case, PartyRoleCode::Musteki, "Deniz", "Kaya")];
    let dir = tempfile::tempdir().unwrap();
    for (name, items) in [
        ("bos.docx", Vec::new()),
        ("bos-edim.docx", vec![PerformanceItem::default()]),
    ] {
        let output = dir.path().join(name);
        let result = DocxTemplateService::generate_report(
            &case,
            &report,
            &parties,
            &sample_mediator(),
            &template("Uzlastirma_Raporu_Sablon.docx"),
            &output,
            &items,
        );
        assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
        assert!(!output_text(&output).contains("Uzlaştırma Kapsamında Belirlenen Edimler"));
    }

    let mut with_performance_case = sample_case("Örnek Kurum", "Örnek Rapor Yeri");
    with_performance_case.result = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into();
    let mut with_performance_report = sample_report(&with_performance_case);
    with_performance_report.report_type = ReportType::WithPerformance;

    let old_template = dir.path().join("eski-edim.docx");
    write_report_template(
        &old_template,
        &format!(
            "{}{}{}",
            para("Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}} {{rapor.tarihi}}"),
            para("{{rapor.anlatim}}"),
            para("İmzalar")
        ),
    );
    let template_bytes = fs::read(&old_template).unwrap();
    let output = dir.path().join("eski-edim-cikti.docx");
    let item = PerformanceItem {
        description: "Özel şablonda edim".into(),
        sort_order: 1,
        ..Default::default()
    };
    let result = DocxTemplateService::generate_report(
        &with_performance_case,
        &with_performance_report,
        &parties,
        &sample_mediator(),
        &old_template,
        &output,
        &[item],
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let text = output_text(&output);
    assert!(text.contains("Uzlaştırma Kapsamında Belirlenen Edimler"), "{text}");
    assert!(text.contains("1. Açıklama: Özel şablonda edim"), "{text}");
    assert_eq!(fs::read(&old_template).unwrap(), template_bytes);

    // İmza bölümü olmayan özelleştirilmiş şablonda edim varsa sessizce atlanmaz.
    let no_signature = dir.path().join("imzasiz.docx");
    write_report_template(
        &no_signature,
        &format!(
            "{}{}",
            para("Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}} {{rapor.tarihi}}"),
            para("{{rapor.anlatim}}")
        ),
    );
    let existing = dir.path().join("mevcut.docx");
    fs::write(&existing, b"eski-belge").unwrap();
    let result = DocxTemplateService::generate_report(
        &with_performance_case,
        &with_performance_report,
        &parties,
        &sample_mediator(),
        &no_signature,
        &existing,
        &[PerformanceItem { description: "Edim".into(), sort_order: 1, ..Default::default() }],
    );
    assert!(!result.succeeded);
    assert!(result.errors.iter().any(|e| e.contains("imza bölümü tanınamadı")), "{:?}", result.errors);
    assert_eq!(fs::read(&existing).unwrap(), b"eski-belge");
}

#[test]
fn anlatimdaki_imzalar_metni_gercek_imza_dayanagi_sanilmaz() {
    let mut case = sample_case("Örnek Kurum", "Örnek Rapor Yeri");
    case.result = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into();
    let mut report = sample_report(&case);
    report.report_type = ReportType::WithPerformance;
    report.narrative = "İmzalar hakkında kullanıcı anlatımı".into();
    let parties = vec![sample_party(&case, PartyRoleCode::Musteki, "Deniz", "Kaya")];
    let item = PerformanceItem {
        description: "Görünür edim".into(),
        sort_order: 1,
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("anlatim-imza.docx");
    write_report_template(
        &template_path,
        &format!(
            "{}{}{}",
            para("Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}} {{rapor.tarihi}}"),
            para("{{rapor.anlatim}}"),
            para("İmzalar")
        ),
    );
    let output = dir.path().join("anlatim-imza-cikti.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &sample_mediator(),
        &template_path,
        &output,
        &[item.clone()],
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let text = output_text(&output);
    let narrative_pos = text.find("İmzalar hakkında kullanıcı anlatımı").expect("anlatım yok");
    let heading_pos = text
        .find("Uzlaştırma Kapsamında Belirlenen Edimler")
        .expect("edim başlığı yok");
    let signature_pos = text.rfind("\nİmzalar").expect("gerçek imza başlığı yok");
    assert!(narrative_pos < heading_pos, "başlık anlatımdan sonra gelmeli:\n{text}");
    assert!(heading_pos < signature_pos, "edimler gerçek imza başlığından önce gelmeli:\n{text}");
    assert!(text.contains("1. Açıklama: Görünür edim"), "{text}");
    let xml = output_part_string(&output, "word/document.xml");
    assert!(!xml.contains("data-uzlastirma-imza-dayanagi"), "geçici işaret çıktıda kalmamalı");

    // Anlatım "İmzalar ..." ile başlasa bile gerçek imza bölümü yoksa işlem güvenle durur.
    let no_signature = dir.path().join("anlatim-imzasiz.docx");
    write_report_template(
        &no_signature,
        &format!(
            "{}{}",
            para("Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}} {{rapor.tarihi}}"),
            para("{{rapor.anlatim}}")
        ),
    );
    let existing = dir.path().join("mevcut.docx");
    fs::write(&existing, b"eski-belge").unwrap();
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &sample_mediator(),
        &no_signature,
        &existing,
        &[item],
    );
    assert!(!result.succeeded);
    assert!(result.errors.iter().any(|error| error.contains("imza bölümü tanınamadı")), "{:?}", result.errors);
    assert_eq!(fs::read(&existing).unwrap(), b"eski-belge");
}

#[test]
fn edimsiz_sonuc_kayitli_edimleri_ciktiya_karistirmaz() {
    let case = sample_case("Örnek Kurum", "Örnek Rapor Yeri");
    let report = sample_report(&case);
    let parties = vec![sample_party(&case, PartyRoleCode::Musteki, "Deniz", "Kaya")];
    let item = PerformanceItem {
        description: "GIZLIEDIM".into(),
        sort_order: 1,
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("edimsiz.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &sample_mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &output,
        &[item.clone()],
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let text = output_text(&output);
    assert!(text.contains("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR."), "{text}");
    assert!(!text.contains("GIZLIEDIM"), "{text}");
    assert!(!text.contains("Uzlaştırma Kapsamında Belirlenen Edimler"), "{text}");

    let mut with_case = case.clone();
    with_case.result = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into();
    let mut with_report = report.clone();
    with_report.report_type = ReportType::WithPerformance;
    with_report.result = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into();
    let with_output = dir.path().join("edimli.docx");
    let result = DocxTemplateService::generate_report(
        &with_case,
        &with_report,
        &parties,
        &sample_mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &with_output,
        &[item],
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let text = output_text(&with_output);
    assert_eq!(text.matches("Uzlaştırma Kapsamında Belirlenen Edimler").count(), 1, "{text}");
    assert!(text.contains("1. Açıklama: GIZLIEDIM"), "{text}");
}

#[test]
fn word_gizliligi_ozel_onek_eksik_alan_ve_diger_parcalari_korur() {
    let dir = tempfile::tempdir().unwrap();
    let names = [
        "Ek_Süre_Talep_Dilekce_Sablon.docx",
        "Istinabe_Dilekcesi_Sablon.docx",
        "Muhtira_Mektup_Sablon.docx",
        "Segbis_Dilekce_Sablon.docx",
        "Tebligat_Talebi_Dilekce_Sablon.docx",
        "Uzlastirma_Raporu_Sablon.docx",
        "Uzlastirma_Teklif_Formu_Sablon.docx",
    ];
    for name in names {
        let core_xml = output_part_string(&template(name), "docProps/core.xml");
        assert!(!core_xml.contains("lastModifiedBy"), "{name} kaynak şablonunda eski düzenleyici kaldırılmalı");
        let core = dom::parse(&core_xml).unwrap();
        assert!(dom::direct_child_index(&core, "title").is_some(), "{name}: başlık alanı korunmalı");
        assert!(dom::direct_child_index(&core, "creator").is_some(), "{name}: oluşturucu alanı korunmalı");
    }

    let case = sample_case("Örnek Kurum", "Örnek Rapor Yeri");
    let party = sample_party(&case, PartyRoleCode::Musteki, "Deniz", "Kaya");
    let mediator = sample_mediator();
    let styles = "<w:styles><w:style w:type=\"paragraph\" w:styleId=\"Normal\"/></w:styles>";
    let app_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>Örnek</Application></Properties>"#;
    let custom_xml = r#"<custom><deger>Korunur</deger></custom>"#;

    // Farklı önekli lastModifiedBy ve eski değerler çıktıya taşınmaz; zorunlu alanlar yazılır.
    let template_path = dir.path().join("ozel-onek.docx");
    let core_input = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Eski Başlık</dc:title><dc:creator>Eski Yazar</dc:creator><x:lastModifiedBy xmlns:x="http://example.invalid/ns">Eski Düzenleyici</x:lastModifiedBy><dc:subject>Konu Korunur</dc:subject><cp:revision>9</cp:revision></cp:coreProperties>"#;
    let document = document_xml(&format!(
        "{}{}",
        para("Görünür metin: {{taraf.ad}} {{taraf.soyad}}"),
        para("Sabit görünüm korunur.")
    ));
    write_package(
        &template_path,
        &[
            ("docProps/core.xml", core_input),
            ("docProps/app.xml", app_xml),
            ("customXml/item1.xml", custom_xml),
            ("word/styles.xml", styles),
            ("word/document.xml", &document),
        ],
    );
    let template_bytes = fs::read(&template_path).unwrap();
    let output = dir.path().join("Gizlilik-Cikti.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &party,
        &mediator,
        &template_path,
        &output,
        None,
        None,
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let core_xml = output_part_string(&output, "docProps/core.xml");
    assert!(!core_xml.contains("lastModifiedBy"), "{core_xml}");
    assert!(!core_xml.contains("Eski Düzenleyici"), "{core_xml}");
    let core = dom::parse(&core_xml).unwrap();
    assert!(core.descendants_local("lastModifiedBy").is_empty());
    assert_eq!(core.descendants_local("title")[0].inner_text(), "Gizlilik-Cikti");
    assert_eq!(core.descendants_local("creator")[0].inner_text(), mediator.full_name);
    assert_eq!(core.descendants_local("subject")[0].inner_text(), "Konu Korunur");
    assert_eq!(core.descendants_local("revision")[0].inner_text(), "9");
    assert_eq!(output_part(&output, "docProps/app.xml"), app_xml.as_bytes());
    assert_eq!(output_part(&output, "customXml/item1.xml"), custom_xml.as_bytes());
    assert_eq!(output_part(&output, "word/styles.xml"), styles.as_bytes());
    let visible = output_text(&output);
    assert!(visible.contains("Görünür metin: Deniz Kaya"), "{visible}");
    assert!(visible.contains("Sabit görünüm korunur."), "{visible}");
    assert_eq!(fs::read(&template_path).unwrap(), template_bytes, "eski kullanıcı şablonu dosyasına dokunulmaz");

    // Eksik başlık/oluşturucu/lastModifiedBy alanları varken de güvenli çalışır.
    let missing_template = dir.path().join("eksik-alan.docx");
    let core_missing = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"><cp:revision>1</cp:revision></cp:coreProperties>"#;
    let document = document_xml(&format!("{}{}", para("Görünür metin: {{taraf.ad}}"), para("Sabit.")));
    write_package(
        &missing_template,
        &[
            ("docProps/core.xml", core_missing),
            ("word/document.xml", &document),
        ],
    );
    let output_missing = dir.path().join("Eksik-Cikti.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &party,
        &mediator,
        &missing_template,
        &output_missing,
        None,
        None,
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let core_missing_xml = output_part_string(&output_missing, "docProps/core.xml");
    assert!(!core_missing_xml.contains("lastModifiedBy"));
    let core = dom::parse(&core_missing_xml).unwrap();
    assert_eq!(core.descendants_local("title")[0].inner_text(), "Eksik-Cikti");
    assert_eq!(core.descendants_local("creator")[0].inner_text(), mediator.full_name);
    assert_eq!(core.descendants_local("revision")[0].inner_text(), "1");
    assert!(output_text(&output_missing).contains("Görünür metin: Deniz"));
}

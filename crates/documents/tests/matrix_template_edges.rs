use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use uuid::Uuid;
use uzlastirma_documents::dom::{self, Element};
use uzlastirma_documents::tokens;
use uzlastirma_documents::*;
use uzlastirma_domain::*;

fn templates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}

fn template(name: &str) -> PathBuf {
    templates_dir().join(name)
}

fn mediator() -> MediatorProfile {
    MediatorProfile {
        full_name: "Ayşe Uzlaştırmacı".into(),
        tc_kimlik_no: "01234567890".into(),
        registry_no: "12345".into(),
        phone: "05321234567".into(),
        email: "ornek@eposta.com".into(),
        bank_name: "Örnek Bank".into(),
        iban: "TR000000000000000000000000".into(),
        address: "Örnek adres".into(),
        ..Default::default()
    }
}

fn sample_file(process: ProcessType) -> CaseFile {
    CaseFile {
        agency_name: "İstanbul".into(),
        conciliation_no: "2026/777".into(),
        process_type: process,
        investigation_no: "2026/100".into(),
        prosecution_no: "2026/55".into(),
        offense_summary: "Örnek suç".into(),
        assignment_date: Some(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()),
        documents_received_date: Some(NaiveDate::from_ymd_opt(2026, 11, 5).unwrap()),
        process_start_date: Some(NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()),
        extension1_enabled: true,
        extension1_date: Some(NaiveDate::from_ymd_opt(2026, 12, 5).unwrap()),
        extension1_days: 10,
        extension1_reason: "Birinci gerekçe".into(),
        extension2_enabled: true,
        extension2_date: Some(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()),
        extension2_days: 20,
        extension2_reason: "İkinci gerekçe".into(),
        result: "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into(),
        report_place: "İstanbul".into(),
        ..Default::default()
    }
}

fn party(case_id: Uuid, role: PartyRoleCode, first: &str, last: &str, address: &str) -> Party {
    Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: first.into(),
        last_name: last.into(),
        tc_kimlik_no: "10000000008".into(),
        father_name: "Baba".into(),
        mother_name: "Anne".into(),
        birth_place: "İstanbul".into(),
        birth_date: Some(NaiveDate::from_ymd_opt(1990, 1, 2).unwrap()),
        phone: "05321234567".into(),
        turkey_address: address.into(),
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

fn write_template(path: &Path, body: &str) {
    let xml = document_xml(body);
    write_package(path, &[("word/document.xml", &xml)]);
}

fn para(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

fn para_runs(parts: &[&str]) -> String {
    let mut out = String::from("<w:p>");
    for part in parts {
        out.push_str(r#"<w:r><w:t xml:space="preserve">"#);
        out.push_str(part);
        out.push_str("</w:t></w:r>");
    }
    out.push_str("</w:p>");
    out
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

fn output_root(path: &Path) -> Element {
    dom::parse(&output_part_string(path, "word/document.xml")).unwrap()
}

fn output_paragraphs(path: &Path) -> Vec<String> {
    let root = output_root(path);
    root.descendants_local("p")
        .into_iter()
        .map(|p| p.inner_text())
        .collect()
}

fn output_text(path: &Path) -> String {
    output_paragraphs(path).join("\n")
}

fn part_text(path: &Path, part: &str) -> String {
    let root = dom::parse(&output_part_string(path, part)).unwrap();
    root.inner_text()
}

fn stage_leftovers(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with(".uzlastirma-"))
        .collect()
}

#[test]
fn malformed_or_incomplete_templates_fail_cleanly_and_preserve_existing_output() {
    let case = sample_file(ProcessType::Investigation);
    let recipient = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("mevcut.docx");
    fs::write(&output, b"pristine").unwrap();

    // Not a zip archive.
    let not_zip = dir.path().join("bozuk.docx");
    fs::write(&not_zip, b"not a zip").unwrap();
    let result = DocxTemplateService::generate_offer(
        &case,
        &recipient,
        &mediator(),
        &not_zip,
        &output,
        None,
        None,
    );
    assert!(!result.succeeded);
    assert_eq!(fs::read(&output).unwrap(), b"pristine");
    assert!(stage_leftovers(dir.path()).is_empty());

    // Zip without word/document.xml.
    let no_document = dir.path().join("belgesiz.docx");
    write_package(&no_document, &[("word/styles.xml", "<w:styles/>")]);
    let result = DocxTemplateService::generate_report(
        &case,
        &Report::default(),
        &[recipient.clone()],
        &mediator(),
        &no_document,
        &output,
        &[],
    );
    assert!(!result.succeeded);
    assert!(result.errors.iter().any(|e| e.contains("DOCX ana belge bölümü")), "{:?}", result.errors);
    assert_eq!(fs::read(&output).unwrap(), b"pristine");
    assert!(stage_leftovers(dir.path()).is_empty());

    // document.xml without a w:body element.
    let no_body = dir.path().join("bodysiz.docx");
    write_package(
        &no_body,
        &[
            (
                "word/document.xml",
                r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#,
            ),
            ("word/styles.xml", "<w:styles/>"),
        ],
    );
    let result = DocxTemplateService::generate_offer(
        &case,
        &recipient,
        &mediator(),
        &no_body,
        &output,
        None,
        None,
    );
    assert!(!result.succeeded);
    assert_eq!(fs::read(&output).unwrap(), b"pristine");

    // Malformed XML.
    let bad_xml = dir.path().join("bozukxml.docx");
    write_package(
        &bad_xml,
        &[("word/document.xml", "<w:document><w:body><w:p></w:document>")],
    );
    let result = DocxTemplateService::generate_offer(
        &case,
        &recipient,
        &mediator(),
        &bad_xml,
        &output,
        None,
        None,
    );
    assert!(!result.succeeded);
    assert_eq!(fs::read(&output).unwrap(), b"pristine");
    assert!(stage_leftovers(dir.path()).is_empty());

    // A valid template creates missing nested output directories and leaves the template untouched.
    let valid_template = dir.path().join("gecerli.docx");
    let body = para("{{taraf.ad}} {{taraf.soyad}}");
    write_template(&valid_template, &body);
    let template_bytes = fs::read(&valid_template).unwrap();
    let nested_output = dir.path().join("yeni").join("alt").join("teklif.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &recipient,
        &mediator(),
        &valid_template,
        &nested_output,
        None,
        None,
    );
    assert!(result.succeeded, "{:?}", result.errors);
    assert_eq!(PathBuf::from(&result.output_path), nested_output);
    assert!(nested_output.is_file());
    assert!(output_text(&nested_output).contains("Deniz Yılmaz"));
    assert_eq!(fs::read(&valid_template).unwrap(), template_bytes);
}

#[test]
fn unresolved_tokens_are_deduplicated_case_insensitively_across_content_parts() {
    let case = sample_file(ProcessType::Investigation);
    let recipient = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let dir = tempfile::tempdir().unwrap();

    // Same unknown token in different casing is reported once.
    let template_path = dir.path().join("bilinmeyen.docx");
    write_template(
        &template_path,
        &format!("{}{}", para("{{Bilinmeyen}} {{bilinmeyen}} {{taraf.ad}}"), para("{{bilinmeyen}}")),
    );
    let output = dir.path().join("cikti.docx");
    fs::write(&output, b"eski").unwrap();
    let result = DocxTemplateService::generate_offer(
        &case,
        &recipient,
        &mediator(),
        &template_path,
        &output,
        None,
        None,
    );
    assert!(!result.succeeded);
    assert_eq!(result.unresolved_tokens.len(), 1, "{:?}", result.unresolved_tokens);
    assert_eq!(result.unresolved_tokens[0].to_ascii_lowercase(), "{{bilinmeyen}}");
    assert!(result.errors.iter().any(|e| e.contains("Çözülememiş DOCX")), "{:?}", result.errors);
    assert_eq!(fs::read(&output).unwrap(), b"eski");
    assert!(stage_leftovers(dir.path()).is_empty());

    // Unknown tokens in header, footer, footnotes and endnotes all block publishing.
    for (part, content) in [
        (
            "word/header1.xml",
            r#"<?xml version="1.0"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>{{header.yok}}</w:t></w:r></w:p></w:hdr>"#,
        ),
        (
            "word/footer1.xml",
            r#"<?xml version="1.0"?><w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>{{footer.yok}}</w:t></w:r></w:p></w:ftr>"#,
        ),
        (
            "word/footnotes.xml",
            r#"<?xml version="1.0"?><w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>{{not.yok}}</w:t></w:r></w:p></w:footnotes>"#,
        ),
        (
            "word/endnotes.xml",
            r#"<?xml version="1.0"?><w:endnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>{{son_not.yok}}</w:t></w:r></w:p></w:endnotes>"#,
        ),
    ] {
        let path = dir.path().join(format!("{}.docx", part.replace('/', "_")));
        let document = document_xml(&para("{{taraf.ad}} {{taraf.soyad}}"));
        write_package(&path, &[("word/document.xml", &document), (part, content)]);
        let out = dir.path().join(format!("{}.out.docx", part.replace('/', "_")));
        let result = DocxTemplateService::generate_offer(
            &case,
            &recipient,
            &mediator(),
            &path,
            &out,
            None,
            None,
        );
        assert!(!result.succeeded, "{part} should fail");
        assert_eq!(result.unresolved_tokens.len(), 1, "{part}: {:?}", result.unresolved_tokens);
        assert!(!out.exists(), "{part} output must not be created");
    }

    // Tokens in opaque non-content parts are not interpreted and bytes stay intact.
    let opaque_template = dir.path().join("opaque.docx");
    let document = document_xml(&format!(
        "{}{}",
        para("{{taraf.ad}} {{taraf.soyad}}"),
        para("Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}}")
    ));
    let custom_xml = r#"<custom>{{taraf.ad}}</custom>"#;
    let footer = r#"<?xml version="1.0"?><w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>Sabit alt bilgi</w:t></w:r></w:p></w:ftr>"#;
    write_package(
        &opaque_template,
        &[
            ("word/document.xml", &document),
            ("customXml/item1.xml", custom_xml),
            ("word/footer1.xml", footer),
        ],
    );
    let opaque_output = dir.path().join("opaque-out.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &Report::default(),
        &[recipient.clone()],
        &mediator(),
        &opaque_template,
        &opaque_output,
        &[],
    );
    assert!(result.succeeded, "{:?}", result.errors);
    assert_eq!(output_part_string(&opaque_output, "customXml/item1.xml"), custom_xml);
    assert_eq!(output_part_string(&opaque_output, "word/footer1.xml"), footer);
    assert!(!output_text(&opaque_output).contains("{{"));
}

#[test]
fn header_footer_and_notes_tokens_resolve_even_split_across_runs() {
    let case = sample_file(ProcessType::Investigation);
    let first = party(case.id, PartyRoleCode::Musteki, "Deniz", "Kaya", "Adres 1");
    let second = party(case.id, PartyRoleCode::Supheli, "Ece", "Yılmaz", "Adres 2");
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("parts.docx");
    let document = document_xml(&format!(
        "{}{}",
        para("Gövde: {{taraf.ad}} {{taraf2.ad}}"),
        para("Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}}")
    ));
    let header = r#"<?xml version="1.0"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>{{tar</w:t></w:r><w:r><w:t>af.ad}}</w:t></w:r></w:p></w:hdr>"#;
    let footer = r#"<?xml version="1.0"?><w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>{{taraf2.soyad}}</w:t></w:r></w:p></w:ftr>"#;
    let footnotes = r#"<?xml version="1.0"?><w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>{{taraf.soyad}}</w:t></w:r></w:p></w:footnotes>"#;
    let endnotes = r#"<?xml version="1.0"?><w:endnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>{{taraf2.ad}}</w:t></w:r></w:p></w:endnotes>"#;
    let styles = "<w:styles/>";
    write_package(
        &template_path,
        &[
            ("word/header1.xml", header),
            ("word/footer1.xml", footer),
            ("word/footnotes.xml", footnotes),
            ("word/endnotes.xml", endnotes),
            ("word/styles.xml", styles),
            ("word/document.xml", &document),
        ],
    );
    let output = dir.path().join("out.docx");
    let report = Report {
        case_id: case.id,
        narrative: "Anlatım".into(),
        ..Default::default()
    };
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &[first, second],
        &mediator(),
        &template_path,
        &output,
        &[],
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    assert_eq!(part_text(&output, "word/header1.xml"), "Deniz");
    assert_eq!(part_text(&output, "word/footer1.xml"), "Yılmaz");
    assert_eq!(part_text(&output, "word/footnotes.xml"), "Kaya");
    assert_eq!(part_text(&output, "word/endnotes.xml"), "Ece");
    assert!(output_text(&output).contains("Gövde: Deniz Ece"));
    // Parts without tokens keep their exact bytes.
    assert_eq!(output_part_string(&output, "word/styles.xml"), styles);
}

#[test]
fn tokens_split_across_many_runs_and_literal_values_are_not_reparsed() {
    let case = sample_file(ProcessType::Investigation);
    let mut recipient = party(case.id, PartyRoleCode::Musteki, "", "", "Adres");
    recipient.first_name = "Literal {{taraf.soyad}} $100\nİkinci satır".into();
    recipient.last_name = "Soyad".into();
    let mut med = mediator();
    med.full_name = "Uzlaştırmacı {{uzlastirmaci.ad_soyad}}".into();
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("runs.docx");
    let mut runs = vec!["{", "{", "t", "a", "r", "a", "f", ".", "a", "d", "}", "}"];
    runs.push(" - ");
    runs.push("{{uzlastirmaci.ad_soyad}}");
    let body = para_runs(&runs);
    write_template(&template_path, &body);
    let output = dir.path().join("out.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &recipient,
        &med,
        &template_path,
        &output,
        None,
        None,
    );
    assert!(result.succeeded, "{:?}", result.errors);
    let paragraphs = output_paragraphs(&output);
    assert_eq!(paragraphs.len(), 1);
    let text = &paragraphs[0];
    assert!(
        text.contains("Literal {{taraf.soyad}} $100")
            && text.contains("İkinci satır - Uzlaştırmacı {{uzlastirmaci.ad_soyad}}"),
        "text={text:?}"
    );
    let xml = output_part_string(&output, "word/document.xml");
    assert_eq!(xml.matches("<w:br").count(), 1, "xml={xml}");

    // Multiple tokens and text segments in the same paragraph keep correct offsets.
    let multi = dir.path().join("multi.docx");
    write_template(
        &multi,
        &para_runs(&["Baş {{taraf.ad}}", " orta {{taraf.soyad}}", " son"]),
    );
    let multi_out = dir.path().join("multi-out.docx");
    let recipient = party(case.id, PartyRoleCode::Musteki, "Ali", "Veli", "Adres");
    let result = DocxTemplateService::generate_offer(
        &case,
        &recipient,
        &mediator(),
        &multi,
        &multi_out,
        None,
        None,
    );
    assert!(result.succeeded, "{:?}", result.errors);
    assert_eq!(output_text(&multi_out), "Baş Ali orta Veli son");
}

#[test]
fn offer_role_markers_cover_every_role_and_process() {
    let dir = tempfile::tempdir().unwrap();
    let stock_template = template("Uzlastirma_Teklif_Formu_Sablon.docx");
    let original_bytes = fs::read(&stock_template).unwrap();
    let mut case = sample_file(ProcessType::Investigation);
    case.offense_summary = "Hakaret".into();

    for process in [ProcessType::Investigation, ProcessType::Prosecution] {
        case.process_type = process;
        for role in PartyRoleCode::ALL {
            let expected_row: usize = match role {
                PartyRoleCode::MustekiKanuniTemsilcisi
                | PartyRoleCode::MagdurunKanuniTemsilcisi
                | PartyRoleCode::KatilaninKanuniTemsilcisi
                | PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi => 2,
                PartyRoleCode::SuctanZararGoren => 3,
                PartyRoleCode::SuctanZararGoreninKanuniTemsilcisi => 4,
                PartyRoleCode::Sanik | PartyRoleCode::Supheli => 5,
                PartyRoleCode::SaniginKanuniTemsilcisi
                | PartyRoleCode::SuphelininKanuniTemsilcisi => 6,
                _ => 1,
            };
            let client = party(case.id, PartyRoleCode::Musteki, "Efe", "Karaca", "Adres");
            let mut recipient = party(case.id, role, "Deniz", "Kaya", "Adres");
            let mut attorney_client: Option<&Party> = None;
            if role == PartyRoleCode::Vekil {
                recipient.attorney_client_id = Some(client.id);
                recipient.bar_association = "İstanbul Barosu".into();
                recipient.bar_registration_no = "00482".into();
                attorney_client = Some(&client);
            }
            let output = dir
                .path()
                .join(format!("{}-{}.docx", process as i32, role as i32));
            let result = DocxTemplateService::generate_offer(
                &case,
                &recipient,
                &mediator(),
                &stock_template,
                &output,
                None,
                attorney_client,
            );
            assert!(
                result.succeeded,
                "process={process:?} role={role:?} errors={:?} unresolved={:?}",
                result.errors,
                result.unresolved_tokens
            );
            let output_path = PathBuf::from(&result.output_path);
            let rows: Vec<String> = output_paragraphs(&output_path)
                .into_iter()
                .filter(|text| {
                    text.len() > 3
                        && text.as_bytes()[0].is_ascii_digit()
                        && text.as_bytes()[1] == b'.'
                        && text.as_bytes()[2] == b' '
                        && text.as_bytes()[3] == b'('
                })
                .collect();
            assert_eq!(rows.len(), 6, "process={process:?} role={role:?} rows={rows:?}");
            for (index, row) in rows.iter().enumerate() {
                let number = index + 1;
                let expected_prefix = if number == expected_row {
                    format!("{number}. (X)")
                } else {
                    format!("{number}. ( )")
                };
                assert!(
                    row.starts_with(&expected_prefix),
                    "process={process:?} role={role:?} row={number} expected={expected_prefix} row={row:?}"
                );
            }
            if expected_row != 1 {
                assert!(
                    rows[0].contains("Mağdur/Müşteki/Katılan"),
                    "row1 generic label missing: {:?}",
                    rows[0]
                );
            }
            let text = output_text(&output_path);
            assert!(!text.contains('$'), "unresolved dollar in {role:?}: {text}");
            assert!(text.contains("Deniz"), "recipient missing in {role:?}");
            if process == ProcessType::Prosecution {
                assert!(text.contains("Kovuşturma"), "process label missing for {role:?}");
            } else {
                assert!(text.contains("Soruşturma"), "process label missing for {role:?}");
            }
        }
    }
    assert_eq!(fs::read(&stock_template).unwrap(), original_bytes, "template modified");
}

#[test]
fn attorney_and_represented_offer_edge_cases() {
    let case = sample_file(ProcessType::Investigation);
    let other_case = sample_file(ProcessType::Investigation);
    let client = party(case.id, PartyRoleCode::Musteki, "Efe", "Karaca", "Adres");
    let mut attorney = party(case.id, PartyRoleCode::Vekil, "Ahmet", "Karaca", "Vekil adresi");
    attorney.attorney_client_id = Some(client.id);
    attorney.bar_association = "İstanbul Barosu".into();
    attorney.bar_registration_no = "00482".into();
    let dir = tempfile::tempdir().unwrap();
    let body = format!("{}{}", para("{{taraf.ad_soyad}}"), para("{{taraf.baro_sicil}}"));
    let custom_template = dir.path().join("custom.docx");
    write_template(&custom_template, &body);

    // Attorney from another case is rejected.
    let mut foreign_attorney = attorney.clone();
    foreign_attorney.case_id = other_case.id;
    let out = dir.path().join("foreign.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &foreign_attorney,
        &mediator(),
        &custom_template,
        &out,
        None,
        Some(&client),
    );
    assert!(!result.succeeded);
    assert!(result.errors.iter().any(|e| e == "Vekil bu dosyaya ait değil."), "{:?}", result.errors);
    assert!(!out.exists());

    // Missing client.
    let out = dir.path().join("no-client.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &attorney,
        &mediator(),
        &custom_template,
        &out,
        None,
        None,
    );
    assert!(!result.succeeded);
    assert!(
        result.errors.iter().any(|e| e == "Vekil Ahmet Karaca: dosyadan temsil edilen kişiyi seçin."),
        "{:?}",
        result.errors
    );
    assert!(!out.exists());

    // Missing bar details (existing output preserved).
    let mut no_bar = attorney.clone();
    no_bar.bar_registration_no = "  ".into();
    fs::write(&out, b"eski").unwrap();
    let result = DocxTemplateService::generate_offer(
        &case,
        &no_bar,
        &mediator(),
        &custom_template,
        &out,
        None,
        Some(&client),
    );
    assert!(!result.succeeded);
    assert!(
        result.errors.iter().any(|e| e == "Vekil Ahmet Karaca: baro ve sicil numarasını doldurun."),
        "{:?}",
        result.errors
    );
    assert_eq!(fs::read(&out).unwrap(), b"eski");

    // Valid attorney offer uses Vekili suffix and bar line. The stock template is
    // required here because attorney offers restructure the C identity rows.
    let _ = fs::remove_file(&out);
    let stock = template("Uzlastirma_Teklif_Formu_Sablon.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &attorney,
        &mediator(),
        &stock,
        &out,
        None,
        Some(&client),
    );
    assert!(result.succeeded, "{:?}", result.errors);
    let text = output_text(Path::new(&result.output_path));
    assert!(
        text.contains("Ahmet Karaca") && text.contains("(Efe Karaca’nın Vekili)"),
        "text={text}"
    );
    assert!(text.contains("İstanbul Barosu / 00482"), "text={text}");
    assert!(!text.contains('$'), "unresolved dollar: {text}");

    // Guardian recipient with a valid child link shows Kanuni Temsilcisi.
    let child = party(case.id, PartyRoleCode::AdliSurectekiCocuk, "Ali", "Kaya", "Çocuk adresi");
    let mut guardian = party(
        case.id,
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        "Veli",
        "Kaya",
        "Veli adresi",
    );
    guardian.represented_party_id = Some(child.id);
    let mut child_link = child.clone();
    child_link.legal_representative_id = Some(guardian.id);
    let guardian_out = dir.path().join("guardian.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &guardian,
        &mediator(),
        &custom_template,
        &guardian_out,
        Some(&child_link),
        None,
    );
    assert!(result.succeeded, "{:?}", result.errors);
    let text = output_text(&guardian_out);
    assert!(
        text.contains("Veli Kaya") && text.contains("(Ali Kaya’nın Kanuni Temsilcisi)"),
        "text={text:?}"
    );
    assert!(!text.contains("Vekili"), "text={text:?}");

    // Passing an unlinked represented party is ignored instead of being imagined as a link.
    let mut unlinked_guardian = guardian.clone();
    unlinked_guardian.represented_party_id = None;
    let unlinked_out = dir.path().join("unlinked.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &unlinked_guardian,
        &mediator(),
        &custom_template,
        &unlinked_out,
        Some(&child),
        None,
    );
    assert!(result.succeeded, "{:?}", result.errors);
    let text = output_text(&unlinked_out);
    assert!(text.contains("Veli Kaya"), "text={text:?}");
    assert!(!text.contains("Kanuni Temsilcisi"), "unlinked relationship leaked: {text:?}");

    // Turkish uppercase agency and vowel-harmony suffixes across names.
    let mut case_upper = case.clone();
    case_upper.agency_name = "izmir".into();
    let suffix_template = dir.path().join("suffix.docx");
    write_template(&suffix_template, &format!("{}{}", para("{{adliye.buyuk}}"), para("{{taraf.ad_soyad}}")));
    for (represented_first, represented_last, expected_suffix) in [
        ("Ali", "Kaya", "Ali Kaya’nın Kanuni Temsilcisi"),
        ("Can", "Öz", "Can Öz’ün Kanuni Temsilcisi"),
        ("Ali", "Su", "Ali Su’nun Kanuni Temsilcisi"),
        ("Deniz", "Işık", "Deniz Işık’ın Kanuni Temsilcisi"),
    ] {
        let child = party(case.id, PartyRoleCode::AdliSurectekiCocuk, represented_first, represented_last, "Adres");
        let mut guardian = party(
            case.id,
            PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
            "Veli",
            "Kaya",
            "Adres",
        );
        guardian.represented_party_id = Some(child.id);
        let mut child_link = child.clone();
        child_link.legal_representative_id = Some(guardian.id);
        let out = dir.path().join(format!("suffix-{represented_first}-{represented_last}.docx"));
        let result = DocxTemplateService::generate_offer(
            &case_upper,
            &guardian,
            &mediator(),
            &suffix_template,
            &out,
            Some(&child_link),
            None,
        );
        assert!(result.succeeded, "{:?}", result.errors);
        let text = output_text(Path::new(&result.output_path));
        assert!(text.contains("İZMİR"), "agency not Turkish-uppercased: {text:?}");
        assert!(
            text.contains(&expected_suffix),
            "expected suffix {expected_suffix:?} in {text:?}"
        );
    }
}

#[test]
fn extension_petition_template_contracts_and_explicit_ordinal() {
    let case = sample_file(ProcessType::Investigation);
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("dilekce.docx");
    fs::write(&existing, b"eski-dilekce").unwrap();

    // Missing {{ek_sure.sira}} fails and preserves existing file.
    let no_ordinal = dir.path().join("no-ordinal.docx");
    write_template(
        &no_ordinal,
        &para("{{adliye.buyuk}} {{dosya.uzlastirma_no}} {{ek_sure.gerekce}} {{ek_sure.son_tarih}} {{ek_sure.gun}} {{uzlastirmaci.ad_soyad}}"),
    );
    let result = DocxTemplateService::generate_extension_petition(
        &case,
        &mediator(),
        false,
        10,
        "Gerekçe",
        &no_ordinal,
        &existing,
    );
    assert!(!result.succeeded);
    assert!(result.errors.iter().any(|e| e.contains("Ek süre şablonunun alanları tanınamadı")), "{:?}", result.errors);
    assert_eq!(fs::read(&existing).unwrap(), b"eski-dilekce");

    // Missing one required token fails cleanly.
    let missing_token = dir.path().join("missing-token.docx");
    write_template(
        &missing_token,
        &para("{{adliye.buyuk}} {{dosya.uzlastirma_no}} {{ek_sure.gerekce}} {{ek_sure.sira}} {{ek_sure.gun}} {{uzlastirmaci.ad_soyad}}"),
    );
    let result = DocxTemplateService::generate_extension_petition(
        &case,
        &mediator(),
        false,
        10,
        "Gerekçe",
        &missing_token,
        &existing,
    );
    assert!(!result.succeeded);
    assert_eq!(fs::read(&existing).unwrap(), b"eski-dilekce");

    // Explicit ordinal token switches text for the second petition.
    let explicit = dir.path().join("explicit.docx");
    write_template(
        &explicit,
        &para("{{adliye.buyuk}}|{{dosya.uzlastirma_no}}|{{ek_sure.gerekce}}|{{ek_sure.sira}}|{{ek_sure.son_tarih}}|{{ek_sure.gun}}|{{uzlastirmaci.ad_soyad}}"),
    );
    let first_out = dir.path().join("first.docx");
    let result = DocxTemplateService::generate_extension_petition(
        &case,
        &mediator(),
        false,
        10,
        "Gerekçe",
        &explicit,
        &first_out,
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let first_text = output_text(Path::new(&result.output_path));
    assert_eq!(
        first_text,
        "İSTANBUL|2026/777|Gerekçe||25.12.2026|10|Ayşe Uzlaştırmacı"
    );
    let second_out = dir.path().join("second.docx");
    let result = DocxTemplateService::generate_extension_petition(
        &case,
        &mediator(),
        true,
        10,
        "Gerekçe",
        &explicit,
        &second_out,
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let second_text = output_text(Path::new(&result.output_path));
    assert_eq!(
        second_text,
        "İSTANBUL|2026/777|Gerekçe|ikinci |04.01.2027|10|Ayşe Uzlaştırmacı"
    );

    // Blank reason and out-of-range days fail without creating output.
    let none_out = dir.path().join("none.docx");
    for (second, days, reason) in [(false, 0, "Gerekçe"), (false, 21, "Gerekçe"), (false, 5, "   ")] {
        let result = DocxTemplateService::generate_extension_petition(
            &case,
            &mediator(),
            second,
            days,
            reason,
            &explicit,
            &none_out,
        );
        assert!(!result.succeeded);
        assert!(!none_out.exists());
    }
}

#[test]
fn supplementary_tokens_blank_placeholders_counts_and_casing() {
    let ellipsis = "\u{2026}\u{2026}\u{2026}\u{2026}";
    let dir = tempfile::tempdir().unwrap();

    // Notice with unsupplied optional values gets four ellipsis characters in each blank field.
    let mut file = sample_file(ProcessType::Prosecution);
    file.agency_name = "KÜÇÜKÇEKMECE".into();
    file.result.clear();
    let mut blank_party = party(file.id, PartyRoleCode::Musteki, "Ceren", "Öztürk", "");
    blank_party.tc_kimlik_no.clear();
    blank_party.father_name.clear();
    blank_party.mother_name.clear();
    blank_party.birth_place.clear();
    blank_party.birth_date = None;
    blank_party.phone.clear();
    let mut empty_mediator = mediator();
    empty_mediator.phone.clear();
    let notice_template = dir.path().join("notice.docx");
    write_template(
        &notice_template,
        &format!(
            "{}{}{}",
            para("{{adliye.buyuk}}|{{dosya.uzlastirma_no}}|{{taraf.ad}}|{{taraf.soyad}}|{{taraf.adres}}|{{dosya.esas_no}}|{{uzlastirmaci.ad_soyad}}"),
            para("{{adliye.ad}}|{{dosya.turu_kucuk}}|{{tebligat.taraf_sayisi}}|{{tebligat.teklif_sayfa_sayisi}}"),
            para("{{uzlastirmaci.telefon}}|{{dosya.sonuc}}|{{ek_belge.ceza_infaz_kurumu}}|{{ek_belge.talimat_yeri}}|{{taraf.tckn}}|{{taraf.baba_adi}}|{{taraf.anne_adi}}|{{taraf.dogum_yeri}}|{{taraf.dogum_tarihi}}|{{taraf.telefon}}")
        ),
    );
    let notice_out = dir.path().join("notice-out.docx");
    let details = SupplementaryDetails {
        prison: "Silivri Cezaevi".into(),
        authority: String::new(),
    };
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Notice,
        &file,
        &[blank_party.clone()],
        &empty_mediator,
        &details,
        &notice_template,
        &notice_out,
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let lines = output_paragraphs(&notice_out);
    assert_eq!(
        lines[0],
        format!("KÜÇÜKÇEKMECE|2026/777|Ceren|Öztürk|{ellipsis}|2026/55|Ayşe Uzlaştırmacı")
    );
    assert_eq!(lines[1], "Küçükçekmece|kovuşturma|1|2");
    assert_eq!(
        lines[2],
        format!(
            "{ellipsis}|{ellipsis}|Silivri Cezaevi|{ellipsis}|{ellipsis}|{ellipsis}|{ellipsis}|{ellipsis}|{ellipsis}|{ellipsis}"
        )
    );

    // Segbis uses explicit fields and lower-cased outcome text without the trailing period.
    file.result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
    let segbis_template = dir.path().join("segbis.docx");
    write_template(
        &segbis_template,
        &format!(
            "{}{}",
            para("{{adliye.buyuk}}|{{dosya.uzlastirma_no}}|{{taraf.ad}}|{{taraf.soyad}}|{{taraf.adres}}|{{taraf.tckn}}|{{dosya.esas_no}}|{{uzlastirmaci.ad_soyad}}|{{ek_belge.ceza_infaz_kurumu}}"),
            para("{{dosya.sonuc}}")
        ),
    );
    let segbis_out = dir.path().join("segbis-out.docx");
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Segbis,
        &file,
        &[blank_party.clone()],
        &mediator(),
        &SupplementaryDetails {
            prison: "Silivri Cezaevi".into(),
            authority: String::new(),
        },
        &segbis_template,
        &segbis_out,
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let text = output_text(&segbis_out);
    assert!(text.contains("Silivri Cezaevi"), "text={text}");
    assert!(text.contains("uzlaşma edimsiz sağlanmıştır"), "text={text}");
    assert!(!text.contains("SAĞLANMIŞTIR."), "text={text}");

    // Rogatory with prosecution case uses lowercase process label and blanks authority.
    let rogatory_template = dir.path().join("rogatory.docx");
    write_template(
        &rogatory_template,
        &format!(
            "{}{}",
            para("{{adliye.buyuk}}|{{dosya.uzlastirma_no}}|{{taraf.ad}}|{{taraf.soyad}}|{{taraf.adres}}|{{taraf.tckn}}|{{dosya.esas_no}}|{{uzlastirmaci.ad_soyad}}|{{ek_belge.talimat_yeri}}"),
            para("{{dosya.turu_kucuk}}|{{dosya.sonuc}}")
        ),
    );
    let rogatory_out = dir.path().join("rogatory-out.docx");
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Rogatory,
        &file,
        &[blank_party.clone()],
        &mediator(),
        &SupplementaryDetails::default(),
        &rogatory_template,
        &rogatory_out,
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let lines = output_paragraphs(&rogatory_out);
    assert!(lines[0].contains(&format!("|{ellipsis}")), "{:?}", lines[0]);
    assert_eq!(lines[1], "kovuşturma|uzlaşma edimsiz sağlanmıştır");

    // Service request expands one bookmarked row per selected party and prints exact counts.
    let mut service_file = sample_file(ProcessType::Investigation);
    service_file.result = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into();
    let parties: Vec<Party> = (0..3)
        .map(|index| {
            let mut p = party(
                service_file.id,
                PartyRoleCode::Magdur,
                ["Selin", "Ceren", "Deniz"][index],
                ["Aksoy", "Öztürk", "Karaca"][index],
                "",
            );
            p.tc_kimlik_no = format!("1000000000{index}");
            p
        })
        .collect();
    let service_template = dir.path().join("service.docx");
    let bookmarked_row = r#"<w:p><w:bookmarkStart w:id="1" w:name="UzlastirmaTebligatTaraf"/><w:r><w:t xml:space="preserve">{{taraf.sifat}} {{taraf.ad}} {{taraf.soyad}} “{{taraf.adres}}” adresine;</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>"#;
    write_template(
        &service_template,
        &format!(
            "{}{}{}{}{}",
            para("{{adliye.buyuk}}|{{dosya.uzlastirma_no}}|{{taraf.ad}}|{{taraf.soyad}}|{{taraf.adres}}|{{dosya.esas_no}}|{{uzlastirmaci.ad_soyad}}|{{uzlastirmaci.telefon}}|{{dosya.turu_kucuk}}|{{dosya.sonuc}}"),
            bookmarked_row,
            para("{{tebligat.taraf_sayisi}} Adet Uzlaşma Teklif Formu ({{tebligat.teklif_sayfa_sayisi}} Sayfa)"),
            para("Sonuç: {{dosya.sonuc}}"),
            para("Küçük not"),
        ),
    );
    let service_out = dir.path().join("service-out.docx");
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Service,
        &service_file,
        &parties,
        &mediator(),
        &SupplementaryDetails::default(),
        &service_template,
        &service_out,
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let lines = output_paragraphs(&service_out);
    let text = lines.join("\n");
    for p in &parties {
        assert!(text.contains(&format!("{} {}", p.first_name, p.last_name)), "missing {}: {text}", p.first_name);
    }
    let recipient_rows: Vec<&String> = lines.iter().filter(|line| line.ends_with("adresine;")).collect();
    assert_eq!(recipient_rows.len(), 3, "text={text}");
    assert!(recipient_rows.iter().all(|line| line.contains(ellipsis)), "text={text}");
    assert!(text.contains("3 Adet Uzlaşma Teklif Formu (6 Sayfa)"), "text={text}");
    assert!(text.contains("soruşturma"), "text={text}");
    assert!(text.contains("uzlaşma edimli sağlanmıştır"), "text={text}");
    assert!(!text.contains("{{"), "unresolved:\n{text}");
}

#[test]
fn supplementary_validation_failures_do_not_write_output() {
    let dir = tempfile::tempdir().unwrap();
    let file = sample_file(ProcessType::Investigation);
    let foreign = party(Uuid::new_v4(), PartyRoleCode::Musteki, "Yabancı", "Kişi", "Adres");
    let template_path = dir.path().join("supp.docx");
    write_template(
        &template_path,
        &para("{{adliye.buyuk}} {{dosya.uzlastirma_no}} {{taraf.ad}} {{taraf.soyad}} {{taraf.adres}} {{dosya.esas_no}} {{uzlastirmaci.ad_soyad}}"),
    );
    let output = dir.path().join("out.docx");
    fs::write(&output, b"eski").unwrap();

    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Notice,
        &file,
        &[foreign],
        &mediator(),
        &SupplementaryDetails::default(),
        &template_path,
        &output,
    );
    assert!(!result.succeeded);
    assert_eq!(result.errors[0], "Belgedeki taraflar bu dosyaya ait olmalıdır.");
    assert_eq!(fs::read(&output).unwrap(), b"eski");

    // Missing required template token contract for supplementary documents.
    let incomplete = dir.path().join("eksik.docx");
    write_template(&incomplete, &para("{{adliye.buyuk}} {{taraf.ad}}"));
    let party_ok = party(file.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres");
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Notice,
        &file,
        &[party_ok],
        &mediator(),
        &SupplementaryDetails::default(),
        &incomplete,
        &output,
    );
    assert!(!result.succeeded);
    assert!(result.errors.iter().any(|e| e.contains("Ek belge şablonunun ilgili alanı tanınamadı")), "{:?}", result.errors);
    assert_eq!(fs::read(&output).unwrap(), b"eski");
}

#[test]
fn report_token_map_respects_enabled_extensions_and_party_names() {
    let mut file = sample_file(ProcessType::Prosecution);
    file.extension2_enabled = false;
    file.extension2_days = 20;
    file.extension2_reason = "Gizli kapalı taslak".into();
    let report = Report {
        case_id: file.id,
        report_type: ReportType::WithPerformance,
        narrative: "Tarafların anlaşması".into(),
        result: "KISMİ UZLAŞMA SAĞLANMIŞTIR.".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 12, 30).unwrap()),
        report_place: "İstanbul".into(),
        ..Default::default()
    };
    let parties = vec![
        party(file.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1"),
        party(file.id, PartyRoleCode::Supheli, "Ece", "Kaya", "Adres 2"),
    ];
    let tokens = TokenMap::build_report(&file, &report, &parties, &mediator(), &[]);
    assert_eq!(tokens.get("DOSYA.UZLASTIRMA_NO").map(String::as_str), Some("2026/777"));
    assert_eq!(tokens.get("DOSYA.TURU").map(String::as_str), Some("Kovuşturma"));
    assert_eq!(tokens.get("DOSYA.ESAS_NO").map(String::as_str), Some("2026/55"));
    assert_eq!(tokens.get("DOSYA.ONAY_MAKAMI").map(String::as_str), Some("Hakim"));
    assert_eq!(tokens.get("DOSYA.SURE_GUN").map(String::as_str), Some("40"));
    assert_eq!(tokens.get("DOSYA.EK_SURE").map(String::as_str), Some("10 gün"));
    assert_eq!(tokens.get("DOSYA.SONUC").map(String::as_str), Some("KISMİ UZLAŞMA SAĞLANMIŞTIR."));
    assert_eq!(tokens.get("RAPOR.ANLATIM").map(String::as_str), Some("Tarafların anlaşması"));
    assert_eq!(tokens.get("RAPOR.TARIHI").map(String::as_str), Some("30.12.2026"));
    assert_eq!(tokens.get("DOSYA.GOREVLENDIRME_TARIHI").map(String::as_str), Some("01.11.2026"));
    assert_eq!(tokens.get("DOSYA.BASLAMA_TARIHI").map(String::as_str), Some("25.11.2026"));
    assert_eq!(tokens.get("TARAF.SIFAT").map(String::as_str), Some("Müşteki"));
    assert_eq!(tokens.get("TARAF.AD").map(String::as_str), Some("Deniz"));
    assert_eq!(tokens.get("TARAF2.SIFAT").map(String::as_str), Some("Şüpheli"));
    assert_eq!(tokens.get("TARAF2.SOYAD").map(String::as_str), Some("Kaya"));
    assert_eq!(tokens.get("TARAF2.ADRES").map(String::as_str), Some("Adres 2"));

    // Enabling the second extension appends its days; duration uses base + both.
    file.extension2_enabled = true;
    let tokens = TokenMap::build_report(&file, &report, &parties[..1], &mediator(), &[]);
    assert_eq!(tokens.get("DOSYA.EK_SURE").map(String::as_str), Some("10+20 gün"));
    assert_eq!(tokens.get("DOSYA.SURE_GUN").map(String::as_str), Some("60"));
    assert_eq!(tokens.get("TARAF2.AD").map(String::as_str), Some(""));
    assert_eq!(tokens.get("TARAF2.SIFAT").map(String::as_str), Some(""));

    // Report date falls back to file.report_date when report date is absent.
    let report_no_date = Report {
        report_date: None,
        ..report.clone()
    };
    let mut file_date = file.clone();
    file_date.report_date = Some(NaiveDate::from_ymd_opt(2027, 1, 5).unwrap());
    let tokens = TokenMap::build_report(&file_date, &report_no_date, &[], &mediator(), &[]);
    assert_eq!(tokens.get("RAPOR.TARIHI").map(String::as_str), Some("05.01.2027"));
    let mut invalid = file.clone();
    invalid.extension2_days = 99;
    let tokens = TokenMap::build_report(&invalid, &report, &[], &mediator(), &[]);
    assert_eq!(tokens.get("DOSYA.SURE_GUN").map(String::as_str), Some(""));
    let mut bare = file.clone();
    bare.extension1_enabled = false;
    bare.extension2_enabled = false;
    let tokens = TokenMap::build_report(&bare, &report, &[], &mediator(), &[]);
    assert_eq!(tokens.get("DOSYA.EK_SURE").map(String::as_str), Some(""));
    assert_eq!(tokens.get("DOSYA.ONAY_MAKAMI").map(String::as_str), Some("Hakim"));
    let report_field = Report {
        report_type: ReportType::OfferStageEnded,
        ..report.clone()
    };
    let tokens = TokenMap::build_report(&file, &report_field, &[], &mediator(), &[]);
    assert_eq!(tokens.get("DOSYA.SONUC").map(String::as_str), Some("KISMİ UZLAŞMA SAĞLANMIŞTIR."));
}

#[test]
fn token_name_representation_variants_and_helpers() {
    let rec = |first: &str, last: &str| Party {
        first_name: first.into(),
        last_name: last.into(),
        role_code: PartyRoleCode::Magdur,
        role_display_name: "Mağdur".into(),
        ..Default::default()
    };
    // V30 TokenMap.NameWithRepresentation uses the U+2019 apostrophe in every form.
    for (rep_first, rep_last, capacity, expected) in [
        ("Ali", "Kaya", "Kanuni Temsilcisi", "Veli Kaya\n(Ali Kaya’nın Kanuni Temsilcisi)"),
        ("Can", "Öz", "Kanuni Temsilcisi", "Veli Kaya\n(Can Öz’ün Kanuni Temsilcisi)"),
        ("Ali", "Su", "Vekili", "Veli Kaya\n(Ali Su’nun Vekili)"),
        ("Deniz", "Işık", "Vekili", "Veli Kaya\n(Deniz Işık’ın Vekili)"),
        ("Efe", "Karaca", "Vekili", "Veli Kaya\n(Efe Karaca’nın Vekili)"),
    ] {
        let represented = rec(rep_first, rep_last);
        assert_eq!(
            TokenMap::name_with_representation(&rec("Veli", "Kaya"), Some(&represented), capacity),
            expected
        );
    }
    assert_eq!(
        TokenMap::name_with_representation(&rec("Veli", "Kaya"), None, "Vekili"),
        "Veli Kaya"
    );
    let empty = Party::default();
    assert_eq!(
        TokenMap::name_with_representation(&rec("Veli", "Kaya"), Some(&empty), "Vekili"),
        "Veli Kaya"
    );
    // Whitespace is trimmed in names.
    let spaced = Party {
        first_name: "  Veli ".into(),
        last_name: " Kaya  ".into(),
        ..Default::default()
    };
    assert_eq!(spaced_trim(&spaced), "Veli Kaya");

    assert_eq!(tokens::turkish_upper("istanbul izmir"), "İSTANBUL İZMİR");
    assert_eq!(tokens::turkish_upper("çğöşü"), "ÇĞÖŞÜ");
    assert_eq!(tokens::turkish_upper("ı"), "I");
    assert_eq!(tokens::turkish_lower("İSTANBUL"), "istanbul");
    assert_eq!(tokens::turkish_lower("IĞDIR"), "ığdır");
    assert_eq!(tokens::turkish_lower("ÇĞÖŞÜ"), "çğöşü");

    // role_display_name whitespace is collapsed; empty label falls back to role code label.
    let mut p = rec("Deniz", "Yılmaz");
    p.role_display_name = "  Müşteki   Kanuni\n Temsilcisi ".into();
    assert_eq!(tokens::party_role_name(&p), "Müşteki Kanuni Temsilcisi");
    p.role_display_name = "   ".into();
    p.role_code = PartyRoleCode::AdliSurectekiCocuk;
    assert_eq!(tokens::party_role_name(&p), "Adli Süreçteki Çocuk");
    p.role_code = PartyRoleCode::Vekil;
    assert_eq!(tokens::party_role_name(&p), "Vekil");
    // process_label switches by process type.
    let mut file = sample_file(ProcessType::Investigation);
    assert_eq!(tokens::process_label(&file), ("Soruşturma", "2026/100"));
    file.process_type = ProcessType::Prosecution;
    assert_eq!(tokens::process_label(&file), ("Kovuşturma", "2026/55"));
    assert_eq!(format_date(NaiveDate::from_ymd_opt(2026, 1, 5)), "05.01.2026");
    assert_eq!(tokens::get(&HashMap::from([("KEY".to_string(), "val".to_string())]), "key"), Some("val"));
    assert_eq!(tokens::get(&tokens::Tokens::new(), "missing"), None);
}

fn spaced_trim(p: &Party) -> String {
    let full = format!("{} {}", p.first_name.trim(), p.last_name.trim());
    full.trim().to_string()
}

#[test]
fn report_without_parties_does_not_leave_role_placeholders_in_custom_template() {
    let case = sample_file(ProcessType::Investigation);
    let report = Report {
        case_id: case.id,
        narrative: "Anlatım".into(),
        report_type: ReportType::WithoutPerformance,
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("bos.docx");
    let mut report = report;
    report.report_place = "Ankara".into();
    write_template(
        &template_path,
        &format!(
            "{}{}{}",
            para("Kurum: {{adliye.ad}} Rapor: {{rapor.anlatim}}"),
            para("Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}}"),
            para("Taraf: [{{taraf.ad}} {{taraf.soyad}}] Ek: [{{taraf2.ad}} {{taraf2.soyad}}]")
        ),
    );
    let output = dir.path().join("out.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &[],
        &mediator(),
        &template_path,
        &output,
        &[],
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
    let text = output_text(&output);
    assert_eq!(
        text,
        "Kurum: İstanbul Rapor: Anlatım\nRaporun düzenlendiği yer ve tarihi: Ankara\nTaraf: [ ] Ek: [ ]"
    );
    assert!(!text.contains("{{"));
}

#[test]
fn output_conflicts_progress_through_suffixes_and_same_template_path_is_rejected() {
    let case = sample_file(ProcessType::Investigation);
    let recipient = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres");
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("sablon.docx");
    write_template(&template_path, &para("{{taraf.ad}} {{taraf.soyad}}"));
    let template_bytes = fs::read(&template_path).unwrap();

    let requested = dir.path().join("rapor.docx");
    fs::write(&requested, b"bir").unwrap();
    fs::write(dir.path().join("rapor-2.docx"), b"iki").unwrap();
    let result = DocxTemplateService::generate_offer(
        &case,
        &recipient,
        &mediator(),
        &template_path,
        &requested,
        None,
        None,
    );
    assert!(result.succeeded, "{:?}", result.errors);
    assert_eq!(
        PathBuf::from(&result.output_path),
        dir.path().join("rapor-3.docx")
    );
    assert_eq!(fs::read(&requested).unwrap(), b"bir");
    assert_eq!(fs::read(dir.path().join("rapor-2.docx")).unwrap(), b"iki");
    assert!(output_text(&dir.path().join("rapor-3.docx")).contains("Deniz Yılmaz"));

    // Same template path (including a relative spelling) is rejected without overwriting.
    let same = DocxTemplateService::generate_offer(
        &case,
        &recipient,
        &mediator(),
        &template_path,
        &template_path,
        None,
        None,
    );
    assert!(!same.succeeded);
    assert!(same.errors.iter().any(|e| e.contains("Şablon ve çıktı aynı dosya olamaz")));
    assert_eq!(fs::read(&template_path).unwrap(), template_bytes);
}

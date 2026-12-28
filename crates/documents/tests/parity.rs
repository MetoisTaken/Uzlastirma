use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use chrono::{Datelike, NaiveDate};
use uzlastirma_documents::dom::{self as wdom, Element};
use uzlastirma_documents::*;
use uzlastirma_domain::*;

fn template(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates").join(name)
}

fn sample_file(process: ProcessType) -> CaseFile {
    CaseFile {
        agency_name: "Küçükçekmece".into(),
        conciliation_no: "2026/001".into(),
        process_type: process,
        investigation_no: "2026/100".into(),
        prosecution_no: "2026/55".into(),
        offense_summary: "Örnek suç".into(),
        assignment_date: Some(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()),
        documents_received_date: Some(NaiveDate::from_ymd_opt(2026, 11, 5).unwrap()),
        process_start_date: Some(NaiveDate::from_ymd_opt(2026, 11, 11).unwrap()),
        extension1_enabled: true,
        extension1_date: Some(NaiveDate::from_ymd_opt(2026, 11, 20).unwrap()),
        extension1_days: 20,
        extension1_reason: "Gerekçe".into(),
        result: "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into(),
        report_place: "Küçükçekmece".into(),
        ..Default::default()
    }
}

fn mediator() -> MediatorProfile {
    MediatorProfile {
        full_name: "Ayşe Uzlaştırmacı".into(),
        tc_kimlik_no: "01234567890".into(),
        registry_no: "12345".into(),
        phone: "05321234567".into(),
        bank_name: "Örnek Bank".into(),
        iban: "TR000000000000000000000000".into(),
        ..Default::default()
    }
}

fn party(case_id: uuid::Uuid, role: PartyRoleCode, first: &str, last: &str, address: &str) -> Party {
    Party {
        id: uuid::Uuid::new_v4(),
        case_id,
        first_name: first.into(),
        last_name: last.into(),
        tc_kimlik_no: "01234567890".into(),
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

fn output_text(path: &Path) -> String {
    let bytes = fs::read(path).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut entry = archive.by_name("word/document.xml").unwrap();
    let mut xml = String::new();
    entry.read_to_string(&mut xml).unwrap();
    // Collect w:t contents preserving paragraph separators.
    let mut out = String::new();
    let mut i = 0;
    while i < xml.len() {
        let Some(rel) = xml[i..].find('<') else { break };
        let Some(end) = xml[i + rel..].find('>') else { break };
        let tag = &xml[i + rel..i + rel + end + 1];
        i += rel + end + 1;
        if tag.starts_with("</w:p") {
            out.push('\n');
        }
        if (tag.starts_with("<w:t>") || tag.starts_with("<w:t ")) && !tag.ends_with("/>") {
            if let Some(close) = xml[i..].find("</w:t>") {
                let text = &xml[i..i + close];
                out.push_str(&text.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">"));
                i += close + 6;
            }
        }
    }
    out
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

fn output_dom(path: &Path) -> Element {
    wdom::parse(&output_part_string(path, "word/document.xml")).unwrap()
}

fn direct_child<'a>(element: &'a Element, local: &str) -> Option<&'a Element> {
    element.element_children().find(|child| child.local() == local)
}

fn children_named<'a>(element: &'a Element, local: &str) -> Vec<&'a Element> {
    element
        .element_children()
        .filter(|child| child.local() == local)
        .collect()
}

fn all_named<'a>(element: &'a Element, local: &str) -> Vec<&'a Element> {
    element.descendants_local(local)
}

fn table_grid(table: &Element) -> Vec<String> {
    direct_child(table, "tblGrid")
        .map(|grid| {
            children_named(grid, "gridCol")
                .into_iter()
                .filter_map(|column| column.attr("w:w").map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn tab_char_count(element: &Element) -> usize {
    all_named(element, "tab")
        .into_iter()
        .filter(|tab| {
            tab.attr("w:val").is_none()
                && tab.attr("w:pos").is_none()
                && tab.attr("w:leader").is_none()
        })
        .count()
}

#[test]
fn offer_role_rows_are_marked_for_recipient() {
    let case = sample_file(ProcessType::Investigation);
    let dir = tempfile::tempdir().unwrap();
    for (role, expected_row) in [
        (PartyRoleCode::Musteki, "1. (X)"),
        (PartyRoleCode::MagdurunKanuniTemsilcisi, "2. (X)"),
        (PartyRoleCode::SuctanZararGoren, "3. (X)"),
        (PartyRoleCode::SuctanZararGoreninKanuniTemsilcisi, "4. (X)"),
        (PartyRoleCode::Sanik, "5. (X)"),
        (PartyRoleCode::SaniginKanuniTemsilcisi, "6. (X)"),
    ] {
        let recipient = party(case.id, role, "Deniz", "Yılmaz", "Adres 1");
        let output = dir.path().join(format!("teklif-{}.docx", role as i32));
        let result = DocxTemplateService::generate_offer(
            &case,
            &recipient,
            &mediator(),
            &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
            &output,
            None,
            None,
        );
        assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
        let text = output_text(Path::new(&result.output_path));
        assert!(text.contains(expected_row), "role {:?}: expected {expected_row} in:\n{text}", role);
        assert_eq!(text.matches("(X)").count(), 1, "exactly one role row must be marked");
        if expected_row != "1. (X)" {
            assert!(text.contains("Mağdur/Müşteki/Katılan"), "generic first role label missing:\n{text}");
        } else {
            assert!(text.contains("1. (X) Müşteki"), "selected generic role should show recipient role:\n{text}");
        }
    }
}

#[test]
fn attorney_offer_restructures_identity_rows_and_name_line() {
    let case = sample_file(ProcessType::Investigation);
    let client = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let attorney = Party {
        case_id: case.id,
        role_code: PartyRoleCode::Vekil,
        role_display_name: "Vekil".into(),
        first_name: "Avukat".into(),
        last_name: "Kerem".into(),
        bar_association: "İstanbul".into(),
        bar_registration_no: "12345".into(),
        attorney_client_id: Some(client.id),
        offer_required: true,
        ..party(case.id, PartyRoleCode::Vekil, "Avukat", "Kerem", "Adres Avukat")
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("vekil-teklif.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &attorney,
        &mediator(),
        &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
        &output,
        None,
        Some(&client),
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    println!("--- ATTORNEY OFFER ---\n{text}");
    assert!(text.contains("3. Baro ve Sicil Numarası"), "baro label missing:\n{text}");
    assert!(text.contains("İstanbul / 12345"), "baro value missing:\n{text}");
    assert!(text.contains("4. Adres ve İletişim Bilgileri"), "address label missing:\n{text}");
    assert!(!text.contains("$"), "unresolved dollar in output");
    assert!(text.contains("Vekili"), "capacity suffix missing");
    // The removed rows must not leave their old labels behind.
    assert!(!text.contains("3. Baba Adı"), "old baba label remains");
    assert!(!text.contains("6. Adres"), "old address label remains");
}

#[test]
fn report_expands_parties_and_normalizes_signatures() {
    let case = sample_file(ProcessType::Investigation);
    let parties = vec![
        party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1"),
        party(case.id, PartyRoleCode::Supheli, "Ece", "Kaya", "Adres 2"),
        party(case.id, PartyRoleCode::Magdur, "Can", "Demir", "Adres 3"),
    ];
    let report = Report {
        case_id: case.id,
        narrative: "Süreç anlatımı.".into(),
        result: case.result.clone(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: "Küçükçekmece".into(),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("rapor.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &output,
        &[],
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    println!("--- REPORT ---\n{text}");
    assert!(!text.contains("$"), "unresolved token:\n{text}");
    for name in ["Deniz", "Ece", "Can"] {
        assert!(text.contains(name), "missing party {name}");
    }
    assert!(text.contains("Adres 3"), "third party address missing (party expansion failed)");
    assert!(text.contains("Ek süre:"), "extension summary label not shortened");
    assert!(!text.contains("Ek süre verilme tarihi ve Süresi"), "old extension label remains");
    // Every party should have a signature heading role token resolved (no $Party tokens left).
    assert!(text.matches("................").count() >= 3, "signature dots missing");
    // Uzlaştırmacı sample name replaced by mediator name.
    assert!(!text.contains("Yalçın BEYAZ"), "sample mediator name remains");
    // Signature table normalization must have unified the 17.0 cm (9638 twips) signature table.
    let bytes = fs::read(&result.output_path).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    archive.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
    assert!(xml.contains("w:w=\"9638\""), "signature table width not normalized");
    assert!(xml.contains("w:gridCol w:w=\"3800\""), "signature grid col 1 mismatch");
    assert!(xml.contains("w:gridCol w:w=\"3838\""), "signature grid col 2 mismatch");
    assert!(xml.contains("w:gridCol w:w=\"2000\""), "signature grid col 3 mismatch");
    assert!(!xml.contains("w:gridCol w:w=\"3938\""), "attorney grid used without attorney names");
    assert!(xml.contains("w:hRule=\"atLeast\""), "signature row height rule missing");
    assert!(xml.contains("w:cantSplit"), "signature row cantSplit missing");
    assert!(xml.contains("w:pos=\"5050\""), "extension summary tab stop not normalized");
    assert!(xml.contains("Ek süre") && xml.contains("w:pos=\"5050\""));
}

#[test]
fn three_party_report_signature_rows_keep_with_next_except_last() {
    let case = sample_file(ProcessType::Investigation);
    let parties = vec![
        party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1"),
        party(case.id, PartyRoleCode::Supheli, "Ece", "Kaya", "Adres 2"),
        party(case.id, PartyRoleCode::Magdur, "Can", "Demir", "Adres 3"),
    ];
    let report = Report {
        case_id: case.id,
        narrative: "Süreç anlatımı.".into(),
        result: case.result.clone(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: "Küçükçekmece".into(),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("rapor.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &output,
        &[],
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let root = output_dom(Path::new(&result.output_path));
    let body = direct_child(&root, "body").expect("body missing");
    assert!(children_named(body, "p").iter().all(|p| p.inner_text().trim() != "İmzalar"));
    let signature = children_named(body, "tbl").into_iter()
        .find(|table| table.inner_text().contains("İmzalar"))
        .expect("İmza tablosu bulunamadı.");
    assert!(signature.inner_text().contains("................"));
    let rows = signature_rows_without_gaps(signature, 3);
    assert_eq!(rows.len(), 5, "başlık, 3 taraf ve uzlaştırmacı");
    let heading_paragraphs = signature_heading(rows[0]);
    let [heading] = <[&Element; 1]>::try_from(heading_paragraphs).unwrap();

    // Heading keeps its keepNext property (no empty spacer paragraph hack).
    let keep_next = direct_child(heading, "pPr")
        .and_then(|ppr| direct_child(ppr, "keepNext"))
        .unwrap_or_else(|| panic!("heading keepNext missing"));
    assert!(keep_next.attrs.is_empty() && keep_next.children.is_empty());

    // Three party rows plus the mediator row; every row except the last must
    // carry keepNext on all three cell paragraphs, placed per P_ORDER.
    let rows = &rows[1..];
    let mut row_keep_next = 0usize;
    for (row_index, row) in rows.iter().enumerate() {
        let is_last_row = row_index + 1 == rows.len();
        assert!(!row.inner_text().trim().is_empty(), "row {row_index} must have text");
        let cells = children_named(row, "tc");
        assert_eq!(cells.len(), 3, "signature row {row_index} must have 3 cells");
        for (cell_index, cell) in cells.iter().enumerate() {
            let paragraphs = children_named(cell, "p");
            assert_eq!(paragraphs.len(), 1, "row {row_index} cell {cell_index} must have one paragraph");
            let ppr = direct_child(paragraphs[0], "pPr");
            if is_last_row {
                // Mediator row is the final row: it must close the keepNext chain.
                let has_keep_next = ppr
                    .and_then(|properties| direct_child(properties, "keepNext"))
                    .is_some();
                assert!(
                    !has_keep_next,
                    "last signature row must not have keepNext (cell {cell_index}): {}",
                    ppr.map(dom::serialize).unwrap_or_default()
                );
                continue;
            }
            let ppr = ppr.unwrap_or_else(|| {
                panic!("cell paragraph pPr missing in signature row {row_index} cell {cell_index}")
            });
            let ppr_children: Vec<&Element> = ppr.element_children().collect();
            let index = ppr_children
                .iter()
                .position(|child| child.local() == "keepNext")
                .unwrap_or_else(|| {
                    panic!(
                        "keepNext missing in signature row {row_index} cell {cell_index}: {}",
                        dom::serialize(ppr)
                    )
                });
            row_keep_next += 1;
            let keep_next = ppr_children[index];
            assert!(keep_next.attrs.is_empty(), "keepNext must have no attributes");
            assert!(keep_next.children.is_empty(), "keepNext must be an empty marker");
            assert!(
                index == 0 || (index == 1 && ppr_children[0].local() == "pStyle"),
                "keepNext must follow P_ORDER (only pStyle may precede it): {}",
                dom::serialize(ppr)
            );
        }
    }
    assert_eq!(row_keep_next, 9, "3 non-final signature rows x 3 cell paragraphs");

    // Başlık ve imza aralarındaki boş satırlar da sonraki satıra bağlıdır
    // (1 başlık + 9 satır hücresi + 3 aralık x 3 boş satır = 19).
    let signature_xml = dom::serialize(signature);
    assert_eq!(
        signature_xml.matches("<w:keepNext/>").count(),
        19,
        "signature table keepNext count: {signature_xml}"
    );
    let last_row_xml = dom::serialize(rows[3]);
    assert!(!last_row_xml.contains("<w:keepNext"), "mediator row must not have keepNext: {last_row_xml}");
    // The raw saved package contains the same markers.
    let output_xml = output_part_string(Path::new(&result.output_path), "word/document.xml");
    assert!(output_xml.matches("<w:keepNext/>").count() >= 10, "heading + 9 row keepNext expected");
}

#[test]
fn prosecution_report_uses_court_label() {
    let case = sample_file(ProcessType::Prosecution);
    let parties = vec![party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1")];
    let report = Report {
        case_id: case.id,
        result: case.result.clone(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: "Küçükçekmece".into(),
        narrative: "Anlatım".into(),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("rapor.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &output,
        &[],
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    assert!(text.contains("Mahkeme Adı ve Esası:"), "court label missing");
    assert!(!text.contains("Kovuşturma No"), "old prosecution label remains");
}

#[test]
fn tebligat_expands_multiple_recipients() {
    let case = sample_file(ProcessType::Investigation);
    let parties = vec![
        party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1 Mahallesi"),
        party(case.id, PartyRoleCode::Supheli, "Ece", "Kaya", "Adres 2 Mahallesi"),
        party(case.id, PartyRoleCode::Magdur, "Can", "Demir", "Adres 3 Mahallesi"),
    ];
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("tebligat.docx");
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Service,
        &case,
        &parties,
        &mediator(),
        &SupplementaryDetails::default(),
        &template("Tebligat_Talebi_Dilekce_Sablon.docx"),
        &output,
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    println!("--- TEBLIGAT ---\n{text}");
    for name in ["Deniz", "Ece", "Can"] {
        assert!(text.contains(name), "recipient {name} missing:\n{text}");
    }
    for address in ["Adres 1 Mahallesi", "Adres 2 Mahallesi", "Adres 3 Mahallesi"] {
        assert!(text.contains(address), "recipient address {address} missing:\n{text}");
    }
    assert_eq!(text.matches("adresine;").count(), 3, "tebligat rows not expanded:\n{text}");
    assert!(!text.contains("$"), "unresolved token in tebligat");

    // Recipient rows are left-aligned so long wrapped names/addresses do not
    // stretch; other justified template paragraphs keep their alignment.
    let root = output_dom(Path::new(&result.output_path));
    let rows: Vec<&Element> = all_named(&root, "p")
        .into_iter()
        .filter(|paragraph| paragraph.inner_text().contains("adresine;"))
        .collect();
    assert_eq!(rows.len(), 3);
    for row in rows {
        let ppr = direct_child(row, "pPr").expect("recipient row pPr missing");
        let jc = direct_child(ppr, "jc").expect("recipient row jc missing");
        assert_eq!(jc.attr("w:val"), Some("left"), "recipient row must be left aligned");
    }
    let intro = all_named(&root, "p")
        .into_iter()
        .find(|paragraph| paragraph.inner_text().contains("görevlendirildim"))
        .expect("tebligat intro paragraph missing");
    let intro_jc = direct_child(intro, "pPr")
        .and_then(|ppr| direct_child(ppr, "jc"))
        .expect("intro jc missing");
    assert_eq!(intro_jc.attr("w:val"), Some("both"), "unrelated justified paragraph must stay justified");
}

#[test]
fn notice_segbis_rogatory_rewrites_match_stock_templates() {
    let case = sample_file(ProcessType::Investigation);
    let party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let dir = tempfile::tempdir().unwrap();

    // Muhtıra: body "Cumhuriyet Başsavcılığı" is preceded by title-case agency.
    let out = dir.path().join("muhtira.docx");
    let r = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Notice,
        &case,
        &[party.clone()],
        &mediator(),
        &SupplementaryDetails::default(),
        &template("Muhtira_Mektup_Sablon.docx"),
        &out,
    );
    assert!(r.succeeded, "errors={:?} unresolved={:?}", r.errors, r.unresolved_tokens);
    let text = output_text(Path::new(&r.output_path));
    assert!(text.contains("Küçükçekmece Cumhuriyet Başsavcılığı"), "title-case agency body missing:\n{text}");
    assert!(text.contains("KÜÇÜKÇEKMECE CUMHURİYET") || text.contains("KÜÇÜKÇEKMECE"), "uppercase heading missing");
    assert!(!text.contains("$"), "unresolved token in muhtira");

    // SEGBİS: prison label + sample signer.
    let out = dir.path().join("segbis.docx");
    let r = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Segbis,
        &case,
        &[party.clone()],
        &mediator(),
        &SupplementaryDetails { prison: "Örnek Ceza İnfaz Kurumu".into(), authority: String::new() },
        &template("Segbis_Dilekce_Sablon.docx"),
        &out,
    );
    assert!(r.succeeded, "errors={:?} unresolved={:?}", r.errors, r.unresolved_tokens);
    let text = output_text(Path::new(&r.output_path));
    assert!(!text.contains("Yalçın BEYAZ"), "sample signer remains in SEGBİS:\n{text}");
    assert!(text.contains("Ayşe Uzlaştırmacı"), "mediator signer missing in SEGBİS");
    assert!(text.contains("Bulunduğu Ceza İnfaz Kurumu: Örnek Ceza İnfaz Kurumu"), "prison label rewrite failed:\n{text}");
    assert!(!text.contains("$"), "unresolved token in segbis");

    // İstinabe: ellipsis blank before "Cumhuriyet Başsavcılığı" filled.
    let out = dir.path().join("istinabe.docx");
    let r = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Rogatory,
        &case,
        &[party.clone()],
        &mediator(),
        &SupplementaryDetails { prison: String::new(), authority: "Ankara".into() },
        &template("Istinabe_Dilekcesi_Sablon.docx"),
        &out,
    );
    assert!(r.succeeded, "errors={:?} unresolved={:?}", r.errors, r.unresolved_tokens);
    let text = output_text(Path::new(&r.output_path));
    assert!(text.contains("Ankara Cumhuriyet Başsavcılığı") || text.contains("Ankara Cumhuriyet Başsavcılığ"), "authority blank not filled:\n{text}");
    assert!(!text.contains("$"), "unresolved token in istinabe");
}

#[test]
fn segbis_parent_names_render_with_spaced_hyphen() {
    let case = sample_file(ProcessType::Investigation);
    let mut suspect = party(case.id, PartyRoleCode::Supheli, "Ece", "Kaya", "Adres 1");
    suspect.mother_name = "Zeynep".into();
    suspect.father_name = "Ali".into();
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("segbis.docx");
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Segbis,
        &case,
        std::slice::from_ref(&suspect),
        &mediator(),
        &SupplementaryDetails {
            prison: "Silivri L Tipi Kapalı Ceza İnfaz Kurumu".into(),
            authority: String::new(),
        },
        &template("Segbis_Dilekce_Sablon.docx"),
        &output,
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    assert!(text.contains("Anne-Baba Adı"), "parent label missing:\n{text}");
    assert!(text.contains("Zeynep - Ali"), "parent names must have spaces around hyphen:\n{text}");
    assert!(!text.contains("Zeynep -Ali"), "old tight hyphen remains:\n{text}");
    assert!(!text.contains("$"), "unresolved token in segbis:\n{text}");
}

#[test]
fn rogatory_agency_heading_is_fully_bold_and_title_case_body_untouched() {
    let case = sample_file(ProcessType::Investigation);
    let party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let details = SupplementaryDetails {
        prison: String::new(),
        authority: "Ankara".into(),
    };
    let dir = tempfile::tempdir().unwrap();

    // Stock İstinabe template: the $Adli_Kurum runs used to stay regular while
    // the adjacent uppercase CUMHURİYET BAŞSAVCILIĞI run was bold.
    let output = dir.path().join("istinabe.docx");
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Rogatory,
        &case,
        std::slice::from_ref(&party),
        &mediator(),
        &details,
        &template("Istinabe_Dilekcesi_Sablon.docx"),
        &output,
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let root = output_dom(Path::new(&result.output_path));
    let heading = all_named(&root, "p")
        .into_iter()
        .find(|paragraph| paragraph.inner_text().trim() == "KÜÇÜKÇEKMECE CUMHURİYET BAŞSAVCILIĞI")
        .expect("stock istinabe heading missing");
    let heading_runs: Vec<&Element> = children_named(heading, "r")
        .into_iter()
        .filter(|run| run.inner_text().chars().any(|c| !c.is_whitespace()))
        .collect();
    assert!(!heading_runs.is_empty(), "heading runs missing");
    for run in heading_runs {
        let bold = direct_child(run, "rPr")
            .and_then(|rpr| direct_child(rpr, "b"))
            .unwrap_or_else(|| panic!("heading run is not bold: {:?}", run.inner_text()));
        assert!(!matches!(bold.attr("w:val"), Some("0" | "false" | "off")));
    }

    // Synthetic template: title-case body text and an unbolded uppercase
    // paragraph must not be changed by the heading pass.
    let synthetic = dir.path().join("rogatory-heading.docx");
    let heading_xml = r#"<w:p><w:pPr><w:jc w:val="center"/><w:rPr><w:b/></w:rPr></w:pPr><w:r><w:t>{{</w:t></w:r><w:r><w:t>adliye.buyuk}}</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> CUMHURİYET BAŞSAVCILIĞI</w:t></w:r></w:p>"#;
    let body = format!(
        "{}{}{}{}",
        heading_xml,
        para("{{adliye.ad}} Cumhuriyet Başsavcılığının dosyası"),
        para("{{adliye.buyuk}} CUMHURİYET BAŞSAVCILIĞI"),
        para("{{adliye.buyuk}} {{dosya.uzlastirma_no}} {{taraf.ad}} {{taraf.soyad}} {{taraf.tckn}} {{taraf.adres}} {{uzlastirmaci.ad_soyad}} {{dosya.sonuc}} {{ek_belge.talimat_yeri}}")
    );
    write_template(&synthetic, &body);
    let out = dir.path().join("synthetic-rogatory.docx");
    let r = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Rogatory,
        &case,
        &[party],
        &mediator(),
        &details,
        &synthetic,
        &out,
    );
    assert!(r.succeeded, "errors={:?} unresolved={:?}", r.errors, r.unresolved_tokens);
    let root = output_dom(Path::new(&r.output_path));
    let paragraphs = all_named(&root, "p");
    let title_case = paragraphs
        .iter()
        .find(|paragraph| paragraph.inner_text().contains("Cumhuriyet Başsavcılığının dosyası"))
        .expect("title-case body paragraph missing");
    for run in children_named(title_case, "r") {
        if run.inner_text().contains("Küçükçekmece") {
            let bold = direct_child(run, "rPr").and_then(|rpr| direct_child(rpr, "b"));
            assert!(bold.is_none(), "title-case agency body must not be bolded");
        }
    }
    let unbolded_upper = paragraphs
        .iter()
        .find(|paragraph| paragraph.inner_text().trim() == "KÜÇÜKÇEKMECE CUMHURİYET BAŞSAVCILIĞI" && children_named(paragraph, "r").len() == 1)
        .expect("unbolded uppercase paragraph missing");
    for run in children_named(unbolded_upper, "r") {
        assert!(
            direct_child(run, "rPr").and_then(|rpr| direct_child(rpr, "b")).is_none(),
            "paragraph without adjacent bold heading run must stay unchanged"
        );
    }
}

#[test]
fn extension_petition_body_is_left_aligned_for_both_variants() {
    let case = sample_file(ProcessType::Investigation);
    let dir = tempfile::tempdir().unwrap();
    for second in [false, true] {
        let output = dir.path().join(if second { "ek-sure-2.docx" } else { "ek-sure-1.docx" });
        let result = DocxTemplateService::generate_extension_petition(
            &case,
            &mediator(),
            second,
            20,
            "Ortak görüşme tarihi belirlenemedi",
            &template("Ek_Süre_Talep_Dilekce_Sablon.docx"),
            &output,
        );
        assert!(
            result.succeeded,
            "second={second} errors={:?} unresolved={:?}",
            result.errors,
            result.unresolved_tokens
        );
        let root = output_dom(Path::new(&result.output_path));
        let mut reason_checked = false;
        let mut request_checked = false;
        for paragraph in all_named(&root, "p") {
            let text = paragraph.inner_text();
            if text.trim().is_empty() {
                continue;
            }
            let jc = direct_child(paragraph, "pPr").and_then(|ppr| direct_child(ppr, "jc"));
            let value = jc.and_then(|el| el.attr("w:val"));
            assert!(
                !matches!(value, Some("both" | "distribute" | "distributeD")),
                "non-empty extension paragraph must not stay justified: {:?} -> {:?}",
                text,
                value
            );
            if text.contains("Ortak görüşme tarihi belirlenemedi nedeniyle") {
                assert_eq!(value, Some("left"), "reason paragraph not left aligned");
                reason_checked = true;
            }
            if text.contains("Görevlendirmemin son günü") {
                assert_eq!(value, Some("left"), "extension request paragraph not left aligned");
                request_checked = true;
                if second {
                    assert!(text.contains("ikinci (20) gün"), "second ordinal missing:\n{text}");
                }
            }
            if text.trim() == "T.C." {
                assert_eq!(value, Some("center"), "heading alignment changed");
            }
            if text.contains("Uzlaştırma Sayılı dosyada") {
                assert!(
                    !matches!(value, Some("both" | "distribute" | "distributeD")),
                    "first paragraph must not be justified"
                );
            }
        }
        assert!(reason_checked, "reason paragraph not found (second={second})");
        assert!(request_checked, "request paragraph not found (second={second})");
    }
}

#[test]
fn report_approval_dates_use_current_year_and_keep_blanks() {
    let case = sample_file(ProcessType::Investigation);
    let parties = vec![
        party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1"),
        party(case.id, PartyRoleCode::Supheli, "Ece", "Kaya", "Adres 2"),
        party(case.id, PartyRoleCode::Magdur, "Can", "Demir", "Adres 3"),
    ];
    let report = Report {
        case_id: case.id,
        narrative: "Süreç anlatımı.".into(),
        result: case.result.clone(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: "Küçükçekmece".into(),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("rapor.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &output,
        &[],
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    let year = chrono::Local::now().year();
    let expected = format!("...../...../{year}");
    assert_eq!(
        text.matches(&expected).count(),
        2,
        "both approval date blanks must use the current year {year}:\n{text}"
    );
    if year != 2024 {
        assert!(
            !text.contains("...../...../2024"),
            "template sample year 2024 must not remain:\n{text}"
        );
    }
    assert!(text.contains("19.11.2026"), "report date must stay intact:\n{text}");
    assert!(!text.contains('$'), "unresolved token in report:\n{text}");
}

#[test]
fn report_with_child_guardian_and_attorney_names_shows_representation() {
    let case = sample_file(ProcessType::Investigation);
    let mut child = party(case.id, PartyRoleCode::AdliSurectekiCocuk, "Çocuk", "Ali", "Adres Çocuk");
    child.offer_required = false;
    child.role_display_name = PartyRoleCode::AdliSurectekiCocuk.label().into();
    let mut guardian = party(case.id, PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi, "Veli", "Ali", "Adres Veli");
    guardian.is_legal_representative = true;
    guardian.represented_party_id = Some(child.id);
    guardian.role_display_name = PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi.label().into();
    child.legal_representative_id = Some(guardian.id);
    let client = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let attorney = Party {
        case_id: case.id,
        role_code: PartyRoleCode::Vekil,
        role_display_name: "Vekil".into(),
        first_name: "Avukat".into(),
        last_name: "Kerem".into(),
        bar_association: "İstanbul".into(),
        bar_registration_no: "12345".into(),
        attorney_client_id: Some(client.id),
        ..party(case.id, PartyRoleCode::Vekil, "Avukat", "Kerem", "Adres Avukat")
    };
    let parties = vec![client, child, guardian, attorney];
    let report = Report {
        case_id: case.id,
        result: case.result.clone(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: "Küçükçekmece".into(),
        narrative: "Anlatım".into(),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("rapor.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &output,
        &[],
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    println!("--- REPORT (represented + attorney) ---\n{text}");
    assert!(text.contains("Çocuk Ali"), "child missing");
    assert!(text.contains("Veli Ali"), "guardian missing");
    assert!(text.contains("Avukat Kerem"), "attorney missing");
    assert!(text.contains("Vekili"), "attorney representation suffix missing");
    assert!(!text.contains("$"), "unresolved token in report");
}

#[test]
fn attorney_offer_bound_name_line_uses_turkish_suffix() {
    let case = sample_file(ProcessType::Investigation);
    let client = party(case.id, PartyRoleCode::Musteki, "Deniz", "Kaya", "Adres 1");
    let attorney = Party {
        case_id: case.id,
        role_code: PartyRoleCode::Vekil,
        role_display_name: "Vekil".into(),
        first_name: "Avukat".into(),
        last_name: "Kerem".into(),
        bar_association: "İstanbul".into(),
        bar_registration_no: "12345".into(),
        attorney_client_id: Some(client.id),
        offer_required: true,
        ..party(case.id, PartyRoleCode::Vekil, "Avukat", "Kerem", "Adres Avukat")
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("vekil-teklif.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &attorney,
        &mediator(),
        &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
        &output,
        None,
        Some(&client),
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    assert!(!text.contains('$'), "unresolved token in attorney offer:\n{text}");
    assert!(text.contains("Avukat Kerem"), "attorney name missing:\n{text}");
    assert!(text.contains("Deniz Kaya"), "client name missing:\n{text}");
    // Vowel-ending client name takes the buffer "n" and vowel-harmony suffix.
    assert!(
        text.contains("Kaya’nın Vekili"),
        "Turkish representation suffix missing:\n{text}"
    );
    assert!(text.contains("3. Baro ve Sicil Numarası"), "attorney identity rows not restructured");
}

#[test]
fn prosecution_notice_rewrites_court_label_and_process_wording() {
    let case = sample_file(ProcessType::Prosecution);
    let party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("notice-prosecution.docx");
    let body = format!(
        "{}{}{}{}",
        para("{{adliye.buyuk}} {{dosya.uzlastirma_no}} {{taraf.ad}} {{taraf.soyad}} {{taraf.adres}} {{uzlastirmaci.ad_soyad}} {{dosya.esas_no}}"),
        para("{{dosya.turu}} No : {{dosya.esas_no}}"),
        para("Bu {{dosya.turu_kucuk}} dosyası kapsamında"),
        para("{{adliye.ad}} Cumhuriyet Başsavcılığının")
    );
    write_template(&template_path, &body);
    let output = dir.path().join("muhtira.docx");
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Notice,
        &case,
        std::slice::from_ref(&party),
        &mediator(),
        &SupplementaryDetails::default(),
        &template_path,
        &output,
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    assert!(!text.contains("{{"), "unresolved token:\n{text}");
    assert!(text.contains("Mahkeme Adı ve Esası: 2026/55"), "court label missing:\n{text}");
    assert!(!text.contains("Kovuşturma No"), "old label remains:\n{text}");
    assert!(text.contains("Bu kovuşturma dosyası kapsamında"), "lowercase process token missing:\n{text}");
    assert!(text.contains("Küçükçekmece Cumhuriyet Başsavcılığının"), "agency title case missing:\n{text}");
}

#[test]
fn prosecution_rogatory_resolves_authority_and_lowercase_result() {
    let case = sample_file(ProcessType::Prosecution);
    let party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("rogatory-prosecution.docx");
    let body = format!(
        "{}{}",
        para("{{adliye.buyuk}} {{dosya.uzlastirma_no}} {{taraf.ad}} {{taraf.soyad}} {{taraf.tckn}} {{taraf.adres}} {{uzlastirmaci.ad_soyad}} {{dosya.sonuc}}"),
        para("Talimat: {{ek_belge.talimat_yeri}} Cumhuriyet Başsavcılığı")
    );
    write_template(&template_path, &body);
    let output = dir.path().join("istinabe.docx");
    let details = SupplementaryDetails {
        prison: String::new(),
        authority: "Ankara".into(),
    };
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Rogatory,
        &case,
        std::slice::from_ref(&party),
        &mediator(),
        &details,
        &template_path,
        &output,
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    assert!(!text.contains("{{"), "unresolved token:\n{text}");
    assert!(text.contains("Talimat: Ankara Cumhuriyet Başsavcılığı"), "authority missing:\n{text}");
    assert!(text.contains("uzlaşma edimsiz sağlanmıştır"), "lowercase result missing:\n{text}");
}

#[test]
fn service_request_uses_the_court_label_only_for_prosecution() {
    for (process, expected, unexpected) in [
        (ProcessType::Prosecution, "Mahkeme Adı ve Esası: 2026/55", "Kovuşturma No"),
        (ProcessType::Investigation, "Soruşturma No: 2026/100", "Mahkeme Adı"),
    ] {
        let case = sample_file(process);
        let party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
        let dir = tempfile::tempdir().unwrap();
        let result = DocxTemplateService::generate_supplementary(
            SupplementaryDocumentType::Service,
            &case,
            std::slice::from_ref(&party),
            &mediator(),
            &SupplementaryDetails::default(),
            &template("Tebligat_Talebi_Dilekce_Sablon.docx"),
            &dir.path().join("tebligat.docx"),
        );
        assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
        let text = output_text(Path::new(&result.output_path));
        assert!(text.contains(expected), "{expected} missing:\n{text}");
        assert!(!text.contains(unexpected), "{unexpected} remains:\n{text}");
    }
}

#[test]
fn prosecution_segbis_resolves_prison_and_court_label() {
    let case = sample_file(ProcessType::Prosecution);
    let party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("segbis.docx");
    let details = SupplementaryDetails {
        prison: "Silivri".into(),
        authority: String::new(),
    };
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Segbis,
        &case,
        std::slice::from_ref(&party),
        &mediator(),
        &details,
        &template("Segbis_Dilekce_Sablon.docx"),
        &output,
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    assert!(!text.contains("{{"), "unresolved token:\n{text}");
    assert!(text.contains("Mahkeme Adı ve Esası: 2026/55"), "court label missing:\n{text}");
    assert!(!text.contains("Kovuşturma No"), "old label remains:\n{text}");
    assert!(text.contains("Ayşe Uzlaştırmacı"), "mediator signer missing:\n{text}");
    assert!(text.contains("Bulunduğu Ceza İnfaz Kurumu: Silivri"), "prison missing:\n{text}");
}

#[test]
fn report_attorney_signature_table_structure_and_details() {
    let case = sample_file(ProcessType::Investigation);
    let client = party(case.id, PartyRoleCode::Magdur, "Deniz", "Kaya", "Adres 1");
    let attorney = Party {
        case_id: case.id,
        role_code: PartyRoleCode::Vekil,
        role_display_name: "Vekil".into(),
        first_name: "Avukat".into(),
        last_name: "Kerem".into(),
        bar_association: "İstanbul".into(),
        bar_registration_no: "12345".into(),
        attorney_client_id: Some(client.id),
        offer_required: true,
        ..party(case.id, PartyRoleCode::Vekil, "Avukat", "Kerem", "Adres Avukat")
    };
    let parties = vec![attorney, client];
    let report = Report {
        case_id: case.id,
        result: case.result.clone(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: "Küçükçekmece".into(),
        narrative: "Anlatım".into(),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("rapor.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &mediator(),
        &template("Uzlastirma_Raporu_Sablon.docx"),
        &output,
        &[],
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let path = Path::new(&result.output_path);
    let text = output_text(path);
    assert!(text.find("Adres 1").unwrap() < text.find("Adres Avukat").unwrap());
    assert!(!text.contains('$'), "unresolved token in report:\n{text}");
    assert!(!text.contains("Yalçın BEYAZ"), "mediator sample name remains");

    let root = output_dom(path);
    let body = direct_child(&root, "body").expect("body missing");
    let tables: Vec<&Element> = children_named(body, "tbl");
    assert_eq!(tables.len(), 3, "expected two party tables and one merged signature table");
    let dotted: Vec<&Element> = tables
        .iter()
        .copied()
        .filter(|table| table.inner_text().contains("................"))
        .collect();
    assert_eq!(dotted.len(), 1, "signature row tables must merge into one");
    let signature = dotted[0];
    let detail_tables: Vec<&Element> = tables
        .iter()
        .copied()
        .filter(|table| !table.inner_text().contains("................"))
        .collect();
    assert_eq!(detail_tables.len(), 2);

    // Detail sections: clean bold role headings with keepNext (no cluttered underline bars).
    for (table, role) in [(detail_tables[0], "Mağdur"), (detail_tables[1], "Vekil")] {
        let heading = all_named(table, "p")
            .into_iter()
            .find(|paragraph| paragraph.inner_text().trim() == role)
            .unwrap_or_else(|| panic!("detail heading for {role} missing"));
        assert!(
            direct_child(heading, "pPr")
                .and_then(|p| direct_child(p, "keepNext"))
                .is_some(),
            "detail heading keepNext missing for {role}"
        );
    }
    let attorney_detail = detail_tables[1];
    let indent_paragraph = all_named(attorney_detail, "p")
        .into_iter()
        .find(|paragraph| {
            let value = paragraph.inner_text();
            value.trim_start().starts_with(':') && value.contains("Vekili") && value.contains("Deniz Kaya")
        })
        .expect("attorney detail paragraph missing");
    assert!(!all_named(indent_paragraph, "br").is_empty(), "attorney detail line break missing");
    let ind = direct_child(indent_paragraph, "pPr")
        .and_then(|ppr| direct_child(ppr, "ind"))
        .expect("attorney detail indentation missing");
    assert_eq!(ind.attr("w:left"), Some("120"));
    assert_eq!(ind.attr("w:hanging"), Some("120"));

    // Signature table: fixed layout, 17.0 cm (9638 twips) attorney grid (3800/3938/1900), merged 3 rows.
    let grid = table_grid(signature);
    assert_eq!(grid, vec!["3800", "3938", "1900"]);
    let tbl_pr = direct_child(signature, "tblPr").expect("tblPr missing");
    assert_eq!(
        direct_child(tbl_pr, "tblLayout").and_then(|layout| layout.attr("w:type")),
        Some("fixed")
    );
    let tbl_w = direct_child(tbl_pr, "tblW").expect("tblW missing");
    assert_eq!(tbl_w.attr("w:w"), Some("9638"));
    assert_eq!(tbl_w.attr("w:type"), Some("dxa"));

    let rows = signature_rows_without_gaps(signature, 2);
    assert_eq!(rows.len(), 4, "başlık, iki taraf ve uzlaştırmacı");
    let heading_paragraphs = signature_heading(rows[0]);
    let rows = &rows[1..];
    let expected_roles = ["Mağdur", "Vekil", "Uzlaştırmacı"];
    for (index, row) in rows.iter().enumerate() {
        let tr_pr = direct_child(row, "trPr").expect("trPr missing");
        assert!(direct_child(tr_pr, "cantSplit").is_some(), "cantSplit missing");
        let height = direct_child(tr_pr, "trHeight").expect("trHeight missing");
        assert_eq!(height.attr("w:val"), Some("380"));
        assert_eq!(height.attr("w:hRule"), Some("atLeast"));

        let cells = children_named(row, "tc");
        assert_eq!(cells.len(), 3);
        for (column, cell) in cells.iter().enumerate() {
            let tc_pr = direct_child(cell, "tcPr").expect("tcPr missing");
            let tc_w = direct_child(tc_pr, "tcW").expect("tcW missing");
            assert_eq!(tc_w.attr("w:w"), Some(grid[column].as_str()));
            assert_eq!(tc_w.attr("w:type"), Some("dxa"));
            let margin = direct_child(tc_pr, "tcMar").expect("tcMar missing");
            for (local, expected_mar) in [("top", "60"), ("bottom", "60")] {
                let edges = children_named(margin, local);
                assert_eq!(edges.len(), 1, "tcMar {local} missing");
                assert_eq!(edges[0].attr("w:w"), Some(expected_mar));
                assert_eq!(edges[0].attr("w:type"), Some("dxa"));
            }
        }
        let role_paragraph = children_named(cells[0], "p")
            .into_iter()
            .next()
            .expect("role paragraph missing");
        assert_eq!(role_paragraph.inner_text(), expected_roles[index]);
        assert!(
            direct_child(role_paragraph, "pPr")
                .and_then(|p| direct_child(p, "pBdr"))
                .is_none(),
            "signature role must not have cluttered underline bar for {}",
            expected_roles[index]
        );
        assert_eq!(tab_char_count(cells[1]), 0, "second signature cell must not keep tabs");
        assert_eq!(tab_char_count(cells[2]), 0, "third signature cell must not keep tabs");
        assert_eq!(cells[2].inner_text().trim(), "................");
        match index {
            0 => assert_eq!(cells[1].inner_text(), "Deniz Kaya"),
            1 => {
                let value = cells[1].inner_text();
                assert!(value.contains("Avukat Kerem"), "attorney signature name missing: {value}");
                assert!(value.contains("Deniz Kaya") && value.contains("Vekili"), "attorney representation missing: {value}");
                assert!(!all_named(cells[1], "br").is_empty(), "attorney signature line break missing");
            }
            2 => assert_eq!(cells[1].inner_text(), "Ayşe Uzlaştırmacı"),
            _ => unreachable!(),
        }
    }

    // Heading keeps keepNext, extension summary tab stop at 5050.
    assert!(children_named(body, "p").iter().all(|p| p.inner_text().trim() != "İmzalar"));
    let [heading] = <[&Element; 1]>::try_from(heading_paragraphs).unwrap();
    assert!(
        direct_child(heading, "pPr")
            .and_then(|ppr| direct_child(ppr, "keepNext"))
            .is_some(),
        "İmzalar heading keepNext missing"
    );

    let extension = children_named(body, "p")
        .into_iter()
        .find(|element| element.inner_text().trim_start().starts_with("Ek süre:"))
        .expect("extension summary paragraph missing");
    assert_eq!(extension.inner_text().trim(), "Ek süre: 20 gün");
    assert_eq!(tab_char_count(extension), 1, "two of the three stock tabs should be removed");
    let tabs = direct_child(extension, "pPr")
        .and_then(|ppr| direct_child(ppr, "tabs"))
        .expect("extension tab stop property missing");
    let stops: Vec<&str> = children_named(tabs, "tab")
        .into_iter()
        .filter_map(|tab| tab.attr("w:pos"))
        .collect();
    assert_eq!(stops, vec!["5050"]);
}

#[test]
fn report_non_details_party_tables_skip_represented_parties() {
    let case = sample_file(ProcessType::Investigation);
    let mut child = party(case.id, PartyRoleCode::AdliSurectekiCocuk, "ÇocukAd", "Ali", "AdresBir");
    child.offer_required = false;
    let mut guardian = party(
        case.id,
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        "VeliAd",
        "Ali",
        "AdresIki",
    );
    guardian.is_legal_representative = true;
    guardian.represented_party_id = Some(child.id);
    child.legal_representative_id = Some(guardian.id);
    let ordinary = party(case.id, PartyRoleCode::Musteki, "Deniz", "Kaya", "AdresUc");
    let parties = vec![child, guardian, ordinary];
    let report = Report {
        case_id: case.id,
        result: case.result.clone(),
        narrative: "Anlatım".into(),
        ..Default::default()
    };
    let details_table = concat!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="5000"/><w:gridCol w:w="5000"/></w:tblGrid>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{{taraf.sifat}}</w:t></w:r></w:p></w:tc>"#,
        r#"<w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Adı</w:t></w:r></w:p></w:tc>"#,
        r#"<w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>: {{taraf.ad}} {{taraf.soyad}}</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Adres</w:t></w:r></w:p></w:tc>"#,
        r#"<w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>: {{taraf.adres}}</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    let non_details_table = concat!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="5000"/><w:gridCol w:w="5000"/></w:tblGrid>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{{taraf2.sifat}}</w:t></w:r></w:p></w:tc>"#,
        r#"<w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{{taraf2.ad}} {{taraf2.soyad}}</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("report-non-details.docx");
    write_template(
        &template_path,
        &format!(
            "{details_table}{non_details_table}{}",
            para("Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}}")
        ),
    );
    let output = dir.path().join("rapor.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &parties,
        &mediator(),
        &template_path,
        &output,
        &[],
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let path = Path::new(&result.output_path);
    let text = output_text(path);
    assert!(!text.contains("{{"), "unresolved token:\n{text}");
    assert_eq!(text.matches("ÇocukAd").count(), 1, "represented child must be omitted from non-details table:\n{text}");
    assert_eq!(text.matches("VeliAd").count(), 2, "guardian must appear in both tables:\n{text}");
    assert_eq!(text.matches("Deniz").count(), 2, "ordinary party must appear in both tables:\n{text}");
    let root = output_dom(path);
    let body = direct_child(&root, "body").expect("body missing");
    assert_eq!(children_named(body, "tbl").len(), 5, "3 detail clones + 2 non-details clones expected");
}

#[test]
fn unresolved_token_fails_and_preserves_existing_output() {
    let case = sample_file(ProcessType::Investigation);
    let party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("unknown.docx");
    write_template(
        &template_path,
        &format!("{}{}", para("{{bilinmeyen.alan}}"), para("{{taraf.ad}}")),
    );
    let template_bytes = fs::read(&template_path).unwrap();
    let output = dir.path().join("mevcut.docx");
    fs::write(&output, b"pristine").unwrap();
    let result = DocxTemplateService::generate_offer(
        &case,
        &party,
        &mediator(),
        &template_path,
        &output,
        None,
        None,
    );
    assert!(!result.succeeded);
    assert!(!result.unresolved_tokens.is_empty());
    assert!(result.unresolved_tokens.iter().any(|token| token == "{{bilinmeyen.alan}}"), "unresolved={:?}", result.unresolved_tokens);
    assert!(result.errors.iter().any(|error| error.contains("Çözülememiş DOCX değişkenleri")), "errors={:?}", result.errors);
    assert_eq!(fs::read(&output).unwrap(), b"pristine", "existing output must never be clobbered");
    assert_eq!(fs::read(&template_path).unwrap(), template_bytes, "template must never be modified");
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".uzlastirma-"))
        .collect();
    assert!(leftovers.is_empty(), "stage file left behind");
}

#[test]
fn missing_template_fails_cleanly_and_same_path_is_rejected() {
    let case = sample_file(ProcessType::Investigation);
    let party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("olmayan-sablon.docx");
    let output = dir.path().join("cikti.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &party,
        &mediator(),
        &missing,
        &output,
        None,
        None,
    );
    assert!(!result.succeeded);
    assert!(result.unresolved_tokens.is_empty());
    assert!(result.errors[0].starts_with("Şablon bulunamadı:"), "errors={:?}", result.errors);
    assert!(result.errors[0].contains("olmayan-sablon.docx"));
    assert!(!output.exists(), "missing template must not create output");

    let template_path = dir.path().join("teklif-sablon.docx");
    write_template(&template_path, &para("{{taraf.ad}}"));
    let original = fs::read(&template_path).unwrap();
    let same = DocxTemplateService::generate_offer(
        &case,
        &party,
        &mediator(),
        &template_path,
        &template_path,
        None,
        None,
    );
    assert!(!same.succeeded);
    assert_eq!(same.errors[0], "Şablon ve çıktı aynı dosya olamaz.");
    assert_eq!(fs::read(&template_path).unwrap(), original, "template was overwritten by same-path attempt");
}

#[test]
fn conflict_output_uses_next_suffix_without_overwriting() {
    let case = sample_file(ProcessType::Investigation);
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("teklif-sablon.docx");
    write_template(&template_path, &para("{{taraf.ad}} {{taraf.soyad}}"));
    let template_bytes = fs::read(&template_path).unwrap();
    let output = dir.path().join("teklif.docx");
    fs::write(&output, b"mevcut").unwrap();

    let first_party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "Adres 1");
    let first = DocxTemplateService::generate_offer(
        &case,
        &first_party,
        &mediator(),
        &template_path,
        &output,
        None,
        None,
    );
    assert!(first.succeeded, "errors={:?}", first.errors);
    let first_path = PathBuf::from(&first.output_path);
    assert_eq!(first_path.file_name().and_then(|name| name.to_str()), Some("teklif-2.docx"));
    assert_eq!(fs::read(&output).unwrap(), b"mevcut", "pre-existing target overwritten");
    assert_eq!(fs::read(&template_path).unwrap(), template_bytes);
    assert!(output_text(&first_path).contains("Deniz Yılmaz"));
    let second_bytes = fs::read(&first_path).unwrap();

    let second_party = party(case.id, PartyRoleCode::Musteki, "Ece", "Kaya", "Adres 2");
    let second = DocxTemplateService::generate_offer(
        &case,
        &second_party,
        &mediator(),
        &template_path,
        &output,
        None,
        None,
    );
    assert!(second.succeeded, "errors={:?}", second.errors);
    let second_path = PathBuf::from(&second.output_path);
    assert_eq!(second_path.file_name().and_then(|name| name.to_str()), Some("teklif-3.docx"));
    assert_eq!(fs::read(&first_path).unwrap(), second_bytes, "earlier conflict output changed");
    assert_eq!(fs::read(&output).unwrap(), b"mevcut");
    assert!(output_text(&second_path).contains("Ece Kaya"));
}

#[test]
fn header_parts_use_prepared_values_and_untouched_parts_keep_bytes() {
    let case = sample_file(ProcessType::Investigation);
    let party = party(case.id, PartyRoleCode::Musteki, "Deniz", "Kaya", "Adres 1");
    let report = Report {
        case_id: case.id,
        result: case.result.clone(),
        narrative: "Anlatım".into(),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let template_path = dir.path().join("report-header-template.docx");
    let header = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>Başlık: {{taraf_0.ad}}</w:t></w:r></w:p></w:hdr>"#;
    let footer = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:ftr xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:p><w:r><w:t>Sabit alt bilgi</w:t></w:r></w:p></w:ftr>";
    let document_body = concat!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="5000"/><w:gridCol w:w="5000"/></w:tblGrid>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{{taraf.sifat}}</w:t></w:r></w:p></w:tc>"#,
        r#"<w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{{taraf.ad}} {{taraf.soyad}}</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{{taraf.adres}}</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"<w:p><w:r><w:t>Raporun düzenlendiği yer ve tarihi: {{rapor.yeri}}</w:t></w:r></w:p>"#,
    );
    let document = document_xml(document_body);
    write_package(
        &template_path,
        &[
            ("word/header1.xml", header),
            ("word/footer1.xml", footer),
            ("word/document.xml", &document),
        ],
    );
    let output = dir.path().join("rapor.docx");
    let result = DocxTemplateService::generate_report(
        &case,
        &report,
        &[party],
        &mediator(),
        &template_path,
        &output,
        &[],
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let path = Path::new(&result.output_path);
    let header_out = output_part_string(path, "word/header1.xml");
    assert!(header_out.contains("Başlık: Deniz"), "header did not resolve prepared taraf_0 token:\n{header_out}");
    assert!(!header_out.contains("{{"));
    assert_eq!(
        output_part(path, "word/footer1.xml"),
        footer.as_bytes(),
        "unchanged footer part should keep its original bytes"
    );
    let text = output_text(path);
    assert!(text.contains("Deniz Kaya") && text.contains("Adres 1"), "body tokens not resolved:\n{text}");
}

fn offer_role_rows(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| {
            line.len() > 4
                && line.as_bytes()[0].is_ascii_digit()
                && line.as_bytes()[1] == b'.'
                && line.as_bytes()[2] == b' '
                && line.as_bytes()[3] == b'('
        })
        .map(str::to_string)
        .collect()
}

/// İmza satırları arasında Word'de silinebilen üç boş satır bulunur; sonuncudan sonra bulunmaz.
fn signature_rows_without_gaps(signature: &Element, expected_gaps: usize) -> Vec<&Element> {
    let mut gaps = 0;
    let mut kept = Vec::new();
    let rows = children_named(signature, "tr");
    for (index, row) in rows.iter().enumerate() {
        if index == 0 || !row.inner_text().trim().is_empty() {
            kept.push(*row);
            continue;
        }
        let cells = children_named(row, "tc");
        assert_eq!(cells.len(), 1, "boşluk satırı tek hücre olmalı");
        assert_eq!(children_named(cells[0], "p").len(), 3, "boş satır sayısı");
        assert!(!rows[index - 1].inner_text().trim().is_empty(), "boşluklar art arda gelmemeli");
        gaps += 1;
    }
    assert!(!rows.last().unwrap().inner_text().trim().is_empty(), "tablo boşlukla bitmemeli");
    assert_eq!(gaps, expected_gaps);
    kept
}

fn signature_heading(row: &Element) -> Vec<&Element> {
    let cells = children_named(row, "tc");
    assert_eq!(cells.len(), 1);
    let span = direct_child(cells[0], "tcPr").and_then(|properties| direct_child(properties, "gridSpan"));
    assert_eq!(span.and_then(|span| span.attr("w:val")), Some("3"));
    let paragraphs = children_named(cells[0], "p");
    assert_eq!(paragraphs.first().unwrap().inner_text().trim(), "İmzalar");
    assert!(paragraphs[1..].iter().all(|p| p.inner_text().trim().is_empty()));
    paragraphs
}

fn signature_table_rows(root: &Element) -> Vec<(String, String)> {
    let signature = all_named(root, "tbl")
        .into_iter()
        .find(|table| table.inner_text().contains("................"))
        .expect("signature table missing");
    children_named(signature, "tr")
        .into_iter()
        .skip(1)
        .filter(|row| children_named(row, "tc").len() > 1)
        .map(|row| {
            let cells = children_named(row, "tc");
            (
                cells[0].inner_text().trim().to_string(),
                cells[1].inner_text().trim().to_string(),
            )
        })
        .collect()
}

#[test]
fn offer_child_legal_representative_marks_guardian_row_not_generic_row() {
    // Reproduces the offer defect seen in real child+guardian files: the V30
    // fallback put "1. (X) Adli Süreçteki Çocuğun Kanuni Temsilcisi" on the
    // generic row and left the official "Kanunî Temsilci" row unmarked.
    let case = sample_file(ProcessType::Investigation);
    let mut child = party(case.id, PartyRoleCode::AdliSurectekiCocuk, "asddas", "asdasd", "Çocuk adres");
    child.offer_required = false;
    child.tc_kimlik_no = "21331231241".into();
    let mut guardian = party(
        case.id,
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        "dasdas",
        "sdadas",
        "Temsilci adres",
    );
    guardian.tc_kimlik_no = "10000000016".into();
    guardian.phone = "+90 506 056 83 08".into();
    guardian.is_legal_representative = true;
    guardian.represented_party_id = Some(child.id);
    child.legal_representative_id = Some(guardian.id);
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("teklif.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &guardian,
        &mediator(),
        &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
        &output,
        Some(&child),
        None,
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let path = Path::new(&result.output_path);
    let text = output_text(path);
    assert!(!text.contains('$'), "unresolved token:\n{text}");
    let rows = offer_role_rows(&text);
    assert_eq!(rows.len(), 6, "rows={rows:?}");
    assert_eq!(rows[0], "1. ( ) Mağdur/Müşteki/Katılan", "row 1 must keep the generic label: {rows:?}");
    assert_eq!(rows[1], "2. (X) Mağdurun/Müştekinin/Katılanın Kanunî Temsilcisi", "guardian row: {rows:?}");
    assert_eq!(rows[2], "3. ( ) Suçtan Zarar Gören", "{rows:?}");
    assert_eq!(rows[3], "4. ( ) Suçtan Zarar Görenin Kanunî Temsilcisi", "{rows:?}");
    assert_eq!(rows[4], "5. ( ) Şüpheli", "{rows:?}");
    assert_eq!(rows[5], "6. ( ) Şüphelinin Kanunî Temsilcisi", "{rows:?}");
    assert_eq!(text.matches("(X)").count(), 1, "exactly one role row must be marked:\n{text}");
    assert!(
        !text.contains("Adli Süreçteki Çocuğun Kanuni Temsilcisi")
            && !text.contains("Adli Süreçteki Çocuğun Kanunî Temsilcisi"),
        "guardian role must not be injected into the B-section role list:\n{text}"
    );
    assert!(text.contains("dasdas sdadas"), "guardian name missing:\n{text}");
    assert!(
        text.contains("(asddas asdasd’ın Kanuni Temsilcisi)"),
        "representation line missing:\n{text}"
    );
    let root = output_dom(path);
    let name_paragraph = all_named(&root, "p")
        .into_iter()
        .find(|p| p.inner_text().contains("dasdas sdadas"))
        .expect("name paragraph missing");
    assert!(!all_named(name_paragraph, "br").is_empty(), "name line break missing");
    assert!(text.contains("+90 506 056 83 08"), "guardian phone missing:\n{text}");
    assert!(!text.contains("21331231241"), "child TCKN must not leak into guardian offer:\n{text}");
}

#[test]
fn offer_suspect_legal_representative_marks_accused_representative_row() {
    let case = sample_file(ProcessType::Investigation);
    let mut suspect = party(case.id, PartyRoleCode::Supheli, "Ali", "Veli", "Şüpheli adres");
    suspect.offer_required = false;
    let mut representative = party(
        case.id,
        PartyRoleCode::SuphelininKanuniTemsilcisi,
        "Ayşe",
        "Veli",
        "Temsilci adres",
    );
    representative.is_legal_representative = true;
    representative.represented_party_id = Some(suspect.id);
    suspect.legal_representative_id = Some(representative.id);
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("supheli-temsilci-teklif.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &representative,
        &mediator(),
        &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
        &output,
        Some(&suspect),
        None,
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let text = output_text(Path::new(&result.output_path));
    let rows = offer_role_rows(&text);
    assert_eq!(rows.len(), 6, "rows={rows:?}");
    assert_eq!(rows[0], "1. ( ) Mağdur/Müşteki/Katılan", "{rows:?}");
    assert_eq!(rows[4], "5. ( ) Şüpheli", "{rows:?}");
    assert_eq!(rows[5], "6. (X) Şüphelinin Kanunî Temsilcisi", "{rows:?}");
    assert_eq!(text.matches("(X)").count(), 1, "rows={rows:?}");
    assert!(text.contains("(Ali Veli’nin Kanuni Temsilcisi)"), "representation line missing:\n{text}");
    assert!(!text.contains("1. (X)"), "representative role must not overwrite row 1:\n{text}");
    assert!(!text.contains("Şüpheli / Sanık"), "never render combined slash label");

    // Plain suspect marks Row 5 cleanly as "5. (X) Şüpheli" (no slash), keeping Row 1 generic.
    let suspect_offer = dir.path().join("supheli-teklif.docx");
    let result = DocxTemplateService::generate_offer(
        &case,
        &suspect,
        &mediator(),
        &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
        &suspect_offer,
        None,
        None,
    );
    assert!(result.succeeded, "errors={:?}", result.errors);
    let rows = offer_role_rows(&output_text(Path::new(&result.output_path)));
    assert_eq!(rows[0], "1. ( ) Mağdur/Müşteki/Katılan", "{rows:?}");
    assert_eq!(rows[4], "5. (X) Şüpheli", "{rows:?}");
    assert_eq!(rows[5], "6. ( ) Şüphelinin Kanunî Temsilcisi", "{rows:?}");

    // Prosecution defendant marks Row 5 cleanly as "5. (X) Sanık" (no slash).
    let pros_case = sample_file(ProcessType::Prosecution);
    let defendant = party(pros_case.id, PartyRoleCode::Sanik, "Can", "Kaya", "Sanık adres");
    let sanik_offer = dir.path().join("sanik-teklif.docx");
    let result = DocxTemplateService::generate_offer(
        &pros_case,
        &defendant,
        &mediator(),
        &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
        &sanik_offer,
        None,
        None,
    );
    assert!(result.succeeded, "errors={:?}", result.errors);
    let rows = offer_role_rows(&output_text(Path::new(&result.output_path)));
    assert_eq!(rows[4], "5. (X) Sanık", "{rows:?}");
    assert_eq!(rows[5], "6. ( ) Sanığın Kanunî Temsilcisi", "{rows:?}");
}

#[test]
fn report_with_defendant_and_legal_representative_never_mixes_mediator_into_party_rows() {
    let case = sample_file(ProcessType::Investigation);
    let report = Report {
        case_id: case.id,
        result: case.result.clone(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: "Küçükçekmece".into(),
        narrative: "Görüşme yapıldı.".into(),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    for linked in [true, false] {
        let mut sanik = party(case.id, PartyRoleCode::Sanik, "Ahmet", "Yılmaz", "Sanık adres");
        let mut temsilci = party(
            case.id,
            PartyRoleCode::SaniginKanuniTemsilcisi,
            "Mehmet",
            "Yılmaz",
            "Temsilci adres",
        );
        temsilci.is_legal_representative = true;
        if linked {
            sanik.legal_representative_id = Some(temsilci.id);
            temsilci.represented_party_id = Some(sanik.id);
        }
        let parties = vec![sanik, temsilci];
        let output = dir.path().join(if linked { "rapor-linked.docx" } else { "rapor-unlinked.docx" });
        let result = DocxTemplateService::generate_report(
            &case,
            &report,
            &parties,
            &mediator(),
            &template("Uzlastirma_Raporu_Sablon.docx"),
            &output,
            &[],
        );
        assert!(result.succeeded, "linked={linked} errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
        let path = Path::new(&result.output_path);
        let text = output_text(path);
        assert!(!text.contains('$'), "linked={linked} unresolved token:\n{text}");
        assert!(!text.contains("Yalçın BEYAZ"), "sample mediator name remains");
        let root = output_dom(path);
        let rows = signature_table_rows(&root);
        let expected: Vec<(String, String)> = if linked {
            vec![
                ("Sanığın Kanuni Temsilcisi".to_string(), "Mehmet Yılmaz".to_string()),
                ("Uzlaştırmacı".to_string(), "Ayşe Uzlaştırmacı".to_string()),
            ]
        } else {
            vec![
                ("Sanık".to_string(), "Ahmet Yılmaz".to_string()),
                ("Sanığın Kanuni Temsilcisi".to_string(), "Mehmet Yılmaz".to_string()),
                ("Uzlaştırmacı".to_string(), "Ayşe Uzlaştırmacı".to_string()),
            ]
        };
        assert_eq!(rows, expected, "linked={linked} signature rows");
        let mediator_rows = rows
            .iter()
            .filter(|(role, name)| role == "Uzlaştırmacı" || name == "Ayşe Uzlaştırmacı")
            .count();
        assert_eq!(mediator_rows, 1, "mediator must appear in exactly one signature row: {rows:?}");
        for (role, name) in &rows {
            if role != "Uzlaştırmacı" {
                assert_ne!(name, "Ayşe Uzlaştırmacı", "mediator name leaked into party row {role}");
            }
        }
        let detail_tables: Vec<&Element> = root
            .descendants_local("tbl")
            .into_iter()
            .filter(|table| !table.inner_text().contains("................"))
            .collect();
        assert_eq!(detail_tables.len(), 2, "linked={linked} detail tables");
        assert!(detail_tables[0].inner_text().contains("Ahmet Yılmaz"));
        assert!(detail_tables[1].inner_text().contains("Mehmet Yılmaz"));
        assert!(detail_tables[1].inner_text().contains("Sanığın Kanuni Temsilcisi"));
        assert!(
            detail_tables.iter().all(|table| !table.inner_text().contains("Ayşe Uzlaştırmacı")),
            "mediator name must not appear in party detail tables"
        );
    }
}

#[test]
fn tebligat_rows_keep_defendant_and_legal_representative_roles() {
    let case = sample_file(ProcessType::Investigation);
    let sanik = party(case.id, PartyRoleCode::Sanik, "Ahmet", "Yılmaz", "Sanık adres");
    let temsilci = party(
        case.id,
        PartyRoleCode::SaniginKanuniTemsilcisi,
        "Mehmet",
        "Yılmaz",
        "Temsilci adres",
    );
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("tebligat.docx");
    let result = DocxTemplateService::generate_supplementary(
        SupplementaryDocumentType::Service,
        &case,
        &[sanik, temsilci],
        &mediator(),
        &SupplementaryDetails::default(),
        &template("Tebligat_Talebi_Dilekce_Sablon.docx"),
        &output,
    );
    assert!(result.succeeded, "errors={:?} unresolved={:?}", result.errors, result.unresolved_tokens);
    let path = Path::new(&result.output_path);
    let text = output_text(path);
    assert!(!text.contains('$'), "unresolved token:\n{text}");
    let root = output_dom(path);
    let recipient_rows: Vec<String> = all_named(&root, "p")
        .into_iter()
        .map(|p| p.inner_text())
        .filter(|line| line.contains("adresine;"))
        .collect();
    assert_eq!(recipient_rows.len(), 2, "rows={recipient_rows:?}");
    assert!(recipient_rows[0].trim_start().starts_with("Sanık Ahmet Yılmaz"), "{recipient_rows:?}");
    assert!(
        recipient_rows[1]
            .trim_start()
            .starts_with("Sanığın Kanuni Temsilcisi Mehmet Yılmaz"),
        "{recipient_rows:?}"
    );
    assert!(
        recipient_rows.iter().all(|row| !row.contains("Uzlaştırmacı")),
        "mediator leaked into a recipient row: {recipient_rows:?}"
    );
}

#[test]
fn token_role_fallbacks_and_representation_match_v30() {
    let case = sample_file(ProcessType::Investigation);
    let label = |role: PartyRoleCode| {
        let mut value = party(case.id, role, "Ali", "Veli", "Adres");
        value.role_display_name.clear();
        uzlastirma_documents::tokens::party_role_name(&value)
    };
    assert_eq!(label(PartyRoleCode::Sanik), "Sanık");
    assert_eq!(label(PartyRoleCode::SaniginKanuniTemsilcisi), "Sanığın Kanunî Temsilcisi");
    assert_eq!(label(PartyRoleCode::SuphelininKanuniTemsilcisi), "Şüphelinin Kanunî Temsilcisi");
    assert_eq!(label(PartyRoleCode::MagdurunKanuniTemsilcisi), "Mağdurun Kanunî Temsilcisi");
    assert_eq!(label(PartyRoleCode::MustekiKanuniTemsilcisi), "Müştekinin Kanunî Temsilcisi");
    assert_eq!(
        label(PartyRoleCode::SuctanZararGoreninKanuniTemsilcisi),
        "Suçtan Zarar Görenin Kanunî Temsilcisi"
    );
    assert_eq!(
        label(PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi),
        "Adli Süreçteki Çocuğun Kanunî Temsilcisi"
    );
    assert_eq!(label(PartyRoleCode::MustekiSupheli), "Müşteki Şüpheli");
    assert_eq!(label(PartyRoleCode::SupheliMusteki), "Şüpheli Müşteki");
    assert_eq!(label(PartyRoleCode::BorclununKanuniTemsilcisi), "Borçlunun Kanunî Temsilcisi");
    assert_eq!(PartyRoleCode::BorclununKanuniTemsilcisi.label(), "Borçlunun Kanunî Temsilcisi");

    // Persisted role_display_name wins over the fallback label.
    let stored = party(case.id, PartyRoleCode::Sanik, "Ali", "Veli", "Adres");
    assert_eq!(uzlastirma_documents::tokens::party_role_name(&stored), "Sanık");

    let recipient = party(case.id, PartyRoleCode::Musteki, "Veli", "Kaya", "Adres");
    let represented = |first: &str, last: &str| Party {
        first_name: first.into(),
        last_name: last.into(),
        ..party(case.id, PartyRoleCode::Magdur, first, last, "Adres")
    };
    let name = |first: &str, last: &str, capacity: &str| {
        uzlastirma_documents::tokens::name_with_representation(
            &recipient,
            Some(&represented(first, last)),
            capacity,
        )
    };
    assert_eq!(name("Deniz", "Kaya", "Vekili"), "Veli Kaya\n(Deniz Kaya’nın Vekili)");
    assert_eq!(name("Ali", "Su", "Vekili"), "Veli Kaya\n(Ali Su’nun Vekili)");
    assert_eq!(name("Ece", "Gül", "Kanuni Temsilcisi"), "Veli Kaya\n(Ece Gül’ün Kanuni Temsilcisi)");
    assert_eq!(name("Can", "Işık", "Kanuni Temsilcisi"), "Veli Kaya\n(Can Işık’ın Kanuni Temsilcisi)");
    assert_eq!(name("Efe", "Karaca", "Vekili"), "Veli Kaya\n(Efe Karaca’nın Vekili)");
    // None/empty represented party yields the bare recipient name.
    assert_eq!(
        uzlastirma_documents::tokens::name_with_representation(&recipient, None, "Vekili"),
        "Veli Kaya"
    );
}

#[test]
fn all_seven_templates_clean_metadata_normalize_fonts_and_render_embedded_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let case = sample_file(ProcessType::Investigation);
    let mut med = mediator();
    let parties = vec![
        party(case.id, PartyRoleCode::Musteki, "Deniz", "Kaya", "İstanbul"),
        party(case.id, PartyRoleCode::Supheli, "Ece", "Demir", "Ankara"),
    ];
    let report = Report {
        case_id: case.id,
        report_type: ReportType::WithoutPerformance,
        narrative: "Örnek rapor anlatımı.".into(),
        result: case.result.clone(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: case.report_place.clone(),
        ..Default::default()
    };
    let details = SupplementaryDetails {
        prison: "Örnek Cezaevi".into(),
        authority: "Ankara Cumhuriyet Başsavcılığı".into(),
    };

    let cases: Vec<(&str, PathBuf, DocumentResult)> = vec![
        (
            "Teklif-Ornek",
            dir.path().join("Teklif-Ornek.docx"),
            DocxTemplateService::generate_offer(
                &case,
                &parties[0],
                &med,
                &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
                &dir.path().join("Teklif-Ornek.docx"),
                None,
                None,
            ),
        ),
        (
            "Uzlastirma-Raporu-Ornek",
            dir.path().join("Uzlastirma-Raporu-Ornek.docx"),
            DocxTemplateService::generate_report(
                &case,
                &report,
                &parties,
                &med,
                &template("Uzlastirma_Raporu_Sablon.docx"),
                &dir.path().join("Uzlastirma-Raporu-Ornek.docx"),
                &[],
            ),
        ),
        (
            "Ek-Sure-Ornek",
            dir.path().join("Ek-Sure-Ornek.docx"),
            DocxTemplateService::generate_extension_petition(
                &case,
                &med,
                false,
                20,
                "Örnek gerekçe",
                &template("Ek_Süre_Talep_Dilekce_Sablon.docx"),
                &dir.path().join("Ek-Sure-Ornek.docx"),
            ),
        ),
        (
            "Muhtira-Ornek",
            dir.path().join("Muhtira-Ornek.docx"),
            DocxTemplateService::generate_supplementary(
                SupplementaryDocumentType::Notice,
                &case,
                &parties[..1],
                &med,
                &details,
                &template("Muhtira_Mektup_Sablon.docx"),
                &dir.path().join("Muhtira-Ornek.docx"),
            ),
        ),
        (
            "Segbis-Ornek",
            dir.path().join("Segbis-Ornek.docx"),
            DocxTemplateService::generate_supplementary(
                SupplementaryDocumentType::Segbis,
                &case,
                &parties[..1],
                &med,
                &details,
                &template("Segbis_Dilekce_Sablon.docx"),
                &dir.path().join("Segbis-Ornek.docx"),
            ),
        ),
        (
            "Istinabe-Ornek",
            dir.path().join("Istinabe-Ornek.docx"),
            DocxTemplateService::generate_supplementary(
                SupplementaryDocumentType::Rogatory,
                &case,
                &parties[..1],
                &med,
                &details,
                &template("Istinabe_Dilekcesi_Sablon.docx"),
                &dir.path().join("Istinabe-Ornek.docx"),
            ),
        ),
        (
            "Tebligat-Ornek",
            dir.path().join("Tebligat-Ornek.docx"),
            DocxTemplateService::generate_supplementary(
                SupplementaryDocumentType::Service,
                &case,
                &parties,
                &med,
                &details,
                &template("Tebligat_Talebi_Dilekce_Sablon.docx"),
                &dir.path().join("Tebligat-Ornek.docx"),
            ),
        ),
    ];

    let pdf_dir = dir.path().join("pdf");
    fs::create_dir_all(&pdf_dir).unwrap();
    let converter = PdfConverter::embedded_only();
    for (stem, path, result) in &cases {
        assert!(result.succeeded, "{stem}: {:?}", result.errors);
        let bytes = fs::read(path).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let mut core_xml = String::new();
        archive.by_name("docProps/core.xml").unwrap().read_to_string(&mut core_xml).unwrap();
        assert!(!core_xml.contains("metin_template"), "{stem}: {core_xml}");
        assert!(!core_xml.contains(">oem<"), "{stem}: {core_xml}");
        assert!(!core_xml.contains("lastModifiedBy"), "{stem}: {core_xml}");
        let core = wdom::parse(&core_xml).unwrap();
        assert_eq!(direct_child(&core, "title").unwrap().inner_text(), *stem);
        assert_eq!(direct_child(&core, "creator").unwrap().inner_text(), med.full_name);

        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).unwrap();
            let name = entry.name().unwrap().into_owned();
            if name.starts_with("word/") && name.ends_with(".xml") {
                let mut xml = String::new();
                entry.read_to_string(&mut xml).unwrap();
                assert!(!xml.contains("TimesNewRomanPS"), "{stem} / {name} still has PS font name");
            }
        }

        // ECMA-376 strict Microsoft Word validity: every <w:tc> must end with <w:p>
        // and <w:body> must end with <w:p> before <w:sectPr> (prevents Word unreadable-content dialogs).
        let doc_dom = output_dom(path);
        for cell in all_named(&doc_dom, "tc") {
            let last_child = cell.element_children().last().map(|e| e.local());
            assert_eq!(last_child, Some("p"), "{stem}: <w:tc> must end with <w:p>");
        }
        let body = direct_child(&doc_dom, "body").expect("body missing");
        let last_non_sect = body
            .element_children()
            .filter(|e| e.local() != "sectPr")
            .last()
            .map(|e| e.local());
        assert_eq!(last_non_sect, Some("p"), "{stem}: <w:body> must end with <w:p> before <w:sectPr>");

        let pdf = converter.convert(path, &pdf_dir);
        assert!(pdf.succeeded, "{stem}: {:?}", pdf.errors);
        assert!(pdf.missing_fonts.is_empty(), "{stem}: {:?}", pdf.missing_fonts);
        let pdf_bytes = fs::read(pdf.output_path.as_ref().unwrap()).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"), "{stem}");
    }

    // Rapor taraf tablolarında yalnız tblLayout=fixed olmalı, sabit tblW verilmemeli.
    let report_root = output_dom(&cases[1].1);
    let party_tables: Vec<&Element> = all_named(&report_root, "tbl")
        .into_iter()
        .filter(|table| table.inner_text().contains("Adresi"))
        .collect();
    assert_eq!(party_tables.len(), 2);
    for table in party_tables {
        let props = direct_child(table, "tblPr").expect("tblPr missing");
        let layout = direct_child(props, "tblLayout").expect("tblLayout missing");
        assert_eq!(layout.attr("w:type"), Some("fixed"));
        if let Some(tbl_w) = direct_child(props, "tblW") {
            assert_eq!(tbl_w.attr("w:type"), Some("auto"), "tblW sabitlenmemeli");
        }
    }

    // Uzlaştırmacı adı boşsa dc:creator da boş olmalı.
    med.full_name.clear();
    let blank_author_path = dir.path().join("Bos-Yazar.docx");
    let res = DocxTemplateService::generate_offer(
        &case,
        &parties[0],
        &med,
        &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
        &blank_author_path,
        None,
        None,
    );
    assert!(res.succeeded, "{:?}", res.errors);
    let core = wdom::parse(&output_part_string(&blank_author_path, "docProps/core.xml")).unwrap();
    assert_eq!(direct_child(&core, "creator").unwrap().inner_text(), "");
}

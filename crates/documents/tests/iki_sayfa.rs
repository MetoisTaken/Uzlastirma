//! Teklif formu iki sayfanın dibine oturur; taşan raporun boşlukları azaltılır.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use chrono::NaiveDate;
use docxide_pdf::display::{Item, Segment};
use uzlastirma_documents::dom::{self, Element};
use uzlastirma_documents::{fit_offers, fit_reports, DocxTemplateService, PageFit};
use uzlastirma_domain::*;

/// Teklif şablonunun alt kenar boşluğu (720 twip).
const OFFER_MARGIN: f32 = 36.0;

fn template(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates").join(name)
}

fn case(process_type: ProcessType) -> CaseFile {
    CaseFile {
        agency_name: "Kocaeli".into(),
        conciliation_no: "2026/13458".into(),
        process_type,
        investigation_no: "2026/45871".into(),
        prosecution_no: "Kocaeli 12. Asliye Ceza Mahkemesi 2026/845 Esas".into(),
        offense_summary: "Basit Tehdit, Hakaret".into(),
        process_start_date: NaiveDate::from_ymd_opt(2026, 11, 11),
        result: "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into(),
        report_date: NaiveDate::from_ymd_opt(2026, 12, 15),
        report_place: "Kocaeli".into(),
        ..Default::default()
    }
}

fn mediator() -> MediatorProfile {
    MediatorProfile {
        full_name: "Örnek Uzlaştırmacı".into(),
        tc_kimlik_no: "12345678901".into(),
        registry_no: "12345".into(),
        ..Default::default()
    }
}

fn party(case: &CaseFile, role: PartyRoleCode, first: &str, last: &str, address: &str) -> Party {
    Party {
        case_id: case.id,
        first_name: first.into(),
        last_name: last.into(),
        tc_kimlik_no: "12345678901".into(),
        father_name: "Mehmet".into(),
        mother_name: "Fatma".into(),
        birth_place: "İzmit".into(),
        birth_date: NaiveDate::from_ymd_opt(1990, 1, 2),
        phone: "0532 123 45 67".into(),
        turkey_address: address.into(),
        role_code: role,
        role_display_name: role.label().into(),
        ..Default::default()
    }
}

fn lowest(items: &[Item], limit: f32) -> f32 {
    items.iter().fold(limit, |lowest_y, item| match item {
        Item::Group(items) => lowest(items, lowest_y),
        Item::Stroke { path, .. } | Item::Fill { path, .. } => {
            path.0.iter().fold(lowest_y, |y, segment| match *segment {
                Segment::MoveTo(_, b) | Segment::LineTo(_, b) => y.min(b),
                Segment::Rect(_, b, _, h) => y.min(b).min(b + h),
                _ => y,
            })
        }
        _ => lowest_y,
    })
}

/// Her sayfadaki en alt çizginin sayfa altına uzaklığı.
fn page_bottoms(docx: &Path) -> Vec<f32> {
    let options = docxide_pdf::ConvertOptions::new().font_cache(false).display_list(true);
    let result = docxide_pdf::convert(&fs::read(docx).unwrap(), &options).unwrap();
    result.display.unwrap().pages.iter().map(|page| lowest(&page.items, page.height)).collect()
}

fn document(docx: &Path) -> Element {
    let mut archive = zip::ZipArchive::new(fs::File::open(docx).unwrap()).unwrap();
    let mut xml = String::new();
    archive.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
    dom::parse(&xml).unwrap()
}

/// Boş satırlar dışındaki bütün yazılar, belge sırasıyla.
fn written_lines(root: &Element) -> Vec<String> {
    root.descendants_local("p")
        .iter()
        .map(|paragraph| paragraph.inner_text().trim().to_string())
        .filter(|text| !text.is_empty())
        .collect()
}

fn blank_line_count(root: &Element) -> usize {
    root.descendants_local("p").iter().filter(|p| p.inner_text().trim().is_empty()).count()
}

fn render_report(output: &Path, case: &CaseFile, parties: &[Party], narrative: &str) {
    let report = Report {
        case_id: case.id,
        narrative: narrative.into(),
        result: case.result.clone(),
        report_date: case.report_date,
        report_place: case.report_place.clone(),
        ..Default::default()
    };
    let result = DocxTemplateService::generate_report(
        case, &report, parties, &mediator(), &template("Uzlastirma_Raporu_Sablon.docx"), output, &[],
    );
    assert!(result.succeeded, "{:?} {:?}", result.errors, result.unresolved_tokens);
}

const PARAGRAPH: &str = "Taraflarla ayrı ayrı görüşülmüş, uzlaştırmanın mahiyeti ile uzlaşmayı kabul veya \
reddetmenin hukukî sonuçları kendilerine ayrıntılı olarak anlatılmıştır. Tarafların ortak rızasıyla \
belirlenen gün ve saatte müzakere yapılmış, her iki tarafa eşit söz hakkı tanınmış ve görüşme karşılıklı \
saygı içinde tamamlanmıştır. Müzakere sonunda taraflar özgür iradeleriyle uzlaştıklarını beyan etmiştir.";

fn narrative(paragraphs: usize) -> String {
    vec![PARAGRAPH; paragraphs].join("\n\n")
}

#[test]
fn teklif_formu_her_uzunlukta_iki_sayfayi_dibine_kadar_doldurur() {
    // 4 satır adres + 1 satır telefon ve iki satıra sarılan ad soyad.
    let address = "Yahya Kaptan Mahallesi, Şehit Ergün Köncü Caddesi, Yeşil Vadi Konakları Sitesi, B Blok, \
Kat: 4, Daire: 17, Posta Kodu: 41050, İzmit / Kocaeli (Yahya Kaptan Muhtarlığı karşısı)";
    let long = format!("{address} ikamet eder; tebligatın iş saatlerinde yapılması");
    let short = "Barış Cad. No: 12, İzmit/Kocaeli";
    let dir = tempfile::tempdir().unwrap();
    let mut outputs = Vec::new();
    for (name, process, role, first, last, address, offense) in [
        ("kisa", ProcessType::Investigation, PartyRoleCode::Musteki, "Deniz", "Yılmaz", short, "Hakaret"),
        ("supheli", ProcessType::Investigation, PartyRoleCode::Supheli,
            "Muhammed Abdurrahman Selahaddin", "Karamustafaoğulları", address, "Basit Tehdit, Hakaret"),
        ("sanik", ProcessType::Prosecution, PartyRoleCode::Sanik,
            "Muhammed Abdurrahman Selahaddin", "Karamustafaoğulları", address, "Basit Tehdit, Hakaret"),
        ("en-uzun", ProcessType::Investigation, PartyRoleCode::Magdur,
            "Muhammed Abdurrahman Selahaddin", "Karamustafaoğulları", long.as_str(),
            "Basit Tehdit, Hakaret, Kişilerin Huzur ve Sükûnunu Bozma, Mala Zarar Verme"),
    ] {
        let mut case = case(process);
        case.offense_summary = offense.into();
        let recipient = party(&case, role, first, last, address);
        let output = dir.path().join(format!("{name}.docx"));
        let result = DocxTemplateService::generate_offer(
            &case, &recipient, &mediator(), &template("Uzlastirma_Teklif_Formu_Sablon.docx"), &output, None, None,
        );
        assert!(result.succeeded, "{:?}", result.errors);
        outputs.push(output);
    }
    let before: Vec<_> = outputs.iter().map(|path| written_lines(&document(path))).collect();
    let fits = fit_offers(&outputs, &AtomicBool::new(false));
    assert_eq!(fits, vec![PageFit::Fits; outputs.len()]);
    for (path, before) in outputs.iter().zip(before) {
        let bottoms = page_bottoms(path);
        assert_eq!(bottoms.len(), 2, "{}: {bottoms:?}", path.display());
        for bottom in bottoms {
            let gap = bottom - OFFER_MARGIN;
            assert!((0.0..=8.0).contains(&gap), "{}: sayfa dibinde {gap} punto kaldı", path.display());
        }
        assert_eq!(written_lines(&document(path)), before, "yazılar değişmemeli");
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), outputs.len(), "ölçüm kopyası kalmamalı");
}

#[test]
fn tasan_rapor_yaziya_dokunmadan_iki_sayfaya_iner() {
    let case = case(ProcessType::Investigation);
    let parties = [
        party(&case, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "İzmit/Kocaeli"),
        party(&case, PartyRoleCode::Supheli, "Ece", "Kaya", "İzmit/Kocaeli"),
        party(&case, PartyRoleCode::Supheli, "Hakan", "Şahin", "İzmit/Kocaeli"),
    ];
    let dir = tempfile::tempdir().unwrap();
    let outputs: Vec<PathBuf> = [2, 9, 30]
        .into_iter()
        .map(|count| {
            let output = dir.path().join(format!("rapor-{count}.docx"));
            render_report(&output, &case, &parties, &narrative(count));
            output
        })
        .collect();
    let [short, long, endless] = <[PathBuf; 3]>::try_from(outputs.clone()).unwrap();
    assert_eq!(page_bottoms(&short).len(), 2);
    assert!(page_bottoms(&long).len() > 2, "örnek üçüncü sayfaya taşmalı");
    let originals: Vec<_> = outputs.iter().map(|path| fs::read(path).unwrap()).collect();
    let before = document(&long);

    let fits = fit_reports(&outputs, &AtomicBool::new(false));
    assert_eq!(fits, [PageFit::Fits, PageFit::Tightened, PageFit::TooLong]);
    assert_eq!(fs::read(&short).unwrap(), originals[0], "sığan rapor değişmemeli");
    assert_eq!(fs::read(&endless).unwrap(), originals[2], "sığmayan rapor değişmemeli");

    assert_eq!(page_bottoms(&long).len(), 2);
    let after = document(&long);
    assert_eq!(written_lines(&after), written_lines(&before), "yazılar değişmemeli");
    assert!(blank_line_count(&after) < blank_line_count(&before));
    // Taraflar arasında en az bir boş satır her durumda kalır.
    let signature = after
        .descendants_local("tbl")
        .into_iter()
        .find(|table| table.inner_text().contains("İmzalar"))
        .unwrap();
    let rows: Vec<bool> = signature
        .element_children()
        .filter(|row| row.local() == "tr")
        .skip(1)
        .map(|row| row.inner_text().trim().is_empty())
        .collect();
    assert_eq!(rows, [false, true, false, true, false, true, false]);
}

#[test]
fn anlatimin_her_satiri_ayri_paragraf_olur() {
    let case = case(ProcessType::Investigation);
    let parties = [party(&case, PartyRoleCode::Musteki, "Deniz", "Yılmaz", "İzmit/Kocaeli")];
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("rapor.docx");
    render_report(&output, &case, &parties, "Birinci paragraf.\r\n\r\nİmzalar\r\nSon {{taraf.ad}} paragraf.\r\n");
    let root = document(&output);
    let body = root.element_children().find(|child| child.local() == "body").unwrap();
    let paragraphs: Vec<&Element> = body.element_children().collect();
    let first = paragraphs.iter().position(|p| p.inner_text() == "Birinci paragraf.").unwrap();
    let texts: Vec<String> = paragraphs[first..first + 4].iter().map(|p| p.inner_text()).collect();
    assert_eq!(texts, ["Birinci paragraf.", "", "İmzalar", "Son {{taraf.ad}} paragraf."]);
    let spacing_after = |index: usize| {
        let element = paragraphs[first + index].descendants_local("spacing")[0];
        element.attr("w:after").unwrap().to_string()
    };
    assert_eq!([spacing_after(0), spacing_after(1), spacing_after(2)], ["0", "0", "0"]);
    assert_eq!(spacing_after(3), "220", "son paragraf şablondaki aralığı korur");
    assert!(paragraphs[first..first + 4].iter().all(|p| p.descendants_local("br").is_empty()));
}

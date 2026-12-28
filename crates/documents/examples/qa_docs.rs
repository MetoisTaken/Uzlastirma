//! QA sample generator for the DOCX templates and the PDF converter.
//!
//! Usage (from the workspace root):
//!   cargo run -p uzlastirma-documents --example qa_docs -- [docx_dir] [--convert <pdf_dir>]
//!
//! Defaults to `<repo>/target/qa/docx`. With `--convert <pdf_dir>` every
//! generated DOCX is also passed through the embedded engine. The
//! `--rapor-varyantlari` option adds reports with 1, 2, 4, 8 and 14 parties.
//!
//! All personal data below is synthetic and only meant for layout QA.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use chrono::NaiveDate;
use uuid::Uuid;
use uzlastirma_documents::{DocxTemplateService, DocumentResult, PdfConverter};
use uzlastirma_domain::*;

fn templates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}

fn template(name: &str) -> PathBuf {
    templates_dir().join(name)
}

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("valid date")
}

fn sample_case() -> CaseFile {
    CaseFile {
        agency_name: "Küçükçekmece".into(),
        conciliation_no: "2026/001".into(),
        process_type: ProcessType::Investigation,
        investigation_no: "2026/100".into(),
        prosecution_no: "2026/55".into(),
        offense_summary: "Tehdit ve hakaret".into(),
        assignment_date: Some(date(2026, 11, 1)),
        documents_received_date: Some(date(2026, 11, 5)),
        process_start_date: Some(date(2026, 11, 11)),
        extension1_enabled: true,
        extension1_date: Some(date(2026, 11, 20)),
        extension1_days: 10,
        extension1_reason: "Ortak görüşme tarihi belirlenememesi".into(),
        extension2_enabled: false,
        extension2_date: None,
        extension2_days: 0,
        extension2_reason: String::new(),
        expenses: "Ulaşım ve kırtasiye giderleri taraflarca karşılanmıştır.".into(),
        turkey_service_address: "Küçükçekmece Adalet Sarayı, Halkalı Cad. No: 1, Küçükçekmece/İstanbul".into(),
        result: "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into(),
        report_date: Some(date(2026, 12, 15)),
        report_place: "Küçükçekmece".into(),
        ..Default::default()
    }
}

fn sample_mediator() -> MediatorProfile {
    MediatorProfile {
        full_name: "Ayşe Uzlaştırmacı".into(),
        tc_kimlik_no: "12345678901".into(),
        registry_no: "12345".into(),
        phone: "05321234567".into(),
        email: "ayse.uzlastirmaci@example.com".into(),
        bank_name: "Örnek Bank".into(),
        iban: "TR000000000000000000000000".into(),
        address: "Atatürk Mahallesi, Uzlaştırma Caddesi No: 1, Küçükçekmece/İstanbul".into(),
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn make_party(
    case_id: Uuid,
    role: PartyRoleCode,
    first_name: &str,
    last_name: &str,
    tc_kimlik_no: &str,
    father_name: &str,
    mother_name: &str,
    birth_place: &str,
    birth_date: NaiveDate,
    phone: &str,
    address: &str,
) -> Party {
    Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: first_name.into(),
        last_name: last_name.into(),
        tc_kimlik_no: tc_kimlik_no.into(),
        father_name: father_name.into(),
        mother_name: mother_name.into(),
        birth_place: birth_place.into(),
        birth_date: Some(birth_date),
        phone: phone.into(),
        turkey_address: address.into(),
        role_code: role,
        role_display_name: role.label().into(),
        offer_required: true,
        is_legal_representative: PartyRoles::is_legal_representative(role),
        ..Default::default()
    }
}

fn deniz(case: &CaseFile) -> Party {
    make_party(
        case.id,
        PartyRoleCode::Musteki,
        "Deniz",
        "Yılmaz",
        "12345678901",
        "Mehmet",
        "Fatma",
        "İstanbul",
        date(1990, 1, 2),
        "05321234567",
        "Atatürk Mahallesi, Cumhuriyet Caddesi No: 12 Daire: 3, Küçükçekmece/İstanbul",
    )
}

fn ece(case: &CaseFile) -> Party {
    make_party(
        case.id,
        PartyRoleCode::Supheli,
        "Ece",
        "Kaya",
        "12345678902",
        "Ali",
        "Zeynep",
        "Ankara",
        date(1988, 5, 17),
        "05331234568",
        "Yeni Mahalle, İstiklal Sokak No: 7 Daire: 2, Bakırköy/İstanbul",
    )
}

fn can(case: &CaseFile) -> Party {
    make_party(
        case.id,
        PartyRoleCode::Magdur,
        "Can",
        "Demir",
        "12345678903",
        "Hasan",
        "Emine",
        "İzmir",
        date(1995, 9, 23),
        "05341234569",
        "Barbaros Mahallesi, Vatan Caddesi No: 45, Bahçelievler/İstanbul",
    )
}

/// Child (Adli Süreçteki Çocuk) linked two-way with the guardian below.
fn child(case: &CaseFile, guardian_id: Uuid) -> Party {
    let mut party = make_party(
        case.id,
        PartyRoleCode::AdliSurectekiCocuk,
        "Mert",
        "Ali",
        "12345678904",
        "Veli",
        "Ayşe",
        "İstanbul",
        date(2012, 3, 15),
        "05351234570",
        "Atatürk Mahallesi, Cumhuriyet Caddesi No: 12 Daire: 3, Küçükçekmece/İstanbul",
    );
    party.offer_required = false;
    party.legal_representative_id = Some(guardian_id);
    party
}

fn guardian(case: &CaseFile, child_id: Uuid) -> Party {
    let mut party = make_party(
        case.id,
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        "Veli",
        "Ali",
        "12345678905",
        "Hasan",
        "Hatice",
        "Konya",
        date(1984, 7, 8),
        "05351234570",
        "Atatürk Mahallesi, Cumhuriyet Caddesi No: 12 Daire: 3, Küçükçekmece/İstanbul",
    );
    party.represented_party_id = Some(child_id);
    party
}

fn attorney(case: &CaseFile, client_id: Uuid) -> Party {
    let mut party = make_party(
        case.id,
        PartyRoleCode::Vekil,
        "Kerem",
        "Yıldız",
        "12345678906",
        "Osman",
        "Nermin",
        "Bursa",
        date(1985, 11, 30),
        "05361234571",
        "Kadıköy Adliyesi, Avukatlar Girişi No: 5, Kadıköy/İstanbul",
    );
    party.bar_association = "İstanbul".into();
    party.bar_registration_no = "12345".into();
    party.attorney_client_id = Some(client_id);
    party
}

fn sample_report(case: &CaseFile, narrative: &str) -> Report {
    Report {
        case_id: case.id,
        report_type: ReportType::WithoutPerformance,
        narrative: narrative.into(),
        result: case.result.clone(),
        report_date: case.report_date,
        report_place: case.report_place.clone(),
        ..Default::default()
    }
}

fn run(
    outcomes: &mut Vec<(PathBuf, DocumentResult)>,
    name: &str,
    docx_dir: &Path,
    generate: impl FnOnce(&Path) -> DocumentResult,
) {
    let path = docx_dir.join(name);
    let started = Instant::now();
    let result = generate(&path);
    let elapsed_ms = started.elapsed().as_millis();
    match &result {
        ok if ok.succeeded => {
            let bytes = fs::metadata(&ok.output_path).map(|m| m.len()).unwrap_or(0);
            println!("DOCX OK   {name} ({bytes} bytes, {elapsed_ms} ms)");
        }
        failed => {
            eprintln!(
                "DOCX FAIL {name}: errors={:?} unresolved={:?}",
                failed.errors, failed.unresolved_tokens
            );
        }
    }
    outcomes.push((path, result));
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut docx_dir: Option<PathBuf> = None;
    let mut convert_dir: Option<PathBuf> = None;
    let mut report_variants = false;
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--rapor-varyantlari" => report_variants = true,
            "--convert" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!("--convert requires a directory argument");
                    return ExitCode::from(2);
                };
                convert_dir = Some(PathBuf::from(value));
            }
            other => {
                if docx_dir.is_some() {
                    eprintln!("unexpected argument: {other}");
                    return ExitCode::from(2);
                }
                docx_dir = Some(PathBuf::from(other));
            }
        }
        index += 1;
    }
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let docx_dir = docx_dir.unwrap_or_else(|| repo_root.join("target/qa/docx"));
    if let Err(error) = fs::create_dir_all(&docx_dir) {
        eprintln!("cannot create {}: {error}", docx_dir.display());
        return ExitCode::from(2);
    }
    let docx_dir = std::path::absolute(&docx_dir).unwrap_or(docx_dir);

    let case = sample_case();
    let mediator = sample_mediator();
    let mut outcomes: Vec<(PathBuf, DocumentResult)> = Vec::new();

    // 01 — standard offer (recipient: Müşteki Deniz Yılmaz).
    let deniz_party = deniz(&case);
    run(&mut outcomes, "01-teklif-standart.docx", &docx_dir, |out| {
        DocxTemplateService::generate_offer(
            &case,
            &deniz_party,
            &mediator,
            &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
            out,
            None,
            None,
        )
    });

    // 02 — attorney offer (recipient: Vekil Kerem Yıldız, client: Deniz Yılmaz).
    let vekil = attorney(&case, deniz_party.id);
    run(&mut outcomes, "02-teklif-vekil.docx", &docx_dir, |out| {
        DocxTemplateService::generate_offer(
            &case,
            &vekil,
            &mediator,
            &template("Uzlastirma_Teklif_Formu_Sablon.docx"),
            out,
            None,
            Some(&deniz_party),
        )
    });

    // 03 — report with three ordinary parties.
    let ece_party = ece(&case);
    let can_party = can(&case);
    let three_parties = vec![deniz_party.clone(), ece_party.clone(), can_party.clone()];
    let report_three = sample_report(
        &case,
        "Uzlaştırmacı olarak taraflarla ayrı ayrı ön görüşmeler yapılmış, taraflara uzlaştırma sürecinin işleyişi ve olası sonuçları hakkında bilgi verilmiştir. Yapılan görüşmelerde tarafların bir araya gelerek uzlaşma sağlanmasına yönelik irade göstermediği tespit edilmiştir. Bu nedenle süreç sonuçsuz kapanmıştır.",
    );
    run(&mut outcomes, "03-rapor-3-taraf.docx", &docx_dir, |out| {
        DocxTemplateService::generate_report(
            &case,
            &report_three,
            &three_parties,
            &mediator,
            &template("Uzlastirma_Raporu_Sablon.docx"),
            out,
            &[],
        )
    });

    // 04 — report with three party groups plus guardian and attorney:
    //      Müşteki Deniz Yılmaz (+ Vekil Kerem Yıldız), Şüpheli Ece Kaya,
    //      Adli Süreçteki Çocuk Mert Ali (+ Kanuni Temsilci Veli Ali).
    let guardian_id = Uuid::new_v4();
    let child_id = Uuid::new_v4();
    let mut child_party = child(&case, guardian_id);
    child_party.id = child_id;
    let mut guardian_party = guardian(&case, child_id);
    guardian_party.id = guardian_id;
    let attorney_party = attorney(&case, deniz_party.id);
    let represented_parties = vec![
        deniz_party.clone(),
        ece_party.clone(),
        child_party,
        guardian_party,
        attorney_party,
    ];
    let report_represented = sample_report(
        &case,
        "Müşteki Deniz Yılmaz ve vekili Avukat Kerem Yıldız ile, şüpheli Ece Kaya ile ve adli süreçteki çocuk Mert Ali'nin kanuni temsilcisi Veli Ali ile ayrı ayrı görüşmeler yapılmıştır. Taraflara uzlaştırma sürecinin işleyişi ve olası sonuçları hakkında bilgi verilmiş; ancak tarafların uzlaşma konusunda anlaşamadığı görülmüştür.",
    );
    run(
        &mut outcomes,
        "04-rapor-3-taraf-vasi-vekil.docx",
        &docx_dir,
        |out| {
            DocxTemplateService::generate_report(
                &case,
                &report_represented,
                &represented_parties,
                &mediator,
                &template("Uzlastirma_Raporu_Sablon.docx"),
                out,
                &[],
            )
        },
    );

    // 05 — Muhtıra mektubu (single party).
    run(&mut outcomes, "05-muhtira.docx", &docx_dir, |out| {
        DocxTemplateService::generate_supplementary(
            SupplementaryDocumentType::Notice,
            &case,
            std::slice::from_ref(&deniz_party),
            &mediator,
            &SupplementaryDetails::default(),
            &template("Muhtira_Mektup_Sablon.docx"),
            out,
        )
    });

    // 06 — SEGBİS dilekçesi (single party + prison).
    run(&mut outcomes, "06-segbis.docx", &docx_dir, |out| {
        DocxTemplateService::generate_supplementary(
            SupplementaryDocumentType::Segbis,
            &case,
            std::slice::from_ref(&ece_party),
            &mediator,
            &SupplementaryDetails {
                prison: "Silivri L Tipi Kapalı Ceza İnfaz Kurumu".into(),
                authority: String::new(),
            },
            &template("Segbis_Dilekce_Sablon.docx"),
            out,
        )
    });

    // 07 — İstinabe dilekçesi (single party + authority).
    run(&mut outcomes, "07-istinabe.docx", &docx_dir, |out| {
        DocxTemplateService::generate_supplementary(
            SupplementaryDocumentType::Rogatory,
            &case,
            std::slice::from_ref(&ece_party),
            &mediator,
            &SupplementaryDetails {
                prison: String::new(),
                authority: "Bakırköy".into(),
            },
            &template("Istinabe_Dilekcesi_Sablon.docx"),
            out,
        )
    });

    // 08 — Tebligat talebi with two recipients.
    let two_recipients = vec![deniz_party.clone(), ece_party.clone()];
    run(&mut outcomes, "08-tebligat-2-taraf.docx", &docx_dir, |out| {
        DocxTemplateService::generate_supplementary(
            SupplementaryDocumentType::Service,
            &case,
            &two_recipients,
            &mediator,
            &SupplementaryDetails::default(),
            &template("Tebligat_Talebi_Dilekce_Sablon.docx"),
            out,
        )
    });

    // 09 — Tebligat talebi with three recipients.
    run(&mut outcomes, "09-tebligat-3-taraf.docx", &docx_dir, |out| {
        DocxTemplateService::generate_supplementary(
            SupplementaryDocumentType::Service,
            &case,
            &three_parties,
            &mediator,
            &SupplementaryDetails::default(),
            &template("Tebligat_Talebi_Dilekce_Sablon.docx"),
            out,
        )
    });

    // 10/11 — Ek süre talep dilekçesi, first and second.
    for (name, second) in [
        ("10-ek-sure-1.docx", false),
        ("11-ek-sure-2.docx", true),
    ] {
        run(&mut outcomes, name, &docx_dir, |out| {
            DocxTemplateService::generate_extension_petition(
                &case,
                &mediator,
                second,
                20,
                "Ortak görüşme tarihi belirlenemedi",
                &template("Ek_Süre_Talep_Dilekce_Sablon.docx"),
                out,
            )
        });
    }

    if report_variants {
        for count in [1, 2, 4, 8, 14] {
            let parties: Vec<Party> = (0..count).map(|index| {
                let mut party = [&deniz_party, &ece_party, &can_party][index % 3].clone();
                party.id = Uuid::new_v4();
                party.first_name = format!("{} {}", party.first_name, index + 1);
                party
            }).collect();
            run(&mut outcomes, &format!("rapor-{count:02}-taraf.docx"), &docx_dir, |out| {
                DocxTemplateService::generate_report(
                    &case, &report_three, &parties, &mediator,
                    &template("Uzlastirma_Raporu_Sablon.docx"), out, &[],
                )
            });
        }
    }
    let failures = outcomes
        .iter()
        .filter(|(_, result)| !result.succeeded || !Path::new(&result.output_path).is_file())
        .count();
    println!(
        "\n{} samples in {} ({} failed)",
        outcomes.len(),
        docx_dir.display(),
        failures
    );
    if failures > 0 {
        return ExitCode::from(1);
    }

    if let Some(pdf_dir) = convert_dir {
        if let Err(error) = fs::create_dir_all(&pdf_dir) {
            eprintln!("cannot create {}: {error}", pdf_dir.display());
            return ExitCode::from(2);
        }
        let converter = PdfConverter::embedded_only();
        let mut pdf_failures = 0usize;
        let convert_started = Instant::now();
        for (_, result) in &outcomes {
            let docx_path = PathBuf::from(&result.output_path);
            let started = Instant::now();
            let outcome = converter.convert(&docx_path, &pdf_dir);
            let elapsed_ms = started.elapsed().as_millis();
            if outcome.succeeded {
                let produced = outcome.output_path.unwrap_or_default();
                let bytes = fs::metadata(&produced).map(|m| m.len()).unwrap_or(0);
                println!(
                    "PDF  OK   {} -> {} ({bytes} bytes, {elapsed_ms} ms)",
                    docx_path.display(),
                    produced
                );
            } else {
                pdf_failures += 1;
                eprintln!(
                    "PDF  FAIL {} ({} ms): {}",
                    docx_path.display(),
                    elapsed_ms,
                    outcome.errors.join(" | ")
                );
            }
        }
        let convert_ms = convert_started.elapsed().as_millis();
        println!(
            "\nPDF conversions: {} ok, {pdf_failures} failed (total {convert_ms} ms)",
            outcomes.len() - pdf_failures
        );
        if pdf_failures > 0 {
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

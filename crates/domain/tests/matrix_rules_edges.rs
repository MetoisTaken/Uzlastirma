use chrono::NaiveDate;
use uuid::Uuid;

use uzlastirma_domain::*;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn party(case_id: Uuid, role: PartyRoleCode, offer: bool) -> Party {
    Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: "Ad".into(),
        last_name: "Soyad".into(),
        role_code: role,
        role_display_name: role.label().to_string(),
        is_legal_representative: PartyRoles::is_legal_representative(role),
        offer_required: offer,
        ..Default::default()
    }
}

fn sample_case() -> CaseFile {
    CaseFile {
        agency_name: "Küçükçekmece".into(),
        conciliation_no: "2026/001".into(),
        investigation_no: "2026/100".into(),
        offense_summary: "Hırsızlık".into(),
        process_start_date: Some(d(2026, 11, 1)),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Deadline / extension edges
// ---------------------------------------------------------------------------

#[test]
fn deadline_arithmetic_crosses_month_year_and_leap_day() {
    assert_eq!(
        DeadlineCalculator::calculate_base_deadline(d(2026, 1, 31)),
        d(2026, 3, 2)
    );
    assert_eq!(
        DeadlineCalculator::calculate_base_deadline(d(2026, 12, 15)),
        d(2027, 1, 14)
    );
    // 2024 is a leap year: 1 Feb + 30 days lands after 29 Feb.
    assert_eq!(
        DeadlineCalculator::calculate_base_deadline(d(2024, 2, 1)),
        d(2024, 3, 2)
    );
    let mut file = sample_case();
    file.process_start_date = Some(d(2026, 12, 15));
    file.extension1_enabled = true;
    file.extension1_days = 1;
    file.extension2_enabled = true;
    file.extension2_days = 20;
    assert_eq!(
        DeadlineCalculator::calculate_deadline(&file).unwrap(),
        d(2027, 2, 4)
    );
}

#[test]
fn deadline_requires_start_and_valid_extension_bounds() {
    let mut file = sample_case();
    file.process_start_date = None;
    assert_eq!(
        DeadlineCalculator::calculate_deadline(&file).unwrap_err(),
        "Sürecin başlangıcını girin."
    );
    // Open case surfaces the invalid extension error.
    let mut open = sample_case();
    open.extension1_enabled = true;
    open.extension1_days = 0;
    assert!(DeadlineCalculator::calculate_deadline(&open).is_err());
    open.extension1_days = 21;
    assert!(DeadlineCalculator::calculate_deadline(&open).is_err());
    open.extension1_days = 1;
    assert_eq!(DeadlineCalculator::calculate_deadline(&open).unwrap(), d(2026, 12, 2));
    assert!(DeadlineCalculator::validate_extension_days(-5).is_err());
    assert!(DeadlineCalculator::validate_extension_days(1).is_ok());
}

#[test]
fn extension_petition_edge_validations_and_reference_dates() {
    assert!(ExtensionPetition::is_document_kind("EkSureTalep1"));
    assert!(ExtensionPetition::is_document_kind("EkSureTalep2"));
    assert!(!ExtensionPetition::is_document_kind("EkSureTalep3"));
    assert!(!ExtensionPetition::is_document_kind("Teklif"));

    let start = d(2026, 11, 25);
    assert_eq!(
        ExtensionPetition::reference_date(start, false, 0).unwrap(),
        d(2026, 12, 25)
    );
    assert_eq!(
        ExtensionPetition::reference_date(start, true, 1).unwrap(),
        d(2026, 12, 26)
    );
    assert_eq!(
        ExtensionPetition::reference_date(start, true, 20).unwrap(),
        d(2027, 1, 14)
    );
    assert!(ExtensionPetition::reference_date(start, true, 0).is_err());
    assert!(ExtensionPetition::reference_date(start, true, 21).is_err());

    let mut file = sample_case();
    assert_eq!(
        ExtensionPetition::validate(&file, false, 5, "gerekçe").unwrap(),
        d(2026, 12, 1)
    );
    assert_eq!(
        ExtensionPetition::validate(&file, false, 1, "g").unwrap(),
        d(2026, 12, 1)
    );
    assert_eq!(
        ExtensionPetition::validate(&file, false, 20, "g").unwrap(),
        d(2026, 12, 1)
    );
    assert!(ExtensionPetition::validate(&file, false, 0, "g").is_err());
    assert!(ExtensionPetition::validate(&file, false, 21, "g").is_err());
    assert!(ExtensionPetition::validate(&file, false, 5, "   ").is_err());
    assert_eq!(
        ExtensionPetition::validate(&file, true, 5, "g").unwrap_err(),
        ExtensionPetition::FIRST_REQUIRED
    );

    // First must be enabled and within range (approval date may be absent when synced from UYAP).
    file.extension1_enabled = true;
    file.extension1_days = 0;
    assert!(!ExtensionPetition::has_recorded_first(Some(&file)));
    file.extension1_days = 21;
    assert!(!ExtensionPetition::has_recorded_first(Some(&file)));
    file.extension1_days = 20;
    assert!(ExtensionPetition::has_recorded_first(Some(&file)));
    file.extension1_date = Some(d(2026, 12, 1));
    assert!(ExtensionPetition::has_recorded_first(Some(&file)));
    assert!(!ExtensionPetition::has_recorded_first(None));

    file.process_start_date = None;
    assert_eq!(
        ExtensionPetition::validate(&file, true, 5, "g").unwrap_err(),
        "Önce sürecin başlangıcını girin."
    );
}

// ---------------------------------------------------------------------------
// Enum mappings and labels
// ---------------------------------------------------------------------------

#[test]
fn enum_integer_mappings_and_status_transitions() {
    assert_eq!(ProcessType::from_i32(0), ProcessType::Investigation);
    assert_eq!(ProcessType::from_i32(1), ProcessType::Prosecution);
    assert_eq!(ProcessType::from_i32(2), ProcessType::Investigation);
    assert_eq!(ProcessType::from_i32(-1), ProcessType::Investigation);

    assert_eq!(CaseStatus::from_i32(0), CaseStatus::Open);
    assert_eq!(CaseStatus::from_i32(1), CaseStatus::Closed);
    assert_eq!(CaseStatus::from_i32(2), CaseStatus::Archived);
    assert_eq!(CaseStatus::from_i32(3), CaseStatus::TrashedOpen);
    assert_eq!(CaseStatus::from_i32(4), CaseStatus::TrashedClosed);
    assert_eq!(CaseStatus::from_i32(5), CaseStatus::TrashedArchived);
    assert_eq!(CaseStatus::from_i32(99), CaseStatus::Open);
    assert_eq!(CaseStatus::from_i32(-1), CaseStatus::Open);

    assert!(CaseStatus::TrashedOpen.is_trashed());
    assert!(CaseStatus::TrashedClosed.is_trashed());
    assert!(CaseStatus::TrashedArchived.is_trashed());
    assert!(!CaseStatus::Open.is_trashed());
    assert!(!CaseStatus::Closed.is_trashed());
    assert!(!CaseStatus::Archived.is_trashed());
    assert_eq!(CaseStatus::TrashedOpen.from_trash(), CaseStatus::Open);
    assert_eq!(CaseStatus::TrashedClosed.from_trash(), CaseStatus::Closed);
    assert_eq!(CaseStatus::TrashedArchived.from_trash(), CaseStatus::Archived);
    assert_eq!(CaseStatus::Open.from_trash(), CaseStatus::Open);
    assert_eq!(CaseStatus::Closed.from_trash(), CaseStatus::Closed);
    assert_eq!(CaseStatus::Archived.from_trash(), CaseStatus::Archived);

    assert_eq!(OfferStatus::from_i32(0), OfferStatus::Draft);
    assert_eq!(OfferStatus::from_i32(1), OfferStatus::Accepted);
    assert_eq!(OfferStatus::from_i32(2), OfferStatus::Rejected);
    assert_eq!(OfferStatus::from_i32(3), OfferStatus::NoResponse);
    assert_eq!(OfferStatus::from_i32(4), OfferStatus::Unreachable);
    assert_eq!(OfferStatus::from_i32(5), OfferStatus::Draft);

    assert_eq!(ReportType::from_i32(1), ReportType::WithPerformance);
    assert_eq!(ReportType::from_i32(2), ReportType::NoAgreement);
    assert_eq!(ReportType::from_i32(3), ReportType::OfferStageEnded);
    assert_eq!(ReportType::from_i32(42), ReportType::WithoutPerformance);

    // Beş kullanıcı sonucu dört eski türe içerik üzerinden eşlenir; özel metin tür uydurmaz.
    assert_eq!(
        ReportType::from_result_text("UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.", true),
        Some(ReportType::WithoutPerformance)
    );
    assert_eq!(
        ReportType::from_result_text("UZLAŞMA EDİMLİ SAĞLANMIŞTIR.", false),
        Some(ReportType::WithPerformance)
    );
    assert_eq!(
        ReportType::from_result_text("UZLAŞMA TEKLİF AŞAMASINDA SONLANDIRILMIŞTIR.", false),
        Some(ReportType::OfferStageEnded)
    );
    assert_eq!(
        ReportType::from_result_text("UZLAŞMA SAĞLANAMAMIŞTIR.", false),
        Some(ReportType::NoAgreement)
    );
    assert_eq!(
        ReportType::from_result_text("KISMİ UZLAŞMA SAĞLANMIŞTIR.", false),
        Some(ReportType::WithoutPerformance)
    );
    assert_eq!(
        ReportType::from_result_text("KISMİ UZLAŞMA SAĞLANMIŞTIR.", true),
        Some(ReportType::WithPerformance)
    );
    assert_eq!(ReportType::from_result_text("Eski özel sonuç", true), None);
}

#[test]
fn all_22_roles_round_trip_with_unique_labels() {
    assert_eq!(PartyRoleCode::ALL.len(), 22);
    assert_eq!(PartyRoles::LABELS.len(), 22);
    let mut labels = std::collections::HashSet::new();
    for (index, role) in PartyRoleCode::ALL.iter().enumerate() {
        assert_eq!(*role as usize, index);
        assert_eq!(PartyRoleCode::from_i32(index as i32), *role);
        assert_eq!(role.label(), PartyRoles::LABELS[index]);
        assert!(!role.label().trim().is_empty());
        assert!(labels.insert(role.label()), "duplicate label {}", role.label());
    }
    assert_eq!(PartyRoleCode::from_i32(22), PartyRoleCode::Sanik);
    assert_eq!(PartyRoleCode::from_i32(-7), PartyRoleCode::Sanik);

    let representatives: Vec<PartyRoleCode> = PartyRoleCode::ALL
        .iter()
        .copied()
        .filter(|role| PartyRoles::is_legal_representative(*role))
        .collect();
    assert_eq!(
        representatives,
        vec![
            PartyRoleCode::SaniginKanuniTemsilcisi,
            PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
            PartyRoleCode::SuphelininKanuniTemsilcisi,
            PartyRoleCode::MustekiKanuniTemsilcisi,
            PartyRoleCode::MagdurunKanuniTemsilcisi,
            PartyRoleCode::SuctanZararGoreninKanuniTemsilcisi,
            PartyRoleCode::KatilaninKanuniTemsilcisi,
            PartyRoleCode::BorclununKanuniTemsilcisi,
        ]
    );
    assert!(!PartyRoles::is_legal_representative(PartyRoleCode::Vekil));
    assert!(!PartyRoles::is_legal_representative(PartyRoleCode::AdliSurectekiCocuk));
}

#[test]
fn entity_defaults_and_display_helpers() {
    let file = CaseFile::default();
    assert_eq!(file.status, CaseStatus::Open);
    assert_eq!(file.process_type, ProcessType::Investigation);
    assert_eq!(file.extension1_days, 0);
    assert_eq!(file.extension2_days, 0);
    assert!(file.closed_at.is_none());

    let mut file = sample_case();
    assert_eq!(file.active_process_no(), "2026/100");
    file.process_type = ProcessType::Prosecution;
    assert_eq!(file.active_process_no(), "");
    file.prosecution_no = "2026/55".into();
    assert_eq!(file.active_process_no(), "2026/55");

    let person = Party {
        first_name: "  Ali ".into(),
        last_name: " Veli  ".into(),
        ..Default::default()
    };
    assert_eq!(person.full_name(), "Ali Veli");
    assert_eq!(Party::default().full_name(), "");
    assert!(Party::default().offer_required);
    assert_eq!(Offer::default().status, OfferStatus::Draft);
    assert_eq!(Report::default().report_type, ReportType::WithoutPerformance);
    assert_eq!(PerformanceItem::default().sort_order, 0);

    assert!(report_narrative_preset(1).contains("edimli"));
    assert!(!report_narrative_preset(2).contains("ulaşılamadığından"));
    assert!(report_narrative_preset(2).contains("sağlanamamıştır"));
    assert!(!report_narrative_preset(3).contains("reddetmiştir"));
    assert!(report_narrative_preset(3).contains("teklif aşamasında"));
    assert!(is_report_narrative_preset(report_narrative_preset(2)));
    assert!(is_report_narrative_preset(report_narrative_preset(3)));
    assert!(!is_report_narrative_preset("Kullanıcının özel metni"));
    assert!(!report_narrative_preset(99).is_empty());
    let empty = PerformanceItem::default();
    assert!(!has_performance_items(&[empty.clone()]));
    assert!(performance_item_display_line(1, &empty).is_none());
    let filled = PerformanceItem { description: "Örnek".into(), ..Default::default() };
    assert!(has_performance_items(&[empty, filled]));
    assert_eq!(ReportType::resolve("UZLAŞMA SAĞLANAMAMIŞTIR.", ReportType::OfferStageEnded, true), ReportType::NoAgreement);
    assert_eq!(ReportType::resolve("Özel sonuç", ReportType::OfferStageEnded, true), ReportType::OfferStageEnded);
    assert_eq!(ReportType::resolve("Özel sonuç", ReportType::NoAgreement, false), ReportType::NoAgreement);
    assert!(!ReportType::OfferStageEnded.includes_performance());
    assert!(ReportType::WithPerformance.includes_performance());
}

// ---------------------------------------------------------------------------
// Validators
// ---------------------------------------------------------------------------

#[test]
fn case_validator_reports_every_missing_field_with_exact_keys() {
    let whitespace = CaseFile {
        agency_name: "   ".into(),
        conciliation_no: "\t".into(),
        offense_summary: " \n".into(),
        investigation_no: "  ".into(),
        ..Default::default()
    };
    let result = CaseValidator::validate(&whitespace);
    let fields: Vec<&str> = result.errors.iter().map(|e| e.field.as_str()).collect();
    assert_eq!(
        fields,
        vec![
            "AgencyName",
            "ConciliationNo",
            "OffenseSummary",
            "ProcessStartDate",
            "InvestigationNo"
        ]
    );
    assert!(!result.is_valid());

    // Prosecution only needs the prosecution number.
    let mut prosecution = CaseFile {
        agency_name: "A".into(),
        conciliation_no: "B".into(),
        offense_summary: "C".into(),
        process_start_date: Some(d(2026, 1, 1)),
        process_type: ProcessType::Prosecution,
        prosecution_no: "   ".into(),
        ..Default::default()
    };
    let result = CaseValidator::validate(&prosecution);
    assert_eq!(result.errors.len(), 1);
    assert_eq!(result.errors[0].field, "ProsecutionNo");
    assert_eq!(result.errors[0].message, "Mahkeme adını ve esasını girin.");
    prosecution.prosecution_no = "2026/9".into();
    assert!(CaseValidator::validate(&prosecution).is_valid());
    assert!(ValidationResult::success().is_valid());
}

// ---------------------------------------------------------------------------
// Form input rules
// ---------------------------------------------------------------------------

#[test]
fn identity_and_phone_rules_cover_boundaries_and_formatting() {
    assert!(FormInputRules::identity_error("", false).is_none());
    assert!(FormInputRules::identity_error("   ", false).is_none());
    assert!(FormInputRules::identity_error("", true).is_some());
    assert!(FormInputRules::identity_error("   ", true).is_some());
    assert!(FormInputRules::identity_error("1234567890", true).is_some());
    assert!(FormInputRules::identity_error("123456789012", true).is_some());
    assert!(FormInputRules::identity_error("1234567890a", true).is_some());
    assert!(FormInputRules::identity_error("１２３４５６７８９０１", true).is_some());
    assert!(FormInputRules::identity_error("00000000000", true).is_none());
    // Identity validation does not trim: wrapping spaces make the value 13 chars.
    assert!(FormInputRules::identity_error(" 00000000000 ", true).is_some());
    assert_eq!(
        FormInputRules::identity_error("12", true).unwrap(),
        "11 rakam girin."
    );

    assert!(FormInputRules::phone_error("", false).is_none());
    assert!(FormInputRules::phone_error("   ", false).is_none());
    assert_eq!(
        FormInputRules::phone_error("", true).unwrap(),
        "Telefonu girin."
    );
    for valid in [
        "05321234567",
        "0532 123 45 67",
        "0532-123-45-67",
        "(0532) 123 45 67",
        "0532\t123\u{a0}45 67",
        "+90 532 123 45 67",
        "+905321234567",
        "0090 532 123 45 67",
        "00905321234567",
        "0212 123 45 67",
    ] {
        assert!(
            FormInputRules::phone_error(valid, true).is_none(),
            "expected valid: {valid:?}"
        );
    }
    for invalid in [
        "12345",
        "53212345678",
        "053212345678",
        "0532123456",
        "+9053212345678",
        "+90532123456",
        "0090532123456",
        "0090532123456",
        "0532+1234567",
        "0532/1234567",
        "abc",
    ] {
        assert!(
            FormInputRules::phone_error(invalid, true).is_some(),
            "expected invalid: {invalid:?}"
        );
    }
    // The short phone message is shared for formatting and incomplete-number errors.
    let bad_char = FormInputRules::phone_error("abc", false).unwrap();
    assert_eq!(bad_char, "Telefon 0 (5XX) XXX XX XX olmalı.");
    let bad_length = FormInputRules::phone_error("12345", false).unwrap();
    assert_eq!(bad_length, "Telefon 0 (5XX) XXX XX XX olmalı.");
}

#[test]
fn date_and_time_parsing_and_error_boundaries() {
    assert!(FormInputRules::try_date("").is_none());
    assert!(FormInputRules::try_date("   ").is_none());
    assert_eq!(FormInputRules::try_date(" 1.2.2026 "), Some(d(2026, 2, 1)));
    assert_eq!(FormInputRules::try_date("01.02.2026"), Some(d(2026, 2, 1)));
    assert_eq!(FormInputRules::try_date("2026-02-01"), Some(d(2026, 2, 1)));
    assert_eq!(FormInputRules::try_date("29.02.2024"), Some(d(2024, 2, 29)));
    for invalid in [
        "29.02.2026",
        "31.04.2026",
        "00.01.2026",
        "01.13.2026",
        "01.01.26",
        "01..2026",
        "1.2.20261",
        "01.02.2026.",
        "a1.02.2026",
        "01.02.2026x",
        "2026/02/01",
    ] {
        assert!(FormInputRules::try_date(invalid).is_none(), "expected none: {invalid:?}");
    }

    assert!(FormInputRules::date_error("", false, false).is_none());
    assert!(FormInputRules::date_error("   ", false, true).is_none());
    assert!(FormInputRules::date_error("", true, false).is_some());
    assert!(FormInputRules::date_error("31.02.2026", false, false).is_some());
    assert!(FormInputRules::date_error("01.01.2000", true, true).is_none());
    assert!(FormInputRules::date_error("01.01.2999", true, false).is_none());
    assert_eq!(
        FormInputRules::date_error("01.01.2999", true, true).unwrap(),
        "Doğum tarihi gelecekte olamaz."
    );

    assert_eq!(
        FormInputRules::try_time("14:30"),
        chrono::NaiveTime::from_hms_opt(14, 30, 0)
    );
    assert_eq!(
        FormInputRules::try_time(" 14:30:45 "),
        chrono::NaiveTime::from_hms_opt(14, 30, 45)
    );
    assert_eq!(
        FormInputRules::try_time("00:00"),
        chrono::NaiveTime::from_hms_opt(0, 0, 0)
    );
    assert_eq!(
        FormInputRules::try_time("23:59:59"),
        chrono::NaiveTime::from_hms_opt(23, 59, 59)
    );
    for invalid in ["", "24:00", "12:60", "12:60:00", "1230", "12", "ab:cd"] {
        assert!(FormInputRules::try_time(invalid).is_none(), "expected none: {invalid:?}");
    }
    assert!(FormInputRules::time_error("", false).is_none());
    assert!(FormInputRules::time_error("", true).is_some());
    assert!(FormInputRules::time_error("14:30", true).is_none());
    assert!(FormInputRules::time_error("7:5", true).is_none());
    assert!(FormInputRules::time_error("25:00", true).is_some());
}

#[test]
fn partial_edit_allowed_characters_and_lengths() {
    assert!(FormInputRules::allows_edit(FormInputKind::None, "anything €"));
    for ok in ["", "1", "12345678901"] {
        assert!(FormInputRules::allows_edit(FormInputKind::Identity, ok));
    }
    for bad in ["123456789012", "12a45678901", "123 4567890", "١٢٣٤٥٦٧٨٩٠١"] {
        assert!(!FormInputRules::allows_edit(FormInputKind::Identity, bad), "{bad:?}");
    }
    for ok in [
        "",
        "0532",
        "0 (532) 123-45-67",
        "+90 (532) 123 45 67",
        "0090 532 123 45 67",
        "+",
    ] {
        assert!(FormInputRules::allows_edit(FormInputKind::Phone, ok), "{ok:?}");
    }
    for bad in [
        "123456789012345",
        "+90+532",
        "90+532",
        "0532a",
        "0532/123",
        "k",
    ] {
        assert!(!FormInputRules::allows_edit(FormInputKind::Phone, bad), "{bad:?}");
    }
    assert!(FormInputRules::allows_edit(FormInputKind::Phone, "+90 532 123 45 67"));
    assert!(!FormInputRules::allows_edit(
        FormInputKind::Phone,
        "0532 123 45 67 89 01"
    )); // 15 digits
    for ok in ["", "1.2.2026", "16.11.2026", "2026-11-16"] {
        assert!(FormInputRules::allows_edit(FormInputKind::Date, ok), "{ok:?}");
    }
    for bad in ["16.11.2026 ", "16/11/2026", "12345678901", "abc"] {
        assert!(!FormInputRules::allows_edit(FormInputKind::Date, bad), "{bad:?}");
    }
    for ok in ["", "1", "14:3", "23:59", "14:0"] {
        assert!(FormInputRules::allows_edit(FormInputKind::Time, ok), "{ok:?}");
    }
    for bad in ["14:30:1", "14::", "1:2:3", "14.30", "14:30 "] {
        assert!(!FormInputRules::allows_edit(FormInputKind::Time, bad), "{bad:?}");
    }
    assert!(FormInputRules::allows_edit(FormInputKind::Digits, "1234567890"));
    assert!(!FormInputRules::allows_edit(FormInputKind::Digits, "12345678901"));
    assert!(!FormInputRules::allows_edit(FormInputKind::Digits, "12a"));
}

#[test]
fn extension_days_parsing_formatting_and_date_format_helpers() {
    for ok in ["1", "20", "10", "01"] {
        assert!(FormInputRules::extension_days_error(ok).is_none(), "{ok:?}");
        assert!(FormInputRules::parse_extension_days(ok).is_some(), "{ok:?}");
    }
    for bad in ["", "0", "21", "-1", "1.5", "abc", " 5 ", "20 "] {
        assert!(FormInputRules::extension_days_error(bad).is_some(), "{bad:?}");
    }
    assert_eq!(FormInputRules::parse_extension_days(" 5 "), Some(5));
    assert_eq!(FormInputRules::parse_extension_days("01"), Some(1));
    assert_eq!(FormInputRules::parse_extension_days(""), None);
    assert_eq!(FormInputRules::parse_extension_days("0"), None);
    assert_eq!(FormInputRules::parse_extension_days("21"), None);
    assert_eq!(FormInputRules::parse_extension_days("-2"), None);
    assert_eq!(FormInputRules::parse_extension_days("abc"), None);

    assert_eq!(format_date(None), "");
    assert_eq!(format_date(Some(d(2026, 1, 5))), "05.01.2026");
    assert_eq!(format_date(Some(d(2024, 2, 29))), "29.02.2024");
    assert_eq!(format_iso_date(None), None);
    assert_eq!(format_iso_date(Some(d(2026, 1, 5))), Some("2026-01-05".to_string()));
}

// ---------------------------------------------------------------------------
// Legal representation / attorney representation
// ---------------------------------------------------------------------------

fn linked_pair(case_id: Uuid, person_role: PartyRoleCode, rep_role: PartyRoleCode) -> (Party, Party) {
    let mut person = party(case_id, person_role, true);
    let mut representative = party(case_id, rep_role, true);
    person.legal_representative_id = Some(representative.id);
    representative.represented_party_id = Some(person.id);
    (person, representative)
}

#[test]
fn legal_representation_resolves_two_way_and_one_way_links() {
    let case_id = Uuid::new_v4();
    let (person, representative) = linked_pair(
        case_id,
        PartyRoleCode::Magdur,
        PartyRoleCode::MagdurunKanuniTemsilcisi,
    );
    assert!(representative.is_legal_representative);
    let pairs = LegalRepresentation::resolve(case_id, &[person.clone(), representative.clone()]);
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].represented_party.id, person.id);
    assert_eq!(pairs[0].representative.id, representative.id);

    // One-way via represented_party_id only.
    let mut one_way_rep = representative.clone();
    one_way_rep.represented_party_id = Some(person.id);
    let mut person_no_link = person.clone();
    person_no_link.legal_representative_id = None;
    let pairs = LegalRepresentation::resolve(case_id, &[person_no_link, one_way_rep]);
    assert_eq!(pairs.len(), 1);

    // One-way via legal_representative_id only (the representative still must carry a rep role).
    let mut one_way_person = person.clone();
    one_way_person.legal_representative_id = Some(representative.id);
    let mut rep_no_link = representative.clone();
    rep_no_link.represented_party_id = None;
    let pairs = LegalRepresentation::resolve(case_id, &[one_way_person, rep_no_link]);
    assert_eq!(pairs.len(), 1);

    // Role alone is not a link.
    let mut role_only_rep = party(case_id, PartyRoleCode::MagdurunKanuniTemsilcisi, true);
    role_only_rep.represented_party_id = None;
    let plain = party(case_id, PartyRoleCode::Magdur, true);
    assert!(LegalRepresentation::resolve(case_id, &[plain.clone(), role_only_rep.clone()]).is_empty());
    assert!(LegalRepresentation::resolve(case_id, &[plain, role_only_rep]).is_empty());
}

#[test]
fn legal_representation_rejects_ambiguous_conflicting_and_cross_case_links() {
    let case_id = Uuid::new_v4();
    let other_case = Uuid::new_v4();
    let person = party(case_id, PartyRoleCode::Magdur, true);
    let rep_a = party(case_id, PartyRoleCode::MagdurunKanuniTemsilcisi, true);
    let rep_b = party(case_id, PartyRoleCode::SuphelininKanuniTemsilcisi, true);

    // Two representatives for one person: ambiguous when the person pins neither.
    let mut person_two = person.clone();
    person_two.legal_representative_id = None;
    let mut rep_b_two = rep_b.clone();
    rep_b_two.represented_party_id = Some(person.id);
    let mut rep_a_two = rep_a.clone();
    rep_a_two.represented_party_id = Some(person.id);
    assert!(LegalRepresentation::resolve(
        case_id,
        &[person_two, rep_a_two, rep_b_two]
    )
    .is_empty());

    // One representative for two people: ambiguous.
    let mut first = party(case_id, PartyRoleCode::Magdur, true);
    let mut second = party(case_id, PartyRoleCode::Musteki, true);
    let mut shared_rep = party(case_id, PartyRoleCode::MagdurunKanuniTemsilcisi, true);
    first.legal_representative_id = Some(shared_rep.id);
    second.legal_representative_id = Some(shared_rep.id);
    shared_rep.represented_party_id = None;
    assert!(LegalRepresentation::resolve(case_id, &[first, second, shared_rep]).is_empty());

    // Conflicting links on two-way records are ignored.
    let (mut person_conflict, rep_conflict) = linked_pair(
        case_id,
        PartyRoleCode::Magdur,
        PartyRoleCode::MagdurunKanuniTemsilcisi,
    );
    person_conflict.legal_representative_id = Some(Uuid::new_v4());
    assert!(LegalRepresentation::resolve(case_id, &[person_conflict, rep_conflict.clone()]).is_empty());

    let (mut person_conflict2, rep_conflict2) = linked_pair(
        case_id,
        PartyRoleCode::Magdur,
        PartyRoleCode::MagdurunKanuniTemsilcisi,
    );
    let mut bad_rep = rep_conflict2.clone();
    bad_rep.represented_party_id = Some(Uuid::new_v4());
    let _ = &mut person_conflict2;
    assert!(LegalRepresentation::resolve(case_id, &[person_conflict2, bad_rep]).is_empty());

    // Cross-case records are never paired.
    let (person_cross, rep_cross) = linked_pair(
        other_case,
        PartyRoleCode::Magdur,
        PartyRoleCode::MagdurunKanuniTemsilcisi,
    );
    assert!(LegalRepresentation::resolve(case_id, &[person_cross, rep_cross]).is_empty());

    // Vekil and self links are not legal-representation pairs.
    let (person_velik, mut vekil_rep) = linked_pair(
        case_id,
        PartyRoleCode::Magdur,
        PartyRoleCode::Vekil,
    );
    vekil_rep.is_legal_representative = true;
    assert!(LegalRepresentation::resolve(case_id, &[person_velik.clone(), vekil_rep.clone()]).is_empty());

    let mut self_person = party(case_id, PartyRoleCode::Magdur, true);
    let mut self_rep = party(case_id, PartyRoleCode::MagdurunKanuniTemsilcisi, true);
    self_person.id = self_rep.id;
    self_person.legal_representative_id = Some(self_rep.id);
    self_rep.represented_party_id = Some(self_person.id);
    assert!(LegalRepresentation::resolve(case_id, &[self_person, self_rep]).is_empty());

    // A person who is themselves a representative cannot be represented in another pair.
    let (mut person_rep, mut rep_rep) = linked_pair(
        case_id,
        PartyRoleCode::Sanik,
        PartyRoleCode::SaniginKanuniTemsilcisi,
    );
    rep_rep.is_legal_representative = false;
    rep_rep.role_code = PartyRoleCode::Magdur;
    rep_rep.role_display_name = PartyRoleCode::Magdur.label().into();
    assert!(LegalRepresentation::resolve(case_id, &[person_rep.clone(), rep_rep.clone()]).is_empty());
    let _ = &mut person_rep;
}

#[test]
fn legal_representation_requires_role_or_flag_and_orders_by_representative_position() {
    let case_id = Uuid::new_v4();
    // Linked but representative role/flags are absent: rejected.
    let person = party(case_id, PartyRoleCode::Magdur, true);
    let mut plain_rep = party(case_id, PartyRoleCode::Katilan, true);
    plain_rep.is_legal_representative = false;
    plain_rep.represented_party_id = Some(person.id);
    let mut person_link = person.clone();
    person_link.legal_representative_id = Some(plain_rep.id);
    assert!(LegalRepresentation::resolve(case_id, &[person_link, plain_rep]).is_empty());

    // Role-based recognition without the flag still works.
    let person_b = party(case_id, PartyRoleCode::Sanik, true);
    let mut role_rep = party(case_id, PartyRoleCode::SaniginKanuniTemsilcisi, true);
    role_rep.is_legal_representative = false;
    let mut person_b_link = person_b.clone();
    person_b_link.legal_representative_id = Some(role_rep.id);
    let pairs = LegalRepresentation::resolve(case_id, &[person_b_link, role_rep.clone()]);
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].representative.id, role_rep.id);

    // Output follows the input ordering of the representatives.
    let (first_person, first_rep) = linked_pair(
        case_id,
        PartyRoleCode::Magdur,
        PartyRoleCode::MagdurunKanuniTemsilcisi,
    );
    let (second_person, second_rep) = linked_pair(
        case_id,
        PartyRoleCode::Musteki,
        PartyRoleCode::MustekiKanuniTemsilcisi,
    );
    let parties = vec![
        second_rep.clone(),
        first_person.clone(),
        first_rep.clone(),
        second_person.clone(),
    ];
    let pairs = LegalRepresentation::resolve(case_id, &parties);
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs[0].representative.id, second_rep.id);
    assert_eq!(pairs[1].representative.id, first_rep.id);
}

#[test]
fn offer_recipients_skip_represented_parties_and_honor_offer_flag() {
    let case_id = Uuid::new_v4();
    let (mut child, mut guardian) = linked_pair(
        case_id,
        PartyRoleCode::AdliSurectekiCocuk,
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
    );
    child.offer_required = true;
    guardian.offer_required = false;
    let independent_off = party(case_id, PartyRoleCode::Magdur, false);
    let independent_on = party(case_id, PartyRoleCode::Supheli, true);
    let mut attorney = party(case_id, PartyRoleCode::Vekil, true);
    let client = party(case_id, PartyRoleCode::Musteki, true);
    attorney.attorney_client_id = Some(client.id);
    let parties = vec![
        child.clone(),
        guardian.clone(),
        independent_off.clone(),
        independent_on.clone(),
        attorney.clone(),
        client.clone(),
    ];

    // Without flag filtering every non-represented party is a recipient.
    let all = LegalRepresentation::select_offer_recipients(case_id, &parties, false);
    assert_eq!(all.len(), 5);
    assert!(all.iter().all(|t| t.recipient.id != child.id));
    let guardian_target = all.iter().find(|t| t.recipient.id == guardian.id).unwrap();
    assert_eq!(
        guardian_target.represented_party.as_ref().map(|p| p.id),
        Some(child.id)
    );
    // Guardian inherits child's offer_required requirement.
    assert!(guardian_target.recipient.offer_required == false);
    let attorney_target = all.iter().find(|t| t.recipient.id == attorney.id).unwrap();
    assert_eq!(
        attorney_target.attorney_client.as_ref().map(|p| p.id),
        Some(client.id)
    );
    assert!(attorney_target.represented_party.is_none());

    // With flag filtering, the guardian is kept because the represented child requires an offer.
    let filtered = LegalRepresentation::select_offer_recipients(case_id, &parties, true);
    let ids: Vec<Uuid> = filtered.iter().map(|t| t.recipient.id).collect();
    assert!(ids.contains(&guardian.id));
    assert!(!ids.contains(&child.id));
    assert!(!ids.contains(&independent_off.id));
    assert!(ids.contains(&independent_on.id));
    assert!(ids.contains(&attorney.id));
    assert!(ids.contains(&client.id));

    // Neither flag set for guardian or child => filtered out too.
    child.offer_required = false;
    let filtered = LegalRepresentation::select_offer_recipients(case_id, &[child, guardian], true);
    assert!(filtered.is_empty());
}

#[test]
fn attorney_representation_client_resolution_and_error_messages() {
    let case_id = Uuid::new_v4();
    let client = party(case_id, PartyRoleCode::Musteki, true);
    let mut attorney = party(case_id, PartyRoleCode::Vekil, true);
    attorney.attorney_client_id = Some(client.id);
    assert!(AttorneyRepresentation::is_client(&attorney, &client));
    assert_eq!(
        AttorneyRepresentation::resolve(&attorney, &[client.clone(), attorney.clone()])
            .map(|p| p.id),
        Some(client.id)
    );

    // Role and case constraints.
    let mut plain = party(case_id, PartyRoleCode::Musteki, true);
    plain.id = attorney.id;
    let _ = &mut plain;
    assert!(!AttorneyRepresentation::is_client(&plain, &client));
    let mut attorney_self = attorney.clone();
    attorney_self.attorney_client_id = Some(attorney.id);
    assert!(!AttorneyRepresentation::is_client(&attorney_self, &attorney));
    let mut client_velik = client.clone();
    client_velik.role_code = PartyRoleCode::Vekil;
    assert!(!AttorneyRepresentation::is_client(&attorney, &client_velik));
    let mut other_case_client = client.clone();
    other_case_client.case_id = Uuid::new_v4();
    assert!(!AttorneyRepresentation::is_client(&attorney, &other_case_client));
    let mut nil_client = client.clone();
    nil_client.id = Uuid::nil();
    assert!(!AttorneyRepresentation::is_client(&attorney, &nil_client));
    let mut client_same_id = client.clone();
    client_same_id.id = attorney.id;
    assert!(!AttorneyRepresentation::is_client(&attorney, &client_same_id));

    // Duplicate/missing client resolution yields None.
    assert!(AttorneyRepresentation::resolve(&attorney, &[]).is_none());
    assert!(AttorneyRepresentation::resolve(&attorney, &[client.clone(), client.clone(), attorney.clone()]).is_none());
    let mut unbound = attorney.clone();
    unbound.attorney_client_id = None;
    assert!(AttorneyRepresentation::resolve(&unbound, &[client.clone()]).is_none());

    // Missing client error text.
    let mut named = attorney.clone();
    named.first_name = "Ahmet".into();
    named.last_name = "Karaca".into();
    assert_eq!(
        AttorneyRepresentation::offer_error(&named, None).unwrap(),
        "Vekil Ahmet Karaca: dosyadan temsil edilen kişiyi seçin."
    );
    // Wrong client for the attorney.
    let other_client = party(case_id, PartyRoleCode::Sanik, true);
    assert_eq!(
        AttorneyRepresentation::offer_error(&named, Some(&other_client)).unwrap(),
        "Vekil Ahmet Karaca: dosyadan temsil edilen kişiyi seçin."
    );
    // Bar details are required for a valid client.
    named.bar_association = "".into();
    named.bar_registration_no = "1234".into();
    assert_eq!(
        AttorneyRepresentation::offer_error(&named, Some(&client)).unwrap(),
        "Vekil Ahmet Karaca: baro ve sicil numarasını doldurun."
    );
    named.bar_association = "İstanbul".into();
    named.bar_registration_no = "  ".into();
    assert_eq!(
        AttorneyRepresentation::offer_error(&named, Some(&client)).unwrap(),
        "Vekil Ahmet Karaca: baro ve sicil numarasını doldurun."
    );
    named.bar_registration_no = "1234".into();
    assert!(AttorneyRepresentation::offer_error(&named, Some(&client)).is_none());
}

// ---------------------------------------------------------------------------
// Supplementary documents
// ---------------------------------------------------------------------------

#[test]
fn supplementary_catalog_definitions_are_consistent() {
    let catalog = SupplementaryDocuments::catalog();
    assert_eq!(catalog.len(), 4);
    assert_eq!(SupplementaryDocuments::FOLDER, "Ek Belgeler");
    let mut kinds = std::collections::HashSet::new();
    let mut templates = std::collections::HashSet::new();
    let mut stems = std::collections::HashSet::new();
    for definition in catalog {
        assert!(SupplementaryDocuments::is_kind(definition.kind));
        assert!(kinds.insert(definition.kind));
        assert!(templates.insert(definition.template_name));
        assert!(stems.insert(definition.file_stem));
        assert!(!definition.label.is_empty());
        let found = SupplementaryDocuments::definition(definition.doc_type);
        assert_eq!(found.kind, definition.kind);
        assert_eq!(found.label, definition.label);
        assert_eq!(
            definition.needs_party(),
            definition.doc_type != SupplementaryDocumentType::Service
        );
    }
    assert!(!SupplementaryDocuments::is_kind(""));
    assert!(!SupplementaryDocuments::is_kind("Teklif"));
    let p = Party {
        first_name: "  Ali ".into(),
        last_name: " Veli  ".into(),
        ..Default::default()
    };
    assert_eq!(SupplementaryDocuments::full_name(&p), "Ali Veli");
}

#[test]
fn supplementary_validation_covers_required_fields_parties_and_document_types() {
    let case_id = Uuid::new_v4();
    let mut file = sample_case();
    file.id = case_id;
    let first = party(case_id, PartyRoleCode::Musteki, true);
    let second = party(case_id, PartyRoleCode::Supheli, true);

    // Every type needs agency + conciliation number.
    let mut missing_agency = file.clone();
    missing_agency.agency_name = "   ".into();
    for doc_type in [
        SupplementaryDocumentType::Notice,
        SupplementaryDocumentType::Segbis,
        SupplementaryDocumentType::Rogatory,
        SupplementaryDocumentType::Service,
    ] {
        assert_eq!(
            SupplementaryDocuments::validate(doc_type, &missing_agency, &[first.clone()])
                .unwrap_err(),
            "Adli kurum ve uzlaştırma numarasını Dosya bilgileri bölümünde tamamlayın."
        );
        let mut missing_no = file.clone();
        missing_no.conciliation_no = "".into();
        assert!(SupplementaryDocuments::validate(doc_type, &missing_no, &[first.clone()]).is_err());
    }

    // Notice/Segbis/Service need the active process number; Rogatory does not.
    let mut no_process = file.clone();
    no_process.investigation_no = "  ".into();
    for doc_type in [
        SupplementaryDocumentType::Notice,
        SupplementaryDocumentType::Segbis,
        SupplementaryDocumentType::Service,
    ] {
        assert_eq!(
            SupplementaryDocuments::validate(doc_type, &no_process, &[first.clone()])
                .unwrap_err(),
            "Soruşturma numarasını veya mahkeme adı ve esasını Dosya bilgileri bölümünde tamamlayın."
        );
    }
    assert!(SupplementaryDocuments::validate(
        SupplementaryDocumentType::Rogatory,
        &no_process,
        &[first.clone()]
    )
    .is_ok());

    // Prosecution checks prosecution_no instead of investigation_no.
    let mut prosecution = file.clone();
    prosecution.process_type = ProcessType::Prosecution;
    prosecution.investigation_no = "".into();
    prosecution.prosecution_no = "2026/55".into();
    assert!(SupplementaryDocuments::validate(
        SupplementaryDocumentType::Notice,
        &prosecution,
        &[first.clone()]
    )
    .is_ok());
    prosecution.prosecution_no = "".into();
    assert!(SupplementaryDocuments::validate(
        SupplementaryDocumentType::Notice,
        &prosecution,
        &[first.clone()]
    )
    .is_err());

    // Party cardinality: non-service exactly one; service one or more.
    for doc_type in [
        SupplementaryDocumentType::Notice,
        SupplementaryDocumentType::Segbis,
        SupplementaryDocumentType::Rogatory,
    ] {
        assert_eq!(
            SupplementaryDocuments::validate(doc_type, &file, &[]).unwrap_err(),
            "Bu dosyadan bir taraf seçin."
        );
        assert_eq!(
            SupplementaryDocuments::validate(doc_type, &file, &[first.clone(), second.clone()])
                .unwrap_err(),
            "Bu dosyadan bir taraf seçin."
        );
        assert!(SupplementaryDocuments::validate(doc_type, &file, &[first.clone()]).is_ok());
    }
    assert_eq!(
        SupplementaryDocuments::validate(SupplementaryDocumentType::Service, &file, &[]).unwrap_err(),
        "Dosyaya en az bir taraf ekleyin."
    );
    assert!(SupplementaryDocuments::validate(
        SupplementaryDocumentType::Service,
        &file,
        &[first.clone(), second.clone()]
    )
    .is_ok());

    // Ownership / uniqueness / nil checks.
    let foreign = Party {
        case_id: Uuid::new_v4(),
        ..first.clone()
    };
    assert_eq!(
        SupplementaryDocuments::validate(SupplementaryDocumentType::Notice, &file, &[foreign])
            .unwrap_err(),
        "Belgedeki taraflar bu dosyaya ait olmalıdır."
    );
    let mut nil_party = first.clone();
    nil_party.id = Uuid::nil();
    assert_eq!(
        SupplementaryDocuments::validate(SupplementaryDocumentType::Notice, &file, &[nil_party])
            .unwrap_err(),
        "Belgedeki taraflar bu dosyaya ait olmalıdır."
    );
    assert_eq!(
        SupplementaryDocuments::validate(
            SupplementaryDocumentType::Service,
            &file,
            &[first.clone(), first.clone()]
        )
        .unwrap_err(),
        "Belgedeki taraflar bu dosyaya ait olmalıdır."
    );
    // Duplicate detection on a two-party service list.
    let duplicate_second = second.clone();
    assert!(SupplementaryDocuments::validate(
        SupplementaryDocumentType::Service,
        &file,
        &[first, second, duplicate_second]
    )
    .is_err());
}

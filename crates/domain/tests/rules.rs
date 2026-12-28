use chrono::NaiveDate;
use uuid::Uuid;

use uzlastirma_domain::*;

fn case_with_start(start: NaiveDate) -> CaseFile {
    CaseFile {
        process_start_date: Some(start),
        ..Default::default()
    }
}

fn party(case_id: Uuid, role: PartyRoleCode, offer: bool) -> Party {
    Party {
        id: Uuid::new_v4(),
        case_id,
        role_code: role,
        role_display_name: role.label().to_string(),
        offer_required: offer,
        is_legal_representative: PartyRoles::is_legal_representative(role),
        ..Default::default()
    }
}

#[test]
fn base_deadline_is_start_plus_30_days() {
    let start = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
    assert_eq!(
        DeadlineCalculator::calculate_base_deadline(start),
        NaiveDate::from_ymd_opt(2026, 12, 16).unwrap()
    );
}

#[test]
fn extensions_add_to_deadline_and_remaining_days_follow() {
    let start = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
    let mut file = case_with_start(start);
    file.extension1_enabled = true;
    file.extension1_days = 10;
    file.extension1_date = Some(start);
    file.extension2_enabled = true;
    file.extension2_days = 5;
    file.extension2_date = Some(start);
    let deadline = DeadlineCalculator::calculate_deadline(&file).unwrap();
    assert_eq!(deadline, NaiveDate::from_ymd_opt(2026, 12, 16).unwrap());
}

#[test]
fn extension_constraints_match_original() {
    let start = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
    let mut file = case_with_start(start);
    assert!(DeadlineCalculator::validate_extension_days(0).is_err());
    assert!(DeadlineCalculator::validate_extension_days(21).is_err());
    assert!(DeadlineCalculator::validate_extension_days(20).is_ok());

    file.extension2_enabled = true;
    file.extension2_days = 5;
    assert!(DeadlineCalculator::calculate_deadline(&file).is_err());

    assert_eq!(
        ExtensionPetition::validate(&file, true, 5, "gerekçe").unwrap_err(),
        ExtensionPetition::FIRST_REQUIRED
    );
    file.extension1_enabled = true;
    file.extension1_date = Some(start);
    file.extension1_days = 10;
    assert!(ExtensionPetition::has_recorded_first(Some(&file)));
    assert_eq!(
        ExtensionPetition::reference_date(start, true, 10).unwrap(),
        start + chrono::Duration::days(40)
    );
    assert!(ExtensionPetition::validate(&file, true, 5, "gerekçe").is_ok());
    assert!(ExtensionPetition::validate(&file, false, 0, "gerekçe").is_err());
    assert!(ExtensionPetition::validate(&file, false, 5, "  ").is_err());
}

#[test]
fn legal_representative_pair_is_resolved_from_links() {
    let case_id = Uuid::new_v4();
    let child = Party {
        id: Uuid::new_v4(),
        case_id,
        role_code: PartyRoleCode::AdliSurectekiCocuk,
        role_display_name: PartyRoleCode::AdliSurectekiCocuk.label().to_string(),
        offer_required: false,
        ..Default::default()
    };
    let guardian = Party {
        id: Uuid::new_v4(),
        case_id,
        role_code: PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        role_display_name: PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi.label().to_string(),
        is_legal_representative: true,
        represented_party_id: Some(child.id),
        offer_required: true,
        ..Default::default()
    };
    let mut child = child;
    child.legal_representative_id = Some(guardian.id);
    let parties = vec![child.clone(), guardian.clone()];
    let pairs = LegalRepresentation::resolve(case_id, &parties);
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].represented_party.id, child.id);
    assert_eq!(pairs[0].representative.id, guardian.id);

    let recipients = LegalRepresentation::select_offer_recipients(case_id, &parties, true);
    assert_eq!(recipients.len(), 1);
    assert_eq!(recipients[0].recipient.id, guardian.id);
    assert_eq!(recipients[0].represented_party.as_ref().unwrap().id, child.id);
}

#[test]
fn attorney_requires_client_and_bar_details() {
    let case_id = Uuid::new_v4();
    let client = party(case_id, PartyRoleCode::Musteki, true);
    let mut attorney = party(case_id, PartyRoleCode::Vekil, true);
    attorney.attorney_client_id = Some(client.id);
    attorney.bar_association = "İstanbul".into();
    attorney.bar_registration_no = "12345".into();
    assert!(AttorneyRepresentation::offer_error(&attorney, Some(&client)).is_none());
    attorney.bar_registration_no.clear();
    assert!(AttorneyRepresentation::offer_error(&attorney, Some(&client)).is_some());
    assert!(AttorneyRepresentation::offer_error(&attorney, None).is_some());
}

#[test]
fn supplementary_document_rules_match_original() {
    let case_id = Uuid::new_v4();
    let mut file = CaseFile {
        id: case_id,
        agency_name: "Küçükçekmece".into(),
        conciliation_no: "2026/001".into(),
        investigation_no: "2026/100".into(),
        ..Default::default()
    };
    let p = party(case_id, PartyRoleCode::Musteki, true);
    assert!(SupplementaryDocuments::validate(SupplementaryDocumentType::Notice, &file, &[p.clone()]).is_ok());
    assert!(SupplementaryDocuments::validate(SupplementaryDocumentType::Notice, &file, &[]).is_err());
    assert!(SupplementaryDocuments::validate(SupplementaryDocumentType::Service, &file, &[p.clone(), party(case_id, PartyRoleCode::Supheli, true)]).is_ok());
    file.process_type = ProcessType::Prosecution;
    assert!(SupplementaryDocuments::validate(SupplementaryDocumentType::Notice, &file, &[p.clone()]).is_err());
    file.prosecution_no = "2026/5".into();
    assert!(SupplementaryDocuments::validate(SupplementaryDocumentType::Notice, &file, &[p]).is_ok());
    assert!(SupplementaryDocuments::is_kind("SegbisDilekce"));
    assert!(!SupplementaryDocuments::definition(SupplementaryDocumentType::Service).needs_party());
}

#[test]
fn input_rules_are_string_preserving_and_turkish() {
    assert!(FormInputRules::identity_error("01234567890", true).is_none());
    assert!(FormInputRules::identity_error("123", true).is_some());
    assert!(FormInputRules::identity_error("0123456789a", true).is_some());
    assert!(FormInputRules::phone_error("0532 123 45 67", false).is_none());
    assert!(FormInputRules::phone_error("+90 532 123 45 67", false).is_none());
    assert!(FormInputRules::phone_error("12345", false).is_some());
    assert!(FormInputRules::allows_edit(FormInputKind::Identity, "12345678901"));
    assert!(!FormInputRules::allows_edit(FormInputKind::Identity, "123456789012"));
    let date = FormInputRules::try_date("16.11.2026").unwrap();
    assert_eq!(date, NaiveDate::from_ymd_opt(2026, 11, 16).unwrap());
    assert_eq!(FormInputRules::try_date("2026-11-16").unwrap(), date);
    assert!(FormInputRules::try_date("31.02.2026").is_none());
    assert!(FormInputRules::date_error("31.12.2030", true, true).is_some());
    assert!(FormInputRules::date_error("", false, false).is_none());
    assert!(FormInputRules::time_error("14:30", true).is_none());
    assert!(FormInputRules::time_error("25:00", true).is_some());
    assert_eq!(FormInputRules::parse_extension_days("20"), Some(20));
    assert_eq!(FormInputRules::parse_extension_days("21"), None);
    assert_eq!(format_date(Some(date)), "16.11.2026");
}

#[test]
fn validators_cover_required_fields() {
    let file = CaseFile::default();
    let result = CaseValidator::validate(&file);
    assert!(!result.is_valid());
    assert!(result.errors.iter().any(|e| e.field == "AgencyName"));
    assert!(result.errors.iter().any(|e| e.field == "InvestigationNo"));

    let mut ok = CaseFile {
        agency_name: "Küçükçekmece".into(),
        conciliation_no: "2026/001".into(),
        offense_summary: "Hırsızlık".into(),
        investigation_no: "2026/100".into(),
        process_start_date: Some(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()),
        ..Default::default()
    };
    assert!(CaseValidator::validate(&ok).is_valid());
    ok.process_type = ProcessType::Prosecution;
    assert!(!CaseValidator::validate(&ok).is_valid());
    ok.prosecution_no = "2026/5".into();
    assert!(CaseValidator::validate(&ok).is_valid());
}

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{NaiveDate, NaiveTime};
use rusqlite::Connection;
use uuid::Uuid;
use uzlastirma_domain::*;

use uzlastirma_persistence::schema::{migrate, open_connection};
use uzlastirma_persistence::*;

fn temp_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("Veriler"), dir.path().join("Dosyalar")).unwrap();
    (dir, store)
}

fn sample_case() -> CaseFile {
    CaseFile {
        agency_name: "İstanbul".into(),
        conciliation_no: "2026/101".into(),
        process_type: ProcessType::Prosecution,
        investigation_no: "2026/11".into(),
        prosecution_no: "2026/22".into(),
        offense_summary: "Hakaret".into(),
        process_start_date: Some(NaiveDate::from_ymd_opt(2026, 10, 26).unwrap()),
        ..Default::default()
    }
}

fn party(case_id: Uuid, first: &str, role: PartyRoleCode) -> Party {
    Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: first.into(),
        last_name: "Test".into(),
        tc_kimlik_no: "10000000008".into(),
        role_code: role,
        role_display_name: role.label().into(),
        is_legal_representative: PartyRoles::is_legal_representative(role),
        offer_required: true,
        ..Default::default()
    }
}

fn sqlite_scalar(store: &Store, sql: &str) -> i64 {
    let connection = Connection::open(store.database_path()).unwrap();
    connection.query_row(sql, [], |row| row.get(0)).unwrap()
}

#[test]
fn schema_creation_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Veriler");
    let docs = dir.path().join("Dosyalar");
    let store = Store::new(&root, &docs).unwrap();

    let case = sample_case();
    store.save_case(&case).unwrap();
    let p = party(case.id, "Ali", PartyRoleCode::Musteki);
    store.save_party(&p).unwrap();

    let db_path = store.database_path().to_path_buf();
    let versions: Vec<i64> = {
        let connection = Connection::open(&db_path).unwrap();
        let mut statement = connection
            .prepare("SELECT Version FROM SchemaVersions ORDER BY Version;")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(versions, vec![1]);

    // Yeniden açmak veya şemayı tekrar çalıştırmak satır/kayıt kaybetmez veya çoğaltmaz.
    drop(store);
    let store = Store::new(&root, &docs).unwrap();
    let connection = open_connection(&db_path, false).unwrap();
    migrate(&connection).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT COUNT(*) FROM SchemaVersions;", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(store.list_cases().unwrap().len(), 1);
    assert_eq!(store.list_parties(case.id).unwrap().len(), 1);
}

#[test]
fn connection_enables_foreign_keys_and_case_delete_cascades_dependents() {
    let (_dir, store) = temp_store();
    let open = open_connection(store.database_path(), false).unwrap();
    let fk: i64 = open
        .query_row("PRAGMA foreign_keys;", [], |row| row.get(0))
        .unwrap();
    assert_eq!(fk, 1);
    drop(open);

    let file = sample_case();
    store.save_case(&file).unwrap();
    let recipient = party(file.id, "Ece", PartyRoleCode::Musteki);
    let other = party(file.id, "Deniz", PartyRoleCode::Supheli);
    store.save_parties(&[recipient.clone(), other.clone()]).unwrap();
    let doc = GeneratedDocumentRecord {
        case_id: file.id,
        recipient_party_id: Some(recipient.id),
        kind: "Teklif".into(),
        docx_path: "documents/a.docx".into(),
        docx_sha256: "A".repeat(64),
        ..Default::default()
    };
    let offer = Offer {
        case_id: file.id,
        recipient_party_id: recipient.id,
        ..Default::default()
    };
    store.save_offer_document(&offer, &doc).unwrap();
    let report = Report {
        case_id: file.id,
        report_type: ReportType::WithPerformance,
        narrative: "Metin".into(),
        result: "UZLAŞMA SAĞLANMIŞTIR.".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 20).unwrap()),
        report_place: "İstanbul".into(),
        ..Default::default()
    };
    let item = PerformanceItem {
        report_id: report.id,
        description: "Ödeme".into(),
        ..Default::default()
    };
    store.save_report(&report, &[item]).unwrap();

    let result = store.delete_case(file.id, CaseDeletionMode::ApplicationOnly).unwrap();
    assert!(result.unremoved_outputs.is_none());
    assert!(store.list_cases().unwrap().is_empty());
    assert!(store.list_parties(file.id).unwrap().is_empty());
    assert!(store.list_offers(file.id).unwrap().is_empty());
    assert!(store.list_documents(file.id).unwrap().is_empty());
    assert!(store.load_report(file.id).unwrap().is_none());
    assert_eq!(
        sqlite_scalar(&store, "SELECT COUNT(*) FROM PerformanceItems;"),
        0
    );
}

#[test]
fn case_fields_roundtrip_and_nullable_updates_clear_values() {
    let (_dir, store) = temp_store();
    let created = chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05.123+03:00")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let mut file = CaseFile {
        agency_name: "İstanbul Anadolu".into(),
        conciliation_no: "2026/17".into(),
        process_type: ProcessType::Prosecution,
        investigation_no: "2026/11".into(),
        prosecution_no: "2026/24".into(),
        offense_summary: "Örnek olay".into(),
        assignment_date: Some(NaiveDate::from_ymd_opt(2026, 10, 1).unwrap()),
        documents_received_date: Some(NaiveDate::from_ymd_opt(2026, 10, 2).unwrap()),
        process_start_date: Some(NaiveDate::from_ymd_opt(2026, 10, 3).unwrap()),
        extension1_enabled: true,
        extension1_date: Some(NaiveDate::from_ymd_opt(2026, 11, 2).unwrap()),
        extension1_days: 20,
        extension1_reason: "Birinci gerekçe\nikinci satır".into(),
        extension2_enabled: true,
        extension2_date: Some(NaiveDate::from_ymd_opt(2026, 11, 22).unwrap()),
        extension2_days: 20,
        extension2_reason: "İkinci gerekçe".into(),
        expenses: "475,25 TL".into(),
        turkey_service_address: "İstanbul adresi".into(),
        result: "Uzlaşma sağlandı".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()),
        report_place: "Kadıköy".into(),
        status: CaseStatus::Closed,
        created_at: created,
        updated_at: created + chrono::Duration::hours(2),
        closed_at: Some(created + chrono::Duration::days(5)),
        ..Default::default()
    };
    store.save_case(&file).unwrap();
    let loaded = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(loaded.id, file.id);
    assert_eq!(loaded.conciliation_no, file.conciliation_no);
    assert_eq!(loaded.process_type, ProcessType::Prosecution);
    assert_eq!(loaded.assignment_date, file.assignment_date);
    assert_eq!(loaded.documents_received_date, file.documents_received_date);
    assert_eq!(loaded.extension1_reason, file.extension1_reason);
    assert_eq!(loaded.extension2_reason, file.extension2_reason);
    assert_eq!(loaded.expenses, file.expenses);
    assert_eq!(loaded.status, CaseStatus::Closed);
    assert_eq!(loaded.closed_at, file.closed_at);

    file.assignment_date = Some(NaiveDate::from_ymd_opt(2026, 10, 8).unwrap());
    file.documents_received_date = None;
    file.extension1_date = None;
    file.extension2_enabled = false;
    file.extension2_date = None;
    file.closed_at = None;
    file.extension1_reason = "".into();
    store.save_case(&file).unwrap();
    let loaded = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(loaded.assignment_date, Some(NaiveDate::from_ymd_opt(2026, 10, 8).unwrap()));
    assert_eq!(loaded.documents_received_date, None);
    assert_eq!(loaded.extension1_date, None);
    assert!(!loaded.extension2_enabled);
    assert_eq!(loaded.closed_at, None);
    assert_eq!(loaded.extension1_reason, "");
    assert_eq!(store.list_cases().unwrap().len(), 1);
}

#[test]
fn every_party_field_roundtrips_including_attorney_and_links() {
    let (_dir, store) = temp_store();
    let file = sample_case();
    store.save_case(&file).unwrap();
    let client = Party {
        case_id: file.id,
        first_name: "İpek".into(),
        last_name: "Çağlar".into(),
        tc_kimlik_no: "10000000146".into(),
        father_name: "Ahmet".into(),
        mother_name: "Şule".into(),
        birth_place: "İzmir".into(),
        birth_date: Some(NaiveDate::from_ymd_opt(2012, 4, 5).unwrap()),
        phone: "+90 555 123 45 67".into(),
        turkey_address: "Örnek Mah. 12/3\nKadıköy / İstanbul".into(),
        role_code: PartyRoleCode::Magdur,
        role_display_name: "Mağdur".into(),
        offer_required: false,
        ..Default::default()
    };
    let mut attorney = party(file.id, "Avukat", PartyRoleCode::Vekil);
    attorney.bar_association = "İstanbul Barosu".into();
    attorney.bar_registration_no = "00482".into();
    attorney.attorney_client_id = Some(client.id);
    attorney.phone = "05321234567".into();
    attorney.turkey_address = "Vekil adresi".into();
    store.save_parties(&[client.clone(), attorney.clone()]).unwrap();
    let loaded = store.list_parties(file.id).unwrap();
    assert_eq!(loaded.len(), 2);
    let loaded_client = loaded.iter().find(|p| p.id == client.id).unwrap();
    assert_eq!(loaded_client.first_name, "İpek");
    assert_eq!(loaded_client.tc_kimlik_no, "10000000146");
    assert_eq!(loaded_client.father_name, "Ahmet");
    assert_eq!(loaded_client.mother_name, "Şule");
    assert_eq!(loaded_client.birth_place, "İzmir");
    assert_eq!(loaded_client.birth_date, Some(NaiveDate::from_ymd_opt(2012, 4, 5).unwrap()));
    assert_eq!(loaded_client.phone, "+90 555 123 45 67");
    assert_eq!(loaded_client.turkey_address, "Örnek Mah. 12/3\nKadıköy / İstanbul");
    assert!(!loaded_client.offer_required);
    let loaded_attorney = loaded.iter().find(|p| p.id == attorney.id).unwrap();
    assert_eq!(loaded_attorney.attorney_client_id, Some(client.id));
    assert_eq!(loaded_attorney.bar_association, "İstanbul Barosu");
    assert_eq!(loaded_attorney.bar_registration_no, "00482");

    // Updating the same id changes fields instead of creating a second row.
    attorney.bar_registration_no = "99999".into();
    attorney.offer_required = false;
    store.save_party(&attorney).unwrap();
    let loaded = store.list_parties(file.id).unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(
        loaded.iter().find(|p| p.id == attorney.id).unwrap().bar_registration_no,
        "99999"
    );
}

#[test]
fn party_batch_and_link_constraints_are_atomic() {
    let (_dir, store) = temp_store();
    let case_a = sample_case();
    let mut case_b = sample_case();
    case_b.id = Uuid::new_v4();
    case_b.conciliation_no = "2026/102".into();
    store.save_case(&case_a).unwrap();
    store.save_case(&case_b).unwrap();

    // Cross-case batch.
    let err = store
        .save_parties(&[
            party(case_a.id, "A", PartyRoleCode::Musteki),
            party(case_b.id, "B", PartyRoleCode::Musteki),
        ])
        .unwrap_err();
    assert!(err.contains("benzersiz"), "{err}");
    assert!(store.list_parties(case_a.id).unwrap().is_empty());
    assert!(store.list_parties(case_b.id).unwrap().is_empty());

    // Nil case / nil id / duplicate ids.
    assert!(store.save_parties(&[party(Uuid::nil(), "A", PartyRoleCode::Musteki)]).is_err());
    let mut nil_id = party(case_a.id, "A", PartyRoleCode::Musteki);
    nil_id.id = Uuid::nil();
    assert!(store.save_parties(&[nil_id]).is_err());
    let duplicate = party(case_a.id, "A", PartyRoleCode::Musteki);
    assert!(store.save_parties(&[duplicate.clone(), duplicate]).is_err());

    // Cross-case link target rejected.
    let foreign = party(case_b.id, "Yabancı", PartyRoleCode::Musteki);
    store.save_party(&foreign).unwrap();
    let mut child = party(case_a.id, "Çocuk", PartyRoleCode::AdliSurectekiCocuk);
    child.legal_representative_id = Some(foreign.id);
    assert!(store.save_parties(&[child.clone()]).is_err());
    assert!(store.list_parties(case_a.id).unwrap().is_empty());

    // Self link and missing target rejected.
    let mut self_guardian = party(case_a.id, "Kendi", PartyRoleCode::MagdurunKanuniTemsilcisi);
    self_guardian.represented_party_id = Some(self_guardian.id);
    assert!(store.save_parties(&[self_guardian]).is_err());
    let mut missing_rep = party(case_a.id, "Eksik", PartyRoleCode::Musteki);
    missing_rep.legal_representative_id = Some(Uuid::new_v4());
    assert!(store.save_parties(&[missing_rep]).is_err());

    // Attorney constraints: must be Vekil, cannot target self/unknown/Vekil.
    let client = party(case_a.id, "Müvekkil", PartyRoleCode::Magdur);
    store.save_party(&client).unwrap();
    let mut non_attorney = party(case_a.id, "VekilDeğil", PartyRoleCode::Musteki);
    non_attorney.attorney_client_id = Some(client.id);
    assert!(store.save_parties(&[non_attorney]).is_err());
    let mut attorney = party(case_a.id, "Vekil", PartyRoleCode::Vekil);
    attorney.attorney_client_id = Some(foreign.id);
    assert!(store.save_parties(&[attorney.clone()]).is_err());
    attorney.attorney_client_id = Some(attorney.id);
    assert!(store.save_parties(&[attorney.clone()]).is_err());
    attorney.attorney_client_id = Some(Uuid::new_v4());
    assert!(store.save_parties(&[attorney.clone()]).is_err());
    let mut second_attorney = party(case_a.id, "İkinciVekil", PartyRoleCode::Vekil);
    store.save_party(&second_attorney).unwrap();
    attorney.attorney_client_id = Some(second_attorney.id);
    assert!(store.save_parties(&[attorney.clone()]).is_err());

    // Vekil cannot hold legal-representation links.
    attorney.attorney_client_id = Some(client.id);
    let mut linked_attorney = attorney.clone();
    linked_attorney.represented_party_id = Some(client.id);
    assert!(store.save_parties(&[linked_attorney]).is_err());
    let mut flagged_attorney = attorney.clone();
    flagged_attorney.is_legal_representative = true;
    assert!(store.save_parties(&[flagged_attorney]).is_err());
    let mut guardian_attorney = attorney.clone();
    guardian_attorney.legal_representative_id = Some(client.id);
    assert!(store.save_parties(&[guardian_attorney]).is_err());

    // Valid attorney saves and survives reopen.
    second_attorney.attorney_client_id = Some(client.id);
    second_attorney.bar_association = "Ankara Barosu".into();
    second_attorney.bar_registration_no = "77".into();
    store.save_parties(&[attorney, second_attorney]).unwrap();
    let loaded = store.list_parties(case_a.id).unwrap();
    assert_eq!(loaded.len(), 3);

    // A failed batch rolls back an earlier valid update in the same batch.
    let mut changed = client.clone();
    changed.first_name = "Değişti".into();
    let invalid = Party {
        case_id: case_a.id,
        first_name: "Bozuk".into(),
        legal_representative_id: Some(Uuid::new_v4()),
        ..Default::default()
    };
    assert!(store.save_parties(&[changed, invalid]).is_err());
    let loaded = store.list_parties(case_a.id).unwrap();
    assert_eq!(loaded.iter().find(|p| p.id == client.id).unwrap().first_name, "Müvekkil");
    assert!(!loaded.iter().any(|p| p.first_name == "Bozuk"));
}

#[test]
fn party_id_cannot_move_between_cases() {
    let (_dir, store) = temp_store();
    let case_a = sample_case();
    let mut case_b = sample_case();
    case_b.id = Uuid::new_v4();
    case_b.conciliation_no = "2026/102".into();
    store.save_case(&case_a).unwrap();
    store.save_case(&case_b).unwrap();
    let person = party(case_a.id, "Taşınamaz", PartyRoleCode::Musteki);
    store.save_party(&person).unwrap();
    let mut foreign = person.clone();
    foreign.case_id = case_b.id;
    foreign.first_name = "Yeni".into();
    let err = store.save_parties(&[foreign]).unwrap_err();
    assert!(err.contains("taşınamaz"), "{err}");
    let loaded = store.list_parties(case_a.id).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].first_name, "Taşınamaz");
    assert!(store.list_parties(case_b.id).unwrap().is_empty());
}

#[test]
fn child_guardian_links_roundtrip_and_can_be_cleared() {
    let (_dir, store) = temp_store();
    let file = sample_case();
    store.save_case(&file).unwrap();
    let mut child = party(file.id, "Deniz", PartyRoleCode::AdliSurectekiCocuk);
    let mut guardian = party(
        file.id,
        "Veli",
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
    );
    child.legal_representative_id = Some(guardian.id);
    guardian.represented_party_id = Some(child.id);
    store.save_parties(&[child.clone(), guardian.clone()]).unwrap();
    let loaded = store.list_parties(file.id).unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(
        loaded.iter().find(|p| p.id == child.id).unwrap().legal_representative_id,
        Some(guardian.id)
    );
    assert_eq!(
        loaded.iter().find(|p| p.id == guardian.id).unwrap().represented_party_id,
        Some(child.id)
    );
    assert!(loaded.iter().find(|p| p.id == guardian.id).unwrap().is_legal_representative);

    child.legal_representative_id = None;
    guardian.represented_party_id = None;
    guardian.mother_name = "Ayşe".into();
    store.save_parties(&[child.clone(), guardian.clone()]).unwrap();
    let loaded = store.list_parties(file.id).unwrap();
    assert!(loaded.iter().find(|p| p.id == child.id).unwrap().legal_representative_id.is_none());
    let g = loaded.iter().find(|p| p.id == guardian.id).unwrap();
    assert!(g.represented_party_id.is_none());
    assert_eq!(g.mother_name, "Ayşe");
}

#[test]
fn deleting_child_or_guardian_removes_both_people_only() {
    for delete_guardian in [false, true] {
        let (_dir, store) = temp_store();
        let file = sample_case();
        store.save_case(&file).unwrap();
        let mut child = party(file.id, "Çocuk", PartyRoleCode::AdliSurectekiCocuk);
        let mut guardian = party(
            file.id,
            "Temsilci",
            PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        );
        child.legal_representative_id = Some(guardian.id);
        guardian.represented_party_id = Some(child.id);
        let unrelated = party(file.id, "Bağımsız", PartyRoleCode::Musteki);
        store
            .save_parties(&[child.clone(), guardian.clone(), unrelated.clone()])
            .unwrap();
        let target = if delete_guardian { guardian.id } else { child.id };
        store.delete_party(file.id, target).unwrap();
        let remaining = store.list_parties(file.id).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, unrelated.id);
    }
}

#[test]
fn party_deletion_refuses_history_and_malformed_relationships() {
    let (_dir, store) = temp_store();
    let file = sample_case();
    store.save_case(&file).unwrap();
    let mut child = party(file.id, "Çocuk", PartyRoleCode::AdliSurectekiCocuk);
    let mut guardian = party(
        file.id,
        "Temsilci",
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
    );
    child.legal_representative_id = Some(guardian.id);
    guardian.represented_party_id = Some(child.id);
    store.save_parties(&[child.clone(), guardian.clone()]).unwrap();

    // Extension petitions (recipient-less) do not block party deletion.
    let petition = GeneratedDocumentRecord {
        case_id: file.id,
        recipient_party_id: None,
        kind: ExtensionPetition::FIRST_KIND.into(),
        docx_path: "documents/dilekce.docx".into(),
        docx_sha256: "A".repeat(64),
        ..Default::default()
    };
    store.save_document(&petition).unwrap();

    // An offer record for the representative blocks deletion of the pair.
    let offer = Offer {
        case_id: file.id,
        recipient_party_id: guardian.id,
        ..Default::default()
    };
    store.save_offer(&offer).unwrap();
    let err = store.delete_party(file.id, child.id).unwrap_err();
    assert!(err.contains("silinmedi"), "{err}");
    assert_eq!(store.list_parties(file.id).unwrap().len(), 2);
    store.delete_case(file.id, CaseDeletionMode::ApplicationOnly).unwrap();

    // Generated document addressed to the child blocks deletion.
    let file2 = sample_case();
    store.save_case(&file2).unwrap();
    let mut child2 = party(file2.id, "Çocuk", PartyRoleCode::AdliSurectekiCocuk);
    let mut guardian2 = party(
        file2.id,
        "Temsilci",
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
    );
    child2.legal_representative_id = Some(guardian2.id);
    guardian2.represented_party_id = Some(child2.id);
    store.save_parties(&[child2.clone(), guardian2.clone()]).unwrap();
    let doc = GeneratedDocumentRecord {
        case_id: file2.id,
        recipient_party_id: Some(child2.id),
        kind: "EkSureTalep1".into(), // recipient-bearing petition still blocks
        docx_path: "documents/x.docx".into(),
        docx_sha256: "B".repeat(64),
        ..Default::default()
    };
    store.save_document(&doc).unwrap();
    assert!(store.delete_party(file2.id, guardian2.id).is_err());
    assert_eq!(store.list_parties(file2.id).unwrap().len(), 2);

    // Report with a stored document path blocks case-wide.
    store.delete_case(file2.id, CaseDeletionMode::ApplicationOnly).unwrap();
    let file3 = sample_case();
    store.save_case(&file3).unwrap();
    let person = party(file3.id, "Taraf", PartyRoleCode::Musteki);
    store.save_party(&person).unwrap();
    let report = Report {
        case_id: file3.id,
        docx_path: Some("documents/rapor.docx".into()),
        ..Default::default()
    };
    store.save_report(&report, &[]).unwrap();
    assert!(store.delete_party(file3.id, person.id).is_err());
    assert_eq!(store.list_parties(file3.id).unwrap().len(), 1);

    // Malformed child/guardian links refuse deletion without partial changes.
    let file4 = sample_case();
    store.save_case(&file4).unwrap();
    let mut malformed_child = party(file4.id, "Çocuk", PartyRoleCode::AdliSurectekiCocuk);
    let malformed_guardian = party(
        file4.id,
        "Temsilci",
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
    );
    malformed_child.legal_representative_id = Some(malformed_guardian.id);
    // Guardian does not point back to the child.
    store
        .save_parties(&[malformed_child.clone(), malformed_guardian.clone()])
        .unwrap();
    assert!(store.delete_party(file4.id, malformed_child.id).is_err());
    assert_eq!(store.list_parties(file4.id).unwrap().len(), 2);

    // Unknown party / nil ids / unknown case.
    assert!(store.delete_party(file4.id, Uuid::new_v4()).is_err());
    assert!(store.delete_party(Uuid::nil(), malformed_child.id).is_err());
    assert!(store.delete_party(file4.id, Uuid::nil()).is_err());
    assert!(store.delete_party(Uuid::new_v4(), malformed_child.id).is_err());
    assert!(store.delete_party(file.id, child.id).is_err()); // old case gone

    // Deleting a party referenced as an attorney client clears the link first.
    let file5 = sample_case();
    store.save_case(&file5).unwrap();
    let client = party(file5.id, "Müvekkil", PartyRoleCode::Magdur);
    let mut attorney = party(file5.id, "Vekil", PartyRoleCode::Vekil);
    attorney.attorney_client_id = Some(client.id);
    store.save_parties(&[client.clone(), attorney.clone()]).unwrap();
    store.delete_party(file5.id, client.id).unwrap();
    let remaining = store.list_parties(file5.id).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, attorney.id);
    assert!(remaining[0].attorney_client_id.is_none());
}

#[test]
fn deleting_case_refuses_missing_cancel_and_legacy_cross_case_links() {
    let (_dir, store) = temp_store();
    let file = sample_case();
    let mut other = sample_case();
    other.id = Uuid::new_v4();
    other.conciliation_no = "2026/777".into();
    store.save_case(&file).unwrap();
    store.save_case(&other).unwrap();

    assert!(store.delete_case(file.id, CaseDeletionMode::Cancel).is_err());
    assert!(store.delete_case(Uuid::new_v4(), CaseDeletionMode::ApplicationOnly).is_err());
    assert!(store.delete_case(file.id, CaseDeletionMode::ApplicationOnly).is_ok());
    assert_eq!(store.list_cases().unwrap().len(), 1);

    // Recreate a case with a party and inject a legacy cross-case offer row.
    let case_a = sample_case();
    store.save_case(&case_a).unwrap();
    let local = party(case_a.id, "Yerel", PartyRoleCode::Musteki);
    store.save_party(&local).unwrap();
    {
        let connection = Connection::open(store.database_path()).unwrap();
        connection
            .execute(
                "INSERT INTO Offers (Id, CaseId, RecipientPartyId, Status, SelectedRoleCode, CreatedAt, UpdatedAt) \
                 VALUES (?1, ?2, ?3, 0, 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
                rusqlite::params![
                    Uuid::new_v4().to_string(),
                    other.id.to_string(),
                    local.id.to_string()
                ],
            )
            .unwrap();
    }
    let err = store.delete_case(case_a.id, CaseDeletionMode::ApplicationOnly).unwrap_err();
    assert!(err.contains("başka dosyaya ait bağlantı"), "{err}");
    assert_eq!(store.list_cases().unwrap().len(), 2);
    assert_eq!(store.list_parties(case_a.id).unwrap().len(), 1);
}

#[test]
fn deletion_modes_handle_outputs_readonly_and_interrupted_staging() {
    let (_dir, store) = temp_store();
    let file = sample_case();
    store.save_case(&file).unwrap();
    let folder = store.case_folder(file.id, Some(&file.conciliation_no)).unwrap();
    fs::write(folder.join("belge.txt"), "içerik".as_bytes()).unwrap();
    let outside = store.documents_root().join("baska.txt");
    fs::write(&outside, b"dokunma").unwrap();

    // Read-only output aborts before any rename or database delete.
    let readonly = folder.join("salt-okunur.txt");
    fs::write(&readonly, b"x").unwrap();
    let mut permissions = fs::metadata(&readonly).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&readonly, permissions).unwrap();
    let err = store.delete_case(file.id, CaseDeletionMode::WithOutputs).unwrap_err();
    assert!(err.contains("salt okunur"), "{err}");
    assert!(folder.exists());
    assert_eq!(store.list_cases().unwrap().len(), 1);
    let mut permissions = fs::metadata(&readonly).unwrap().permissions();
    permissions.set_readonly(false);
    fs::set_permissions(&readonly, permissions).unwrap();
    fs::remove_file(&readonly).unwrap();

    // Interrupted deletion stage is moved back when the folder is reopened.
    let stage = CaseDocumentPaths::deletion_stage_path(store.documents_root(), file.id);
    fs::rename(&folder, &stage).unwrap();
    let recovered = store.case_folder(file.id, Some("yeni/no")).unwrap();
    assert_eq!(recovered, folder);
    assert!(!stage.exists());
    assert_eq!(fs::read(folder.join("belge.txt")).unwrap(), "içerik".as_bytes());

    // If both the stage and the live folder exist, reopen refuses to merge them.
    fs::rename(&folder, &stage).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let err = store.case_folder(file.id, Some(&file.conciliation_no)).unwrap_err();
    assert!(err.contains("Kesintiden kalan"), "{err}");
    assert!(stage.exists());
    fs::remove_dir_all(&folder).unwrap();
    let folder = store.case_folder(file.id, Some(&file.conciliation_no)).unwrap();

    // WithOutputs deletes the database row and only that case folder.
    let result = store.delete_case(file.id, CaseDeletionMode::WithOutputs).unwrap();
    assert!(result.unremoved_outputs.is_none());
    assert!(!folder.exists());
    assert_eq!(fs::read(&outside).unwrap(), b"dokunma");
    assert!(store.list_cases().unwrap().is_empty());
}

#[test]
fn report_draft_roundtrip_replaces_items_and_rejects_invalid_rows() {
    let (_dir, store) = temp_store();
    let file = sample_case();
    store.save_case(&file).unwrap();
    let report = Report {
        case_id: file.id,
        report_type: ReportType::WithPerformance,
        narrative: "Taraflarla yapılan görüşmeler\nİkinci satır.".into(),
        result: "Uzlaşma sağlandı".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 16).unwrap()),
        report_place: "İstanbul".into(),
        docx_path: Some("documents/rapor.docx".into()),
        pdf_path: Some("documents/rapor.pdf".into()),
        ..Default::default()
    };
    let second = PerformanceItem {
        report_id: report.id,
        description: "İkinci edim".into(),
        performance_type: "Tazminat".into(),
        amount_or_value: "12.345,67 TL".into(),
        recipient: "Ayşe".into(),
        due_date: Some(NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()),
        due_time: Some(NaiveTime::from_hms_opt(13, 24, 35).unwrap()),
        installment_info: "3 eşit taksit".into(),
        completed: true,
        sort_order: 2,
        ..Default::default()
    };
    let mut first = PerformanceItem {
        report_id: report.id,
        description: "İlk edim".into(),
        sort_order: 1,
        due_time: Some(NaiveTime::from_hms_opt(9, 5, 0).unwrap()),
        completed: false,
        ..Default::default()
    };
    first.due_date = None;
    store.save_report(&report, &[second.clone(), first.clone()]).unwrap();

    let draft = store.load_report(file.id).unwrap().unwrap();
    assert_eq!(draft.report.id, report.id);
    assert_eq!(draft.report.narrative, report.narrative);
    assert_eq!(draft.report.report_type, ReportType::WithPerformance);
    assert_eq!(draft.items.len(), 2);
    // Ordered by SortOrder.
    assert_eq!(draft.items[0].id, first.id);
    assert_eq!(draft.items[1].id, second.id);
    assert_eq!(draft.items[0].due_date, None);
    assert_eq!(draft.items[0].due_time, Some(NaiveTime::from_hms_opt(9, 5, 0).unwrap()));
    assert!(!draft.items[0].completed);
    assert_eq!(draft.items[1].amount_or_value, "12.345,67 TL");
    assert_eq!(draft.items[1].due_date, second.due_date);
    assert_eq!(draft.items[1].due_time, Some(NaiveTime::from_hms_opt(13, 24, 35).unwrap()));
    assert!(draft.items[1].completed);

    // Invalid item (wrong report id) leaves the saved draft untouched.
    let mut bad_item = PerformanceItem {
        description: "Bozuk".into(),
        ..Default::default()
    };
    bad_item.report_id = Uuid::new_v4();
    let changed = Report {
        narrative: "Değişmemeli".into(),
        ..draft.report.clone()
    };
    assert!(store.save_report(&changed, &[bad_item]).is_err());
    let draft = store.load_report(file.id).unwrap().unwrap();
    assert_eq!(draft.report.narrative, report.narrative);
    assert_eq!(draft.items.len(), 2);

    // Nil item id and duplicate item ids rejected.
    let mut nil_item = first.clone();
    nil_item.id = Uuid::nil();
    assert!(store.save_report(&report, &[nil_item]).is_err());
    assert!(store.save_report(&report, &[first.clone(), first.clone()]).is_err());
    let mut nil_report = report.clone();
    nil_report.id = Uuid::nil();
    assert!(store.save_report(&nil_report, &[]).is_err());

    // Editing replaces all items atomically.
    let updated = Report {
        narrative: "Güncel tutanak".into(),
        report_date: None,
        docx_path: None,
        pdf_path: None,
        ..report.clone()
    };
    let replacement = PerformanceItem {
        report_id: report.id,
        description: "Tek edim".into(),
        sort_order: 5,
        ..Default::default()
    };
    store.save_report(&updated, &[replacement.clone()]).unwrap();
    let draft = store.load_report(file.id).unwrap().unwrap();
    assert_eq!(draft.report.narrative, "Güncel tutanak");
    assert_eq!(draft.report.report_date, None);
    assert!(draft.report.docx_path.is_none());
    assert_eq!(draft.items.len(), 1);
    assert_eq!(draft.items[0].id, replacement.id);

    // Saving a new report id for the same case replaces the old draft entirely.
    let replacement_report = Report {
        case_id: file.id,
        narrative: "Yeni rapor".into(),
        ..Default::default()
    };
    store.save_report(&replacement_report, &[]).unwrap();
    let draft = store.load_report(file.id).unwrap().unwrap();
    assert_eq!(draft.report.id, replacement_report.id);
    assert!(draft.items.is_empty());
    assert_eq!(sqlite_scalar(&store, "SELECT COUNT(*) FROM Reports;"), 1);
    assert_eq!(sqlite_scalar(&store, "SELECT COUNT(*) FROM PerformanceItems;"), 0);

    // Cross-case report item rejection and report id ownership.
    let other = sample_case();
    store.save_case(&other).unwrap();
    let foreign = Report {
        case_id: other.id,
        ..replacement_report.clone()
    };
    assert!(store.save_report(&foreign, &[]).is_err());
    let stolen_item = PerformanceItem {
        report_id: replacement_report.id,
        ..Default::default()
    };
    let other_report = Report {
        case_id: other.id,
        ..Default::default()
    };
    assert!(store.save_report(&other_report, &[stolen_item]).is_err());
    assert!(store.load_report(other.id).unwrap().is_none());
}

#[test]
fn offer_and_document_records_validate_ownership_and_store_relative_paths() {
    let (_dir, store) = temp_store();
    let file = sample_case();
    store.save_case(&file).unwrap();
    let recipient = party(file.id, "Alıcı", PartyRoleCode::Musteki);
    let other = sample_case();
    let mut other_case = other.clone();
    other_case.id = Uuid::new_v4();
    store.save_case(&other_case).unwrap();
    let foreign = party(other_case.id, "Yabancı", PartyRoleCode::Musteki);
    store.save_parties(&[recipient.clone()]).unwrap();
    store.save_parties(&[foreign.clone()]).unwrap();

    // Nil ids rejected.
    let nil_offer = Offer {
        case_id: file.id,
        recipient_party_id: Uuid::nil(),
        ..Default::default()
    };
    assert!(store.save_offer(&nil_offer).is_err());
    let mut nil_case_offer = Offer {
        case_id: Uuid::nil(),
        recipient_party_id: recipient.id,
        ..Default::default()
    };
    assert!(store.save_offer(&nil_case_offer).is_err());
    nil_case_offer.case_id = file.id;
    nil_case_offer.id = Uuid::nil();
    assert!(store.save_offer(&nil_case_offer).is_err());

    // Recipient from another case rejected.
    let cross = Offer {
        case_id: file.id,
        recipient_party_id: foreign.id,
        ..Default::default()
    };
    assert!(store.save_offer(&cross).is_err());
    assert!(store.list_offers(file.id).unwrap().is_empty());

    let folder = store.case_folder(file.id, Some(&file.conciliation_no)).unwrap();
    let docx_abs = folder.join("Teklifler").join("teklif.docx");
    let pdf_abs = folder.join("Teklifler").join("teklif.pdf");
    let offer = Offer {
        case_id: file.id,
        recipient_party_id: recipient.id,
        offer_date: Some(NaiveDate::from_ymd_opt(2026, 11, 16).unwrap()),
        response_date: Some(NaiveDate::from_ymd_opt(2026, 11, 18).unwrap()),
        status: OfferStatus::Accepted,
        selected_role_code: PartyRoleCode::Magdur,
        docx_path: Some(docx_abs.to_string_lossy().to_string()),
        pdf_path: Some(pdf_abs.to_string_lossy().to_string()),
        ..Default::default()
    };
    let record = GeneratedDocumentRecord {
        case_id: file.id,
        recipient_party_id: Some(recipient.id),
        kind: "Teklif".into(),
        docx_path: docx_abs.to_string_lossy().to_string(),
        pdf_path: Some(pdf_abs.to_string_lossy().to_string()),
        docx_sha256: "A".repeat(64),
        pdf_sha256: Some("B".repeat(64)),
        ..Default::default()
    };
    store.save_offer_document(&offer, &record).unwrap();
    let loaded_offer = store.list_offers(file.id).unwrap().into_iter().next().unwrap();
    assert_eq!(loaded_offer.id, offer.id);
    assert_eq!(loaded_offer.status, OfferStatus::Accepted);
    assert_eq!(loaded_offer.selected_role_code, PartyRoleCode::Magdur);
    assert_eq!(loaded_offer.offer_date, offer.offer_date);
    assert_eq!(loaded_offer.response_date, offer.response_date);
    assert_eq!(
        PathBuf::from(loaded_offer.docx_path.as_ref().unwrap()),
        docx_abs
    );
    assert_eq!(PathBuf::from(loaded_offer.pdf_path.as_ref().unwrap()), pdf_abs);
    let loaded_doc = store.list_documents(file.id).unwrap().into_iter().next().unwrap();
    assert_eq!(loaded_doc.id, record.id);
    assert_eq!(loaded_doc.recipient_party_id, Some(recipient.id));
    assert_eq!(PathBuf::from(&loaded_doc.docx_path), docx_abs);
    assert_eq!(loaded_doc.docx_sha256, "A".repeat(64));
    assert_eq!(loaded_doc.pdf_sha256, Some("B".repeat(64)));

    // SQLite stores forward-slash relative paths.
    let connection = Connection::open(store.database_path()).unwrap();
    let stored_docx: String = connection
        .query_row(
            "SELECT DocxPath FROM GeneratedDocuments WHERE Id=?1;",
            [record.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(stored_docx.starts_with("documents/"), "{stored_docx}");
    assert!(!stored_docx.contains('\\'));
    let stored_offer: String = connection
        .query_row(
            "SELECT DocxPath FROM Offers WHERE Id=?1;",
            [offer.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(stored_offer.starts_with("documents/"), "{stored_offer}");

    // Editing the same ids updates the rows; nullable resets persist.
    let updated = Offer {
        status: OfferStatus::Rejected,
        offer_date: None,
        response_date: None,
        docx_path: None,
        pdf_path: None,
        ..offer.clone()
    };
    let updated_record = GeneratedDocumentRecord {
        recipient_party_id: None,
        pdf_path: None,
        pdf_sha256: None,
        kind: "Rapor".into(),
        ..record.clone()
    };
    store.save_offer(&updated).unwrap();
    store.save_document(&updated_record).unwrap();
    let loaded_offer = store.list_offers(file.id).unwrap().into_iter().next().unwrap();
    assert_eq!(loaded_offer.status, OfferStatus::Rejected);
    assert!(loaded_offer.offer_date.is_none());
    assert!(loaded_offer.docx_path.is_none());
    let loaded_doc = store.list_documents(file.id).unwrap().into_iter().next().unwrap();
    assert_eq!(loaded_doc.kind, "Rapor");
    assert!(loaded_doc.recipient_party_id.is_none());
    assert!(loaded_doc.pdf_path.is_none());

    // Document ownership validations.
    let bad_doc = GeneratedDocumentRecord {
        case_id: file.id,
        recipient_party_id: Some(foreign.id),
        kind: "Teklif".into(),
        docx_path: "documents/x.docx".into(),
        ..Default::default()
    };
    assert!(store.save_document(&bad_doc).is_err());
    let mut moved = record.clone();
    moved.case_id = other_case.id;
    moved.recipient_party_id = None;
    assert!(store.save_document(&moved).is_err());
    let mut nil_doc = record.clone();
    nil_doc.id = Uuid::nil();
    assert!(store.save_document(&nil_doc).is_err());
    let mut nil_doc_case = record.clone();
    nil_doc_case.case_id = Uuid::nil();
    assert!(store.save_document(&nil_doc_case).is_err());

    // Offer id cannot move to another case either.
    let mut moved_offer = updated.clone();
    moved_offer.case_id = other_case.id;
    moved_offer.recipient_party_id = foreign.id;
    assert!(store.save_offer(&moved_offer).is_err());

    // save_offer_document rejects mismatched pairs and writes nothing on failure.
    let second_offer = Offer {
        case_id: file.id,
        recipient_party_id: recipient.id,
        ..Default::default()
    };
    let mismatched_doc = GeneratedDocumentRecord {
        case_id: file.id,
        recipient_party_id: Some(recipient.id),
        kind: "Rapor".into(),
        docx_path: "documents/r.docx".into(),
        ..Default::default()
    };
    assert!(store.save_offer_document(&second_offer, &mismatched_doc).is_err());
    let other_offer = Offer {
        case_id: other_case.id,
        recipient_party_id: foreign.id,
        ..Default::default()
    };
    assert!(store.save_offer_document(&other_offer, &record).is_err());
    let mut no_recipient_doc = mismatched_doc.clone();
    no_recipient_doc.kind = "Teklif".into();
    no_recipient_doc.recipient_party_id = None;
    assert!(store.save_offer_document(&second_offer, &no_recipient_doc).is_err());
    assert_eq!(store.list_offers(file.id).unwrap().len(), 1);
    assert_eq!(store.list_documents(file.id).unwrap().len(), 1);
}

#[test]
fn case_document_and_report_document_saves_are_atomic() {
    let (_dir, store) = temp_store();
    let mut file = sample_case();
    store.save_case(&file).unwrap();
    let recipient = party(file.id, "Taraf", PartyRoleCode::Musteki);
    app_save_party(&store, &recipient);
    let mut other_case = sample_case();
    other_case.id = Uuid::new_v4();
    store.save_case(&other_case).unwrap();
    let foreign = party(other_case.id, "Yabancı", PartyRoleCode::Musteki);
    app_save_party(&store, &foreign);

    // Extension petition document commits the edited case atomically.
    file.offense_summary = "Güncel suç".into();
    let petition = GeneratedDocumentRecord {
        case_id: file.id,
        recipient_party_id: None,
        kind: ExtensionPetition::FIRST_KIND.into(),
        docx_path: "documents/dilekce.docx".into(),
        docx_sha256: "C".repeat(64),
        ..Default::default()
    };
    store.save_case_document(&file, &petition).unwrap();
    assert_eq!(store.list_cases().unwrap().into_iter().find(|c| c.id == file.id).unwrap().offense_summary, "Güncel suç");
    assert_eq!(store.list_documents(file.id).unwrap().len(), 1);

    // Invalid recipient/kind combinations roll back both case and document.
    file.offense_summary = "Kaydedilmemeli".into();
    let mut bad_petition = petition.clone();
    bad_petition.id = Uuid::new_v4();
    bad_petition.recipient_party_id = Some(recipient.id);
    assert!(store.save_case_document(&file, &bad_petition).is_err());
    assert_eq!(
        store.list_cases().unwrap().into_iter().find(|c| c.id == file.id).unwrap().offense_summary,
        "Güncel suç"
    );
    assert_eq!(store.list_documents(file.id).unwrap().len(), 1);

    // Supplementary kinds: Notice needs a party; Service must have none; unknown rejected.
    let notice = GeneratedDocumentRecord {
        case_id: file.id,
        recipient_party_id: Some(recipient.id),
        kind: "MuhtiraMektup".into(),
        docx_path: "documents/muhtira.docx".into(),
        ..Default::default()
    };
    let mut bad_notice = notice.clone();
    bad_notice.id = Uuid::new_v4();
    bad_notice.recipient_party_id = None;
    assert!(store.save_case_document(&file, &bad_notice).is_err());

    let mut service_with_party = notice.clone();
    service_with_party.id = Uuid::new_v4();
    service_with_party.kind = "TebligatTalebi".into();
    assert!(store.save_case_document(&file, &service_with_party).is_err());

    let mut unknown = notice.clone();
    unknown.id = Uuid::new_v4();
    unknown.kind = "Bilinmeyen".into();
    assert!(store.save_case_document(&file, &unknown).is_err());

    let mut foreign_notice = notice.clone();
    foreign_notice.id = Uuid::new_v4();
    foreign_notice.recipient_party_id = Some(foreign.id);
    assert!(store.save_case_document(&file, &foreign_notice).is_err());

    let mut wrong_case = file.clone();
    wrong_case.id = other_case.id;
    assert!(store.save_case_document(&wrong_case, &notice).is_err());

    // Valid notice and service documents save.
    store.save_case_document(&file, &notice).unwrap();
    let mut service = notice.clone();
    service.id = Uuid::new_v4();
    service.kind = "TebligatTalebi".into();
    service.recipient_party_id = None;
    store.save_case_document(&file, &service).unwrap();
    assert_eq!(store.list_documents(file.id).unwrap().len(), 3);

    // Report document commits report, items, document and case metadata together.
    let report = Report {
        case_id: file.id,
        report_type: ReportType::WithPerformance,
        narrative: "Rapor metni".into(),
        result: "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: "Kadıköy".into(),
        ..Default::default()
    };
    let item = PerformanceItem {
        report_id: report.id,
        description: "Edim".into(),
        sort_order: 1,
        ..Default::default()
    };
    let folder = store.case_folder(file.id, Some(&file.conciliation_no)).unwrap();
    let report_abs = folder.join("Rapor").join("rapor.docx");
    let report = Report {
        docx_path: Some(report_abs.to_string_lossy().to_string()),
        ..report
    };
    let report_doc = GeneratedDocumentRecord {
        case_id: file.id,
        recipient_party_id: None,
        kind: "Rapor".into(),
        docx_path: report_abs.to_string_lossy().to_string(),
        docx_sha256: "D".repeat(64),
        ..Default::default()
    };
    store
        .save_report_document(&report, &[item.clone()], &report_doc)
        .unwrap();
    let loaded_case = store.list_cases().unwrap().into_iter().find(|c| c.id == file.id).unwrap();
    assert_eq!(loaded_case.result, report.result);
    assert_eq!(loaded_case.report_date, report.report_date);
    assert_eq!(loaded_case.report_place, "Kadıköy");
    let draft = store.load_report(file.id).unwrap().unwrap();
    assert_eq!(draft.report.docx_path, Some(report_abs.to_string_lossy().to_string()));
    assert_eq!(draft.items.len(), 1);

    // Invalid report document pair writes nothing.
    let mut bad_report_doc = report_doc.clone();
    bad_report_doc.id = Uuid::new_v4();
    bad_report_doc.recipient_party_id = Some(recipient.id);
    let changed_report = Report {
        narrative: "Değişmemeli".into(),
        ..report.clone()
    };
    assert!(store.save_report_document(&changed_report, &[], &bad_report_doc).is_err());
    let mut wrong_kind = report_doc.clone();
    wrong_kind.id = Uuid::new_v4();
    wrong_kind.kind = "Teklif".into();
    assert!(store.save_report_document(&changed_report, &[], &wrong_kind).is_err());
    let mut other_owner = report_doc.clone();
    other_owner.id = Uuid::new_v4();
    other_owner.case_id = other_case.id;
    assert!(store.save_report_document(&changed_report, &[], &other_owner).is_err());
    let draft = store.load_report(file.id).unwrap().unwrap();
    assert_eq!(draft.report.narrative, "Rapor metni");
    assert_eq!(store.list_cases().unwrap().into_iter().find(|c| c.id == file.id).unwrap().result, report.result);
}

fn app_save_party(store: &Store, party: &Party) {
    store.save_parties(std::slice::from_ref(party)).unwrap();
}

#[test]
fn path_conversion_normalization_and_containment_rules() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Veriler");
    let docs = dir.path().join("Dosyalar");
    let store = Store::new(&root, &docs).unwrap();

    assert_eq!(normalize_path(Path::new("a/./b/../c")), PathBuf::from("a/c"));
    assert_eq!(normalize_path(Path::new("")), PathBuf::from("."));
    assert!(is_within(&docs.join("x.docx"), &docs));
    // Prefix trap: Dosyalar2 is not inside Dosyalar.
    assert!(!is_within(&dir.path().join("Dosyalar2").join("x.docx"), &docs));
    assert!(!is_within(&docs, &docs));
    assert!(!is_within(&dir.path().join("VerilerBenzeri").join("x"), &root));

    // store_path converts absolute managed paths to forward-slash relative keys.
    let inside = docs.join("Uzl.No.1").join("alt").join("belge.docx");
    assert_eq!(
        store.store_path(Some(&inside.to_string_lossy())),
        Some("documents/Uzl.No.1/alt/belge.docx".to_string())
    );
    let root_file = root.join("data").join("dosya.txt");
    assert_eq!(
        store.store_path(Some(&root_file.to_string_lossy())),
        Some("data/dosya.txt".to_string())
    );
    let outside = dir.path().join("baska").join("dosya.docx");
    assert_eq!(
        store.store_path(Some(&outside.to_string_lossy())),
        Some(outside.to_string_lossy().to_string())
    );
    assert_eq!(store.store_path(None), None);
    assert_eq!(store.store_path(Some("")), Some(String::new()));
    // Already-relative document key stays stable through store_path.
    assert_eq!(
        store.store_path(Some("documents/alt/belge.docx")),
        Some("documents/alt/belge.docx".to_string())
    );

    // resolve_path maps both documents/ and Dosyalar/ prefixes to the actual root.
    let resolved = store.resolve_path("documents/alt/belge.docx").unwrap();
    assert_eq!(PathBuf::from(&resolved), docs.join("alt").join("belge.docx"));
    let resolved_backslash = store.resolve_path("Dosyalar\\alt\\belge.docx").unwrap();
    assert_eq!(PathBuf::from(&resolved_backslash), docs.join("alt").join("belge.docx"));
    assert_eq!(store.resolve_path("").unwrap(), "");
    // Relative data-root path resolves under the data root.
    assert_eq!(
        PathBuf::from(store.resolve_path("data/uzlastirma.db").unwrap()),
        root.join("data").join("uzlastirma.db")
    );
    // Absolute managed path stays as-is.
    assert_eq!(
        PathBuf::from(store.resolve_path(&inside.to_string_lossy()).unwrap()),
        inside
    );
    // Escape attempts are rejected.
    for bad in [
        "documents/../evil.docx",
        "documents/../../evil.docx",
        "documents\\..\\evil.docx",
        "documents/./x.docx",
        "Dosyalar/../evil.docx",
        "../evil.docx",
        "data/../../evil.docx",
        "documents/alt/../../../evil.docx",
    ] {
        assert!(store.resolve_path(bad).is_err(), "expected error for {bad:?}");
    }
    // Tampered stored document paths with traversal segments are rejected by resolve_path.
    let file = sample_case();
    store.save_case(&file).unwrap();
    let connection = Connection::open(store.database_path()).unwrap();
    let bad_id = Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO GeneratedDocuments (Id, CaseId, Kind, DocxPath, DocxSha256, CreatedAt) \
             VALUES (?1, ?2, 'Rapor', 'documents/../outside.txt', 'x', '2026-01-01T00:00:00Z');",
            rusqlite::params![bad_id, file.id.to_string()],
        )
        .unwrap();
    // The loader leaves an unresolvable legacy path untouched instead of touching the outside file.
    let docs_list = store.list_documents(file.id).unwrap();
    assert_eq!(docs_list.len(), 1);
    assert_eq!(docs_list[0].docx_path, "documents/../outside.txt");
    assert!(!dir.path().join("outside.txt").exists());
}

#[test]
fn case_folder_sanitization_mapping_and_tamper_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("Dosyalar");
    fs::create_dir_all(&docs).unwrap();

    // Empty root and nil case id rejected.
    assert!(CaseDocumentPaths::get_directory(Path::new(""), Uuid::new_v4(), None).is_err());
    assert!(CaseDocumentPaths::get_directory(&docs, Uuid::nil(), None).is_err());
    assert!(CaseDocumentPaths::find_existing_directory(&docs, Uuid::nil()).is_err());
    assert_eq!(
        CaseDocumentPaths::find_existing_directory(&docs.join("yok"), Uuid::new_v4()).unwrap(),
        None
    );

    let first = Uuid::new_v4();
    let folder = CaseDocumentPaths::get_directory(&docs, first, Some("2026/123")).unwrap();
    assert_eq!(folder.file_name().unwrap().to_string_lossy(), "Uzl.No.2026-123");
    // Existing folder is stable even after renumbering.
    let renamed = CaseDocumentPaths::get_directory(&docs, first, Some("2027/999")).unwrap();
    assert_eq!(renamed, folder);

    // Duplicate numbers get numbered suffixes without touching occupied user folders.
    let occupied = docs.join("Uzl.No.2026-123-2");
    fs::create_dir_all(&occupied).unwrap();
    fs::write(occupied.join("keep.pdf"), "kullanıcı".as_bytes()).unwrap();
    let second = Uuid::new_v4();
    let second_folder = CaseDocumentPaths::get_directory(&docs, second, Some("2026/123")).unwrap();
    assert_eq!(second_folder.file_name().unwrap().to_string_lossy(), "Uzl.No.2026-123-3");
    let third = CaseDocumentPaths::get_directory(&docs, Uuid::new_v4(), Some("2026/123")).unwrap();
    assert_eq!(third.file_name().unwrap().to_string_lossy(), "Uzl.No.2026-123-4");
    assert_eq!(fs::read(occupied.join("keep.pdf")).unwrap(), "kullanıcı".as_bytes());
    assert_eq!(
        CaseDocumentPaths::get_directory(&docs, second, Some("başka")),
        Ok(second_folder.clone())
    );

    assert_eq!(
        CaseDocumentPaths::find_existing_directory(&docs, second).unwrap(),
        Some(second_folder.clone())
    );
    assert_eq!(
        CaseDocumentPaths::find_existing_directory(&docs, Uuid::new_v4()).unwrap(),
        None
    );

    // Untrusted case numbers are sanitized inside the root.
    for number in [
        "../../2026:3006?*",
        "   ",
        "2024/3006\\..\\outside",
        "<>:\"/\\|?*",
        "---",
        &"A".repeat(500),
    ] {
        let id = Uuid::new_v4();
        let folder = CaseDocumentPaths::get_directory(&docs, id, Some(number)).unwrap();
        assert_eq!(folder.parent().unwrap(), docs.as_path());
        let name = folder.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("Uzl.No."), "name={name}");
        assert!(!name.contains(".."), "name={name}");
        assert!(!name.chars().any(|c| "<>:\"/\\|?*".contains(c)), "name={name}");
        assert!(name.chars().count() <= 200, "name length {}", name.chars().count());
    }
    // Empty number falls back to "Numarasız" even when it is the first case in the root.
    let numereless_root = dir.path().join("numereless");
    let empty_num = CaseDocumentPaths::get_directory(&numereless_root, Uuid::new_v4(), None).unwrap();
    assert_eq!(empty_num.file_name().unwrap().to_string_lossy(), "Uzl.No.Numarasız");

    // Tampered mapping files are rejected without creating outside folders.
    let tampered_cases: Vec<&str> = vec![
        "{bozuk json",
        "[]",
        r#"{"11111111-1111-1111-1111-111111111111":"../outside"}"#,
        r#"{"11111111-1111-1111-1111-111111111111":"Uzl.No.iyi.","#,
        r#"{"00000000-0000-0000-0000-000000000000":"Uzl.No.iyi"}"#,
        r#"{"not-a-uuid":"Uzl.No.iyi"}"#,
        r#"{"11111111-1111-1111-1111-111111111111":123}"#,
        r#"{"11111111-1111-1111-1111-111111111111":"Uzl.No.Bir","22222222-2222-2222-2222-222222222222":"uzl.no.bir"}"#,
        r#"{"11111111-1111-1111-1111-111111111111":"Uzl.No.slash/child"}"#,
        r#"{"11111111-1111-1111-1111-111111111111":"Uzl.No.deneme "}"#,
        r#"{"11111111-1111-1111-1111-111111111111":"Uzl.No.deneme."}"#,
    ];
    for (index, content) in tampered_cases.iter().enumerate() {
        let root = dir.path().join(format!("tampered-{index}"));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(CaseDocumentPaths::MAPPING_FILE), content).unwrap();
        let target_id = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
        let result = CaseDocumentPaths::get_directory(&root, target_id, Some("2026/1"));
        assert!(result.is_err(), "tamper case {index} should fail: {content}");
        assert!(!root.join("..").join("outside").exists());
        assert_eq!(
            fs::read_to_string(root.join(CaseDocumentPaths::MAPPING_FILE)).unwrap(),
            *content,
            "tampered mapping must not be rewritten"
        );
        let entries: Vec<PathBuf> = fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.file_name().and_then(|n| n.to_str()) != Some(CaseDocumentPaths::MAPPING_FILE))
            .collect();
        assert!(entries.is_empty(), "no directories should be created for tamper {index}");
    }

    // find_existing_directory returns None for a stale valid mapping entry.
    let stale_root = dir.path().join("stale");
    fs::create_dir_all(&stale_root).unwrap();
    fs::write(
        stale_root.join(CaseDocumentPaths::MAPPING_FILE),
        r#"{"33333333-3333-3333-3333-333333333333":"Uzl.No.Yok"}"#,
    )
    .unwrap();
    let stale_id = Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap();
    assert_eq!(
        CaseDocumentPaths::find_existing_directory(&stale_root, stale_id).unwrap(),
        None
    );
}

#[cfg(windows)]
#[test]
fn junction_ancestors_are_rejected_for_folders_paths_and_probes() {
    use std::process::Command;

    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let redirect = dir.path().join("redirect");
    let status = Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&redirect)
        .arg(&outside)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "mklink failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let result = CaseDocumentPaths::get_directory(&redirect.join("Dosyalar"), Uuid::new_v4(), Some("2026/1"));
    assert!(result.is_err());
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
    assert!(reject_links(&redirect.join("Dosyalar")).is_err());
    assert!(Store::new(
        redirect.join("Veriler"),
        dir.path().join("normal-docs")
    )
    .is_err());
    assert!(fs::read_dir(&outside).unwrap().next().is_none());
}

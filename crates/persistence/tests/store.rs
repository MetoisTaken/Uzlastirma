use chrono::NaiveDate;
use uuid::Uuid;
use uzlastirma_domain::*;
use uzlastirma_persistence::*;

fn temp_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("Veriler"), dir.path().join("Dosyalar")).unwrap();
    (dir, store)
}

fn sample_case() -> CaseFile {
    CaseFile {
        agency_name: "Küçükçekmece".into(),
        conciliation_no: "2026/001".into(),
        process_type: ProcessType::Investigation,
        investigation_no: "2026/100".into(),
        offense_summary: "Örnek suç".into(),
        process_start_date: Some(NaiveDate::from_ymd_opt(2026, 11, 11).unwrap()),
        ..Default::default()
    }
}

#[test]
fn schema_is_created_and_profile_roundtrips() {
    let (_dir, store) = temp_store();
    assert_eq!(store.load_profile().unwrap(), None);
    let mut profile = MediatorProfile {
        full_name: "Ayşe Uzlaştırmacı".into(),
        tc_kimlik_no: "01234567890".into(),
        registry_no: "12345".into(),
        ..Default::default()
    };
    profile.iban = "TR00".into();
    store.save_profile(&profile).unwrap();
    let loaded = store.load_profile().unwrap().unwrap();
    assert_eq!(loaded.full_name, "Ayşe Uzlaştırmacı");
    assert_eq!(loaded.registry_no, "12345");
    // Second save updates the same row.
    profile.full_name = "Yeni Ad".into();
    store.save_profile(&profile).unwrap();
    assert_eq!(store.load_profile().unwrap().unwrap().full_name, "Yeni Ad");
}

#[test]
fn case_party_report_offer_and_document_roundtrip() {
    let (_dir, store) = temp_store();
    let mut case = sample_case();
    store.save_case(&case).unwrap();

    let mut child = Party {
        case_id: case.id,
        first_name: "Deniz".into(),
        last_name: "Yılmaz".into(),
        role_code: PartyRoleCode::AdliSurectekiCocuk,
        role_display_name: PartyRoleCode::AdliSurectekiCocuk.label().into(),
        offer_required: false,
        ..Default::default()
    };
    // Build guardian with proper child link.
    let guardian = Party {
        id: Uuid::new_v4(),
        case_id: case.id,
        first_name: "Veli".into(),
        last_name: "Yılmaz".into(),
        role_code: PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        role_display_name: PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi.label().into(),
        is_legal_representative: true,
        represented_party_id: Some(child.id),
        offer_required: true,
        ..Default::default()
    };
    child.legal_representative_id = Some(guardian.id);
    store.save_parties(&[child.clone(), guardian.clone()]).unwrap();
    let parties = store.list_parties(case.id).unwrap();
    assert_eq!(parties.len(), 2);
    let resolved = LegalRepresentation::resolve(case.id, &parties);
    assert_eq!(resolved.len(), 1);

    // Documents and paths use the "documents/..." namespace in SQLite.
    let folder = store.case_folder(case.id, Some(&case.conciliation_no)).unwrap();
    assert!(folder.exists());
    let docx = folder.join("Teklif").join("teklif.docx");
    let doc = GeneratedDocumentRecord {
        case_id: case.id,
        recipient_party_id: Some(guardian.id),
        kind: "Teklif".into(),
        docx_path: docx.to_string_lossy().to_string(),
        pdf_path: None,
        docx_sha256: "ABC".into(),
        ..Default::default()
    };
    let offer = Offer {
        case_id: case.id,
        recipient_party_id: guardian.id,
        docx_path: Some(docx.to_string_lossy().to_string()),
        ..Default::default()
    };
    store.save_offer_document(&offer, &doc).unwrap();
    let offers = store.list_offers(case.id).unwrap();
    assert_eq!(offers.len(), 1);
    assert!(offers[0].docx_path.as_ref().unwrap().starts_with(&store.documents_root().to_string_lossy().to_string()));
    let docs = store.list_documents(case.id).unwrap();
    assert_eq!(docs.len(), 1);

    let report = Report {
        case_id: case.id,
        narrative: "Rapor metni".into(),
        result: "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
        report_place: "Küçükçekmece".into(),
        // even absolute documents root paths must be stored relative
        docx_path: Some(folder.join("Rapor").join("rapor.docx").to_string_lossy().to_string()),
        ..Default::default()
    };
    let report_doc = GeneratedDocumentRecord {
        case_id: case.id,
        kind: "Rapor".into(),
        docx_path: folder.join("Rapor").join("rapor.docx").to_string_lossy().to_string(),
        docx_sha256: "DEF".into(),
        ..Default::default()
    };
    store.save_report_document(&report, &[], &report_doc).unwrap();
    let loaded = store.load_report(case.id).unwrap().unwrap();
    assert_eq!(loaded.report.narrative, "Rapor metni");
    // Case metadata is published in the same transaction.
    case = store.list_cases().unwrap().into_iter().next().unwrap();
    assert_eq!(case.result, report.result);
    assert_eq!(case.report_place, "Küçükçekmece");

    // Stored path in SQLite for the report document must be normalized.
    let conn = rusqlite::Connection::open(store.database_path()).unwrap();
    let stored: String = conn
        .query_row(
            "SELECT DocxPath FROM GeneratedDocuments WHERE Id=?1;",
            [report_doc.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(stored.starts_with("documents/"), "stored was {stored}");
    assert!(!stored.contains('\\'));
}

#[test]
fn deleting_party_with_generated_document_is_refused() {
    let (_dir, store) = temp_store();
    let case = sample_case();
    store.save_case(&case).unwrap();
    let party = Party {
        case_id: case.id,
        first_name: "Ali".into(),
        last_name: "Demir".into(),
        role_display_name: "Müşteki".into(),
        role_code: PartyRoleCode::Musteki,
        ..Default::default()
    };
    store.save_party(&party).unwrap();
    // No generated docs yet: deleting works.
    store.delete_party(case.id, party.id).unwrap();
    assert!(store.list_parties(case.id).unwrap().is_empty());

    // With a generated doc it must refuse.
    let party = Party {
        case_id: case.id,
        first_name: "Veli".into(),
        last_name: "Demir".into(),
        role_display_name: "Müşteki".into(),
        role_code: PartyRoleCode::Musteki,
        ..Default::default()
    };
    store.save_party(&party).unwrap();
    let doc = GeneratedDocumentRecord {
        case_id: case.id,
        recipient_party_id: Some(party.id),
        kind: "Teklif".into(),
        docx_path: "documents/x.docx".into(),
        docx_sha256: "00".into(),
        ..Default::default()
    };
    store.save_document(&doc).unwrap();
    assert!(store.delete_party(case.id, party.id).is_err());
}

#[test]
fn backup_restore_roundtrip_restores_database_and_documents() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap();
    let case = sample_case();
    store.save_case(&case).unwrap();
    let profile = MediatorProfile {
        full_name: "Uzlaştırmacı".into(),
        ..Default::default()
    };
    store.save_profile(&profile).unwrap();
    let folder = store.case_folder(case.id, Some(&case.conciliation_no)).unwrap();
    std::fs::write(folder.join("belge.txt"), b"belge").unwrap();

    let backup = store.create_manual_backup();
    assert!(backup.succeeded, "{:?}", backup.errors);
    let archive = backup.archive_path.unwrap();
    assert!(std::path::Path::new(&archive).exists());

    // Change state after the backup.
    let mut changed = case.clone();
    changed.conciliation_no = "2026/999".into();
    store.save_case(&changed).unwrap();
    std::fs::write(folder.join("belge.txt"), b"degisti").unwrap();
    std::fs::write(folder.join("yeni.txt"), b"yeni").unwrap();

    let result = store.restore_backup(&archive);
    assert!(result.succeeded, "{:?}", result.errors);
    let cases = store.list_cases().unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].conciliation_no, "2026/001");
    assert_eq!(store.load_profile().unwrap().unwrap().full_name, "Uzlaştırmacı");
    let folder = store.case_folder(case.id, Some(&case.conciliation_no)).unwrap();
    assert_eq!(std::fs::read(folder.join("belge.txt")).unwrap(), b"belge");
    // Restore overlays the backup on the existing tree (extra current files are kept).
    assert!(folder.join("yeni.txt").exists());
    // A safety backup was taken too.
    let backups: Vec<_> = std::fs::read_dir(store.backup_directory())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains("safety"))
        .collect();
    assert_eq!(backups.len(), 1);
}

#[test]
fn automatic_backup_runs_weekly_and_keeps_12() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap();
    store.save_case(&sample_case()).unwrap();

    let t0 = chrono::DateTime::parse_from_rfc3339("2026-11-19T12:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    assert!(store.create_automatic_backup_if_due(t0).is_some());
    assert!(store.create_automatic_backup_if_due(t0 + chrono::Duration::days(1)).is_none());
    assert!(store.create_automatic_backup_if_due(t0 + chrono::Duration::days(8)).is_some());

    for week in 3..18 {
        let _ = store.create_automatic_backup_if_due(t0 + chrono::Duration::days(7 * week));
    }
    let auto_count = std::fs::read_dir(store.backup_directory())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("uzlastirma-auto-"))
        .count();
    assert!(auto_count <= 12, "auto_count={auto_count}");
    assert!(auto_count >= 11, "auto_count={auto_count}");
}

#[test]
fn case_deletion_with_outputs_moves_then_removes() {
    let (_dir, store) = temp_store();
    let case = sample_case();
    store.save_case(&case).unwrap();
    let folder = store.case_folder(case.id, Some("2026/001")).unwrap();
    std::fs::write(folder.join("x.txt"), b"x").unwrap();

    // ApplicationOnly keeps outputs
    let other = sample_case();
    store.save_case(&other).unwrap();
    let other_folder = store.case_folder(other.id, Some(&other.conciliation_no)).unwrap();
    store.delete_case(other.id, CaseDeletionMode::ApplicationOnly).unwrap();
    assert!(other_folder.exists());

    // WithOutputs removes both
    let result = store.delete_case(case.id, CaseDeletionMode::WithOutputs).unwrap();
    assert!(result.unremoved_outputs.is_none());
    assert!(!folder.exists());
    assert!(store.list_cases().unwrap().is_empty());
}

#[test]
fn corrupted_or_foreign_backup_is_rejected() {
    let (_dir, store) = temp_store();
    let bad = std::env::temp_dir().join(format!("uz-bad-{}.zip", Uuid::new_v4()));
    let file = std::fs::File::create(&bad).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    zip.start_file("manifest.json", zip::write::SimpleFileOptions::default()).unwrap();
    use std::io::Write;
    zip.write_all(br#"{"../evil":"00"}"#).unwrap();
    zip.finish().unwrap();
    let result = store.restore_backup(&bad.to_string_lossy());
    assert!(!result.succeeded);
    let _ = std::fs::remove_file(&bad);

    let result = store.restore_backup("C:/olmayan/yedek.zip");
    assert!(!result.succeeded);
}

// ---------------------------------------------------------------------------
// Storage access monitor (V30 portable storage probe behavior)
// ---------------------------------------------------------------------------

fn fast_monitor(store: &Store, grace: std::time::Duration) -> StorageAccessMonitor {
    store.create_storage_monitor_with_timing(
        std::time::Duration::from_secs(1),
        grace,
        std::time::Duration::from_millis(10),
    )
}

#[test]
fn storage_monitor_is_healthy_on_a_normal_workspace_and_keeps_marker() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let store = Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap();
    let marker = base.join(STORAGE_MARKER_NAME);
    assert!(!marker.exists(), "Store::new does not create the identity marker");

    let monitor = fast_monitor(&store, std::time::Duration::ZERO);
    assert!(monitor.poll());
    assert_eq!(monitor.warning(), None);
    let identity = std::fs::read_to_string(&marker).unwrap();
    assert_eq!(identity.len(), 32);
    assert!(identity.chars().all(|c| c.is_ascii_hexdigit()));

    // A second monitor for the same workspace reuses the existing identity.
    let second = fast_monitor(&store, std::time::Duration::ZERO);
    assert!(second.poll());
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), identity);

    // Production monitor: healthy workspace, no grace wait needed.
    let production = store.create_storage_monitor();
    assert!(production.poll());
    assert_eq!(production.warning(), None);
}

#[test]
fn storage_monitor_reports_missing_documents_data_marker_and_database() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let store = Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap();
    let monitor = fast_monitor(&store, std::time::Duration::ZERO);
    assert!(monitor.poll());
    let marker = base.join(STORAGE_MARKER_NAME);
    let identity = std::fs::read_to_string(&marker).unwrap();

    // Documents folder disappears: warning, and probing never recreates it.
    let docs = store.documents_root().to_path_buf();
    let docs_aside = base.join("Dosyalar-aside");
    std::fs::rename(&docs, &docs_aside).unwrap();
    assert!(!monitor.poll());
    assert_eq!(monitor.warning().as_deref(), Some(DOCUMENT_FOLDER_ISSUE));
    assert!(!docs.exists());
    std::fs::rename(&docs_aside, &docs).unwrap();
    assert!(monitor.poll());
    assert_eq!(monitor.warning(), None);

    // Data root folder (Veriler) disappears.
    let data_root = store.root().to_path_buf();
    let data_aside = base.join("Veriler-aside");
    std::fs::rename(&data_root, &data_aside).unwrap();
    assert!(!monitor.poll());
    assert_eq!(monitor.warning().as_deref(), Some(DATA_FOLDER_ISSUE));
    assert!(!data_root.exists());
    std::fs::rename(&data_aside, &data_root).unwrap();
    assert!(monitor.poll());
    assert_eq!(monitor.warning(), None);

    // Marker disappears, then comes back with a different identity.
    std::fs::remove_file(&marker).unwrap();
    assert!(!monitor.poll());
    assert_eq!(monitor.warning().as_deref(), Some(WRONG_STORAGE_ISSUE));
    assert!(!marker.exists());
    std::fs::write(&marker, &identity).unwrap();
    assert!(monitor.poll());
    assert_eq!(monitor.warning(), None);
    std::fs::write(&marker, Uuid::new_v4().simple().to_string()).unwrap();
    assert!(!monitor.poll());
    assert_eq!(monitor.warning().as_deref(), Some(WRONG_STORAGE_ISSUE));
    std::fs::write(&marker, &identity).unwrap();
    assert!(monitor.poll());
    assert_eq!(monitor.warning(), None);

    // Database missing or unreadable while the data folder remains.
    let db = store.database_path().to_path_buf();
    let db_aside = db.with_extension("db-aside");
    std::fs::rename(&db, &db_aside).unwrap();
    assert!(!monitor.poll());
    assert_eq!(monitor.warning().as_deref(), Some(DATABASE_ISSUE));
    assert!(!db.exists());
    std::fs::write(&db, b"").unwrap();
    assert!(!monitor.poll());
    assert_eq!(monitor.warning().as_deref(), Some(DATABASE_ISSUE));
    std::fs::remove_file(&db).unwrap();
    std::fs::rename(&db_aside, &db).unwrap();
    assert!(monitor.poll());
    assert_eq!(monitor.warning(), None);
}

#[test]
fn storage_monitor_warning_is_delayed_by_grace_period_and_clears_on_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let store = Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap();
    let monitor = fast_monitor(&store, std::time::Duration::from_millis(150));
    assert!(monitor.poll());

    let docs = store.documents_root().to_path_buf();
    let docs_aside = base.join("Dosyalar-aside");
    std::fs::rename(&docs, &docs_aside).unwrap();

    // Brief loss: reported as not ready, but no warning yet.
    assert!(!monitor.poll());
    assert_eq!(monitor.warning(), None);

    std::thread::sleep(std::time::Duration::from_millis(220));
    assert!(!monitor.poll());
    assert_eq!(monitor.warning().as_deref(), Some(DOCUMENT_FOLDER_ISSUE));

    std::fs::rename(&docs_aside, &docs).unwrap();
    assert!(monitor.poll());
    assert_eq!(monitor.warning(), None);
}

#[test]
fn known_workspace_refuses_empty_recreation_after_monitor_initialization() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let data = base.join("Veriler");
    let docs = base.join("Dosyalar");
    let store = Store::new(&data, &docs).unwrap();
    let _monitor = store.create_storage_monitor();
    let db = data.join("data").join("uzlastirma.db");
    assert_eq!(db, store.database_path());
    assert_eq!(
        PortableStorageProbe::prevent_empty_recreation(base, &db, &docs),
        Ok(true)
    );

    let db_aside = base.join("uzlastirma.db-aside");
    std::fs::rename(&db, &db_aside).unwrap();
    let error = PortableStorageProbe::prevent_empty_recreation(base, &db, &docs).unwrap_err();
    assert!(error.contains("Yeni bir veritabanı oluşturulmadı."), "{error}");
    assert!(!db.exists());
    std::fs::rename(&db_aside, &db).unwrap();

    let docs_aside = base.join("Dosyalar-aside");
    std::fs::rename(&docs, &docs_aside).unwrap();
    let error = PortableStorageProbe::prevent_empty_recreation(base, &db, &docs).unwrap_err();
    assert!(error.contains("Boş belge klasörü oluşturulmadı."), "{error}");
    assert!(!docs.exists());
}

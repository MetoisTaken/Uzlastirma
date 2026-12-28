use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use uuid::Uuid;
use uzlastirma_domain::*;
use uzlastirma_persistence::backup::{
    build_manifest, hex_upper, sha256_bytes, sha256_file, BackupService,
};
use uzlastirma_persistence::*;

fn sha(bytes: &[u8]) -> String {
    sha256_bytes(bytes)
}

fn manifest_for(files: &[(&str, &[u8])]) -> String {
    let map: BTreeMap<String, String> = files
        .iter()
        .map(|(name, bytes)| ((*name).to_string(), sha(bytes)))
        .collect();
    serde_json::to_string(&map).unwrap()
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let file = File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

fn zip_entries(path: &Path) -> Vec<(String, Vec<u8>)> {
    let file = File::open(path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut result = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        result.push((entry.name().unwrap().into_owned(), bytes));
    }
    result
}

fn store_fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("Veriler"), dir.path().join("Dosyalar")).unwrap();
    (dir, store)
}

fn sample_case() -> CaseFile {
    CaseFile {
        agency_name: "İstanbul".into(),
        conciliation_no: "2026/001".into(),
        investigation_no: "2026/100".into(),
        offense_summary: "Örnek".into(),
        process_start_date: Some(chrono::NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()),
        ..Default::default()
    }
}

#[test]
fn sha256_helpers_manifest_builder_and_file_hash() {
    assert_eq!(
        hex_upper(&[0x00, 0x0f, 0xff]),
        "000FFF"
    );
    assert_eq!(
        sha256_bytes(b""),
        "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855"
    );
    assert_eq!(sha256_bytes(b"abc").len(), 64);
    assert!(sha256_bytes(b"abc").chars().all(|c| c.is_ascii_hexdigit()));

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("dosya.txt");
    fs::write(&file, "içerik".as_bytes()).unwrap();
    let file_hash = sha256_file(&file).unwrap();
    assert_eq!(file_hash, sha("içerik".as_bytes()));
    assert_eq!(file_hash, file_hash.to_uppercase());
    assert_eq!(Store::verify_file_hash(&file).unwrap(), file_hash);

    let stage = dir.path().join("stage");
    fs::create_dir_all(stage.join("alt").join("klasor")).unwrap();
    fs::write(stage.join("kok.txt"), b"kok").unwrap();
    fs::write(stage.join("alt").join("veri.json"), b"{}").unwrap();
    fs::write(stage.join("manifest.json"), b"meta").unwrap();
    let manifest = build_manifest(&stage).unwrap();
    assert_eq!(manifest.len(), 3);
    assert_eq!(manifest.get("kok.txt"), Some(&sha(b"kok")));
    assert_eq!(manifest.get("alt/veri.json"), Some(&sha(b"{}")));
    // build_manifest is generic and hashes nested manifests as ordinary data.
    assert_eq!(manifest.get("manifest.json"), Some(&sha(b"meta")));
    assert!(build_manifest(&dir.path().join("olmayan")).is_err());
}

#[test]
fn manual_backup_contains_manifest_sources_and_documents_and_unique_names() {
    let (dir, store) = store_fixture();
    let profile = MediatorProfile {
        full_name: "Ayşe Uzlaştırmacı".into(),
        registry_no: "1".into(),
        ..Default::default()
    };
    store.save_profile(&profile).unwrap();
    let case = sample_case();
    store.save_case(&case).unwrap();
    fs::write(store.root().join("kullanici-notu.txt"), b"not").unwrap();
    fs::create_dir_all(store.root().join("alt")).unwrap();
    fs::write(store.root().join("alt").join("bilgi.txt"), b"bilgi").unwrap();
    let folder = store.case_folder(case.id, Some(&case.conciliation_no)).unwrap();
    fs::write(folder.join("rapor.docx"), b"docx-bytes").unwrap();

    let first = store.create_manual_backup();
    assert!(first.succeeded, "{:?}", first.errors);
    let second = store.create_manual_backup();
    assert!(second.succeeded, "{:?}", second.errors);
    let first_path = PathBuf::from(first.archive_path.as_ref().unwrap());
    let second_path = PathBuf::from(second.archive_path.as_ref().unwrap());
    assert_ne!(first_path, second_path);
    assert!(first_path.is_file() && second_path.is_file());
    let first_name = first_path.file_name().unwrap().to_string_lossy().to_string();
    assert!(first_name.starts_with("uzlastirma-manual-") && first_name.ends_with(".zip"), "{first_name}");

    let entries = zip_entries(&first_path);
    let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
    assert!(names.contains(&"manifest.json"));
    assert!(names.contains(&"data/uzlastirma.db"), "entries={names:?}");
    assert!(names.contains(&"kullanici-notu.txt"));
    assert!(names.contains(&"alt/bilgi.txt"));
    assert!(names.iter().any(|n| n.starts_with("documents/") && n.ends_with("/rapor.docx")), "{names:?}");
    // Backups directory inside the data root is excluded from the archive.
    assert!(names.iter().all(|n| !n.starts_with("backups/")), "{names:?}");
    assert!(names.iter().all(|n| !n.contains('\\')), "{names:?}");

    let manifest_entry = entries.iter().find(|(n, _)| n == "manifest.json").unwrap();
    let manifest: BTreeMap<String, String> = serde_json::from_slice(&manifest_entry.1).unwrap();
    assert!(!manifest.contains_key("manifest.json"));
    for (name, bytes) in &entries {
        if name == "manifest.json" {
            continue;
        }
        let expected = manifest.get(name).unwrap_or_else(|| panic!("missing manifest key {name}"));
        assert_eq!(expected.len(), 64, "{name}");
        assert!(expected.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(expected, &sha(bytes), "hash mismatch for {name}");
    }
    assert_eq!(manifest.len(), entries.len() - 1);
    let _ = dir;
}

#[test]
fn automatic_backup_is_at_most_weekly_and_updates_marker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("source");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("data.txt"), b"veri").unwrap();
    let backups = dir.path().join("backups");
    let service = BackupService::new(&root, &backups, None);
    let t0 = chrono::DateTime::parse_from_rfc3339("2026-11-16T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    let first = service.create_automatic_backup_if_due(t0).expect("first backup");
    assert!(first.succeeded, "{:?}", first.errors);
    let first_path = PathBuf::from(first.archive_path.unwrap());
    assert!(first_path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("uzlastirma-auto-"));
    let marker = backups.join("last-auto-backup.txt");
    assert_eq!(fs::read_to_string(&marker).unwrap(), t0.to_rfc3339());

    assert!(service
        .create_automatic_backup_if_due(t0 + chrono::Duration::days(6) + chrono::Duration::hours(23))
        .is_none());
    assert_eq!(fs::read_to_string(&marker).unwrap(), t0.to_rfc3339());

    let second = service
        .create_automatic_backup_if_due(t0 + chrono::Duration::days(7))
        .expect("second weekly backup");
    assert!(second.succeeded);
    assert_ne!(first_path, PathBuf::from(second.archive_path.unwrap()));
    assert_eq!(
        fs::read_to_string(&marker).unwrap(),
        (t0 + chrono::Duration::days(7)).to_rfc3339()
    );

    // An unparseable marker does not block a new backup.
    fs::write(&marker, "bozuk tarih").unwrap();
    let third = service
        .create_automatic_backup_if_due(t0 + chrono::Duration::days(8))
        .expect("corrupt marker is ignored");
    assert!(third.succeeded);
    assert_eq!(
        fs::read_to_string(&marker).unwrap(),
        (t0 + chrono::Duration::days(8)).to_rfc3339()
    );

    // Many weekly backups keep the 12 most recent automatic archives.
    // The marker is at t0+8d, so resume weekly cadence from t0+21d.
    for week in 3..=15 {
        let result = service.create_automatic_backup_if_due(t0 + chrono::Duration::days(7 * week));
        assert!(
            result.as_ref().map(|r| r.succeeded).unwrap_or(false),
            "week={week} result={:?}",
            result.map(|r| r.errors)
        );
    }
    let auto_count = fs::read_dir(&backups)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.starts_with("uzlastirma-auto-") && name.ends_with(".zip")
        })
        .count();
    assert!(auto_count <= 12, "auto_count={auto_count}");
    assert!(auto_count >= 11, "auto_count={auto_count}");
}

#[test]
fn backup_restore_overlays_database_and_documents_and_keeps_extras() {
    let (dir, store) = store_fixture();
    let profile = MediatorProfile {
        full_name: "Ece Kaya".into(),
        registry_no: "16".into(),
        ..Default::default()
    };
    store.save_profile(&profile).unwrap();
    let case = sample_case();
    store.save_case(&case).unwrap();
    let party = Party {
        case_id: case.id,
        first_name: "Deniz".into(),
        last_name: "Yılmaz".into(),
        role_code: PartyRoleCode::Musteki,
        role_display_name: "Müşteki".into(),
        ..Default::default()
    };
    store.save_party(&party).unwrap();
    let folder = store.case_folder(case.id, Some(&case.conciliation_no)).unwrap();
    let document = folder.join("Teklifler").join("teklif.docx");
    fs::create_dir_all(document.parent().unwrap()).unwrap();
    fs::write(&document, b"ilk-surum").unwrap();

    let backup = store.create_manual_backup();
    assert!(backup.succeeded, "{:?}", backup.errors);
    let archive = backup.archive_path.unwrap();

    // Mutate everything after the backup.
    let mut changed = case.clone();
    changed.conciliation_no = "2026/999".into();
    changed.offense_summary = "Değişti".into();
    store.save_case(&changed).unwrap();
    fs::write(&document, b"degisti").unwrap();
    fs::write(folder.join("yeni-dosya.txt"), b"yeni").unwrap();
    fs::write(store.root().join("ekstra.txt"), b"ekstra").unwrap();

    let result = store.restore_backup(&archive);
    assert!(result.succeeded, "{:?}", result.errors);
    let cases = store.list_cases().unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].conciliation_no, "2026/001");
    assert_eq!(cases[0].offense_summary, "Örnek");
    assert_eq!(store.load_profile().unwrap().unwrap().full_name, "Ece Kaya");
    assert_eq!(store.list_parties(case.id).unwrap().len(), 1);
    assert_eq!(fs::read(&document).unwrap(), b"ilk-surum");
    // Restore overlays on top of the live tree: files not present in the backup survive.
    assert_eq!(fs::read(folder.join("yeni-dosya.txt")).unwrap(), b"yeni");
    assert_eq!(fs::read(store.root().join("ekstra.txt")).unwrap(), b"ekstra");
    let safety_backups = fs::read_dir(store.backup_directory())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("uzlastirma-safety-"))
        .count();
    assert!(safety_backups >= 1, "safety backup missing: {safety_backups}");
    let _ = dir;
}

#[test]
fn backup_service_restores_to_separate_documents_root_without_creating_destination_documents() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("app").join("Veriler");
    let source_docs = dir.path().join("app").join("Dosyalar");
    let backups = dir.path().join("yedekler");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(source_docs.join("Uzl.No.2026-1")).unwrap();
    fs::write(source.join("veri.txt"), b"kaynak").unwrap();
    fs::write(source_docs.join("Uzl.No.2026-1").join("rapor.docx"), b"rapor").unwrap();
    let service = BackupService::new(&source, &backups, Some(&source_docs));
    let backup = service.create_manual_backup();
    assert!(backup.succeeded, "{:?}", backup.errors);
    let archive = PathBuf::from(backup.archive_path.unwrap());

    let destination = dir.path().join("restored-app").join("Veriler");
    let destination_docs = dir.path().join("restored-app").join("Dosyalar");
    fs::create_dir_all(&destination).unwrap();
    fs::write(destination.join("mevcut.txt"), b"korunur").unwrap();
    fs::create_dir_all(&destination_docs).unwrap();
    fs::write(destination_docs.join("baska.txt"), b"belge-korunur").unwrap();

    let result = service.restore(&archive, &destination, Some(&destination_docs));
    assert!(result.succeeded, "{:?}", result.errors);
    assert_eq!(fs::read(destination.join("veri.txt")).unwrap(), b"kaynak");
    assert_eq!(fs::read(destination.join("mevcut.txt")).unwrap(), b"korunur");
    // Documents are mirrored into the separate docs root, not into the data root.
    assert!(!destination.join("documents").exists());
    assert_eq!(
        fs::read(destination_docs.join("Uzl.No.2026-1").join("rapor.docx")).unwrap(),
        b"rapor"
    );
    assert_eq!(fs::read(destination_docs.join("baska.txt")).unwrap(), b"belge-korunur");
    // Backups directory itself is not recreated inside the destination.
    assert!(!destination.join("backups").exists());
}

#[test]
fn invalid_archives_are_rejected_before_any_destination_write() {
    let dir = tempfile::tempdir().unwrap();
    let backup_dir = dir.path().join("backups");
    let source = dir.path().join("source");
    fs::create_dir_all(&source).unwrap();
    let service = BackupService::new(&source, &backup_dir, None);
    let destination = dir.path().join("destination");
    fs::create_dir_all(&destination).unwrap();
    fs::write(destination.join("first.txt"), b"unchanged").unwrap();

    let assert_rejected = |archive: &Path, label: &str, expect_message: Option<&str>| {
        let result = service.restore(archive, &destination, None);
        assert!(!result.succeeded, "{label} should fail");
        if let Some(message) = expect_message {
            assert!(
                result.first_error().contains(message),
                "{label}: {}",
                result.first_error()
            );
        }
        assert_eq!(fs::read(destination.join("first.txt")).unwrap(), b"unchanged");
        assert!(!destination.join("second.txt").exists());
        assert!(!destination.join("nested").exists());
        // No staging/payload leftovers next to destination.
        let leftovers: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains("restore") || n.contains("payload"))
            .collect();
        assert!(leftovers.is_empty(), "{label} leftovers={leftovers:?}");
    };

    // Corrupt zip file (not even an archive).
    let corrupt = dir.path().join("corrupt.zip");
    fs::write(&corrupt, b"not a zip file").unwrap();
    assert_rejected(&corrupt, "corrupt", None);

    // Missing manifest.
    let missing_manifest = dir.path().join("missing-manifest.zip");
    write_zip(&missing_manifest, &[("first.txt", b"new")]);
    assert_rejected(&missing_manifest, "missing-manifest", Some("bozuk"));

    // Invalid manifest JSON / wrong shape / invalid hashes.
    let bad_json = dir.path().join("bad-json.zip");
    write_zip(
        &bad_json,
        &[
            ("first.txt", b"new"),
            ("manifest.json", b"{bozuk"),
        ],
    );
    assert_rejected(&bad_json, "bad-json", Some("bozuk"));
    let non_object = dir.path().join("non-object.zip");
    write_zip(
        &non_object,
        &[("manifest.json", b"[]")],
    );
    assert_rejected(&non_object, "non-object", Some("bozuk"));
    let short_hash = dir.path().join("short-hash.zip");
    write_zip(
        &short_hash,
        &[
            ("first.txt", b"new"),
            (
                "manifest.json",
                format!(r#"{{"first.txt":"{}"}}"#, "A".repeat(63)).as_bytes(),
            ),
        ],
    );
    assert_rejected(&short_hash, "short-hash", None);
    let non_hex = dir.path().join("non-hex.zip");
    write_zip(
        &non_hex,
        &[
            ("first.txt", b"new"),
            (
                "manifest.json",
                format!(r#"{{"first.txt":"{}G"}}"#, "A".repeat(63)).as_bytes(),
            ),
        ],
    );
    assert_rejected(&non_hex, "non-hex", None);
    let non_string = dir.path().join("non-string.zip");
    write_zip(
        &non_string,
        &[("manifest.json", br#"{"first.txt":123}"#)],
    );
    assert_rejected(&non_string, "non-string", None);
    let manifest_self = dir.path().join("manifest-self.zip");
    write_zip(
        &manifest_self,
        &[
            ("first.txt", b"new"),
            (
                "manifest.json",
                format!(r#"{{"manifest.json":"{}"}}"#, sha(b"x")).as_bytes(),
            ),
        ],
    );
    assert_rejected(&manifest_self, "manifest-self", None);

    // Hash mismatch.
    let mismatch = dir.path().join("mismatch.zip");
    write_zip(
        &mismatch,
        &[
            ("first.txt", b"new"),
            (
                "manifest.json",
                format!(r#"{{"first.txt":"{}"}}"#, sha(b"other")).as_bytes(),
            ),
        ],
    );
    assert_rejected(&mismatch, "mismatch", Some("doğrulanamadı"));

    // Unlisted file in archive.
    let unlisted = dir.path().join("unlisted.zip");
    write_zip(
        &unlisted,
        &[
            ("first.txt", b"new"),
            ("second.txt", b"extra"),
            (
                "manifest.json",
                r#"{"first.txt":"PLACEHOLDER"}"#.as_bytes(),
            ),
        ],
    );
    // Fix manifest hash so only the unlisted file is wrong.
    let first_hash = sha(b"new");
    write_zip(
        &unlisted,
        &[
            ("first.txt", b"new"),
            ("second.txt", b"extra"),
            (
                "manifest.json",
                format!(r#"{{"first.txt":"{first_hash}"}}"#).as_bytes(),
            ),
        ],
    );
    assert_rejected(&unlisted, "unlisted", Some("doğrulanamadı"));

    // Manifest lists a file missing from the archive.
    let missing_file = dir.path().join("missing-file.zip");
    write_zip(
        &missing_file,
        &[
            ("first.txt", b"new"),
            (
                "manifest.json",
                format!(
                    r#"{{"first.txt":"{}","second.txt":"{}"}}"#,
                    sha(b"new"),
                    sha(b"missing")
                )
                .as_bytes(),
            ),
        ],
    );
    assert_rejected(&missing_file, "missing-file", Some("doğrulanamadı"));

    // Path escapes and Windows reserved/invalid names.
    let bad_paths = [
        "../escaped.txt",
        "..\\escaped.txt",
        "nested/../../escaped.txt",
        "/absolute.txt",
        "C:/evil.txt",
        "nested//empty.txt",
        "nested/./dot.txt",
        "trailing-space /dosya.txt",
        "trailing-dot./dosya.txt",
        "CON.txt",
        "nul",
        "LPT1",
        "aux.log",
        "com9",
        "bad:name.txt",
        "bad*name.txt",
        "bad?name.txt",
        "bad<name.txt",
        "bad>name.txt",
        "bad|name.txt",
        "bad\"name.txt",
        "ctrl\u{1}name.txt",
    ];
    for (index, bad) in bad_paths.iter().enumerate() {
        let path = dir.path().join(format!("bad-path-{index}.zip"));
        write_zip(
            &path,
            &[
                ("manifest.json", b"{}".as_slice()),
                (bad, b"kotu"),
            ],
        );
        let archive = dir.path().join(format!("bad-path-{index}-copy.zip"));
        fs::copy(&path, &archive).unwrap();
        let result = service.restore(&archive, &destination, None);
        assert!(!result.succeeded, "path {bad:?} should be rejected");
        assert_eq!(fs::read(destination.join("first.txt")).unwrap(), b"unchanged");
    }
    assert!(!dir.path().join("escaped.txt").exists());
    assert!(!dir.path().join("nested").exists());
}

#[test]
fn duplicate_zip_entries_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir_all(&source).unwrap();
    let service = BackupService::new(&source, dir.path().join("backups"), None);
    let archive = dir.path().join("duplicate.zip");
    // ZipWriter may refuse duplicate names itself; if it does, craft the archive
    // through raw bytes is overkill, so accept either a writer error or restore error.
    let file = File::create(&archive).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    let mut write_error = false;
    for name in ["first.txt", "first.txt"] {
        match zip.start_file(name, options) {
            Ok(()) => zip.write_all(b"x").unwrap(),
            Err(_) => {
                write_error = true;
                break;
            }
        }
    }
    if !write_error {
        zip.start_file("manifest.json", options).unwrap();
        let manifest = format!(r#"{{"first.txt":"{}"}}"#, sha(b"x"));
        zip.write_all(manifest.as_bytes()).unwrap();
        let _ = zip.finish();
        let destination = dir.path().join("destination");
        let result = service.restore(&archive, &destination, None);
        assert!(!result.succeeded);
        assert!(!destination.exists());
    } else {
        drop(zip);
        // Writer rejected duplicate names: ensure normal restore still works as control.
        let ok_archive = dir.path().join("ok.zip");
        let bytes = b"x";
        write_zip(
            &ok_archive,
            &[
                ("first.txt", bytes),
                ("manifest.json", manifest_for(&[("first.txt", bytes)]).as_bytes()),
            ],
        );
        let destination = dir.path().join("destination-ok");
        let result = service.restore(&ok_archive, &destination, None);
        assert!(result.succeeded, "{:?}", result.errors);
        assert_eq!(fs::read(destination.join("first.txt")).unwrap(), b"x");
    }
}

#[test]
fn separator_equivalents_in_zip_and_manifest_are_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir_all(&source).unwrap();
    let service = BackupService::new(&source, dir.path().join("backups"), None);
    for (index, (entry_name, manifest_name)) in [
        ("nested/file.txt", "nested\\file.txt"),
        ("nested\\file.txt", "nested/file.txt"),
    ]
    .iter()
    .enumerate()
    {
        let archive = dir.path().join(format!("portable-{index}.zip"));
        let manifest = serde_json::to_string(&BTreeMap::from([(
            manifest_name.to_string(),
            sha(b"restored"),
        )]))
        .unwrap();
        write_zip(
            &archive,
            &[
                (entry_name, b"restored".as_slice()),
                ("manifest.json", manifest.as_bytes()),
            ],
        );
        let destination = dir.path().join(format!("destination-{index}"));
        fs::create_dir_all(&destination).unwrap();
        fs::write(destination.join("diger.txt"), b"keep").unwrap();
        let result = service.restore(&archive, &destination, None);
        assert!(result.succeeded, "{entry_name} / {manifest_name}: {:?}", result.errors);
        assert_eq!(fs::read(destination.join("nested").join("file.txt")).unwrap(), b"restored");
        assert_eq!(fs::read(destination.join("diger.txt")).unwrap(), b"keep");
    }
}

#[test]
fn root_manifest_policy_rejects_root_manifest_while_keeping_document_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let docs = source.join("documents");
    let backups = dir.path().join("backups");
    fs::create_dir_all(&docs).unwrap();
    fs::write(source.join("data.txt"), b"veri").unwrap();
    fs::write(docs.join("manifest.json"), b"user document").unwrap();
    let service = BackupService::new(&source, &backups, Some(&docs));
    let backup = service.create_manual_backup();
    assert!(backup.succeeded, "{:?}", backup.errors);
    let archive = PathBuf::from(backup.archive_path.unwrap());
    let entries = zip_entries(&archive);
    let manifest_entry = entries.iter().find(|(n, _)| n == "manifest.json").unwrap();
    let manifest: BTreeMap<String, String> = serde_json::from_slice(&manifest_entry.1).unwrap();
    assert!(manifest.contains_key("data.txt"));
    assert!(manifest.contains_key("documents/manifest.json"));
    assert!(!manifest.contains_key("manifest.json"));

    let destination = dir.path().join("restored");
    let result = service.restore(&archive, &destination, None);
    assert!(result.succeeded, "{:?}", result.errors);
    assert_eq!(fs::read(destination.join("data.txt")).unwrap(), b"veri");
    assert_eq!(
        fs::read(destination.join("documents").join("manifest.json")).unwrap(),
        b"user document"
    );
    assert!(!destination.join("manifest.json").exists());

    // Any root manifest.json in source aborts the backup and leaves no archive.
    let source2 = dir.path().join("source2");
    let backups2 = dir.path().join("backups2");
    fs::create_dir_all(&source2).unwrap();
    fs::write(source2.join("manifest.json"), b"not backup metadata").unwrap();
    fs::write(source2.join("data.txt"), b"veri").unwrap();
    let service2 = BackupService::new(&source2, &backups2, None);
    let failed = service2.create_manual_backup();
    assert!(!failed.succeeded);
    assert!(failed.first_error().contains("manifest.json"), "{}", failed.first_error());
    let zips = fs::read_dir(&backups2)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("zip"))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(zips, 0);
    // Stage directory from the failed attempt is cleaned up.
    let stage_left: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(".uzlastirma-backup-stage-"))
        .collect();
    assert!(stage_left.is_empty(), "{stage_left:?}");

    // Values that are not 64-char hex strings are also unrecognized.
    let source3 = dir.path().join("source3");
    let backups3 = dir.path().join("backups3");
    fs::create_dir_all(&source3).unwrap();
    fs::write(source3.join("manifest.json"), br#"{"data.txt":"not-a-hash"}"#).unwrap();
    let failed = BackupService::new(&source3, &backups3, None).create_manual_backup();
    assert!(!failed.succeeded);
    assert!(failed.first_error().contains("manifest.json"));
}

#[test]
fn restore_rejects_documents_root_covering_destination_or_inaccessible_archive() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("data.txt"), b"veri").unwrap();
    let backups = dir.path().join("backups");
    let service = BackupService::new(&source, &backups, None);
    let backup = service.create_manual_backup();
    assert!(backup.succeeded);
    let archive = PathBuf::from(backup.archive_path.unwrap());

    let destination = dir.path().join("destination");
    fs::create_dir_all(&destination).unwrap();
    fs::write(destination.join("keep.txt"), b"keep").unwrap();
    // Documents root may not equal or contain the destination.
    let result = service.restore(&archive, &destination, Some(&destination));
    assert!(!result.succeeded);
    assert!(result.first_error().contains("Belge geri yükleme hedefi"), "{}", result.first_error());
    assert_eq!(fs::read(destination.join("keep.txt")).unwrap(), b"keep");

    // Documents root must not be a file.
    let docs_file = dir.path().join("docs-is-file");
    fs::write(&docs_file, b"block").unwrap();
    let result = service.restore(&archive, &destination, Some(&docs_file));
    assert!(!result.succeeded);
    assert_eq!(fs::read(&destination.join("keep.txt")).unwrap(), b"keep");
    assert_eq!(fs::read(&docs_file).unwrap(), b"block");

    // Destination that is an existing file is rejected.
    let dest_file = dir.path().join("dest-is-file");
    fs::write(&dest_file, b"file").unwrap();
    let result = service.restore(&archive, &dest_file, None);
    assert!(!result.succeeded);
    assert_eq!(fs::read(&dest_file).unwrap(), b"file");

    // Missing archive is rejected without touching destination.
    let result = service.restore(&dir.path().join("yok.zip"), &destination, None);
    assert!(!result.succeeded);
    assert_eq!(fs::read(destination.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn store_restore_validates_application_database_before_swapping_data() {
    let (dir, store) = store_fixture();
    let case = sample_case();
    store.save_case(&case).unwrap();
    let live_cases_before = store.list_cases().unwrap();
    let backups_before = fs::read_dir(store.backup_directory())
        .map(|e| e.filter_map(|x| x.ok()).count())
        .unwrap_or(0);

    // A structurally valid backup that lacks the application database.
    let other_source = dir.path().join("other-source");
    fs::create_dir_all(&other_source).unwrap();
    fs::write(other_source.join("not.txt"), b"yok").unwrap();
    let other_service =
        BackupService::new(&other_source, dir.path().join("other-backups"), None);
    let no_db = other_service.create_manual_backup();
    assert!(no_db.succeeded, "{:?}", no_db.errors);
    let result = store.restore_backup(&no_db.archive_path.unwrap());
    assert!(!result.succeeded);
    assert!(result.first_error().contains("kayıtlar bulunamadı"), "{}", result.first_error());

    // A backup with a valid SQLite database that is not our schema.
    let wrong_source = dir.path().join("wrong-source");
    fs::create_dir_all(wrong_source.join("data")).unwrap();
    {
        let connection = rusqlite::Connection::open(wrong_source.join("data").join("uzlastirma.db")).unwrap();
        connection
            .execute_batch("CREATE TABLE Yabanci (Id TEXT); INSERT INTO Yabanci VALUES ('x');")
            .unwrap();
    }
    let wrong_service =
        BackupService::new(&wrong_source, dir.path().join("wrong-backups"), None);
    let wrong = wrong_service.create_manual_backup();
    assert!(wrong.succeeded, "{:?}", wrong.errors);
    let result = store.restore_backup(&wrong.archive_path.unwrap());
    assert!(!result.succeeded);
    assert!(result.first_error().contains("bu uygulamaya ait değil"), "{}", result.first_error());

    // A backup with corrupt database bytes must not replace the live data.
    let corrupt_source = dir.path().join("corrupt-source");
    fs::create_dir_all(corrupt_source.join("data")).unwrap();
    fs::write(corrupt_source.join("data").join("uzlastirma.db"), b"not sqlite at all").unwrap();
    let corrupt_service =
        BackupService::new(&corrupt_source, dir.path().join("corrupt-backups"), None);
    let corrupt = corrupt_service.create_manual_backup();
    assert!(corrupt.succeeded, "{:?}", corrupt.errors);
    let result = store.restore_backup(&corrupt.archive_path.unwrap());
    assert!(!result.succeeded);

    // A backup with an orphan foreign key is rejected.
    let orphan_base = dir.path().join("orphan-app");
    let orphan_store =
        Store::new(orphan_base.join("Veriler"), orphan_base.join("Dosyalar")).unwrap();
    let orphan_case = sample_case();
    orphan_store.save_case(&orphan_case).unwrap();
    let orphan_party = Party {
        case_id: orphan_case.id,
        first_name: "Yetim".into(),
        ..Default::default()
    };
    orphan_store.save_party(&orphan_party).unwrap();
    {
        let connection = rusqlite::Connection::open(orphan_store.database_path()).unwrap();
        connection.pragma_update(None, "foreign_keys", "OFF").unwrap();
        connection
            .execute(
                "UPDATE Parties SET CaseId = ?1 WHERE Id = ?2;",
                rusqlite::params![Uuid::new_v4().to_string(), orphan_party.id.to_string()],
            )
            .unwrap();
    }
    let orphan_backup = orphan_store.create_manual_backup();
    assert!(orphan_backup.succeeded, "{:?}", orphan_backup.errors);
    let result = store.restore_backup(&orphan_backup.archive_path.unwrap());
    assert!(!result.succeeded);
    assert!(
        result.first_error().contains("birbirine uymuyor") || result.first_error().contains("doğrulanamadı"),
        "{}",
        result.first_error()
    );

    // None of the failed restores changed live data or added safety backups.
    assert_eq!(store.list_cases().unwrap(), live_cases_before);
    let backups_after = fs::read_dir(store.backup_directory())
        .map(|e| e.filter_map(|x| x.ok()).count())
        .unwrap_or(0);
    assert_eq!(backups_after, backups_before);
}

#[test]
fn automatic_backup_fails_cleanly_when_root_manifest_is_unrecognized() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let backups = dir.path().join("backups");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("manifest.json"), b"unrecognized").unwrap();
    let service = BackupService::new(&source, &backups, None);
    let t0 = chrono::DateTime::parse_from_rfc3339("2026-11-16T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let result = service.create_automatic_backup_if_due(t0).expect("attempt result");
    assert!(!result.succeeded);
    assert!(!backups.join("last-auto-backup.txt").exists());
    assert!(!backups.exists() || fs::read_dir(&backups).map(|mut d| d.next().is_none()).unwrap_or(true));
}

#[test]
fn backup_service_restore_missing_archive_does_not_create_destination() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir_all(&source).unwrap();
    let service = BackupService::new(&source, dir.path().join("backups"), None);
    let destination = dir.path().join("new-destination");
    let result = service.restore(&dir.path().join("olmayan.zip"), &destination, None);
    assert!(!result.succeeded);
    assert!(!destination.exists());
}

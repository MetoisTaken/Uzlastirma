use std::fs;

use tempfile::TempDir;
use uzlastirma_domain::{CaseFile, Party, PartyRoleCode};
use uzlastirma_persistence::backup::{BackupArchiveInfo, BackupKind, BACKUP_CORRUPT};
use uzlastirma_persistence::Store;

fn setup() -> (TempDir, Store, CaseFile) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap();
    let case = CaseFile {
        agency_name: "Küçükçekmece".into(),
        conciliation_no: "2026/777".into(),
        investigation_no: "2026/10".into(),
        offense_summary: "Örnek suç".into(),
        ..CaseFile::default()
    };
    store.save_case(&case).unwrap();
    store
        .save_party(&Party {
            case_id: case.id,
            first_name: "Deniz".into(),
            last_name: "Örnek".into(),
            role_code: PartyRoleCode::Musteki,
            role_display_name: "Müşteki".into(),
            ..Party::default()
        })
        .unwrap();
    let folder = store.case_folder(case.id, Some(&case.conciliation_no)).unwrap();
    fs::write(folder.join("Teklif-Formu-Deniz-Ornek.docx"), b"ornek belge").unwrap();
    (dir, store, case)
}

#[test]
fn yedek_olusturma_geri_yukleme_ve_bozuk_arsiv_denetimi() {
    let (_dir, store, case) = setup();
    let archive = store.create_manual_backup();
    assert!(archive.succeeded, "{:?}", archive.errors);
    let path = archive.archive_path.unwrap();
    let info = BackupArchiveInfo::read(std::path::Path::new(&path)).unwrap();
    assert_eq!(info.file_count, 3);

    let mut changed = case.clone();
    changed.conciliation_no = "2026/888".into();
    store.save_case(&changed).unwrap();
    let restored = store.restore_backup(&path);
    assert!(restored.succeeded, "{:?}", restored.errors);
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/777");
    let folder = store.case_folder(case.id, Some(&case.conciliation_no)).unwrap();
    assert_eq!(
        fs::read(folder.join("Teklif-Formu-Deniz-Ornek.docx")).unwrap(),
        b"ornek belge"
    );
    let safety = fs::read_dir(store.backup_directory())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .find(|name| name.starts_with("uzlastirma-safety-"))
        .expect("güvenlik yedeği");
    assert_eq!(BackupKind::from_file_name(&safety), BackupKind::Safety);

    let broken = store.backup_directory().join("bozuk.zip");
    fs::write(&broken, b"bu bir zip degil").unwrap();
    let corrupt = store.restore_backup(&broken.to_string_lossy());
    assert!(!corrupt.succeeded);
    assert_eq!(corrupt.first_error(), BACKUP_CORRUPT);
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/777");
}

#[test]
fn yarim_kalan_gecici_kopyalar_acilista_silinir_yedeklere_dokunulmaz() {
    let (dir, store, _) = setup();
    let base = dir.path().join("app");
    assert!(store.create_manual_backup().succeeded);
    let backups = store.backup_directory().to_path_buf();
    let stage = base.join(".uzlastirma-backup-stage-abc");
    fs::create_dir_all(stage.join("data")).unwrap();
    fs::write(stage.join("data").join("uzlastirma.db"), "x").unwrap();
    for path in [
        base.join(".uzlastirma-restore-payload-abc"),
        backups.join(".uzlastirma-manual-1.zip.tmp"),
        backups.join("notlarim.tmp"),
    ] {
        fs::write(path, "x").unwrap();
    }
    store.create_automatic_backup_if_due(chrono::Utc::now());
    assert!(!stage.exists());
    assert!(!base.join(".uzlastirma-restore-payload-abc").exists());
    let names: Vec<String> = fs::read_dir(&backups)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|name| name.starts_with('.')), "{names:?}");
    assert!(names.contains(&"notlarim.tmp".to_string()));
    assert!(names.iter().any(|name| name.starts_with("uzlastirma-manual-")));
    assert!(base.join("Veriler").join("data").join("uzlastirma.db").is_file());
}

#[test]
fn yedek_silme_ve_otomatik_yedek_ac_kapa_calisir() {
    let (dir, store, _) = setup();
    let created = store.create_manual_backup();
    assert!(created.succeeded);
    let archive_path = created.archive_path.unwrap();
    assert!(std::path::Path::new(&archive_path).is_file());

    let outside = dir.path().join("disari.zip");
    fs::write(&outside, b"dokunulmaz").unwrap();
    assert!(store.delete_backup(&outside.to_string_lossy()).is_err());
    assert!(outside.is_file());

    let non_zip = store.backup_directory().join("not.txt");
    fs::write(&non_zip, b"dokunulmaz").unwrap();
    assert!(store.delete_backup(&non_zip.to_string_lossy()).is_err());
    assert!(non_zip.is_file());

    store.delete_backup(&archive_path).unwrap();
    assert!(!std::path::Path::new(&archive_path).exists());

    store.set_auto_backup_enabled(false).unwrap();
    assert!(!store.auto_backup_config().enabled);
    assert!(store.create_automatic_backup_if_due(chrono::Utc::now()).is_none());

    store.set_auto_backup_enabled(true).unwrap();
    assert!(store.auto_backup_config().enabled);
    let auto = store
        .create_automatic_backup_if_due(chrono::Utc::now())
        .expect("otomatik yedek alınmalı");
    assert!(auto.succeeded, "{:?}", auto.errors);
}

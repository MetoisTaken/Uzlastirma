use std::fs;
use std::sync::Arc;

use chrono::{Duration, Local, Utc};
use uzlastirma_app_core::{CaseListSort, Controller, MessageKind, ValidationForm};
use uzlastirma_domain::{CaseFile, CaseStatus, FormInputRules, MediatorProfile, Party};
use uzlastirma_persistence::{Store, backup::BackupKind};

#[test]
fn liste_son_gune_gore_siralanir_ve_eklenme_sirasina_donulebilir() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open_portable(root.path()).unwrap());
    let today = Local::now().date_naive();
    let created = Utc::now() - Duration::days(1);
    let cases: Vec<_> = [
        ("Gecikmiş", Some(-33), CaseStatus::Open),
        ("Bugün", Some(-30), CaseStatus::Open),
        ("Yakın", Some(-26), CaseStatus::Open),
        ("Tarihsiz", None, CaseStatus::Open),
        ("Kapalı", Some(-50), CaseStatus::Closed),
    ].into_iter().enumerate().map(|(index, (description, start, status))| CaseFile {
        conciliation_no: format!("2026/{}", index + 1),
        investigation_no: "2026/800".into(),
        agency_name: "İstanbul".into(),
        offense_summary: description.into(),
        process_start_date: start.map(|days| today + Duration::days(days)),
        status,
        created_at: created + Duration::minutes(index as i64),
        ..CaseFile::default()
    }).collect();
    for file in &cases {
        store.save_case(file).unwrap();
    }
    store.save_party(&Party {
        case_id: cases[0].id,
        first_name: "Örnek".into(),
        last_name: "Kişi".into(),
        role_display_name: "Başvuran".into(),
        ..Party::default()
    }).unwrap();
    let mut controller = Controller::new(store, root.path().into());
    controller.reload_cases();
    controller.set_case_filter_index(2);
    let dashboard = controller.dashboard();
    assert_eq!((dashboard.open_count, dashboard.total_count), (4, 5));
    assert_eq!(dashboard.rows.iter().map(|row| row.id).collect::<Vec<_>>(), cases.iter().map(|file| file.id).collect::<Vec<_>>());
    let overdue = &dashboard.rows[0];
    assert_eq!(overdue.remaining_days, Some(-3));
    assert_eq!(overdue.remaining_days_text, "3 gün gecikti");
    assert_eq!(overdue.deadline, Some(today - Duration::days(3)));
    assert_eq!(overdue.party_entries[0].full_name, "Örnek Kişi");
    assert_eq!(overdue.party_entries[0].role_text, "Başvuran");
    assert_eq!(dashboard.rows[1].remaining_days_text, "Bugün son gün");
    assert_eq!(dashboard.rows[2].remaining_days_text, "4 gün kaldı");
    assert!(dashboard.rows[3].deadline.is_none());
    assert!(dashboard.rows[4].deadline.is_none());

    controller.set_case_sort(CaseListSort::AddedAt);
    assert_eq!(controller.dashboard().rows[0].id, cases[4].id);
    assert!(controller.open_case(cases[0].id));
    let current = controller.current_case_deadline().unwrap();
    assert_eq!(current.deadline, overdue.deadline.unwrap());
    assert_eq!(current.remaining_days, -3);
}

#[test]
fn dosya_numarasina_gore_dogal_siralama_ve_kapalilar_kendi_sirasinda() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open_portable(root.path()).unwrap());
    let created = Utc::now() - Duration::hours(1);
    let specs = [
        ("2025/300", CaseStatus::Open, 0),
        ("2026/99", CaseStatus::Open, 1),
        ("2026/105", CaseStatus::Closed, 2),
        ("Ek-B", CaseStatus::Open, 3),
        ("Ek-A", CaseStatus::Closed, 4),
        ("2026/105", CaseStatus::Open, 5),
    ];
    let mut ids = Vec::new();
    for (no, status, offset) in specs {
        let file = CaseFile {
            conciliation_no: no.into(),
            investigation_no: "2026/1".into(),
            agency_name: "İstanbul".into(),
            offense_summary: "Hakaret".into(),
            status,
            created_at: created + Duration::minutes(offset),
            ..CaseFile::default()
        };
        ids.push(file.id);
        store.save_case(&file).unwrap();
    }
    let mut controller = Controller::new(store, root.path().into());
    controller.reload_cases();
    controller.set_case_filter_index(2); // Tümü
    controller.set_case_sort(CaseListSort::CaseNumber);

    let first_pass: Vec<_> = controller.dashboard().rows.iter().map(|r| (r.conciliation_no.clone(), r.id)).collect();
    let numbers: Vec<_> = first_pass.iter().map(|(no, _)| no.as_str()).collect();
    assert_eq!(numbers, vec!["2026/105", "2026/105", "2026/99", "2025/300", "Ek-A", "Ek-B"]);
    // Eşit numarada daha yeni eklenen üstte ve her yenilemede aynı sıra korunur.
    assert_eq!(first_pass[0].1, ids[5]);
    assert_eq!(first_pass[1].1, ids[2]);
    let second_pass: Vec<_> = controller.dashboard().rows.iter().map(|r| r.id).collect();
    assert_eq!(second_pass, first_pass.iter().map(|(_, id)| *id).collect::<Vec<_>>());

    // Eklenme tarihine göre sıralamada da kapalı dosyalar sona atılmaz.
    controller.set_case_sort(CaseListSort::AddedAt);
    let by_added: Vec<_> = controller.dashboard().rows.iter().map(|r| r.id).collect();
    assert_eq!(by_added, vec![ids[5], ids[4], ids[3], ids[2], ids[1], ids[0]]);
}

#[test]
fn eski_bicimle_kaydedilmis_profil_yuklerken_bicimlenir_ve_uyari_kaydi_engellemez() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open_portable(root.path()).unwrap());
    store.save_profile(&MediatorProfile {
        full_name: "Deneme Uzlaştırmacı".into(),
        tc_kimlik_no: "01234567890".into(),
        registry_no: "12345".into(),
        phone: "05320000000".into(),
        iban: "TR000000000000000000000000".into(),
        ..MediatorProfile::default()
    }).unwrap();
    let mut controller = Controller::new(store.clone(), root.path().into());
    controller.edit_profile();
    assert_eq!(controller.profile_form.phone, "0532 000 00 00");
    assert_eq!(controller.profile_form.iban, "TR00 0000 0000 0000 0000 0000 00");
    assert!(!controller.profile_form_dirty());
    assert_eq!(controller.warning("TcKimlikNo"), Some(FormInputRules::CHECK_DIGIT_WARNING));
    assert_eq!(controller.warning("Iban"), Some(FormInputRules::CHECK_DIGIT_WARNING));
    assert_eq!(FormInputRules::identity_check_digit_warning("10000000146"), None);
    assert_eq!(FormInputRules::iban_check_digit_warning("TR33 0006 1005 1978 6457 8413 26"), None);
    assert!(controller.save_profile());
    assert_eq!(controller.message_kind, MessageKind::Warning);
    assert!(controller.message.contains(FormInputRules::CHECK_DIGIT_WARNING));
    assert!(store.load_profile().unwrap().is_some());

    controller.new_case();
    assert!(!controller.save_case());
    let target = controller.first_invalid_target().unwrap();
    assert_eq!((target.field, target.tab), ("AgencyName", 0));
    let required = controller.required_fields(ValidationForm::Case);
    assert!(required.iter().any(|field| field.field == "OffenseSummary" && field.label == "Suç / suçlar"));
    assert_eq!(controller.error("AgencyName"), "Adli kurum seçin.");
}

#[test]
fn yedek_olusturma_geri_yukleme_ve_bozuk_yedek_veriyi_degistirmez() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open_portable(root.path()).unwrap());
    let mut file = CaseFile { conciliation_no: "2026/1".into(), ..CaseFile::default() };
    store.save_case(&file).unwrap();
    let mut controller = Controller::new(store.clone(), root.path().into());
    controller.open_backups();
    assert!(controller.manual_backup());
    let backup = controller
        .backup_items
        .iter()
        .find(|item| item.kind == BackupKind::Manual)
        .unwrap()
        .clone();
    assert!(backup.readable);
    assert!(backup.title.contains("Elle alındı"));
    assert!(backup
        .title
        .starts_with(&format!("{} · Elle alındı · {}", backup.created_text, backup.size_text)));
    assert!(controller
        .backup_items
        .iter()
        .any(|item| item.kind == BackupKind::Automatic && item.readable && item.title.contains("Otomatik alındı")));

    let saved_archives = controller.backup_items.len();
    file.conciliation_no = "2026/2".into();
    store.save_case(&file).unwrap();

    controller.choose_backup_file(&backup.full_path);
    let summary = controller.prepare_restore_backup().unwrap();
    assert_eq!(summary.created_text, backup.created_text);
    assert!(summary.file_count >= 1);
    assert!(summary.confirmation_text().contains(" dosya"));

    assert!(controller.confirm_restore_backup(), "{}", controller.message);
    assert_eq!(store.list_cases().unwrap()[0].conciliation_no, "2026/1");
    let safety = controller
        .backup_items
        .iter()
        .find(|item| item.kind == BackupKind::Safety)
        .unwrap();
    assert!(safety.title.contains("Güvenlik yedeği"));
    assert!(safety.readable);
    assert_eq!(controller.backup_items.len(), saved_archives + 1);

    let broken = store.backup_directory().join("bozuk.zip");
    fs::write(&broken, b"gecersiz").unwrap();
    controller.choose_backup_file(broken.to_str().unwrap());
    assert!(controller.prepare_restore_backup().is_none());
    assert_eq!(controller.message, "Yedek dosyası bozuk veya eksik.");
    assert_eq!(controller.message_kind, MessageKind::Error);
}

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{NaiveDate, NaiveTime, Utc};
use rusqlite::Connection;
use uuid::Uuid;
use uzlastirma_domain::{
    CaseFile, CaseStatus, MediatorProfile, Offer, OfferStatus, Party, PartyRoleCode,
    PerformanceItem, ProcessType, Report, ReportType,
};
use uzlastirma_persistence::Store;

fn seed_backup_with_sql(temp: &Path, name: &str, mutate_sql: &str) -> PathBuf {
    let base = temp.join(format!("src-{name}"));
    let store = Store::open_portable(&base).unwrap();
    let now = Utc::now();

    let profile = MediatorProfile {
        id: Uuid::new_v4(),
        full_name: "Ayşe Uzlaştırmacı".into(),
        tc_kimlik_no: "10000000146".into(),
        registry_no: "34001".into(),
        phone: "05321234567".into(),
        email: "ayse@example.com".into(),
        bank_name: "Ziraat".into(),
        iban: "TR330006100519786457841326".into(),
        address: "İstanbul".into(),
        created_at: now,
        updated_at: now,
    };
    store.save_profile(&profile).unwrap();

    let case = CaseFile {
        id: Uuid::new_v4(),
        agency_name: "İstanbul".into(),
        conciliation_no: "2026/301".into(),
        process_type: ProcessType::Investigation,
        investigation_no: "2026/500".into(),
        offense_summary: "Hakaret".into(),
        assignment_date: Some(NaiveDate::from_ymd_opt(2026, 9, 10).unwrap()),
        documents_received_date: Some(NaiveDate::from_ymd_opt(2026, 9, 11).unwrap()),
        process_start_date: Some(NaiveDate::from_ymd_opt(2026, 9, 12).unwrap()),
        status: CaseStatus::Open,
        created_at: now,
        updated_at: now,
        ..Default::default()
    };
    store.save_case(&case).unwrap();

    let party = Party {
        id: Uuid::new_v4(),
        case_id: case.id,
        first_name: "Mehmet".into(),
        last_name: "Örnek".into(),
        tc_kimlik_no: "10000000146".into(),
        birth_date: Some(NaiveDate::from_ymd_opt(1990, 5, 10).unwrap()),
        role_code: PartyRoleCode::Musteki,
        role_display_name: "Müşteki".into(),
        offer_required: true,
        created_at: now,
        updated_at: now,
        ..Default::default()
    };
    store.save_party(&party).unwrap();

    let offer = Offer {
        id: Uuid::new_v4(),
        case_id: case.id,
        recipient_party_id: party.id,
        offer_date: Some(NaiveDate::from_ymd_opt(2026, 9, 15).unwrap()),
        response_date: Some(NaiveDate::from_ymd_opt(2026, 9, 16).unwrap()),
        status: OfferStatus::Accepted,
        selected_role_code: PartyRoleCode::Musteki,
        created_at: now,
        updated_at: now,
        ..Default::default()
    };
    store.save_offer(&offer).unwrap();

    let report = Report {
        id: Uuid::new_v4(),
        case_id: case.id,
        report_type: ReportType::WithPerformance,
        narrative: "Anlaşma sağlandı.".into(),
        result: "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.".into(),
        report_date: Some(NaiveDate::from_ymd_opt(2026, 9, 20).unwrap()),
        report_place: "İstanbul".into(),
        ..Default::default()
    };
    let item = PerformanceItem {
        id: Uuid::new_v4(),
        report_id: report.id,
        description: "Maddi tazminat".into(),
        performance_type: "Para".into(),
        amount_or_value: "5.000 TL".into(),
        recipient: "Mehmet Örnek".into(),
        due_date: Some(NaiveDate::from_ymd_opt(2026, 10, 20).unwrap()),
        due_time: Some(NaiveTime::from_hms_opt(14, 30, 0).unwrap()),
        installment_info: String::new(),
        completed: false,
        sort_order: 1,
    };
    store.save_report(&report, &[item]).unwrap();

    {
        let conn = Connection::open(store.database_path()).unwrap();
        conn.execute_batch(mutate_sql).unwrap();
    }

    let backup = store.create_manual_backup();
    assert!(backup.succeeded, "{:?}", backup.errors);
    PathBuf::from(backup.archive_path.unwrap())
}

fn live_installation(temp: &Path, name: &str) -> (PathBuf, Store) {
    let live_base = temp.join(format!("live-{name}"));
    let store = Store::open_portable(&live_base).unwrap();
    let now = Utc::now();
    let dummy = CaseFile {
        id: Uuid::new_v4(),
        agency_name: "İstanbul".into(),
        conciliation_no: "2026/999".into(),
        process_type: ProcessType::Investigation,
        investigation_no: "2026/999".into(),
        offense_summary: "Canlı dosya".into(),
        status: CaseStatus::Open,
        created_at: now,
        updated_at: now,
        ..Default::default()
    };
    store.save_case(&dummy).unwrap();
    (live_base.join("Veriler"), store)
}

#[test]
fn yedekte_imkansiz_takvim_tarihi_canli_veriye_dokunmadan_reddedilir() {
    let temp = tempfile::tempdir().unwrap();
    let zip = seed_backup_with_sql(
        temp.path(),
        "imkansiz-tarih",
        "UPDATE CaseFiles SET ProcessStartDate = '2026-02-30';",
    );
    let (live_root, store) = live_installation(temp.path(), "imkansiz-tarih");
    let before_cases = store.list_cases().unwrap();
    let before_profile = store.load_profile().unwrap();
    let before_db = fs::read(store.database_path()).unwrap();

    let result = store.restore_backup(zip.to_string_lossy().as_ref());
    assert!(!result.succeeded, "imkânsız tarihli yedek geri yüklenmemeli");
    let message = result.first_error();
    assert!(message.contains("Yedekteki tarih bilgileri geçersiz"), "{message}");
    assert!(message.contains("Dosya bilgileri · Sürecin başlangıcı"), "{message}");
    assert!(message.contains("örnek: 2026-12-31"), "{message}");
    assert!(!message.contains("2026-02-30"), "ham değer yansıtılmamalı: {message}");
    assert!(message.contains("Geri yükleme yapılmadı"), "{message}");
    assert_eq!(store.list_cases().unwrap(), before_cases);
    assert_eq!(store.load_profile().unwrap(), before_profile);
    assert_eq!(fs::read(store.database_path()).unwrap(), before_db);
    assert_eq!(fs::read_dir(store.backup_directory()).unwrap().count(), 0);
    let leftovers: Vec<_> = fs::read_dir(&live_root)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".uzlastirma"))
        .collect();
    assert!(leftovers.is_empty(), "geçici geri yükleme klasörü kalmamalı: {leftovers:?}");
}

#[test]
fn gecerli_yedek_ve_istege_bagli_bos_tarihler_geri_yuklenir() {
    let temp = tempfile::tempdir().unwrap();
    let zip = seed_backup_with_sql(
        temp.path(),
        "gecerli-bos",
        "UPDATE CaseFiles SET AssignmentDate = NULL, DocumentsReceivedDate = '', Extension1Date = NULL, ReportDate = '';\
         UPDATE Parties SET BirthDate = NULL;\
         UPDATE Offers SET OfferDate = NULL, ResponseDate = '';",
    );
    let (_live_root, store) = live_installation(temp.path(), "gecerli-bos");
    let result = store.restore_backup(zip.to_string_lossy().as_ref());
    assert!(result.succeeded, "geçerli yedek reddedilmemeli: {:?}", result.errors);

    let cases = store.list_cases().unwrap();
    assert_eq!(cases.len(), 1);
    let case = &cases[0];
    assert_eq!(case.conciliation_no, "2026/301");
    assert_eq!(case.assignment_date, None);
    assert_eq!(case.documents_received_date, None);
    assert_eq!(case.extension1_date, None);
    assert_eq!(case.report_date, None);
    assert_eq!(case.process_start_date, Some(NaiveDate::from_ymd_opt(2026, 9, 12).unwrap()));
    let parties = store.list_parties(case.id).unwrap();
    assert!(parties.iter().any(|party| party.birth_date.is_none()));
    let offers = store.list_offers(case.id).unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].offer_date, None);
    assert_eq!(offers[0].response_date, None);
    let draft = store.load_report(case.id).unwrap().unwrap();
    assert_eq!(draft.items.len(), 1);
    assert_eq!(draft.items[0].due_date, Some(NaiveDate::from_ymd_opt(2026, 10, 20).unwrap()));
    assert_eq!(draft.items[0].due_time, Some(NaiveTime::from_hms_opt(14, 30, 0).unwrap()));
}

#[test]
fn yedekte_ham_ozel_metin_bildirime_yansitilmaz() {
    let temp = tempfile::tempdir().unwrap();
    for (name, sql, field) in [
        (
            "isimli-tarih",
            "UPDATE CaseFiles SET ProcessStartDate = 'Ayşe Yılmaz 12345678901';",
            "Dosya bilgileri · Sürecin başlangıcı",
        ),
        (
            "isimli-zaman",
            "UPDATE Parties SET UpdatedAt = 'Veli Örnek 98765432109';",
            "Taraf · Güncellenme zamanı",
        ),
    ] {
        let zip = seed_backup_with_sql(temp.path(), name, sql);
        let (_live_root, store) = live_installation(temp.path(), name);
        let before = store.list_cases().unwrap();
        let result = store.restore_backup(zip.to_string_lossy().as_ref());
        assert!(!result.succeeded, "{name}: bozuk yedek yüklenmemeli");
        let message = result.first_error();
        assert!(message.contains(field), "{name}: {message}");
        assert!(message.contains("örnek:"), "{name}: güvenli biçim örneği yok: {message}");
        for secret in ["Ayşe", "Yılmaz", "Veli", "Örnek", "12345678901", "98765432109"] {
            assert!(!message.contains(secret), "{name}: ham değer sızdı ({secret}): {message}");
        }
        assert_eq!(store.list_cases().unwrap(), before, "{name}: canlı veri değişmemeli");
    }
}

#[test]
fn yedekte_diger_tarih_ve_saat_alanlari_da_alan_adiyla_raporlanir() {
    let temp = tempfile::tempdir().unwrap();
    let cases = [
        (
            "rapor-tarihi",
            "UPDATE Reports SET ReportDate = '2026-02-30';",
            "Rapor · Rapor tarihi",
            "örnek: 2026-12-31",
        ),
        (
            "taraf-dogum",
            "UPDATE Parties SET BirthDate = '2026-02-29';",
            "Taraf · Doğum tarihi",
            "örnek: 2026-12-31",
        ),
        (
            "teklif-yanit",
            "UPDATE Offers SET ResponseDate = '2026-04-31';",
            "Teklif · Yanıt tarihi",
            "örnek: 2026-12-31",
        ),
        (
            "edim-vade",
            "UPDATE PerformanceItems SET DueDate = '2026-13-01';",
            "Edim · Vade tarihi",
            "örnek: 2026-12-31",
        ),
        (
            "edim-saat",
            "UPDATE PerformanceItems SET DueTime = '25:61';",
            "Edim · Vade saati",
            "örnek: 14:30",
        ),
        (
            "taraf-zaman",
            "UPDATE Parties SET UpdatedAt = 'bozuk-zaman';",
            "Taraf · Güncellenme zamanı",
            "örnek: 2026-12-31T14:30:00Z",
        ),
        (
            "teklif-zaman",
            "UPDATE Offers SET CreatedAt = '2026-13-01T00:00:00Z';",
            "Teklif · Oluşturulma zamanı",
            "örnek: 2026-12-31T14:30:00Z",
        ),
        (
            "eksik-zaman",
            "UPDATE Parties SET CreatedAt = '';",
            "Taraf · Oluşturulma zamanı",
            "eksik",
        ),
    ];
    for (name, sql, expected_field, expected_value) in cases {
        let zip = seed_backup_with_sql(temp.path(), name, sql);
        let (_live_root, store) = live_installation(temp.path(), name);
        let before = store.list_cases().unwrap();
        let result = store.restore_backup(zip.to_string_lossy().as_ref());
        assert!(!result.succeeded, "{name}: bozuk yedek yüklenmemeli");
        let message = result.first_error();
        assert!(message.contains("Yedekteki tarih bilgileri geçersiz"), "{name}: {message}");
        assert!(message.contains(expected_field), "{name}: {message}");
        assert!(message.contains(expected_value), "{name}: {message}");
        assert_eq!(store.list_cases().unwrap(), before, "{name}: canlı veri değişmemeli");
    }
}

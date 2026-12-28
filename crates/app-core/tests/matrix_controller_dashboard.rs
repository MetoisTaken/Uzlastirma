use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{Duration, Local, NaiveDate};
use tempfile::TempDir;
use uuid::Uuid;

use uzlastirma_app_core::*;
use uzlastirma_domain::*;
use uzlastirma_persistence::{CaseDeletionMode, Store};

fn templates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}

fn new_controller() -> (TempDir, Arc<Store>, Controller) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Arc::new(Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap());
    let controller = Controller::new(store.clone(), templates_dir());
    (dir, store, controller)
}

fn fill_profile_form(c: &mut Controller) {
    c.profile_form.full_name = "  Ayşe Uzlaştırmacı  ".into();
    c.profile_form.tc_kimlik_no = "01234567890".into();
    c.profile_form.registry_no = " 12345 ".into();
    c.profile_form.phone = " 0532 123 45 67 ".into();
    c.profile_form.email = " ayse@ornek.com ".into();
    c.profile_form.bank_name = " Örnek Bank ".into();
    c.profile_form.iban = " TR000000000000000000000000 ".into();
    c.profile_form.address = " Örnek adres ".into();
}

fn save_valid_profile(c: &mut Controller) {
    fill_profile_form(c);
    assert!(c.save_profile(), "message={} errors={:?}", c.message, c.errors);
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

fn base_case(agency: &str, number: &str) -> CaseFile {
    CaseFile {
        agency_name: agency.into(),
        conciliation_no: number.into(),
        investigation_no: format!("SOR-{number}"),
        prosecution_no: format!("KOV-{number}"),
        offense_summary: "Örnek suç".into(),
        ..Default::default()
    }
}

#[test]
fn empty_profile_explains_each_field_and_valid_profile_is_trimmed_and_persisted() {
    let (_dir, store, mut c) = new_controller();
    assert!(c.is_first_run);
    assert!(c.is_profile_visible());
    assert!(!c.is_dashboard_visible());
    assert_eq!(c.current_location(), "Uzlaştırmacı profili");
    assert_eq!(c.profile_form.full_name, "");

    assert!(!c.save_profile());
    assert!(c.is_first_run);
    assert_eq!(c.first_invalid_field, "FullName");
    assert_eq!(c.error("FullName"), "Ad ve soyad girin.");
    assert_eq!(c.error("RegistryNo"), "Uzlaştırmacı sicil numarasını girin.");
    assert_eq!(
        c.error("TcKimlikNo"),
        "11 rakam girin."
    );
    assert_eq!(c.error("Phone"), "");
    assert_eq!(
        c.message,
        "Ad ve soyad girin. Düzeltilmesi gereken 3 alan var; işaretli alanları kontrol edin."
    );
    assert_eq!(c.notification_title, "Kontrol gerekli");
    assert!(store.load_profile().unwrap().is_none());

    // Fixing one field clears only that error.
    c.profile_form.full_name = "Ayşe".into();
    assert!(!c.save_profile());
    assert_eq!(c.error("FullName"), "");
    assert_ne!(c.error("RegistryNo"), "");
    assert_eq!(c.first_invalid_field, "RegistryNo");
    assert_eq!(
        c.message,
        "Uzlaştırmacı sicil numarasını girin. Düzeltilmesi gereken 2 alan var; işaretli alanları kontrol edin."
    );

    c.profile_form.registry_no = "123".into();
    c.profile_form.tc_kimlik_no = "123".into();
    c.profile_form.phone = "abc".into();
    assert!(!c.save_profile());
    assert_eq!(c.error("RegistryNo"), "");
    assert_eq!(c.error("TcKimlikNo"), "11 rakam girin.");
    assert!(c.error("Phone").contains("Telefon 0 (5XX)"));
    assert!(store.load_profile().unwrap().is_none());

    // Invalid phone keeps the profile unsaved even with valid identity.
    c.profile_form.tc_kimlik_no = "01234567890".into();
    assert!(!c.save_profile());
    assert_eq!(c.error("TcKimlikNo"), "");
    assert!(!c.error("Phone").is_empty());
    assert!(c.is_first_run);

    // Valid formatted phone is accepted and fields are trimmed on save.
    c.profile_form.phone = "0532 123 45 67".into();
    fill_profile_form(&mut c);
    assert!(c.save_profile(), "message={} errors={:?}", c.message, c.errors);
    assert!(!c.is_first_run);
    assert!(c.is_dashboard_visible());
    assert!(!c.is_profile_visible());
    assert_eq!(c.current_location(), "Anasayfa");
    assert_eq!(
        c.message,
        "Uzlaştırmacı bilgileri kaydedildi. Kontrol basamağı uyuşmuyor, yine de kaydedilebilir."
    );
    assert_eq!(c.message_kind, MessageKind::Warning);
    assert_eq!(c.notification_title, "Kontrol gerekli");
    assert_eq!(c.first_invalid_field, "");
    assert!(c.errors.is_empty());

    let stored = store.load_profile().unwrap().unwrap();
    assert_eq!(stored.full_name, "Ayşe Uzlaştırmacı");
    assert_eq!(stored.registry_no, "12345");
    assert_eq!(stored.tc_kimlik_no, "01234567890");
    assert_eq!(stored.phone, "0532 123 45 67");
    assert_eq!(stored.email, "ayse@ornek.com");
    assert_eq!(stored.bank_name, "Örnek Bank");
    assert_eq!(stored.iban, "TR000000000000000000000000");
    assert_eq!(stored.address, "Örnek adres");
    let first_id = stored.id;
    let created = stored.created_at;

    // A second save keeps the profile identity and updates in place.
    c.profile_form.full_name = "Yeni İsim".into();
    assert!(c.save_profile());
    let stored = store.load_profile().unwrap().unwrap();
    assert_eq!(stored.id, first_id);
    assert_eq!(stored.created_at, created);
    assert_eq!(stored.full_name, "Yeni İsim");
}

#[test]
fn profile_accepts_optional_and_formatted_phones_and_rejects_invalid_ones() {
    for (phone, accepted) in [
        ("", true),
        ("05321234567", true),
        ("0212 123 45 67", true),
        ("+90 (555) 123-45-67", true),
        ("0090 555 123 45 67", true),
        ("12345", false),
        ("+901234567890123", false),
        ("abc", false),
        ("0532+1234567", false),
    ] {
        let (_dir, store, mut c) = new_controller();
        fill_profile_form(&mut c);
        c.profile_form.phone = phone.into();
        assert_eq!(
            c.save_profile(),
            accepted,
            "phone={phone:?} message={} error={}",
            c.message,
            c.error("Phone")
        );
        assert_eq!(store.load_profile().unwrap().is_some(), accepted, "phone={phone:?}");
    }
}

#[test]
fn notification_revision_tracks_notify_and_clear_lifecycle() {
    let (_dir, _store, mut c) = new_controller();
    let start = c.message_revision;
    c.notify("Başlık", "Mesaj");
    assert_eq!(c.notification_title, "Başlık");
    assert_eq!(c.message, "Mesaj");
    assert_eq!(c.message_revision, start + 1);
    c.notify("Başlık", "Mesaj");
    assert_eq!(c.message_revision, start + 2, "same message still bumps revision");
    c.clear_message();
    assert_eq!(c.message, "");
    assert_eq!(c.message_revision, start + 3);
    // Clearing an already-empty message does not bump the revision.
    c.clear_message();
    assert_eq!(c.message_revision, start + 3);
    c.set_message("Yeni mesaj");
    assert_eq!(c.notification_title, "İşlem bilgisi");
    assert_eq!(c.message_revision, start + 4);

    // Repeated validation failure can be re-notified after dismissal.
    assert!(!c.save_profile());
    let after_error = c.message_revision;
    assert!(!c.error("FullName").is_empty());
    c.clear_message();
    assert_eq!(c.message, "");
    assert_eq!(c.error("FullName"), "Ad ve soyad girin.");
    assert!(!c.save_profile());
    assert_eq!(c.message_revision, after_error + 2);
    assert!(c.message.contains("Ad ve soyad girin."));
}

#[test]
fn profile_edit_and_back_restore_form_navigation_state() {
    let (_dir, _store, mut c) = new_controller();
    save_valid_profile(&mut c);
    let original_name = "Ayşe Uzlaştırmacı".to_string();

    c.profile_form.full_name = "Kaydedilmemiş Değişiklik".into();
    c.edit_profile();
    assert!(c.is_first_run);
    assert!(c.is_profile_visible());
    assert!(!c.is_case_editor_visible);
    assert!(!c.is_backup_visible);
    assert_eq!(c.message, "");
    assert_eq!(c.current_location(), "Uzlaştırmacı profili");
    c.profile_back();
    assert!(!c.is_first_run);
    assert_eq!(c.profile_form.full_name, original_name);
    assert!(c.is_dashboard_visible());
    assert_eq!(c.current_location(), "Anasayfa");

    // Backup view opened while editing profile clears the first-run flag when profile exists.
    c.edit_profile();
    c.open_backups();
    assert!(!c.is_first_run);
    assert!(c.is_backup_visible);
    assert!(c.is_dashboard_visible() == false);
    assert_eq!(c.current_location(), "Yedekleme");
    c.profile_back();
    assert!(!c.is_first_run);

    // profile_back without a stored profile does nothing.
    let (_dir2, _store2, mut fresh) = new_controller();
    fresh.profile_back();
    assert!(fresh.is_first_run);
    assert!(fresh.is_profile_visible());
}

#[test]
fn case_form_helpers_switch_labels_placeholders_and_active_number() {
    let (_dir, _store, c) = new_controller();
    let mut form = CaseForm::default();
    assert_eq!(form.active_process_no(), "");
    assert_eq!(form.case_number_label(), "C. Başsavcılığı Soruşturma No");
    assert_eq!(form.case_number_placeholder(), "Yıl / numara");
    assert_eq!(form.approval_authority(), "Cumhuriyet Savcısı");
    form.set_active_process_no("2026/100");
    assert_eq!(form.investigation_no, "2026/100");
    assert_eq!(form.prosecution_no, "");
    form.process_type_index = 1;
    assert_eq!(form.case_number_label(), "Mahkeme Adı ve Esası");
    assert_eq!(form.case_number_placeholder(), "Örn. İstanbul 10. Ağır Ceza Mah. 2026/584");
    assert_eq!(form.approval_authority(), "Hakim");
    assert_eq!(form.active_process_no(), "");
    form.set_active_process_no("2026/55");
    assert_eq!(form.prosecution_no, "2026/55");
    assert_eq!(form.investigation_no, "2026/100");
    assert_eq!(form.active_process_no(), "2026/55");
    form.process_type_index = 0;
    assert_eq!(form.active_process_no(), "2026/100");
    // Controller default form mirrors the same helpers.
    assert_eq!(c.case_form.case_number_label(), "C. Başsavcılığı Soruşturma No");
    assert_eq!(c.case_form.approval_authority(), "Cumhuriyet Savcısı");
}

#[test]
fn dashboard_classifies_deadline_badges_and_completed_statuses() {
    let (_dir, store, mut c) = new_controller();
    save_valid_profile(&mut c);
    let today = today();
    let with_offset = |name: &str, offset: i64, status: CaseStatus| CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: name.into(),
        offense_summary: "Suç".into(),
        process_start_date: Some(today + Duration::days(offset)),
        status,
        ..Default::default()
    };
    let overdue = with_offset("GECIKTI", -31, CaseStatus::Open);
    let due_today = with_offset("BUGUN", -30, CaseStatus::Open);
    let soon_seven = with_offset("YEDI", -23, CaseStatus::Open);
    let later = with_offset("SONRA", -22, CaseStatus::Open);
    let fresh = with_offset("YENI", 0, CaseStatus::Open);
    let missing_start = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "TARIHSIZ".into(),
        status: CaseStatus::Open,
        ..Default::default()
    };
    let invalid_extension = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "BOZUK-EK".into(),
        process_start_date: Some(today - Duration::days(10)),
        extension2_enabled: true,
        extension2_days: 5,
        ..Default::default()
    };
    let closed = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "KAPALI".into(),
        process_start_date: Some(today - Duration::days(100)),
        status: CaseStatus::Closed,
        ..Default::default()
    };
    let archived = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "ARSIV".into(),
        process_start_date: Some(today - Duration::days(100)),
        status: CaseStatus::Archived,
        ..Default::default()
    };
    let trashed_open = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "COPTE".into(),
        process_start_date: Some(today - Duration::days(100)),
        status: CaseStatus::TrashedOpen,
        ..Default::default()
    };
    let trashed_closed = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "COPTE-KAPALI".into(),
        process_start_date: Some(today - Duration::days(100)),
        status: CaseStatus::TrashedClosed,
        ..Default::default()
    };
    let trashed_archived = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "COPTE-ARSIV".into(),
        status: CaseStatus::TrashedArchived,
        ..Default::default()
    };
    for file in [
        overdue.clone(),
        due_today.clone(),
        soon_seven.clone(),
        later.clone(),
        fresh.clone(),
        missing_start.clone(),
        invalid_extension.clone(),
        closed.clone(),
        archived.clone(),
        trashed_open.clone(),
        trashed_closed.clone(),
        trashed_archived.clone(),
    ] {
        store.save_case(&file).unwrap();
    }
    c.reload_cases();
    let filter_options = c.dashboard().filter_options;
    assert_eq!(
        filter_options,
        vec!["Açık", "Kapalı", "Tümü", "Silinenler"]
    );
    let all_dash = {
        c.set_case_filter_index(2);
        c.dashboard()
    };
    let row = |id: Uuid| all_dash.rows.iter().find(|r| r.id == id).unwrap();
    let trashed_dash = {
        c.set_case_filter_index(3);
        c.dashboard()
    };
    let trashed_row = |id: Uuid| trashed_dash.rows.iter().find(|r| r.id == id).unwrap();

    let r = row(overdue.id);
    assert_eq!(r.remaining_days_text, "1 gün gecikti");
    assert!(r.is_overdue);
    assert!(!r.is_due_soon);
    assert!(r.deadline_hint.contains("Son gün:"));
    assert!(r.deadline_hint.contains(&format_date(Some(today - Duration::days(1)))));
    assert!(r.is_open);

    let r = row(due_today.id);
    assert_eq!(r.remaining_days_text, "Bugün son gün");
    assert!(!r.is_overdue);
    assert!(r.is_due_soon);
    assert!(r.deadline_hint.contains(&format_date(Some(today))));

    let r = row(soon_seven.id);
    assert_eq!(r.remaining_days_text, "7 gün kaldı");
    assert!(r.is_due_soon);
    assert!(!r.is_overdue);

    let r = row(later.id);
    assert_eq!(r.remaining_days_text, "8 gün kaldı");
    assert!(!r.is_due_soon);
    assert!(!r.is_overdue);
    assert!(r.deadline_hint.contains(&format_date(Some(today + Duration::days(8)))));

    let r = row(fresh.id);
    assert_eq!(r.remaining_days_text, "30 gün kaldı");
    assert!(!r.is_due_soon);

    let r = row(missing_start.id);
    assert_eq!(r.remaining_days_text, "Tarih eksik");
    assert_eq!(r.deadline_hint, "Başlangıç tarihi girilmedi.");
    assert!(!r.is_overdue && !r.is_due_soon);

    let r = row(invalid_extension.id);
    assert_eq!(r.remaining_days_text, "Süreyi kontrol edin");
    assert_eq!(
        r.deadline_hint,
        "Başlangıç tarihi ve ek süre bilgilerini kontrol edin."
    );
    assert!(!r.is_overdue && !r.is_due_soon);

    for (case, expected_status) in [(&closed, "Kapalı"), (&archived, "Arşivde")] {
        let r = row(case.id);
        assert_eq!(r.status_text, expected_status);
        assert_eq!(r.remaining_days_text, "Tamamlandı");
        assert!(!r.is_open);
        assert!(!r.is_overdue && !r.is_due_soon);
        assert!(r.deadline_hint.contains("tamamlandı"));
    }
    for case in [&trashed_open, &trashed_closed, &trashed_archived] {
        let r = trashed_row(case.id);
        assert_eq!(r.status_text, "Silinenler");
        assert!(r.is_trashed);
        assert_eq!(r.remaining_days_text, "Geri yüklenebilir");
        assert_eq!(r.deadline_hint, "Dosyanın belgeleri ve tarafları yerinde korunur.");
        assert!(!r.is_open && !r.is_overdue && !r.is_due_soon);
    }

    // Default filter only shows open, non-trashed cases:
    // overdue, due_today, soon_seven, later, fresh, missing_start, invalid_extension.
    let open_ids: Vec<Uuid> = all_dash
        .rows
        .iter()
        .filter(|r| r.is_open)
        .map(|r| r.id)
        .collect();
    assert_eq!(open_ids.len(), 7);
    assert!(open_ids.contains(&invalid_extension.id));
    assert!(!open_ids.contains(&closed.id));
    assert!(!open_ids.contains(&trashed_open.id));
}

#[test]
fn dashboard_filters_extensions_and_counts_rows() {
    let (_dir, store, mut c) = new_controller();
    save_valid_profile(&mut c);
    let today = today();
    let ext_both = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "EK-IKI".into(),
        investigation_no: "SOR-EK-IKI".into(),
        offense_summary: "Suç".into(),
        process_start_date: Some(today - Duration::days(55)),
        extension1_enabled: true,
        extension1_days: 20,
        extension1_date: Some(today),
        extension2_enabled: true,
        extension2_days: 10,
        extension2_date: Some(today),
        ..Default::default()
    };
    let ext_first = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "EK-BIR".into(),
        offense_summary: "Suç".into(),
        process_start_date: Some(today - Duration::days(50)),
        extension1_enabled: true,
        extension1_days: 20,
        extension1_date: Some(today),
        ..Default::default()
    };
    let closed = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "KAPALI".into(),
        offense_summary: "Suç".into(),
        process_start_date: Some(today),
        status: CaseStatus::Closed,
        ..Default::default()
    };
    let archived = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "ARSIV".into(),
        offense_summary: "Suç".into(),
        status: CaseStatus::Archived,
        ..Default::default()
    };
    let trashed = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "SILINEN".into(),
        offense_summary: "Suç".into(),
        status: CaseStatus::TrashedClosed,
        ..Default::default()
    };
    for file in [&ext_both, &ext_first, &closed, &archived, &trashed] {
        store.save_case(file).unwrap();
    }
    c.reload_cases();

    // Default filter (Açık) shows the two open extension cases.
    let dash = c.dashboard();
    assert_eq!(c.case_filter_index(), 0);
    assert_eq!(dash.cases_count, 5);
    assert_eq!(dash.rows.len(), 2);
    let first = dash.rows.iter().find(|r| r.id == ext_both.id).unwrap();
    assert_eq!(first.remaining_days_text, "5 gün kaldı");
    assert_eq!(first.extension_badge_text, "+30 gün ek süre");
    assert!(first.has_extensions);
    assert_eq!(first.process_number_text, "Soruşturma: SOR-EK-IKI");
    let second = dash.rows.iter().find(|r| r.id == ext_first.id).unwrap();
    assert_eq!(second.remaining_days_text, "Bugün son gün");
    assert_eq!(second.extension_badge_text, "+20 gün ek süre");
    assert_eq!(dash.search_result_summary, "Açık dosyalar: 2 (toplam 4)");

    // Kapalı includes Closed and Archived, never Open or Trashed.
    c.set_case_filter_index(1);
    let dash = c.dashboard();
    assert_eq!(dash.rows.len(), 2);
    assert!(dash.rows.iter().any(|r| r.id == closed.id));
    assert!(dash.rows.iter().any(|r| r.id == archived.id));
    // Tümü includes all five non-trashed cases.
    c.set_case_filter_index(2);
    let dash = c.dashboard();
    assert_eq!(dash.rows.len(), 4);
    // Silinenler only shows trashed cases.
    c.set_case_filter_index(3);
    let dash = c.dashboard();
    assert_eq!(dash.rows.len(), 1);
    assert_eq!(dash.rows[0].id, trashed.id);
    // Out-of-range filter index is ignored.
    c.set_case_filter_index(9);
    assert_eq!(c.case_filter_index(), 3);

    // Once the trashed case is restored/converted, filter options shrink and index resets.
    store
        .save_case(&CaseFile {
            status: CaseStatus::Open,
            ..trashed.clone()
        })
        .unwrap();
    c.reload_cases();
    assert_eq!(c.dashboard().filter_options, vec!["Açık", "Kapalı", "Tümü"]);
    assert_eq!(c.case_filter_index(), 0);
    assert_eq!(c.dashboard().rows.len(), 3);
}

#[test]
fn dashboard_search_folds_turkish_accents_and_scans_case_and_party_fields() {
    let (_dir, store, mut c) = new_controller();
    save_valid_profile(&mut c);
    let today = today();
    let open_case = CaseFile {
        id: Uuid::new_v4(),
        agency_name: "Küçükçekmece".into(),
        conciliation_no: "2026/501".into(),
        investigation_no: "2026/971".into(),
        prosecution_no: "KOV/35".into(),
        offense_summary: "Hakaret".into(),
        process_start_date: Some(today),
        status: CaseStatus::Open,
        ..Default::default()
    };
    let closed_case = CaseFile {
        id: Uuid::new_v4(),
        agency_name: "İstanbul".into(),
        conciliation_no: "KAPALI/5".into(),
        offense_summary: "Tehdit".into(),
        status: CaseStatus::Closed,
        ..Default::default()
    };
    let trashed_case = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "SİLİNEN/9".into(),
        offense_summary: "Darp".into(),
        status: CaseStatus::TrashedOpen,
        ..Default::default()
    };
    for file in [&open_case, &closed_case, &trashed_case] {
        store.save_case(file).unwrap();
    }
    let party = Party {
        id: Uuid::new_v4(),
        case_id: open_case.id,
        first_name: "Ahmet".into(),
        last_name: "Öztürk".into(),
        tc_kimlik_no: "10000000008".into(),
        father_name: "Mehmet".into(),
        mother_name: "Ayşe".into(),
        birth_place: "Silivri".into(),
        birth_date: Some(NaiveDate::from_ymd_opt(1990, 1, 2).unwrap()),
        phone: "05551234567".into(),
        turkey_address: "Örnek Mahalle".into(),
        role_code: PartyRoleCode::Musteki,
        role_display_name: "Müşteki".into(),
        offer_required: true,
        ..Default::default()
    };
    store.save_party(&party).unwrap();
    c.reload_cases();

    // Default open filter: one matching case; total counts include all cases.
    let dash = c.dashboard();
    assert_eq!(dash.cases_count, 3);
    assert!(dash.rows.iter().any(|r| r.id == open_case.id));
    assert_eq!(dash.search_result_summary, "Açık dosyalar: 1 (toplam 2)");

    for query in [
        "ahmet",
        "AHMET",
        "öztürk",
        "OZTURK",
        "mehmet",
        "ayse",
        "silivri",
        "mahalle",
        "05551234567",
        "10000000008",
        "02.01.1990",
        "2026/971",
        "kov/35",
        "hakaret",
        "kucukcekmece",
        "KÜÇÜKÇEKMECE",
        "2026/501",
        "ahmet silivri",
        "müşteki ahmet",
    ] {
        c.set_search_text(query);
        let dash = c.dashboard();
        assert_eq!(dash.rows.len(), 1, "query={query:?}");
        assert_eq!(dash.rows[0].id, open_case.id, "query={query:?}");
        assert_eq!(dash.search_result_summary, "1 / 2 dosya");
        assert!(!dash.has_no_filtered_cases);
    }
    c.set_search_text("bulunamayan kelime");
    let dash = c.dashboard();
    assert!(dash.rows.is_empty());
    assert!(dash.has_no_filtered_cases);
    assert_eq!(
        dash.empty_message,
        "Bu anahtar kelimelerle eşleşen dosya yok. Aramayı veya durum filtresini değiştirin."
    );
    assert_eq!(dash.search_result_summary, "0 / 2 dosya");

    // Closed filter combines with keyword search.
    c.set_search_text("");
    c.set_case_filter_index(1);
    let dash = c.dashboard();
    assert_eq!(dash.rows.len(), 1);
    assert_eq!(dash.rows[0].id, closed_case.id);
    c.set_search_text("tehdit");
    assert_eq!(c.dashboard().rows.len(), 1);
    c.set_search_text("hakaret");
    assert!(c.dashboard().rows.is_empty());
    // Tümü includes open + closed (not trashed), and search still applies.
    c.set_case_filter_index(2);
    c.set_search_text("suç yok");
    assert!(c.dashboard().rows.is_empty());
    c.set_search_text("2026/501");
    assert_eq!(c.dashboard().rows.len(), 1);
    // Silinenler searches within trashed rows.
    c.set_search_text("");
    c.set_case_filter_index(3);
    let dash = c.dashboard();
    assert_eq!(dash.rows.len(), 1);
    assert_eq!(dash.rows[0].id, trashed_case.id);
    assert_eq!(c.search_text(), "");
    c.set_search_text("darp");
    assert_eq!(c.dashboard().rows.len(), 1);
    assert_eq!(c.search_text(), "darp");
}

#[test]
fn dashboard_empty_messages_and_party_previews() {
    let (_dir, store, mut c) = new_controller();
    save_valid_profile(&mut c);
    // No cases at all: default filter message, not a no-match condition.
    let dash = c.dashboard();
    assert!(dash.rows.is_empty());
    assert_eq!(dash.cases_count, 0);
    assert!(!dash.has_no_filtered_cases);
    assert_eq!(
        dash.empty_message,
        "Açık dosyanız yok. Yeni dosya oluşturabilir veya Kapalı / Tümü filtresine geçebilirsiniz."
    );

    let case = CaseFile {
        id: Uuid::new_v4(),
        agency_name: "İstanbul".into(),
        conciliation_no: "2026/700".into(),
        investigation_no: "2026/700-1".into(),
        offense_summary: "Suç".into(),
        process_type: ProcessType::Prosecution,
        prosecution_no: "KOV/700".into(),
        ..Default::default()
    };
    store.save_case(&case).unwrap();
    c.reload_cases();
    let row = c.dashboard().rows.into_iter().next().unwrap();
    assert_eq!(row.party_count_text, "0");
    assert!(!row.has_parties);
    assert!(row.party_entries.is_empty());
    assert_eq!(row.process_number_text, "Kovuşturma: KOV/700");
    assert_eq!(row.status_text, "Açık");

    let mut child = Party {
        id: Uuid::new_v4(),
        case_id: case.id,
        first_name: "Ali".into(),
        last_name: "Kaya".into(),
        role_code: PartyRoleCode::AdliSurectekiCocuk,
        role_display_name: "Adli Süreçteki Çocuk".into(),
        offer_required: false,
        ..Default::default()
    };
    let guardian = Party {
        id: Uuid::new_v4(),
        case_id: case.id,
        first_name: "Veli".into(),
        last_name: "Kaya".into(),
        role_code: PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        role_display_name: "Adli Süreçteki Çocuğun Kanuni Temsilcisi".into(),
        is_legal_representative: true,
        represented_party_id: Some(child.id),
        offer_required: true,
        ..Default::default()
    };
    child.legal_representative_id = Some(guardian.id);
    let ordinary = Party {
        id: Uuid::new_v4(),
        case_id: case.id,
        first_name: "Ece".into(),
        last_name: "Demir".into(),
        role_code: PartyRoleCode::Magdur,
        role_display_name: "Mağdur".into(),
        offer_required: true,
        ..Default::default()
    };
    store
        .save_parties(&[child.clone(), guardian.clone(), ordinary.clone()])
        .unwrap();
    c.reload_cases();
    let row = c.dashboard().rows.into_iter().next().unwrap();
    assert_eq!(row.party_count_text, "3");
    assert!(row.has_parties);
    assert_eq!(row.party_entries.len(), 3);
    let child_entry = row.party_entries.iter().find(|p| p.full_name == "Ali Kaya").unwrap();
    assert_eq!(child_entry.role_text, "Adli Süreçteki Çocuk");
    let guardian_entry = row
        .party_entries
        .iter()
        .find(|p| p.full_name == "Veli Kaya")
        .unwrap();
    assert_eq!(guardian_entry.role_text, "Kanuni temsilci");
    // Party summary uses the stored role display names and raw names.
    let search_dash = {
        c.set_search_text("Adli Süreçteki Çocuk: Ali Kaya");
        c.dashboard()
    };
    assert_eq!(search_dash.rows.len(), 1);

    // Closed-only dataset: Açık filter yields the "no open case" message.
    store.delete_case(case.id, CaseDeletionMode::ApplicationOnly).unwrap();
    let closed = CaseFile {
        id: Uuid::new_v4(),
        conciliation_no: "KAPALI".into(),
        status: CaseStatus::Closed,
        ..Default::default()
    };
    store.save_case(&closed).unwrap();
    c.reload_cases();
    c.set_search_text("");
    c.set_case_filter_index(0);
    let dash = c.dashboard();
    assert!(dash.rows.is_empty());
    assert!(dash.has_no_filtered_cases);
    assert_eq!(
        dash.empty_message,
        "Açık dosyanız yok. Yeni dosya oluşturabilir veya Kapalı / Tümü filtresine geçebilirsiniz."
    );
    assert_eq!(dash.search_result_summary, "Açık dosyalar: 0 (toplam 1)");
    // A filter with no rows in other states gets the generic empty message.
    let (_dir2, store2, mut c2) = new_controller();
    save_valid_profile(&mut c2);
    let open = base_case("İstanbul", "2026/1");
    store2.save_case(&open).unwrap();
    c2.reload_cases();
    c2.set_case_filter_index(1);
    let dash2 = c2.dashboard();
    assert!(dash2.rows.is_empty());
    assert!(dash2.has_no_filtered_cases);
    assert_eq!(
        dash2.empty_message,
        "Bu durumda dosya yok. Diğer durum filtrelerine bakabilirsiniz."
    );
}

#[test]
fn location_text_tracks_profile_dashboard_editor_tabs_and_closed_state() {
    let (_dir, store, mut c) = new_controller();
    assert_eq!(c.current_location(), "Uzlaştırmacı profili");
    save_valid_profile(&mut c);
    assert_eq!(c.current_location(), "Anasayfa");

    c.new_case();
    assert_eq!(c.current_location(), "Anasayfa  /  Yeni dosya  /  Dosya bilgileri");
    for (tab, label) in [
        (0, "Dosya bilgileri"),
        (1, "Taraflar"),
        (2, "Teklif formu"),
        (3, "Ek belgeler"),
        (4, "Uzlaştırma Raporu"),
    ] {
        c.selected_tab = tab;
        let location = c.current_location();
        assert!(location.contains("Yeni dosya"), "{location}");
        assert!(location.contains(label), "{location}");
        assert!(!location.contains("Kapalı"));
    }
    // Out-of-range tab index is clamped to the report label.
    c.selected_tab = 99;
    assert!(c.current_location().ends_with("Uzlaştırma Raporu"));
    c.selected_tab = 2;
    c.case_form.conciliation_no = " 2026/88 ".into();
    assert!(c.current_location().contains("Uzl. No. 2026/88"));
    c.cancel_case();
    assert_eq!(c.current_location(), "Anasayfa");

    // A saved open case keeps the editor path with its number.
    let open = base_case("İstanbul", "2026/321");
    store.save_case(&open).unwrap();
    c.reload_cases();
    assert!(c.open_case(open.id));
    assert_eq!(c.selected_tab, 0);
    c.selected_tab = 3;
    let location = c.current_location();
    assert!(location.contains("Uzl. No. 2026/321"), "{location}");
    assert!(location.contains("Ek belgeler"), "{location}");
    assert!(!location.contains("Kapalı"));
    c.selected_tab = 99;
    assert!(c.current_location().ends_with("Uzlaştırma Raporu"));

    // Closed cases append the Kapalı marker.
    let mut closed = base_case("İstanbul", "2026/654");
    closed.id = Uuid::new_v4();
    closed.status = CaseStatus::Closed;
    store.save_case(&closed).unwrap();
    c.reload_cases();
    assert!(c.open_case(closed.id));
    c.selected_tab = 1;
    let location = c.current_location();
    assert!(location.contains("Uzl. No. 2026/654"), "{location}");
    assert!(location.contains("Taraflar"), "{location}");
    assert!(location.ends_with(" · Kapalı"), "{location}");

    // Backup location overrides editor/dashboard.
    c.open_backups();
    assert_eq!(c.current_location(), "Yedekleme");
    assert!(!c.is_dashboard_visible());
}

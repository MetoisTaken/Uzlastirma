use std::sync::Arc;
use tempfile::tempdir;
use uzlastirma_app_core::Controller;
use uzlastirma_domain::{CaseStatus, PartyRoleCode};
use uzlastirma_persistence::Store;
use uzlastirma_uyap::*;

fn sample_snapshot() -> UyapSnapshot {
    UyapSnapshot {
        profile: UyapProfilePayload {
            user: UyapUserInfo {
                tc_kimlik_no: "10000000146".into(),
                adi: "TEST".into(),
                soyadi: "UZLAŞTIRMACI".into(),
                sicil_no: "55443".into(),
                uzlastirmaci_mi: true,
            },
            address: Some(UyapAddressInfo {
                email: "test@example.test".into(),
                cep: "5329876543".into(),
                adres: "Örnek Mah. No:1".into(),
                ilce_adi: "Beşiktaş".into(),
                il_adi: "İstanbul".into(),
                ..Default::default()
            }),
            ibans: vec![UyapIbanInfo {
                banka_adi: "ÖRNEK BANK".into(),
                iban_numarasi: "TR330006100519786457841326".into(),
                hesap_aktifmi: "E".into(),
            }],
        },
        active_cases: vec![UyapCaseDetail {
            summary: UyapCaseSummary {
                dosya_id: "1001".into(),
                birim_id: "20".into(),
                birim_adi: "İstanbul Cumhuriyet Başsavcılığı".into(),
                dosya_no: "2026/400".into(),
                gorevlendirme_tarihi: "03.04.2026".into(),
                gorev_onay_red_tarihi: "04.04.2026".into(),
                uzlastirmaci_dosya_durum_kod: Some(1),
                ..Default::default()
            },
            parties: vec![UyapPartyRaw {
                guncel_kisi_kurum_no: "77".into(),
                adi: "DENİZ ÖRNEK".into(),
                rol: "Şüpheli".into(),
                tc_no: "33333333330".into(),
                btk_phones: vec!["5350001122".into()],
                ..Default::default()
            }],
            requests: Vec::new(),
        }],
        historical_cases: vec![UyapCaseSummary {
            dosya_id: "900".into(),
            birim_adi: "Küçükçekmece Cumhuriyet Başsavcılığı".into(),
            dosya_no: "2023/111".into(),
            gorevlendirme_tarihi: "01.02.2023".into(),
            uzlastirmaci_dosya_durum_kod: Some(10),
            uzlasma_sonuc_turu_acklm: "Edimsiz Uzlaşma".into(),
            ..Default::default()
        }],
        incoming_count: 2,
        include_history: true,
        ..Default::default()
    }
}

#[test]
fn uyap_sync_completes_first_run_and_populates_dashboard() {
    let dir = tempdir().unwrap();
    let store = Arc::new(Store::open_portable(dir.path()).unwrap());
    let mut controller = Controller::new(store, dir.path().join("Templates"));
    assert!(controller.is_first_run);
    assert!(controller.is_profile_visible());

    let summary = controller.apply_uyap_sync(&sample_snapshot()).unwrap();
    assert!(summary.profile_created);
    assert_eq!(summary.cases_added, 2);
    assert_eq!(summary.closed_cases_added, 1);
    assert!(!controller.is_first_run);
    assert!(controller.is_dashboard_visible());
    assert_eq!(controller.profile_form.full_name, "TEST UZLAŞTIRMACI");
    assert_eq!(controller.profile_form.registry_no, "55443");

    // Açık filtrede 1 aktif dosya görünür.
    assert_eq!(controller.dashboard().rows.len(), 1);
    // Tümü filtresinde açık + kapalı = 2 dosya görünür.
    controller.set_case_filter_index(2);
    assert_eq!(controller.dashboard().rows.len(), 2);
}

#[test]
fn uyap_sync_keeps_unsaved_editor_edits_and_refreshes_clean_editor() {
    let dir = tempdir().unwrap();
    let store = Arc::new(Store::open_portable(dir.path()).unwrap());
    let mut controller = Controller::new(store, dir.path().join("Templates"));
    controller.apply_uyap_sync(&sample_snapshot()).unwrap();

    let open_id = controller.dashboard().rows[0].id;
    assert!(controller.open_case(open_id));
    controller.selected_tab = 1; // Taraflar sekmesi

    // Kirli (kaydedilmemiş) form varken eşitleme kullanıcının yazdığını bozmamalı.
    controller.case_form.investigation_no = "2026/9999".into();
    controller.case_form.offense_summary = "Taslak suç özeti".into();
    assert!(controller.has_unsaved_work());

    let mut snap2 = sample_snapshot();
    snap2.active_cases[0].parties.push(UyapPartyRaw {
        guncel_kisi_kurum_no: "78".into(),
        adi: "ECE ÖRNEK".into(),
        rol: "Müşteki".into(),
        tc_no: "44444444440".into(),
        ..Default::default()
    });
    controller.apply_uyap_sync(&snap2).unwrap();
    assert_eq!(controller.case_form.offense_summary, "Taslak suç özeti");

    // Kaydedip temiz hâlde tekrar eşitleyince açık editör sekmesini koruyarak güncel tarafları gösterir.
    assert!(controller.save_case());
    assert!(!controller.has_unsaved_work());
    controller.apply_uyap_sync(&snap2).unwrap();
    assert_eq!(controller.selected_tab, 1);
    assert_eq!(controller.parties.len(), 2);
    assert!(controller
        .parties
        .iter()
        .any(|p| p.role_code == PartyRoleCode::Musteki && p.first_name == "ECE"));
    assert_eq!(controller.current_case.as_ref().unwrap().status, CaseStatus::Open);
}

#[test]
fn uyap_sync_preserves_unsaved_profile_edits_during_first_run() {
    let dir = tempdir().unwrap();
    let store = Arc::new(Store::open_portable(dir.path()).unwrap());
    let mut controller = Controller::new(store, dir.path().join("Templates"));
    assert!(controller.is_first_run);

    // Kullanıcı ilk kurulumda telefonunu ve adresini elle yazmış olsun.
    controller.profile_form.phone = "0505 111 22 33".into();
    controller.profile_form.address = "Elle girilen büro adresi".into();

    controller.apply_uyap_sync(&sample_snapshot()).unwrap();

    // Elle yazılan telefon ve adres korunmalı, boş olan ad/TC/sicil UYAP'tan tamamlanmalı.
    assert_eq!(controller.profile_form.phone, "0505 111 22 33");
    assert_eq!(controller.profile_form.address, "Elle girilen büro adresi");
    assert_eq!(controller.profile_form.full_name, "TEST UZLAŞTIRMACI");
    assert_eq!(controller.profile_form.registry_no, "55443");
}

#[test]
fn uyap_detected_first_extension_auto_prepares_second_extension_even_without_approval_date() {
    let dir = tempdir().unwrap();
    let store = Arc::new(Store::open_portable(dir.path()).unwrap());
    let mut controller = Controller::new(store.clone(), dir.path().join("Templates"));

    let mut snap = sample_snapshot();
    // UYAP 20 günlük 1. ek süre bildirdi ancak onay tarihi satırı boş.
    snap.active_cases[0].summary.ek_sure = Some(20);
    snap.active_cases[0].requests.clear();
    controller.apply_uyap_sync(&snap).unwrap();

    let case_id = store.list_cases().unwrap()[0].id;
    assert!(controller.open_case(case_id));
    let opened = controller.current_case.as_ref().unwrap();
    assert!(opened.extension1_enabled);
    assert_eq!(opened.extension1_days, 20);
    assert!(opened.extension1_date.is_none());

    // 1. ek süre tespit edildiği için Ek Belgeler otomatik "İkinci ek süre" seçili açılmalı ve engellenmemeli.
    assert_eq!(controller.petition_type_index, 1);
    assert!(controller.can_work_with_petition());
    assert!(controller.can_generate_additional_document());
    assert!(controller.petition_context_notice().contains("2. ek süre dilekçesi hazırlandı"));
}

use chrono::NaiveDate;
use tempfile::tempdir;
use uzlastirma_domain::*;
use uzlastirma_persistence::Store;
use uzlastirma_uyap::*;

fn synthetic_snapshot() -> UyapSnapshot {
    UyapSnapshot {
        profile: UyapProfilePayload {
            user: UyapUserInfo {
                tc_kimlik_no: "10000000146".into(),
                adi: "DENEME".into(),
                soyadi: "UZLAŞTIRMACI".into(),
                sicil_no: "42424".into(),
                uzlastirmaci_mi: true,
            },
            address: Some(UyapAddressInfo {
                email: "deneme@example.test".into(),
                cep: "5321112233".into(),
                tel: String::new(),
                adres: "Test Mah. 1. Sok. No:2".into(),
                il_adi: "İstanbul".into(),
                ilce_adi: "Şişli".into(),
                ..Default::default()
            }),
            ibans: vec![UyapIbanInfo {
                banka_adi: "TEST BANKASI".into(),
                iban_numarasi: "TR330006100519786457841326".into(),
                hesap_aktifmi: "E".into(),
            }],
        },
        active_cases: vec![UyapCaseDetail {
            summary: UyapCaseSummary {
                dosya_id: "90001".into(),
                birim_id: "101".into(),
                birim_adi: "İstanbul Cumhuriyet Başsavcılığı".into(),
                dosya_no: "2026/1234".into(),
                dosya_tur_kod_aciklama: "Uzlaştırma Dosyası".into(),
                gorevlendirme_tarihi: "01.05.2026 09:00".into(),
                gorev_onay_red_tarihi: "02.05.2026 10:00".into(),
                gorevlendirme_suresi: Some(30),
                ek_sure: Some(0),
                uzl_cbs_dosya_durumu: "Aktif".into(),
                uzlastirmaci_dosya_durum_kod: Some(1),
                ..Default::default()
            },
            parties: vec![
                UyapPartyRaw {
                    guncel_kisi_kurum_no: "8801".into(),
                    adi: "AYŞE ÖRNEK".into(),
                    rol: "Müşteki".into(),
                    tc_no: "11111111110".into(),
                    btk_phones: vec!["5332223344".into()],
                    addresses: vec![UyapPartyAddress {
                        adres_turu: "Mernis Adresi".into(),
                        adres: "Örnek Cad. No:10".into(),
                        ilce_adi: "Kadıköy".into(),
                        il_adi: "İstanbul".into(),
                    }],
                    ..Default::default()
                },
                UyapPartyRaw {
                    guncel_kisi_kurum_no: "8802".into(),
                    adi: "CAN ÖRNEK".into(),
                    rol: "Suça Sürüklenen Çocuk".into(),
                    tc_no: "22222222220".into(),
                    guardians: vec!["MEHMET ÖRNEK".into()],
                    ..Default::default()
                },
            ],
            requests: Vec::new(),
        }],
        historical_cases: vec![
            UyapCaseSummary {
                dosya_id: "70001".into(),
                birim_id: "102".into(),
                birim_adi: "İstanbul Anadolu Cumhuriyet Başsavcılığı".into(),
                dosya_no: "2024/888".into(),
                gorevlendirme_tarihi: "10.03.2024".into(),
                gorev_onay_red_tarihi: "11.03.2024".into(),
                uzlastirmaci_dosya_durum_kod: Some(10),
                uzlasma_sonuc_turu_acklm: "Edimsiz Uzlaşma".into(),
                ..Default::default()
            },
            UyapCaseSummary {
                dosya_id: "70002".into(),
                birim_adi: "İstanbul Cumhuriyet Başsavcılığı".into(),
                dosya_no: "2024/889".into(),
                uzlastirmaci_dosya_durum_kod: Some(9),
                uzlastirmaci_dosya_durumu: "Reddedildi".into(),
                ..Default::default()
            },
        ],
        incoming_count: 1,
        include_history: true,
        ..Default::default()
    }
}

#[test]
fn uyap_sync_initial_and_idempotent_repeat() {
    let dir = tempdir().unwrap();
    let store = Store::open_portable(dir.path()).unwrap();
    let snap = synthetic_snapshot();

    let first = store.apply_uyap_sync(&snap).unwrap();
    assert!(first.profile_created);
    assert_eq!(first.cases_added, 2);
    assert_eq!(first.closed_cases_added, 1);
    assert_eq!(first.cases_skipped, 1);
    assert_eq!(first.parties_added, 3); // Müşteki + Çocuk + Veli
    assert_eq!(first.incoming_count, 1);

    let profile = store.load_profile().unwrap().unwrap();
    assert_eq!(profile.full_name, "DENEME UZLAŞTIRMACI");
    assert_eq!(profile.registry_no, "42424");
    assert_eq!(profile.phone, "0532 111 22 33");
    assert_eq!(profile.iban, "TR33 0006 1005 1978 6457 8413 26");

    // İkinci eşitleme mükerrer kayıt oluşturmamalı.
    let second = store.apply_uyap_sync(&snap).unwrap();
    assert!(!second.profile_created);
    assert!(!second.profile_updated);
    assert_eq!(second.cases_added, 0);
    assert_eq!(second.cases_updated, 0);
    assert_eq!(second.parties_added, 0);
    assert_eq!(second.parties_updated, 0);
    assert_eq!(store.list_cases().unwrap().len(), 2);
}

#[test]
fn uyap_sync_preserves_local_edits_and_links_manual_cases() {
    let dir = tempdir().unwrap();
    let store = Store::open_portable(dir.path()).unwrap();

    // Kullanıcı daha önce dosyayı ve tarafı elle açmış olsun.
    let mut manual_case = CaseFile {
        agency_name: "İstanbul".into(),
        conciliation_no: "2026/1234".into(),
        offense_summary: "Hakaret (elle yazılmış özet)".into(),
        ..CaseFile::default()
    };
    store.save_case(&manual_case).unwrap();

    let manual_party = Party {
        case_id: manual_case.id,
        first_name: "AYŞE".into(),
        last_name: "ÖRNEK".into(),
        tc_kimlik_no: "11111111110".into(),
        father_name: "KEMAL".into(),
        phone: "0500 999 88 77".into(), // kullanıcının güncellediği numara
        role_code: PartyRoleCode::Musteki,
        role_display_name: "Müşteki".into(),
        ..Party::default()
    };
    store.save_party(&manual_party).unwrap();

    let summary = store.apply_uyap_sync(&synthetic_snapshot()).unwrap();
    // 2026/1234 eşleşti, sadece kapalı 2024/888 yeni eklendi.
    assert_eq!(summary.cases_added, 1);
    assert_eq!(summary.cases_updated, 1);

    let cases = store.list_cases().unwrap();
    assert_eq!(cases.len(), 2);
    manual_case = store.load_case_by_id(manual_case.id).unwrap().unwrap();
    // Elle yazılmış suç özeti korunmalı, boş olan görevlendirme tarihi dolmalı.
    assert_eq!(manual_case.offense_summary, "Hakaret (elle yazılmış özet)");
    assert_eq!(
        manual_case.assignment_date,
        NaiveDate::from_ymd_opt(2026, 5, 1)
    );

    let parties = store.list_parties(manual_case.id).unwrap();
    assert_eq!(parties.len(), 3);
    let ayse = parties.iter().find(|p| p.id == manual_party.id).unwrap();
    // Kullanıcının girdiği baba adı ve telefon ezilmemeli; boş olan adres tamamlanmalı!
    assert_eq!(ayse.father_name, "KEMAL");
    assert_eq!(ayse.phone, "0500 999 88 77");
    assert!(ayse.turkey_address.contains("Kadıköy"));
}

#[test]
fn uyap_sync_transitions_open_case_to_closed_when_report_accepted() {
    let dir = tempdir().unwrap();
    let store = Store::open_portable(dir.path()).unwrap();

    let mut snap = synthetic_snapshot();
    store.apply_uyap_sync(&snap).unwrap();

    // Sonraki eşitlemede 90001 artık aktif listeden çıkmış, geçmiş listede kod=10 ile kapanmış olsun.
    let closed_case = UyapCaseSummary {
        dosya_id: "90001".into(),
        birim_id: "101".into(),
        birim_adi: "İstanbul Cumhuriyet Başsavcılığı".into(),
        dosya_no: "2026/1234".into(),
        uzlastirmaci_dosya_durum_kod: Some(10),
        uzlasma_sonuc_turu_acklm: "Uzlaşma Sağlanamadı".into(),
        ..Default::default()
    };
    snap.active_cases.clear();
    snap.historical_cases.push(closed_case);

    let second = store.apply_uyap_sync(&snap).unwrap();
    assert_eq!(second.cases_added, 0);
    assert_eq!(second.cases_updated, 1);

    let cases = store.list_cases().unwrap();
    let updated = cases.iter().find(|c| c.conciliation_no == "2026/1234").unwrap();
    assert_eq!(updated.status, CaseStatus::Closed);
    assert_eq!(updated.result, REPORT_RESULT_NO_AGREEMENT);
    // Daha önce çekilen taraflar korunmalı!
    assert_eq!(store.list_parties(updated.id).unwrap().len(), 3);
}

#[test]
fn uyap_sync_disbursements_are_idempotent_and_update_payment_status() {
    let dir = tempdir().unwrap();
    let store = Store::open_portable(dir.path()).unwrap();

    let mut snap = synthetic_snapshot();
    snap.disbursements = vec![
        UyapDisbursementRaw {
            birim_adi: "İstanbul Anadolu Cumhuriyet Başsavcılığı".into(),
            dosya_no: "2024/888".into(),
            ucret: 400_000,
            masraf: 0,
            toplam_miktar: 400_000,
            gelir_vergisi: 60_000,
            damga_vergisi: 3_036,
            yatirilan_miktar: 336_964,
            aciklama: "Beklemede".into(),
            period_year: Some(2024),
        },
        // Aynı satırın tekrarı tekilleştirilmeli.
        UyapDisbursementRaw {
            birim_adi: "İstanbul Anadolu Cumhuriyet Başsavcılığı".into(),
            dosya_no: "2024/888".into(),
            ucret: 400_000,
            masraf: 0,
            toplam_miktar: 400_000,
            gelir_vergisi: 60_000,
            damga_vergisi: 3_036,
            yatirilan_miktar: 336_964,
            aciklama: "Beklemede".into(),
            period_year: Some(2024),
        },
    ];

    let s1 = store.apply_uyap_sync(&snap).unwrap();
    assert_eq!(s1.disbursements_added, 1);
    assert_eq!(s1.disbursements_updated, 0);
    assert_eq!(store.list_disbursements().unwrap().len(), 1);

    // Aynı veride ikinci eşitleme hiçbir değişiklik yapmamalı.
    let s2 = store.apply_uyap_sync(&snap).unwrap();
    assert_eq!(s2.disbursements_added, 0);
    assert_eq!(s2.disbursements_updated, 0);

    // UYAP'ta durum "Ödeme Emri Hazırlandı" olarak değiştiğinde satır yerinde güncellenmeli.
    snap.disbursements[0].aciklama = "Ödeme Emri Hazırlandı".into();
    snap.disbursements.truncate(1);
    let s3 = store.apply_uyap_sync(&snap).unwrap();
    assert_eq!(s3.disbursements_added, 0);
    assert_eq!(s3.disbursements_updated, 1);
    let list = store.list_disbursements().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].status_text, "Ödeme Emri Hazırlandı");
    assert_eq!(list[0].net_kurus, 336_964);
}

#[test]
fn uyap_sync_never_overrides_manual_edits_clears_or_reopened_cases() {
    let dir = tempdir().unwrap();
    let store = Store::open_portable(dir.path()).unwrap();

    let mut snap = synthetic_snapshot();
    snap.active_cases[0].summary.ek_sure = Some(20);
    store.apply_uyap_sync(&snap).unwrap();

    // Kullanıcı eşitleme sonrasında dosyada elle değişiklik yapsın:
    // 1) Ek süreyi kapatsın, 2) Kapalı dosyayı yeniden açsın, 3) Taraf telefon/adresini silsin veya değiştirsin.
    let future_ts = chrono::Utc::now() + chrono::Duration::seconds(5);
    let mut active = store
        .list_cases()
        .unwrap()
        .into_iter()
        .find(|c| c.conciliation_no == "2026/1234")
        .unwrap();
    assert!(active.extension1_enabled);
    active.extension1_enabled = false;
    active.extension1_days = 0;
    active.prosecution_no.clear();
    active.offense_summary = "Elle girilen suç özeti".into();
    active.updated_at = future_ts;
    store.save_case(&active).unwrap();

    let mut closed = store
        .list_cases()
        .unwrap()
        .into_iter()
        .find(|c| c.conciliation_no == "2024/888")
        .unwrap();
    assert_eq!(closed.status, CaseStatus::Closed);
    closed.status = CaseStatus::Open;
    closed.closed_at = None;
    closed.result.clear();
    closed.updated_at = future_ts;
    store.save_case(&closed).unwrap();

    let mut ayse = store
        .list_parties(active.id)
        .unwrap()
        .into_iter()
        .find(|p| p.first_name == "AYŞE")
        .unwrap();
    ayse.phone.clear(); // Kullanıcı yanlış UYAP numarasını bilerek sildi.
    ayse.turkey_address = "Elle girilen güncel adres".into();
    ayse.updated_at = future_ts;
    store.save_party(&ayse).unwrap();

    // Sonraki iki eşitleme de kullanıcının elle düzenlemelerini ve sildiklerini korumalı!
    for _ in 0..2 {
        store.apply_uyap_sync(&snap).unwrap();
        let active_after = store.load_case_by_id(active.id).unwrap().unwrap();
        assert!(!active_after.extension1_enabled, "Kaldırılan ek süre geri gelmemeli");
        assert_eq!(active_after.offense_summary, "Elle girilen suç özeti");

        let closed_after = store.load_case_by_id(closed.id).unwrap().unwrap();
        assert_eq!(closed_after.status, CaseStatus::Open, "Elle yeniden açılan dosya tekrar kapatılmamalı");
        assert!(closed_after.result.is_empty(), "Elle silinen sonuç geri yazılmamalı");

        let ayse_after = store
            .list_parties(active.id)
            .unwrap()
            .into_iter()
            .find(|p| p.id == ayse.id)
            .unwrap();
        assert!(ayse_after.phone.is_empty(), "Elle silinen telefon geri yazılmamalı");
        assert_eq!(ayse_after.turkey_address, "Elle girilen güncel adres");
    }
}

#[test]
fn uyap_sync_field_level_protection_allows_new_extension_and_dedups_guardian_and_reddiyat_corrections() {
    let dir = tempdir().unwrap();
    let store = Store::open_portable(dir.path()).unwrap();

    let mut snap = synthetic_snapshot();
    snap.disbursements = vec![UyapDisbursementRaw {
        birim_adi: "İstanbul Anadolu Cumhuriyet Başsavcılığı".into(),
        dosya_no: "2024/888".into(),
        ucret: 400_000,
        masraf: 0,
        toplam_miktar: 400_000,
        gelir_vergisi: 60_000,
        damga_vergisi: 3_036,
        yatirilan_miktar: 336_964,
        aciklama: "Beklemede".into(),
        period_year: Some(2024),
    }];
    store.apply_uyap_sync(&snap).unwrap();

    // 1) Kullanıcı dosyada yalnızca suç özetini ve esas numarasını elle düzeltsin.
    let mut active = store
        .list_cases()
        .unwrap()
        .into_iter()
        .find(|c| c.conciliation_no == "2026/1234")
        .unwrap();
    active.offense_summary = "Basit yaralama".into();
    active.prosecution_no = "2026/9999".into();
    store.save_case(&active).unwrap();

    // 2) Kullanıcı veli/vasi adındaki bir harfi düzeltsin.
    let mut guardian = store
        .list_parties(active.id)
        .unwrap()
        .into_iter()
        .find(|p| p.is_legal_representative)
        .unwrap();
    guardian.last_name = "ÖRNEKOĞLU".into();
    store.save_party(&guardian).unwrap();

    // 3) Sonraki UYAP eşitlemesinde 1. ek süre (20 gün) onaylansın ve reddiyat tutarı güncellensin.
    snap.active_cases[0].summary.ek_sure = Some(20);
    snap.disbursements[0].ucret = 450_000;
    snap.disbursements[0].toplam_miktar = 450_000;
    snap.disbursements[0].yatirilan_miktar = 380_000;
    snap.disbursements[0].aciklama = "Ödendi".into();

    let res = store.apply_uyap_sync(&snap).unwrap();
    assert_eq!(res.parties_added, 0, "Adı düzeltilen veli/vasi mükerrer eklenmemeli");
    assert_eq!(res.disbursements_added, 0, "Reddiyat tutar düzeltmesi mükerrer satır açmamalı");
    assert_eq!(res.disbursements_updated, 1);

    let active_after = store.load_case_by_id(active.id).unwrap().unwrap();
    assert_eq!(active_after.offense_summary, "Basit yaralama");
    assert_eq!(active_after.prosecution_no, "2026/9999");
    assert!(
        active_after.extension1_enabled && active_after.extension1_days == 20,
        "Başka bir alanı düzenlenmiş dosyaya UYAP'tan yeni onaylanan 1. ek süre yine de işlenmeli"
    );

    let parties_after = store.list_parties(active.id).unwrap();
    assert_eq!(parties_after.len(), 3);
    let guardian_after = parties_after.iter().find(|p| p.id == guardian.id).unwrap();
    assert_eq!(guardian_after.last_name, "ÖRNEKOĞLU");

    let disb_after = store.list_disbursements().unwrap();
    assert_eq!(disb_after.len(), 1);
    assert_eq!(disb_after[0].fee_kurus, 450_000);
    assert_eq!(disb_after[0].net_kurus, 380_000);
    assert_eq!(disb_after[0].status_text, "Ödendi");
}

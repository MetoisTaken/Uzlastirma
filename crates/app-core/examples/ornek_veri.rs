//! Arayüz sınamaları için uydurma kayıtlar üretir; gerçek kişi bilgisi içermez.
//!
//! `cargo run -p uzlastirma-app-core --example ornek_veri -- <klasör> <şablon klasörü> bos|profil|dosya|belge|tanitim|cok <adet>`
//! `olc`, `cok` ile oluşturulmuş veri üzerinde çekirdek açılışını ve liste yenilemesini ölçer.

use std::sync::Arc;
use std::time::Instant;
use uzlastirma_app_core::*;
use uzlastirma_domain::*;
use uzlastirma_persistence::Store;
fn d(offset: i64) -> String { (chrono::Local::now().date_naive() + chrono::Duration::days(offset)).format("%d.%m.%Y").to_string() }
fn case(c: &mut Controller, no: &str, agency: &str, offense: &str, start: i64, kov: bool) {
    c.new_case();
    c.case_form.agency_name = agency.into(); c.case_form.conciliation_no = no.into();
    c.case_form.process_type_index = kov as usize;
    c.case_form.set_active_process_no(if kov { "İstanbul 10. Ağır Ceza Mah. 2026/584" } else { "2026/14582" });
    c.case_form.offense_summary = offense.into();
    c.case_form.assignment_date_text = d(start - 2); c.case_form.documents_received_date_text = d(start - 1); c.case_form.process_start_date_text = d(start);
    assert!(c.save_case(), "{}", c.message);
}
fn party(c: &mut Controller, role: PartyRoleCode, f: &str, l: &str) {
    c.reset_party_form(); c.set_party_role_index(role as usize);
    let p = &mut c.party_form;
    p.first_name = f.into(); p.last_name = l.into(); p.tc_kimlik_no = "10000000008".into(); p.phone = "05320000000".into();
    p.address = "Örnek Mahallesi, Deneme Sokak No: 12 Daire: 4, Küçükçekmece / İstanbul".into(); p.father_name = "Baba".into(); p.mother_name = "Anne".into(); p.birth_place = "İstanbul".into(); p.birth_date_text = "01.02.1990".into();
    if role == PartyRoleCode::AdliSurectekiCocuk { p.guardian_first_name="Veli".into(); p.guardian_last_name=l.into(); p.guardian_tc_kimlik_no="10000000016".into(); p.guardian_phone="05330000000".into(); p.guardian_address="Aynı adres".into(); }
    if role == PartyRoleCode::Vekil { p.attorney_bar_association="İstanbul Barosu".into(); p.attorney_bar_registration_no="54321".into(); }
    if role == PartyRoleCode::Vekil { let id=c.parties[0].id; c.party_form.attorney_client_id=Some(id); }
    assert!(c.add_party(), "{}", c.message);
}

/// README'deki ekran görüntülerinin kayıtları.
fn showcase(c: &mut Controller) {
    use PartyRoleCode::{AdliSurectekiCocuk, Musteki, Supheli, Vekil};
    let others = [
        ("2026/427", "İstanbul", "Mala zarar verme", -4, false, ("Kerem", "Örnek"), ("Derya", "Deneme")),
        ("2026/423", "Bakırköy", "Tehdit", -9, true, ("Burak", "Örnek"), ("Elif", "Deneme")),
        ("2026/421", "Kadıköy", "Hakaret", -13, false, ("Hasan", "Örnek"), ("Ayşe", "Deneme")),
    ];
    for (no, agency, offense, start, kov, suspect, victim) in others {
        case(c, no, agency, offense, start, kov);
        party(c, Supheli, suspect.0, suspect.1);
        party(c, Musteki, victim.0, victim.1);
        assert!(c.save_case(), "{}", c.message);
    }
    case(c, "2026/418", "Küçükçekmece", "Basit yaralama", -42, false);
    party(c, Supheli, "Mehmet", "Örnek"); party(c, Musteki, "Zeynep", "Deneme"); party(c, AdliSurectekiCocuk, "Efe", "Örnek"); party(c, Vekil, "Selin", "Deneme");
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into(); c.case_form.report_date_text = d(0); c.case_form.report_place = "Küçükçekmece".into();
    assert!(c.save_case(), "{}", c.message);
    assert!(c.generate_offers(), "{}", c.message);
    assert!(c.generate_report(), "{}", c.message);
    c.set_petition_reason("Ortak görüşme tarihi belirlenemedi");
    assert!(c.generate_extension_petition(), "{}", c.message);
    payments(c);
}

/// "Analiz ve Reddiyatlar" ekranı için uydurma geçmiş dosya ve ödemeler.
fn payments(c: &mut Controller) {
    use uzlastirma_uyap::{UyapCaseSummary, UyapDisbursementRaw, UyapSnapshot};
    let this_year = chrono::Datelike::year(&chrono::Local::now().date_naive());
    let agencies = ["Küçükçekmece", "İstanbul", "Bakırköy", "Kadıköy"];
    let results = ["Edimsiz Uzlaşma", "Edimli Uzlaşma", "Edimsiz Uzlaşma", "Uzlaşma Sağlanamadı"];
    let mut snapshot = UyapSnapshot { include_history: true, ..Default::default() };
    for (back, count) in [(4, 5), (3, 8), (2, 7), (1, 11), (0, 9)] {
        let year = this_year - back;
        for i in 0..count {
            let agency = format!("{} Cumhuriyet Başsavcılığı", agencies[i % agencies.len()]);
            let number = format!("{year}/{}", 100 + i * 17);
            let fee = 150_000 + 45_000 * (4 - back) as i64 + 12_500 * (i % 4) as i64;
            let expense = 7_500 * (i % 3) as i64;
            let (income_tax, stamp_tax) = (fee / 5, fee * 759 / 100_000);
            snapshot.historical_cases.push(UyapCaseSummary {
                dosya_id: format!("{year}{i}"),
                birim_adi: agency.clone(),
                dosya_no: number.clone(),
                gorevlendirme_tarihi: format!("{:02}.{:02}.{year}", 3 + i, 1 + i % 12),
                uzlastirmaci_dosya_durum_kod: Some(10),
                uzlasma_sonuc_turu_acklm: results[i % results.len()].into(),
                ..Default::default()
            });
            snapshot.disbursements.push(UyapDisbursementRaw {
                birim_adi: agency,
                dosya_no: number,
                ucret: fee,
                masraf: expense,
                toplam_miktar: fee + expense,
                gelir_vergisi: income_tax,
                damga_vergisi: stamp_tax,
                yatirilan_miktar: fee + expense - income_tax - stamp_tax,
                aciklama: if back == 0 && i > 6 { "Sarf kararı bekleniyor" } else { "Ödeme emri tamamlandı" }.into(),
                period_year: Some(year),
            });
        }
    }
    c.apply_uyap_sync(&snapshot).unwrap();
}

fn many_cases(store: &Store, count: usize) {
    let today = chrono::Local::now().date_naive();
    for index in 0..count {
        let file = CaseFile {
            agency_name: "Küçükçekmece".into(),
            conciliation_no: format!("2026/{}", index + 1000),
            investigation_no: format!("2026/{}", index + 5000),
            offense_summary: "Hakaret ve basit yaralama".into(),
            process_start_date: Some(today - chrono::Duration::days((index % 60) as i64)),
            status: if index % 5 == 0 { CaseStatus::Closed } else { CaseStatus::Open },
            ..CaseFile::default()
        };
        store.save_case(&file).unwrap();
        for (name, role) in [("Deneme", PartyRoleCode::Supheli), ("Örnek", PartyRoleCode::Musteki)] {
            store.save_party(&Party {
                case_id: file.id,
                first_name: name.into(),
                last_name: format!("Kişi {}", index + 1),
                role_code: role,
                role_display_name: role.label().into(),
                ..Party::default()
            }).unwrap();
        }
    }
}

fn measure(folder: &str, templates: &str) {
    // İlk otomatik yedek alma, açılış ölçümüne dahil edilmez.
    let store = Store::open_portable(folder).unwrap();
    store.create_automatic_backup_if_due(chrono::Utc::now());
    let mut startup = Vec::new();
    let mut refresh = Vec::new();
    for _ in 0..11 {
        let start = Instant::now();
        let mut controller = Controller::new(
            Arc::new(Store::attach_portable(folder).unwrap()), templates.into(),
        );
        let count = controller.dashboard().cases_count;
        assert!(count > 0, "Ölçüm için önce örnek dosya oluşturun");
        startup.push(start.elapsed());
        let start = Instant::now();
        controller.reload_cases();
        assert_eq!(controller.dashboard().cases_count, count);
        refresh.push(start.elapsed());
    }
    startup.sort_unstable();
    refresh.sort_unstable();
    println!("Açılış {:.2} ms, liste yenileme {:.2} ms (11 çalıştırmanın ortancası)",
        startup[5].as_secs_f64() * 1000.0, refresh[5].as_secs_f64() * 1000.0);
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a[3] == "olc" {
        measure(&a[1], &a[2]);
        return;
    }
    let mut c = Controller::new(Arc::new(Store::open_portable(&a[1]).unwrap()), a[2].clone().into());
    if a[3] == "bos" { return; }
    let p = &mut c.profile_form;
    p.full_name = "Deneme Uzlaştırmacı".into(); p.tc_kimlik_no = "10000000146".into(); p.registry_no = "34567".into(); p.phone = "05321112233".into(); p.email = "deneme@example.com".into(); p.bank_name = "Örnek Bank".into(); p.iban = "TR330006100519786457841326".into(); p.address = "Deneme Caddesi No: 1, İstanbul".into();
    assert!(c.save_profile(), "{}", c.message);
    if a[3] == "profil" { return; }
    if a[3] == "cok" {
        many_cases(&c.store, a[4].parse().expect("Dosya adedi sayı olmalıdır"));
        return;
    }
    if a[3] == "tanitim" { showcase(&mut c); return; }
    case(&mut c, "2026/101", "İstanbul", "Hakaret", -40, false);
    case(&mut c, "2026/102", "Küçükçekmece", "Tehdit, basit yaralama ve kişilerin huzur ve sükûnunu bozma", -26, false);
    party(&mut c, PartyRoleCode::Supheli, "Mehmet", "Örnek"); party(&mut c, PartyRoleCode::Musteki, "Ayşe", "Deneme");
    case(&mut c, "2026/103", "Silivri", "Taksirle yaralama", -3, true);
    party(&mut c, PartyRoleCode::Supheli, "Ali", "Kaya");
    case(&mut c, "2026/104", "Büyükçekmece", "Mala zarar verme", -10, false);
    party(&mut c, PartyRoleCode::Supheli, "Hasan", "Kapalı");
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into(); c.case_form.report_date_text = d(0); c.case_form.report_place = "Büyükçekmece".into();
    assert!(c.close_case(), "{}", c.message);
    case(&mut c, "2026/105", "Küçükçekmece", "Basit yaralama", -12, false);
    party(&mut c, PartyRoleCode::Supheli, "Mehmet", "Yıldız"); party(&mut c, PartyRoleCode::Musteki, "Zeynep", "Uzunsoyadlıoğlu"); party(&mut c, PartyRoleCode::AdliSurectekiCocuk, "Efe", "Yıldız"); party(&mut c, PartyRoleCode::Vekil, "Selin", "Avukat");
    c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into(); c.case_form.report_date_text = d(0); c.case_form.report_place = "Küçükçekmece".into();
    assert!(c.save_case());
    if a[3] == "belge" {
        assert!(c.generate_offers(), "{}", c.message);
        assert!(c.generate_report(), "{}", c.message);
        c.set_petition_reason("Ortak görüşme tarihi belirlenemedi");
        assert!(c.generate_extension_petition(), "{}", c.message);
        c.manual_backup();
    }
}

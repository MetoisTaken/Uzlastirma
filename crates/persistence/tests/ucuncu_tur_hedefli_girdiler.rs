use chrono::{Duration, Utc};
use uuid::Uuid;
use uzlastirma_domain::*;
use uzlastirma_persistence::{GenerationInputs, Store};

fn temp_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("Veriler"), dir.path().join("Dosyalar")).unwrap();
    (dir, store)
}

fn sample_case(number: &str) -> CaseFile {
    CaseFile {
        agency_name: "Örnek Kurum".into(),
        conciliation_no: number.into(),
        investigation_no: "2026/100".into(),
        offense_summary: "Örnek suç".into(),
        ..Default::default()
    }
}

fn sample_party(case_id: Uuid, first_name: &str) -> Party {
    Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: first_name.into(),
        last_name: "Örnek".into(),
        tc_kimlik_no: "10000000008".into(),
        role_code: PartyRoleCode::Musteki,
        role_display_name: PartyRoleCode::Musteki.label().into(),
        ..Default::default()
    }
}

#[test]
fn hedefli_girdi_denetimi_dosya_profil_ve_hedef_tarafla_sinirli_kalir() {
    let (_dir, store) = temp_store();
    let profile = MediatorProfile {
        full_name: "Örnek Uzlaştırmacı".into(),
        tc_kimlik_no: "01234567890".into(),
        registry_no: "12345".into(),
        ..Default::default()
    };
    store.save_profile(&profile).unwrap();

    let case1 = sample_case("2026/901");
    let mut case2 = sample_case("2026/902");
    store.save_case(&case1).unwrap();
    store.save_case(&case2).unwrap();
    let p1 = sample_party(case1.id, "Deniz");
    let p2 = sample_party(case1.id, "Ece");
    let p3 = sample_party(case2.id, "Başka");
    store.save_parties(&[p1.clone(), p2.clone()]).unwrap();
    store.save_party(&p3).unwrap();

    assert_eq!(store.load_case_by_id(case1.id).unwrap().unwrap().id, case1.id);
    assert_eq!(store.load_case_by_id(case2.id).unwrap().unwrap().id, case2.id);
    assert!(store.load_case_by_id(Uuid::new_v4()).unwrap().is_none());

    let expected = [p1.clone()];
    let inputs = GenerationInputs {
        prior_case: Some(&case1),
        expected_case: &case1,
        expected_profile: Some(&profile),
        expected_parties: &expected,
        all_parties: false,
    };
    assert!(store.generation_inputs_match(&inputs).unwrap());

    // Başka dosya, başka taraf ve aynı dosyadaki hedef dışı taraf değişimi
    // hedefli teklif denetimini bozmaz.
    case2.agency_name = "Değişen Kurum".into();
    store.save_case(&case2).unwrap();
    let mut p3_changed = p3.clone();
    p3_changed.first_name = "BaşkaYeni".into();
    store.save_party(&p3_changed).unwrap();
    let mut p2_changed = p2.clone();
    p2_changed.first_name = "EceYeni".into();
    store.save_party(&p2_changed).unwrap();
    assert!(store.generation_inputs_match(&inputs).unwrap());

    // Yalnız zaman damgası değişimi içerik değişikliği sayılmaz.
    let later = Utc::now() + Duration::seconds(60);
    let mut case_same = case1.clone();
    case_same.updated_at = later;
    store.save_case(&case_same).unwrap();
    let mut profile_same = profile.clone();
    profile_same.updated_at = later;
    store.save_profile(&profile_same).unwrap();
    let mut p1_same = p1.clone();
    p1_same.updated_at = later;
    store.save_party(&p1_same).unwrap();
    let expected = [p1_same.clone()];
    let inputs = GenerationInputs {
        prior_case: Some(&case1),
        expected_case: &case1,
        expected_profile: Some(&profile),
        expected_parties: &expected,
        all_parties: false,
    };
    assert!(store.generation_inputs_match(&inputs).unwrap());

    // Hedef tarafın içeriği değişirse eski girdi kabul edilmez.
    let mut p1_changed = p1_same.clone();
    p1_changed.first_name = "KisiYeni".into();
    store.save_party(&p1_changed).unwrap();
    assert!(!store.generation_inputs_match(&inputs).unwrap());
    store.save_party(&p1_same).unwrap();
    assert!(store.generation_inputs_match(&inputs).unwrap());

    // Dosya içeriği değişirse reddedilir.
    let mut case_changed = case1.clone();
    case_changed.agency_name = "Yeni Kurum".into();
    store.save_case(&case_changed).unwrap();
    assert!(!store.generation_inputs_match(&inputs).unwrap());
    store.save_case(&case_same).unwrap();
    assert!(store.generation_inputs_match(&inputs).unwrap());

    // Profil içeriği değişirse reddedilir.
    let mut profile_changed = profile.clone();
    profile_changed.full_name = "Profil Yenilendi".into();
    store.save_profile(&profile_changed).unwrap();
    assert!(!store.generation_inputs_match(&inputs).unwrap());
    store.save_profile(&profile_same).unwrap();
    assert!(store.generation_inputs_match(&inputs).unwrap());

    // Rapor gibi tam taraf listesi karşılaştıran denetim, hedef dışı tarafın
    // değişmesini de ve yeni taraf eklenmesini yakalar.
    let all_now = store.list_parties(case1.id).unwrap();
    assert_eq!(all_now.len(), 2);
    let all_inputs = GenerationInputs {
        prior_case: Some(&case1),
        expected_case: &case1,
        expected_profile: Some(&profile),
        expected_parties: &all_now,
        all_parties: true,
    };
    assert!(store.generation_inputs_match(&all_inputs).unwrap());

    let mut p4 = sample_party(case1.id, "YeniTaraf");
    store.save_party(&p4).unwrap();
    assert!(!store.generation_inputs_match(&all_inputs).unwrap(), "yeni taraf tam listede görünmeli");
    let all_with_new = store.list_parties(case1.id).unwrap();
    let all_inputs = GenerationInputs {
        prior_case: Some(&case_same),
        expected_case: &case_same,
        expected_profile: Some(&profile_same),
        expected_parties: &all_with_new,
        all_parties: true,
    };
    assert!(store.generation_inputs_match(&all_inputs).unwrap());

    // Hedef dışı tarafın içeriği değişince tam liste denetimi reddeder.
    let mut p2_again = all_with_new.iter().find(|party| party.id == p2.id).unwrap().clone();
    p2_again.first_name = "EceSon".into();
    store.save_party(&p2_again).unwrap();
    assert!(!store.generation_inputs_match(&all_inputs).unwrap());

    p4.first_name = "YeniTarafSon".into();
    store.save_party(&p4).unwrap();
    let all_changed = store.list_parties(case1.id).unwrap();
    let refreshed_inputs = GenerationInputs {
        prior_case: Some(&case_same),
        expected_case: &case_same,
        expected_profile: Some(&profile_same),
        expected_parties: &all_changed,
        all_parties: true,
    };
    assert!(store.generation_inputs_match(&refreshed_inputs).unwrap());
}

#[test]
fn hedefli_girdi_denetimi_onceki_ya_da_planlanan_dosya_icerigini_kabul_eder() {
    let (_dir, store) = temp_store();
    let prior = sample_case("2026/903");
    store.save_case(&prior).unwrap();
    let mut planned = prior.clone();
    planned.report_place = "PLANLANAN".into();

    let inputs = GenerationInputs {
        prior_case: Some(&prior),
        expected_case: &planned,
        expected_profile: None,
        expected_parties: &[],
        all_parties: false,
    };
    assert!(
        store.generation_inputs_match(&inputs).unwrap(),
        "planlanan form kaydedilmemişken depodaki önceki içerik geçerli olmalı"
    );
    store.save_case(&planned).unwrap();
    assert!(
        store.generation_inputs_match(&inputs).unwrap(),
        "planlanan form üretim sırasında kaydedilirse yeni içerik geçerli olmalı"
    );
    let mut other = prior.clone();
    other.report_place = "BASKA".into();
    store.save_case(&other).unwrap();
    assert!(
        !store.generation_inputs_match(&inputs).unwrap(),
        "ne önceki ne planlanan içerikle eşleşmeyen değişiklik reddedilmeli"
    );
    store.save_case(&prior).unwrap();
    assert!(store.generation_inputs_match(&inputs).unwrap());
}

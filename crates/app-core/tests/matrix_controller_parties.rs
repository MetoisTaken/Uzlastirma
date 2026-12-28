use std::path::{Path, PathBuf};
use std::sync::Arc;

use tempfile::TempDir;
use uuid::Uuid;

use uzlastirma_app_core::*;
use uzlastirma_domain::*;
use uzlastirma_persistence::Store;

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

fn save_profile(c: &mut Controller) {
    c.profile_form.full_name = "Ayşe Uzlaştırmacı".into();
    c.profile_form.tc_kimlik_no = "01234567890".into();
    c.profile_form.registry_no = "12345".into();
    c.profile_form.phone = "05321234567".into();
    c.profile_form.address = "Örnek adres".into();
    c.profile_form.iban = "TR000000000000000000000000".into();
    c.profile_form.bank_name = "Örnek Bank".into();
    assert!(c.save_profile(), "message={} errors={:?}", c.message, c.errors);
}

fn fill_case_form(c: &mut Controller) {
    c.case_form.agency_name = "Küçükçekmece".into();
    c.case_form.conciliation_no = "2026/001".into();
    c.case_form.process_type_index = 0;
    c.case_form.investigation_no = "2026/100".into();
    c.case_form.offense_summary = "Örnek suç".into();
    c.case_form.assignment_date_text = "01.11.2026".into();
    c.case_form.documents_received_date_text = "05.11.2026".into();
    c.case_form.process_start_date_text = "11.11.2026".into();
}

fn add_valid_case(c: &mut Controller) {
    c.new_case();
    fill_case_form(c);
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
}

fn fill_personal_party(c: &mut Controller, first: &str, last: &str, tc: &str) {
    c.reset_party_form();
    c.party_form.first_name = first.into();
    c.party_form.last_name = last.into();
    c.party_form.tc_kimlik_no = tc.into();
    c.party_form.phone = "0532 123 45 67".into();
    c.party_form.address = "Örnek Mahalle".into();
    c.party_form.birth_date_text = "02.01.1990".into();
}

fn add_party_of_role(c: &mut Controller, role: PartyRoleCode, first: &str, last: &str, tc: &str) {
    fill_personal_party(c, first, last, tc);
    c.set_party_role_index(role as usize);
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
}

#[test]
fn add_party_validations_cover_personal_guardian_and_attorney_fields() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_case_form(&mut c);

    // Adding a party auto-saves a valid dirty case, then reports party field errors.
    c.reset_party_form();
    c.set_party_role_index(PartyRoleCode::Musteki as usize);
    assert!(!c.add_party());
    assert_eq!(store.list_cases().unwrap().len(), 1, "valid case must auto-save");
    let case = store.list_cases().unwrap().into_iter().next().unwrap();
    assert!(store.list_parties(case.id).unwrap().is_empty());
    assert_eq!(c.selected_tab, 1);
    assert_eq!(c.first_invalid_field, "PartyFirstName");
    assert_eq!(c.error("PartyFirstName"), "Ad girin.");
    assert_eq!(c.error("PartyLastName"), "Soyad girin.");
    assert_eq!(c.error("PartyTcKimlikNo"), "11 rakam girin.");
    assert_eq!(
        c.message,
        "Ad girin. Düzeltilmesi gereken 3 alan var; işaretli alanları kontrol edin."
    );
    assert_eq!(c.notification_title, "Kontrol gerekli");

    // Identity and phone errors.
    c.party_form.first_name = "Ali".into();
    c.party_form.last_name = "Veli".into();
    c.party_form.tc_kimlik_no = "123".into();
    assert!(!c.add_party());
    assert_eq!(c.error("PartyFirstName"), "");
    assert_eq!(c.error("PartyTcKimlikNo"), "11 rakam girin.");
    assert_eq!(c.error("PartyLastName"), "");
    c.party_form.tc_kimlik_no = "10000000008".into();
    c.party_form.phone = "abc".into();
    assert!(!c.add_party());
    assert_eq!(c.error("PartyTcKimlikNo"), "");
    assert!(c.error("PartyPhone").contains("Telefon 0 (5XX)"));

    // Birth date format and future checks.
    c.party_form.phone = "05321234567".into();
    c.party_form.birth_date_text = "31.02.2026".into();
    assert!(!c.add_party());
    assert!(c.error("PartyBirthDateText").contains("Geçerli bir tarih"));
    c.party_form.birth_date_text = "01.01.2999".into();
    assert!(!c.add_party());
    assert!(c.error("PartyBirthDateText").contains("gelecekte olamaz"));
    c.party_form.birth_date_text = "".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    assert_eq!(
        c.message,
        "Taraf kaydedildi. Kontrol basamağı uyuşmuyor, yine de kaydedilebilir."
    );
    let parties = store.list_parties(case.id).unwrap();
    assert_eq!(parties.len(), 1);
    assert_eq!(parties[0].first_name, "Ali");
    assert_eq!(parties[0].last_name, "Veli");
    assert_eq!(parties[0].role_code, PartyRoleCode::Musteki);
    assert_eq!(parties[0].role_display_name, "Müşteki");
    assert!(parties[0].offer_required);
    assert!(!parties[0].is_legal_representative);
    assert!(parties[0].birth_date.is_none());
    assert_eq!(c.parties.len(), 1);

    // Child role requires guardian fields and saves a linked pair.
    fill_personal_party(&mut c, "Deniz", "Yılmaz", "10000000016");
    c.set_party_role_index(PartyRoleCode::AdliSurectekiCocuk as usize);
    c.party_form.birth_date_text = "02.01.2015".into();
    assert!(!c.add_party());
    assert_eq!(c.error("GuardianFirstName"), "Temsilcinin adını girin.");
    assert_eq!(c.error("GuardianLastName"), "Temsilcinin soyadını girin.");
    assert_eq!(
        c.error("GuardianTcKimlikNo"),
        "11 rakam girin."
    );
    assert!(c.error("PartyFirstName").is_empty());
    assert_eq!(c.first_invalid_field, "GuardianFirstName");
    assert_eq!(
        c.message,
        "Temsilcinin adını girin. Düzeltilmesi gereken 3 alan var; işaretli alanları kontrol edin."
    );
    let party_count_before = store.list_parties(case.id).unwrap().len();
    assert_eq!(party_count_before, 1, "failed child save must not add rows");

    c.party_form.guardian_first_name = "Veli".into();
    c.party_form.guardian_last_name = "Yılmaz".into();
    c.party_form.guardian_tc_kimlik_no = "12".into();
    c.party_form.guardian_phone = "xyz".into();
    c.party_form.guardian_birth_date_text = "01.01.2999".into();
    assert!(!c.add_party());
    assert_eq!(c.error("GuardianTcKimlikNo"), "11 rakam girin.");
    assert!(c.error("GuardianPhone").contains("Telefon 0 (5XX)"));
    assert!(c.error("GuardianBirthDateText").contains("gelecekte olamaz"));
    assert_eq!(c.error("GuardianFirstName"), "");

    c.party_form.guardian_tc_kimlik_no = "10000000024".into();
    c.party_form.guardian_phone = "05321234567".into();
    c.party_form.guardian_birth_date_text = "05.05.1980".into();
    c.party_form.guardian_address = "Veli adresi".into();
    c.party_form.guardian_father_name = "Orhan".into();
    c.party_form.guardian_mother_name = "Sevgi".into();
    c.party_form.guardian_birth_place = "Silivri".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let parties = store.list_parties(case.id).unwrap();
    assert_eq!(parties.len(), 3);
    let child = parties.iter().find(|p| p.first_name == "Deniz").unwrap();
    let guardian = parties.iter().find(|p| p.first_name == "Veli").unwrap();
    assert_eq!(child.role_code, PartyRoleCode::AdliSurectekiCocuk);
    assert_eq!(child.legal_representative_id, Some(guardian.id));
    assert!(!child.offer_required, "child offer checkbox is forced off");
    assert_eq!(child.birth_date, Some(chrono::NaiveDate::from_ymd_opt(2015, 1, 2).unwrap()));
    assert_eq!(
        guardian.role_code,
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi
    );
    assert_eq!(guardian.represented_party_id, Some(child.id));
    assert!(guardian.is_legal_representative);
    assert!(guardian.offer_required);
    assert_eq!(guardian.father_name, "Orhan");
    assert_eq!(guardian.mother_name, "Sevgi");
    assert_eq!(guardian.birth_place, "Silivri");
    assert_eq!(guardian.birth_date, Some(chrono::NaiveDate::from_ymd_opt(1980, 5, 5).unwrap()));
    assert_eq!(guardian.turkey_address, "Veli adresi");

    // Attorney role requires a selected client and bar details.
    fill_personal_party(&mut c, "Avukat", "Kerem", "10000000032");
    c.party_form.father_name = "YokSayılmalı".into();
    c.set_party_role_index(PartyRoleCode::Vekil as usize);
    assert!(!c.party_form.is_personal_identity_visible());
    assert!(c.party_form.is_attorney_visible());
    assert!(!c.party_form.is_guardian_visible());
    assert!(!c.add_party());
    assert_eq!(c.error("SelectedAttorneyClientId"), "Temsil ettiği tarafı seçin.");
    assert_eq!(c.error("AttorneyBarAssociation"), "Baroyu girin.");
    assert_eq!(c.error("AttorneyBarRegistrationNo"), "Sicil numarasını girin.");
    assert_eq!(c.first_invalid_field, "SelectedAttorneyClientId");
    assert!(c.error("PartyTcKimlikNo").is_empty());

    let client = parties.iter().find(|p| p.first_name == "Ali").unwrap().clone();
    c.party_form.attorney_client_id = Some(client.id);
    c.party_form.attorney_bar_association = "İstanbul Barosu".into();
    c.party_form.attorney_bar_registration_no = "00482".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let parties = store.list_parties(case.id).unwrap();
    assert_eq!(parties.len(), 4);
    let attorney = parties.iter().find(|p| p.first_name == "Avukat").unwrap();
    assert_eq!(attorney.role_code, PartyRoleCode::Vekil);
    assert_eq!(attorney.role_display_name, "Vekil");
    assert_eq!(attorney.attorney_client_id, Some(client.id));
    assert_eq!(attorney.bar_association, "İstanbul Barosu");
    assert_eq!(attorney.bar_registration_no, "00482");
    assert!(attorney.father_name.is_empty(), "personal field must be ignored for Vekil");
    assert!(attorney.birth_date.is_none());
    assert!(!attorney.is_legal_representative);
    assert!(attorney.represented_party_id.is_none());
    assert!(attorney.legal_representative_id.is_none());

    // Attorney client choices exclude Vekil and the editing party.
    let choices = c.attorney_clients(Some(client.id));
    assert_eq!(choices.len(), 2, "child and guardian remain, attorney and client excluded");
    assert!(choices.iter().all(|(id, _)| *id != attorney.id && *id != client.id));
    assert!(choices.iter().any(|(_, label)| label == "Deniz Yılmaz · Adli Süreçteki Çocuk"));
    assert!(c.attorney_clients(None).iter().any(|(id, _)| *id == client.id));
    assert!(c.attorney_clients(None).iter().all(|(id, _)| *id != attorney.id));

    // Editing the attorney reuses its identity and can switch the client.
    c.edit_party(attorney.id);
    assert_eq!(c.party_form.role_index, PartyRoleCode::Vekil as usize);
    assert_eq!(c.party_form.attorney_client_id, Some(client.id));
    assert_eq!(c.party_form.attorney_bar_association, "İstanbul Barosu");
    assert_eq!(c.party_form.attorney_bar_registration_no, "00482");
    let guardian = parties.iter().find(|p| p.first_name == "Veli").unwrap();
    c.party_form.attorney_client_id = Some(guardian.id);
    c.party_form.attorney_bar_registration_no = "999".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let parties = store.list_parties(case.id).unwrap();
    assert_eq!(parties.len(), 4);
    let updated = parties.iter().find(|p| p.id == attorney.id).unwrap();
    assert_eq!(updated.attorney_client_id, Some(guardian.id));
    assert_eq!(updated.bar_registration_no, "999");
    assert_eq!(updated.bar_association, "İstanbul Barosu");

    // Invalid role sent directly through the form field is rejected.
    c.reset_party_form();
    c.party_form.role_index = 22;
    c.party_form.first_name = "Rol".into();
    c.party_form.last_name = "Dışı".into();
    c.party_form.tc_kimlik_no = "10000000040".into();
    assert!(!c.add_party());
    assert_eq!(c.message, "Dosyadaki rolü seçin. İşaretli alanı kontrol edin.");
}

#[test]
fn party_form_role_visibility_capture_and_dirty_snapshot() {
    let mut form = PartyForm::new_default();
    assert!(form.offer_required);
    assert!(form.is_personal_identity_visible());
    assert!(!form.is_guardian_visible());
    assert!(!form.is_attorney_visible());
    assert_eq!(form.capture().len(), 23);
    assert_eq!(form.capture()[6], "true");
    form.offer_required = false;
    assert_eq!(form.capture()[6], "false");

    // Child role includes guardian fields, omits attorney fields and forces offer false in capture.
    form = PartyForm::new_default();
    form.role_index = PartyRoleCode::AdliSurectekiCocuk as usize;
    form.first_name = " Ali ".into();
    form.last_name = " Veli ".into();
    form.tc_kimlik_no = " 10000000008 ".into();
    form.address = " Adres ".into();
    form.phone = " 0532 ".into();
    form.offer_required = true;
    form.father_name = " Baba ".into();
    form.mother_name = " Anne ".into();
    form.birth_place = " İstanbul ".into();
    form.birth_date_text = " 02.01.2015 ".into();
    form.guardian_first_name = " Veli ".into();
    form.guardian_last_name = " Kaya ".into();
    form.guardian_tc_kimlik_no = " 10000000024 ".into();
    form.guardian_address = " Veli Adres ".into();
    form.guardian_phone = " 0533 ".into();
    form.guardian_father_name = " Orhan ".into();
    form.guardian_mother_name = " Sevgi ".into();
    form.guardian_birth_place = " Silivri ".into();
    form.guardian_birth_date_text = " 05.05.1980 ".into();
    form.attorney_bar_association = " Baro ".into();
    form.attorney_bar_registration_no = " 123 ".into();
    form.attorney_client_id = Some(Uuid::nil());
    assert!(form.is_guardian_visible());
    assert!(form.is_personal_identity_visible());
    assert!(!form.is_attorney_visible());
    let captured = form.capture();
    assert_eq!(
        captured,
        vec![
            form.role_index.to_string(),
            "Ali".to_string(),
            "Veli".to_string(),
            "10000000008".to_string(),
            "Adres".to_string(),
            "0532".to_string(),
            "false".to_string(),
            "Baba".to_string(),
            "Anne".to_string(),
            "İstanbul".to_string(),
            "02.01.2015".to_string(),
            "Veli".to_string(),
            "Kaya".to_string(),
            "10000000024".to_string(),
            "Veli Adres".to_string(),
            "0533".to_string(),
            "Orhan".to_string(),
            "Sevgi".to_string(),
            "Silivri".to_string(),
            "05.05.1980".to_string(),
            "".to_string(),
            "".to_string(),
            "".to_string(),
        ]
    );

    // Attorney role hides personal identity and includes attorney fields.
    form.role_index = PartyRoleCode::Vekil as usize;
    form.offer_required = false;
    assert!(!form.is_personal_identity_visible());
    assert!(form.is_attorney_visible());
    assert!(!form.is_guardian_visible());
    let id = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
    form.attorney_client_id = Some(id);
    let captured = form.capture();
    assert_eq!(captured[6], "false");
    assert_eq!(&captured[7..11], &[""; 4]);
    assert_eq!(&captured[11..20], &[""; 9]);
    assert_eq!(captured[20], "Baro");
    assert_eq!(captured[21], "123");
    assert_eq!(captured[22], "11111111222233334444555555555555");

    // Ordinary role hides guardian and attorney fields but keeps personal fields.
    form.role_index = PartyRoleCode::Musteki as usize;
    form.offer_required = true;
    assert!(form.is_personal_identity_visible());
    let captured = form.capture();
    assert_eq!(captured[6], "true");
    assert_eq!(captured[7], "Baba");
    assert_eq!(captured[11], "");
    assert_eq!(captured[20], "");
    assert_eq!(captured[22], "");

    // Controller dirty tracking uses the same trimmed capture baseline.
    let (_dir, _store, mut c) = new_controller();
    save_profile(&mut c);
    add_valid_case(&mut c);
    add_party_of_role(&mut c, PartyRoleCode::Musteki, "Ali", "Veli", "10000000008");
    let party = c.parties[0].clone();
    c.edit_party(party.id);
    assert!(!c.party_form_dirty());
    c.party_form.first_name = "Ali   ".into();
    assert!(!c.party_form_dirty(), "trimmed whitespace does not dirty the form");
    c.party_form.first_name = "Ali Can".into();
    assert!(c.party_form_dirty());
    assert!(c.has_unsaved_changes());
    c.reset_party_form();
    assert!(!c.party_form_dirty());
    assert!(c.editing_party.is_none());
    assert!(c.party_form.first_name.is_empty());

    // edit_party with an unknown id leaves the reset form unchanged.
    c.edit_party(Uuid::new_v4());
    assert!(c.editing_party.is_none());
    assert!(!c.party_form_dirty());
}

#[test]
fn set_party_role_index_clamps_and_resets_offer_required() {
    let (_dir, _store, mut c) = new_controller();
    c.set_party_role_index(PartyRoleCode::Mudafi as usize);
    assert_eq!(c.party_form.role_index, PartyRoleCode::Mudafi as usize);
    assert!(!c.party_form.offer_required);
    c.set_party_role_index(PartyRoleCode::Sanik as usize);
    assert!(c.party_form.offer_required);
    assert!(!c.party_form.is_guardian_visible());
    assert!(!c.party_form.is_attorney_visible());
    c.set_party_role_index(PartyRoleCode::AdliSurectekiCocuk as usize);
    assert!(c.party_form.offer_required);
    assert!(c.party_form.is_guardian_visible());
    c.set_party_role_index(PartyRoleCode::Vekil as usize);
    assert!(c.party_form.offer_required);
    assert!(c.party_form.is_attorney_visible());
    // Out-of-range indices clamp to the last role (Borçlunun Kanuni Temsilcisi, index 21).
    c.party_form.offer_required = false;
    c.set_party_role_index(999);
    assert_eq!(c.party_form.role_index, 21);
    assert!(c.party_form.offer_required);
    assert_eq!(c.party_form.role_index, PartyRoleCode::ALL.len() - 1);
    // Müdafi again resets off, and another role turns it back on.
    c.set_party_role_index(PartyRoleCode::Mudafi as usize);
    assert!(!c.party_form.offer_required);
    c.set_party_role_index(PartyRoleCode::Mudafi as usize);
    assert!(!c.party_form.offer_required);
    c.set_party_role_index(PartyRoleCode::Magdur as usize);
    assert!(c.party_form.offer_required);
}

#[test]
fn child_guardian_pair_create_edit_roundtrip_and_delete_confirmation() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    add_valid_case(&mut c);
    fill_personal_party(&mut c, "Deniz", "Yılmaz", "10000000016");
    c.set_party_role_index(PartyRoleCode::AdliSurectekiCocuk as usize);
    c.party_form.birth_date_text = "02.01.2015".into();
    c.party_form.guardian_first_name = "Veli".into();
    c.party_form.guardian_last_name = "Yılmaz".into();
    c.party_form.guardian_tc_kimlik_no = "10000000024".into();
    c.party_form.guardian_address = "Veli adresi".into();
    c.party_form.guardian_phone = "05331234567".into();
    c.party_form.guardian_father_name = "Orhan".into();
    c.party_form.guardian_mother_name = "Sevgi".into();
    c.party_form.guardian_birth_place = "Silivri".into();
    c.party_form.guardian_birth_date_text = "05.05.1980".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let case_id = c.current_case.as_ref().unwrap().id;
    let parties = store.list_parties(case_id).unwrap();
    assert_eq!(parties.len(), 2);
    let child = parties.iter().find(|p| p.role_code == PartyRoleCode::AdliSurectekiCocuk).unwrap().clone();
    let guardian = parties
        .iter()
        .find(|p| p.role_code == PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi)
        .unwrap()
        .clone();
    assert_eq!(c.parties.len(), 2);

    // Editing either member of the pair loads the child form with guardian details.
    for target in [child.id, guardian.id] {
        c.edit_party(target);
        assert_eq!(c.editing_party.as_ref().map(|p| p.id), Some(child.id));
        assert_eq!(c.party_form.role_index, PartyRoleCode::AdliSurectekiCocuk as usize);
        assert_eq!(c.party_form.first_name, "Deniz");
        assert_eq!(c.party_form.last_name, "Yılmaz");
        assert_eq!(c.party_form.tc_kimlik_no, "10000000016");
        assert_eq!(c.party_form.birth_date_text, "02.01.2015");
        assert_eq!(c.party_form.guardian_first_name, "Veli");
        assert_eq!(c.party_form.guardian_last_name, "Yılmaz");
        assert_eq!(c.party_form.guardian_tc_kimlik_no, "10000000024");
        assert_eq!(c.party_form.guardian_address, "Veli adresi");
        assert_eq!(c.party_form.guardian_phone, "0533 123 45 67");
        assert_eq!(c.party_form.guardian_father_name, "Orhan");
        assert_eq!(c.party_form.guardian_mother_name, "Sevgi");
        assert_eq!(c.party_form.guardian_birth_place, "Silivri");
        assert_eq!(c.party_form.guardian_birth_date_text, "05.05.1980");
        assert!(!c.party_form_dirty());
    }

    // Edit guardian fields through the child form; ids stay stable.
    c.party_form.guardian_first_name = "Mehmet".into();
    c.party_form.guardian_last_name = "Kaya".into();
    c.party_form.guardian_mother_name = "Nermin".into();
    c.party_form.guardian_birth_date_text = "06.06.1979".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let updated = store.list_parties(case_id).unwrap();
    assert_eq!(updated.len(), 2);
    let guardian_after = updated.iter().find(|p| p.id == guardian.id).unwrap();
    assert_eq!(guardian_after.first_name, "Mehmet");
    assert_eq!(guardian_after.last_name, "Kaya");
    assert_eq!(guardian_after.mother_name, "Nermin");
    assert_eq!(guardian_after.birth_date, Some(chrono::NaiveDate::from_ymd_opt(1979, 6, 6).unwrap()));
    assert_eq!(guardian_after.represented_party_id, Some(child.id));
    let child_after = updated.iter().find(|p| p.id == child.id).unwrap();
    assert_eq!(child_after.legal_representative_id, Some(guardian.id));
    assert_eq!(child_after.first_name, "Deniz");

    // Edit child fields, keeping the guardian; ids remain stable.
    c.edit_party(child.id);
    c.party_form.address = "Yeni çocuk adresi".into();
    c.party_form.guardian_phone = "05320000000".into();
    assert!(c.add_party());
    let updated = store.list_parties(case_id).unwrap();
    assert_eq!(updated.len(), 2);
    let child_after = updated.iter().find(|p| p.id == child.id).unwrap();
    assert_eq!(child_after.turkey_address, "Yeni çocuk adresi");
    let guardian_after = updated.iter().find(|p| p.id == guardian.id).unwrap();
    assert_eq!(guardian_after.phone, "05320000000");

    // Delete confirmation requires a pending request; cancel clears it.
    c.request_delete_party(guardian.id);
    let description = c.party_delete_description();
    assert!(description.contains("Adli Süreçteki Çocuğun Kanuni Temsilcisi"), "{description}");
    assert!(description.contains("Mehmet Kaya"), "{description}");
    assert!(description.contains("Bağlı çocuk ve kanuni temsilcisi birlikte silinir."), "{description}");
    c.cancel_delete_party();
    assert_eq!(c.party_delete_description(), "");
    assert!(c.pending_delete_party.is_none());
    assert!(!c.confirm_delete_party());
    assert_eq!(store.list_parties(case_id).unwrap().len(), 2);

    // Requesting deletion then picking another party to edit cancels the pending confirmation.
    add_party_of_role(&mut c, PartyRoleCode::Musteki, "Bağımsız", "Kişi", "10000000040");
    let independent = c.parties.iter().find(|p| p.first_name == "Bağımsız").unwrap().clone();
    c.request_delete_party(child.id);
    c.edit_party(independent.id);
    assert!(c.pending_delete_party.is_none());
    assert_eq!(c.party_delete_description(), "");
    c.reset_party_form();

    // Confirming deletes child + guardian together and preserves unrelated parties.
    c.request_delete_party(child.id);
    let description = c.party_delete_description();
    assert!(description.contains("Adli Süreçteki Çocuk Deniz Yılmaz silinecek."), "{description}");
    assert!(description.contains("Bağlı çocuk ve kanuni temsilcisi birlikte silinir."), "{description}");
    assert!(c.confirm_delete_party());
    assert_eq!(c.message, "Taraf ve varsa bağlı kanuni temsilcisi silindi.");
    assert!(c.pending_delete_party.is_none());
    assert!(c.editing_party.is_none());
    let remaining = store.list_parties(case_id).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, independent.id);
    assert_eq!(c.parties.len(), 1);

    // Deletion is refused when a generated document history references the pair.
    let doc = GeneratedDocumentRecord {
        case_id,
        recipient_party_id: Some(independent.id),
        kind: "Rapor".into(),
        docx_path: "documents/x.docx".into(),
        docx_sha256: "A".repeat(64),
        ..Default::default()
    };
    store.save_document(&doc).unwrap();
    c.request_delete_party(independent.id);
    assert!(!c.confirm_delete_party());
    assert!(c.message.starts_with("Taraf silinemedi."), "message={}", c.message);
    assert!(c.pending_delete_party.is_none());
    assert_eq!(store.list_parties(case_id).unwrap().len(), 1);
    assert_eq!(c.parties.len(), 1);
}

#[test]
fn role_change_restrictions_and_attorney_client_guards() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    add_valid_case(&mut c);
    let case_id = c.current_case.as_ref().unwrap().id;

    // Child + guardian pair created through the controller form.
    c.reset_party_form();
    fill_personal_party(&mut c, "Deniz", "Yılmaz", "10000000016");
    c.set_party_role_index(PartyRoleCode::AdliSurectekiCocuk as usize);
    c.party_form.guardian_first_name = "Veli".into();
    c.party_form.guardian_last_name = "Yılmaz".into();
    c.party_form.guardian_tc_kimlik_no = "10000000024".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let parties = store.list_parties(case_id).unwrap();
    let child = parties.iter().find(|p| p.role_code == PartyRoleCode::AdliSurectekiCocuk).unwrap().clone();

    // Child role cannot change while linked.
    c.edit_party(child.id);
    c.set_party_role_index(PartyRoleCode::Musteki as usize);
    assert!(!c.add_party());
    assert_eq!(
        c.message,
        "Kanuni temsilci bağlantısı varken rol değiştirilemez."
    );
    assert_eq!(
        store.list_parties(case_id).unwrap().iter().find(|p| p.id == child.id).unwrap().role_code,
        PartyRoleCode::AdliSurectekiCocuk
    );
    c.reset_party_form();

    // Non-child representative links adult party; editing loads its own form.
    let adult = Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: "Tuğba".into(),
        last_name: "Öz".into(),
        tc_kimlik_no: "10000000032".into(),
        phone: "05321234567".into(),
        role_code: PartyRoleCode::Katilan,
        role_display_name: "Katılan".into(),
        offer_required: true,
        ..Default::default()
    };
    let guardian = Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: "Rıza".into(),
        last_name: "Öz".into(),
        tc_kimlik_no: "10000000040".into(),
        phone: "05321234567".into(),
        role_code: PartyRoleCode::KatilaninKanuniTemsilcisi,
        role_display_name: "Katılanın Kanuni Temsilcisi".into(),
        offer_required: true,
        is_legal_representative: true,
        represented_party_id: Some(adult.id),
        ..Default::default()
    };
    let mut adult_link = adult.clone();
    adult_link.legal_representative_id = Some(guardian.id);
    store.save_parties(&[adult_link.clone(), guardian.clone()]).unwrap();
    c.reload_cases();
    c.open_case(case_id);

    c.edit_party(guardian.id);
    assert_eq!(c.editing_party.as_ref().map(|p| p.id), Some(guardian.id));
    assert_eq!(c.party_form.role_index, PartyRoleCode::KatilaninKanuniTemsilcisi as usize);
    assert_eq!(c.party_form.first_name, "Rıza");
    assert!(c.party_form.is_personal_identity_visible());
    // Changing this representative's role is refused because a party is linked to it.
    c.set_party_role_index(PartyRoleCode::Katilan as usize);
    assert!(!c.add_party());
    assert_eq!(
        c.message,
        "Kanuni temsilci bağlantısı varken rol değiştirilemez."
    );

    // Editing personal fields preserves the represented link and role.
    c.edit_party(guardian.id);
    c.party_form.father_name = "Kemal".into();
    c.party_form.mother_name = "Selin".into();
    c.party_form.birth_place = "Çatalca".into();
    c.party_form.birth_date_text = "05.05.1980".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let updated = store.list_parties(case_id).unwrap();
    let saved = updated.iter().find(|p| p.id == guardian.id).unwrap();
    assert_eq!(saved.father_name, "Kemal");
    assert_eq!(saved.mother_name, "Selin");
    assert_eq!(saved.birth_place, "Çatalca");
    assert_eq!(saved.birth_date, Some(chrono::NaiveDate::from_ymd_opt(1980, 5, 5).unwrap()));
    assert_eq!(saved.represented_party_id, Some(adult.id));
    assert_eq!(saved.role_code, PartyRoleCode::KatilaninKanuniTemsilcisi);
    assert!(saved.is_legal_representative);

    // Attorney client link blocks turning the client into a Vekil.
    let client = Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: "Efe".into(),
        last_name: "Karaca".into(),
        tc_kimlik_no: "10000000059".into(),
        role_code: PartyRoleCode::Magdur,
        role_display_name: "Mağdur".into(),
        offer_required: true,
        ..Default::default()
    };
    let mut attorney = Party {
        id: Uuid::new_v4(),
        case_id,
        first_name: "Ahmet".into(),
        last_name: "Karaca".into(),
        tc_kimlik_no: "10000000067".into(),
        role_code: PartyRoleCode::Vekil,
        role_display_name: "Vekil".into(),
        offer_required: true,
        attorney_client_id: Some(client.id),
        bar_association: "İstanbul Barosu".into(),
        bar_registration_no: "00482".into(),
        ..Default::default()
    };
    attorney.created_at = chrono::Utc::now();
    store.save_parties(&[client.clone(), attorney.clone()]).unwrap();
    c.reload_cases();
    c.open_case(case_id);
    c.edit_party(client.id);
    c.set_party_role_index(PartyRoleCode::Vekil as usize);
    c.party_form.attorney_bar_association = "Ankara Barosu".into();
    c.party_form.attorney_bar_registration_no = "77".into();
    c.party_form.attorney_client_id = Some(adult.id);
    assert!(!c.add_party());
    assert_eq!(
        c.message,
        "Rolü değiştirmek için önce vekil bağlantısını düzenleyin."
    );
    assert_eq!(
        store.list_parties(case_id).unwrap().iter().find(|p| p.id == client.id).unwrap().role_code,
        PartyRoleCode::Magdur
    );

    // Changing the client to another non-Vekil role is allowed and keeps the attorney link valid.
    c.edit_party(client.id);
    c.set_party_role_index(PartyRoleCode::Sanik as usize);
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let updated = store.list_parties(case_id).unwrap();
    assert_eq!(updated.iter().find(|p| p.id == client.id).unwrap().role_code, PartyRoleCode::Sanik);
    assert_eq!(
        updated.iter().find(|p| p.id == attorney.id).unwrap().attorney_client_id,
        Some(client.id)
    );

    // Editing the attorney keeps the client selection editable.
    c.edit_party(attorney.id);
    assert_eq!(c.party_form.attorney_client_id, Some(client.id));
    assert_eq!(c.party_form.attorney_bar_association, "İstanbul Barosu");
    c.party_form.attorney_bar_association = "Yeni Baro".into();
    assert!(c.add_party());
    let updated = store.list_parties(case_id).unwrap();
    assert_eq!(updated.len(), 6);
    assert_eq!(
        updated.iter().find(|p| p.id == attorney.id).unwrap().bar_association,
        "Yeni Baro"
    );
}

#[test]
fn add_party_auto_saves_dirty_case_but_never_when_case_invalid() {
    let (_dir, store, mut c) = new_controller();
    save_profile(&mut c);
    c.new_case();
    fill_personal_party(&mut c, "Ali", "Veli", "10000000008");
    c.set_party_role_index(PartyRoleCode::Musteki as usize);
    // Case fields are empty: add_party must fail on case validation first.
    assert!(!c.add_party());
    assert!(store.list_cases().unwrap().is_empty());
    assert_eq!(c.error("AgencyName"), "Adli kurum seçin.");
    assert_eq!(c.error("ConciliationNo"), "Uzlaştırma numarasını girin.");
    assert!(!c.error("ActiveProcessNo").is_empty());
    assert_eq!(c.error("OffenseSummary"), "Suç / suçlar alanını doldurun.");
    assert_eq!(c.error("PartyFirstName"), "");
    assert_eq!(c.selected_tab, 0);
    assert!(c.current_case.is_none());

    // Fill the case without pressing save; add_party commits both.
    fill_case_form(&mut c);
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    assert_eq!(
        c.message,
        "Taraf kaydedildi. Kontrol basamağı uyuşmuyor, yine de kaydedilebilir."
    );
    let cases = store.list_cases().unwrap();
    assert_eq!(cases.len(), 1);
    let case_id = cases[0].id;
    assert_eq!(cases[0].agency_name, "Küçükçekmece");
    assert_eq!(store.list_parties(case_id).unwrap().len(), 1);
    assert_eq!(c.current_case.as_ref().map(|c| c.id), Some(case_id));

    // Case form changes are auto-saved before adding another party.
    c.case_form.offense_summary = "Güncellenmiş suç".into();
    fill_personal_party(&mut c, "Ece", "Kaya", "10000000016");
    c.set_party_role_index(PartyRoleCode::Supheli as usize);
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let cases = store.list_cases().unwrap();
    assert_eq!(cases.len(), 1, "case must update, not duplicate");
    assert_eq!(cases[0].offense_summary, "Güncellenmiş suç");
    assert_eq!(store.list_parties(case_id).unwrap().len(), 2);
    assert_eq!(c.parties.len(), 2);
}

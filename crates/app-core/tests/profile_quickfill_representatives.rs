//! Regression tests for related-party phone transfer (child <-> legal representative,
//! Vekil <-> müvekkil, linked legal representative <-> represented party) and for Sanık / Kanuni Temsilci
//! (plus child + guardian) flows through the controller and generated documents.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tempfile::TempDir;
use uzlastirma_app_core::*;
use uzlastirma_documents::dom::{self, Element};
use uzlastirma_domain::*;
use uzlastirma_persistence::Store;

fn templates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}

fn new_controller_in(dir: &TempDir) -> (Arc<Store>, Controller) {
    let base = dir.path().join("app");
    let store = Arc::new(Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap());
    let controller = Controller::new(store.clone(), templates_dir());
    (store, controller)
}

fn save_profile(c: &mut Controller, phone: &str) {
    c.profile_form.full_name = "Ayşe Uzlaştırmacı".into();
    c.profile_form.tc_kimlik_no = "01234567890".into();
    c.profile_form.registry_no = "12345".into();
    c.profile_form.phone = phone.into();
    assert!(c.save_profile(), "message={} errors={:?}", c.message, c.errors);
}

fn new_valid_case(c: &mut Controller, conciliation_no: &str) {
    c.new_case();
    c.case_form.agency_name = "Küçükçekmece".into();
    c.case_form.conciliation_no = conciliation_no.into();
    c.case_form.process_type_index = 0;
    c.case_form.investigation_no = "2026/100".into();
    c.case_form.offense_summary = "Örnek suç".into();
    c.case_form.assignment_date_text = "01.11.2026".into();
    c.case_form.documents_received_date_text = "05.11.2026".into();
    c.case_form.process_start_date_text = "11.11.2026".into();
    assert!(c.save_case(), "message={} errors={:?}", c.message, c.errors);
}

fn fill_party(c: &mut Controller, role: PartyRoleCode, first: &str, last: &str, tc: &str) {
    c.reset_party_form();
    c.set_party_role_index(role as usize);
    c.party_form.first_name = first.into();
    c.party_form.last_name = last.into();
    c.party_form.tc_kimlik_no = tc.into();
    c.party_form.address = format!("{first} adres");
    c.party_form.birth_date_text = "02.01.1990".into();
}

fn add_party(c: &mut Controller, role: PartyRoleCode, first: &str, last: &str, tc: &str) -> Party {
    fill_party(c, role, first, last, tc);
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    c.parties
        .iter()
        .find(|p| p.role_code == role && p.first_name == first && p.last_name == last)
        .cloned()
        .unwrap_or_else(|| panic!("party {first} {last} not found"))
}

fn document_xml(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut entry = archive.by_name("word/document.xml").unwrap();
    let mut xml = String::new();
    entry.read_to_string(&mut xml).unwrap();
    xml
}

fn docx_text(path: &Path) -> String {
    let xml = document_xml(path);
    let mut out = String::new();
    let mut i = 0;
    while i < xml.len() {
        let Some(rel) = xml[i..].find('<') else { break };
        let Some(end) = xml[i + rel..].find('>') else { break };
        let tag = &xml[i + rel..i + rel + end + 1];
        i += rel + end + 1;
        if tag.starts_with("</w:p") {
            out.push('\n');
        }
        if (tag.starts_with("<w:t>") || tag.starts_with("<w:t ")) && !tag.ends_with("/>") {
            if let Some(close) = xml[i..].find("</w:t>") {
                let text = &xml[i..i + close];
                out.push_str(&text.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">"));
                i += close + 6;
            }
        }
    }
    out
}

fn signature_rows(path: &Path) -> Vec<(String, String)> {
    let xml = document_xml(path);
    let root: Element = dom::parse(&xml).unwrap();
    let signature = root
        .descendants_local("tbl")
        .into_iter()
        .find(|table| table.inner_text().contains("................"))
        .expect("signature table missing");
    let mut rows = signature.element_children().filter(|child| child.local() == "tr");
    let heading = rows.next().expect("signature heading row missing");
    assert!(heading.inner_text().contains("İmzalar"));
    // İmzaların arasındaki boş satırlar tek hücredir.
    rows.filter(|row| row.element_children().filter(|c| c.local() == "tc").count() > 1)
        .map(|row| {
            let cells: Vec<&Element> = row.element_children().filter(|c| c.local() == "tc").collect();
            (
                cells[0].inner_text().trim().to_string(),
                cells[1].inner_text().trim().to_string(),
            )
        })
        .collect()
}

#[test]
fn child_guardian_phone_transfer_is_two_way_and_profile_phone_never_leaks() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut c) = new_controller_in(&dir);
    // The mediator's saved profile phone exists, but it is never offered in party forms.
    save_profile(&mut c, "05060568308");
    new_valid_case(&mut c, "2026/010");

    // New party forms have no phone transfer available (the profile phone is not a source).
    c.reset_party_form();
    assert!(!c.child_can_take_guardian_phone());
    assert!(!c.guardian_can_take_child_phone());
    assert!(c.linked_phone_transfer().is_none());
    assert!(c.fill_child_phone_from_guardian().is_none());
    assert!(c.fill_guardian_phone_from_child().is_none());
    assert!(c.fill_linked_phone().is_none());

    // Inline child form: child -> representative transfer.
    fill_party(&mut c, PartyRoleCode::AdliSurectekiCocuk, "Deniz", "Yılmaz", "10000000016");
    c.party_form.birth_date_text = "02.01.2015".into();
    c.party_form.phone = "0324 243 34 22".into();
    assert!(!c.child_can_take_guardian_phone(), "an empty guardian phone is no source");
    assert!(c.guardian_can_take_child_phone());
    assert!(c.fill_child_phone_from_guardian().is_none(), "nothing to copy from the representative");
    let outcome = c.fill_guardian_phone_from_child().expect("child phone can be taken");
    assert_eq!(outcome.value, "0324 243 34 22");
    assert!(outcome.error.is_empty());
    assert_eq!(c.party_form.guardian_phone, "0324 243 34 22");
    assert_eq!(c.party_form.phone, "0324 243 34 22");
    // The embedded child form only uses the inline buttons, never the linked lookup.
    assert!(c.linked_phone_transfer().is_none());

    // Partial/invalid source phones are never offered and never overwrite the target.
    c.party_form.phone = "0532".into();
    assert!(!c.guardian_can_take_child_phone());
    assert!(c.fill_guardian_phone_from_child().is_none());
    assert_eq!(c.party_form.guardian_phone, "0324 243 34 22");

    // Representative -> child transfer, through the same mask/validation path as typing.
    c.party_form.guardian_phone = "+90 506 056 83 08".into();
    c.party_form.phone = "0532".into();
    assert!(c.child_can_take_guardian_phone());
    let outcome = c.fill_child_phone_from_guardian().expect("representative phone can be taken");
    assert_eq!(outcome.value, "+90 506 056 83 08");
    assert!(outcome.error.is_empty());
    assert_eq!(c.party_form.phone, "+90 506 056 83 08");
    assert_eq!(c.party_form.guardian_phone, "+90 506 056 83 08");
    assert!(c.error("PartyPhone").is_empty());

    c.party_form.guardian_first_name = "Veli".into();
    c.party_form.guardian_last_name = "Yılmaz".into();
    c.party_form.guardian_tc_kimlik_no = "10000000024".into();
    c.party_form.guardian_address = "Veli adres".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let case_id = c.current_case.as_ref().unwrap().id;
    let saved = store.list_parties(case_id).unwrap();
    let child = saved.iter().find(|p| p.role_code == PartyRoleCode::AdliSurectekiCocuk).unwrap();
    let guardian = saved
        .iter()
        .find(|p| p.role_code == PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi)
        .unwrap();
    assert_eq!(child.phone, "+90 506 056 83 08");
    assert_eq!(guardian.phone, "+90 506 056 83 08");

    // Sanık role: unrelated to the child/guardian pair, so no transfer is offered at all.
    c.reset_party_form();
    c.set_party_role_index(PartyRoleCode::Sanik as usize);
    c.party_form.phone = "0532 000 00 00".into();
    assert!(!c.child_can_take_guardian_phone());
    assert!(!c.guardian_can_take_child_phone());
    assert!(c.linked_phone_transfer().is_none());
    assert!(c.fill_child_phone_from_guardian().is_none());
    assert!(c.fill_guardian_phone_from_child().is_none());
    assert!(c.fill_linked_phone().is_none());
    assert_eq!(c.party_form.phone, "0532 000 00 00", "no transfer may overwrite an unrelated party");

    // Unsaved mediator phone edits in the profile form are irrelevant as well.
    c.profile_form.phone = "0532 999 99 99".into();
    assert!(c.linked_phone_transfer().is_none());
    assert!(c.fill_linked_phone().is_none());
}

#[test]
fn linked_phone_transfer_only_between_attorney_client_and_linked_representatives() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut c) = new_controller_in(&dir);
    // Mediator profile phone: must never be a transfer source.
    save_profile(&mut c, "05060568308");
    new_valid_case(&mut c, "2026/011");
    let case_id = c.current_case.as_ref().unwrap().id;

    // Client (Mağdur) with a valid phone and an unrelated party without any link.
    fill_party(&mut c, PartyRoleCode::Magdur, "Ayşe", "Kaya", "10000000016");
    c.party_form.phone = "0532 111 22 33".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let client = c.parties.iter().find(|p| p.first_name == "Ayşe").cloned().unwrap();

    fill_party(&mut c, PartyRoleCode::Magdur, "Deniz", "Akar", "10000000024");
    c.party_form.phone = "0532 222 33 44".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let unrelated = c.parties.iter().find(|p| p.first_name == "Deniz").cloned().unwrap();

    // New Vekil: no client selected -> nothing to copy; selecting the client enables client -> attorney.
    fill_party(&mut c, PartyRoleCode::Vekil, "Mehmet", "Kaya", "10000000032");
    c.party_form.phone = "0532".into();
    assert!(c.linked_phone_transfer().is_none());
    assert!(c.fill_linked_phone().is_none());
    assert_eq!(c.party_form.phone, "0532");
    c.party_form.attorney_client_id = Some(client.id);
    let transfer = c.linked_phone_transfer().expect("the selected client is a valid source");
    assert_eq!(transfer.label, "Telefonu müvekkilden al (Ayşe Kaya)");
    assert_eq!(transfer.phone, "0532 111 22 33");
    let outcome = c.fill_linked_phone().expect("client phone available");
    assert_eq!(outcome.value, "0532 111 22 33");
    assert!(outcome.error.is_empty());
    assert_eq!(c.party_form.phone, "0532 111 22 33");
    assert!(c.error("PartyPhone").is_empty());
    c.party_form.attorney_bar_association = "İstanbul Barosu".into();
    c.party_form.attorney_bar_registration_no = "4321".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let attorney = c.parties.iter().find(|p| p.role_code == PartyRoleCode::Vekil).cloned().unwrap();
    assert_eq!(attorney.attorney_client_id, Some(client.id));

    // Editing the attorney: source is its own client (müvekkil).
    c.edit_party(attorney.id);
    let transfer = c.linked_phone_transfer().expect("attorney has a linked client");
    assert_eq!(transfer.label, "Telefonu müvekkilden al (Ayşe Kaya)");
    c.party_form.phone = "0532".into();
    assert_eq!(c.fill_linked_phone().expect("client phone available").value, "0532 111 22 33");
    assert_eq!(c.party_form.phone, "0532 111 22 33");

    // Editing the client: source is its attorney (Vekil).
    c.edit_party(client.id);
    let transfer = c.linked_phone_transfer().expect("client has a linked attorney");
    assert_eq!(transfer.label, "Telefonu vekilden al (Mehmet Kaya)");
    assert_eq!(transfer.phone, "0532 111 22 33");
    assert!(!transfer.label.contains("Uzlaştırmacı"));
    c.party_form.phone = "0532".into();
    assert_eq!(c.fill_linked_phone().unwrap().value, "0532 111 22 33");
    assert_eq!(c.party_form.phone, "0532 111 22 33");

    // Unrelated party (no attorney, no legal representative link): no transfer is offered.
    c.edit_party(unrelated.id);
    assert!(c.linked_phone_transfer().is_none());
    c.party_form.phone = "0532".into();
    assert!(c.fill_linked_phone().is_none());
    assert_eq!(c.party_form.phone, "0532");

    // Linked legal representative <-> represented party (Sanık + Sanığın Kanuni Temsilcisi).
    fill_party(&mut c, PartyRoleCode::Sanik, "Ahmet", "Yılmaz", "10000000040");
    c.party_form.phone = "0533 444 55 66".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let sanik = c.parties.iter().find(|p| p.role_code == PartyRoleCode::Sanik).cloned().unwrap();
    fill_party(&mut c, PartyRoleCode::SaniginKanuniTemsilcisi, "Hasan", "Yılmaz", "10000000059");
    c.party_form.phone = "0534 555 66 77".into();
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);
    let mut rep = c
        .parties
        .iter()
        .find(|p| p.role_code == PartyRoleCode::SaniginKanuniTemsilcisi)
        .cloned()
        .unwrap();
    let mut linked_sanik = sanik.clone();
    rep.represented_party_id = Some(linked_sanik.id);
    linked_sanik.legal_representative_id = Some(rep.id);
    store.save_parties(&[rep.clone(), linked_sanik.clone()]).unwrap();
    assert!(c.open_case(case_id));

    // Legal representative: source is the represented party.
    c.edit_party(rep.id);
    let transfer = c.linked_phone_transfer().expect("legal representative has a represented party");
    assert_eq!(transfer.label, "Telefonu temsil edilen taraftan al (Ahmet Yılmaz)");
    assert_eq!(transfer.phone, "0533 444 55 66");
    c.party_form.phone = "0533".into();
    assert_eq!(c.fill_linked_phone().unwrap().value, "0533 444 55 66");
    assert_eq!(c.party_form.phone, "0533 444 55 66");

    // Represented party: source is its legal representative.
    c.edit_party(linked_sanik.id);
    let transfer = c.linked_phone_transfer().expect("represented party has a legal representative");
    assert_eq!(transfer.label, "Telefonu kanuni temsilciden al (Hasan Yılmaz)");
    assert_eq!(transfer.phone, "0534 555 66 77");
    c.party_form.phone = "0534".into();
    assert_eq!(c.fill_linked_phone().unwrap().value, "0534 555 66 77");
    assert_eq!(c.party_form.phone, "0534 555 66 77");

    // Source phone empty/invalid: no transfer, target untouched.
    let mut rep_without_phone = rep.clone();
    rep_without_phone.phone = String::new();
    store.save_parties(&[rep_without_phone, linked_sanik.clone()]).unwrap();
    assert!(c.open_case(case_id));
    c.edit_party(linked_sanik.id);
    assert!(c.linked_phone_transfer().is_none());
    c.party_form.phone = "0534".into();
    assert!(c.fill_linked_phone().is_none());
    assert_eq!(c.party_form.phone, "0534");

    // The mediator's profile phone is never the source in any linked scenario.
    c.profile_form.phone = "0506 056 83 08".into();
    c.edit_party(attorney.id);
    let transfer = c.linked_phone_transfer().unwrap();
    assert_ne!(transfer.phone, "0506 056 83 08");
    assert!(!transfer.label.contains("Uzlaştırmacı"));
}

fn configure_report(c: &mut Controller) {
    c.case_form.report_result = "UZLAŞMA SAĞLANAMAMIŞTIR.".into();
    c.case_form.report_date_text = "10.12.2026".into();
    c.case_form.report_place = "Küçükçekmece".into();
    c.report_form.narrative = "Görüşme yapıldı.".into();
    c.selected_tab = 4;
}

#[test]
fn controller_offers_and_report_keep_defendant_and_legal_representative_roles() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut c) = new_controller_in(&dir);
    save_profile(&mut c, "05321234567");
    new_valid_case(&mut c, "2026/020");
    let case_id = c.current_case.as_ref().unwrap().id;

    // Fresh UI flow: Sanık and Sanığın Kanuni Temsilcisi are separate parties (no link).
    let sanik = add_party(&mut c, PartyRoleCode::Sanik, "Ahmet", "Yılmaz", "10000000008");
    let temsilci = add_party(&mut c, PartyRoleCode::SaniginKanuniTemsilcisi, "Mehmet", "Yılmaz", "10000000016");
    let magdur = add_party(&mut c, PartyRoleCode::Magdur, "Ayşe", "Kaya", "10000000024");
    assert!(sanik.offer_required && temsilci.offer_required && magdur.offer_required);
    assert!(temsilci.is_legal_representative);
    assert_eq!(temsilci.role_display_name, "Sanığın Kanuni Temsilcisi");
    assert!(store.list_parties(case_id).unwrap().iter().all(|p| {
        p.role_code != PartyRoleCode::Sanik || p.role_display_name == "Sanık"
    }));

    assert!(c.generate_offers(), "message={} docs={:?}", c.message, c.errors);
    let offers = store.list_offers(case_id).unwrap();
    assert_eq!(offers.len(), 3, "offers={:?}", offers.iter().map(|o| o.recipient_party_id).collect::<Vec<_>>());
    let offer_path = |party: &Party| -> PathBuf {
        let offer = offers.iter().find(|o| o.recipient_party_id == party.id).expect("offer missing");
        assert_eq!(offer.selected_role_code, party.role_code);
        PathBuf::from(offer.docx_path.clone().unwrap())
    };
    let sanik_offer = docx_text(&offer_path(&sanik));
    assert!(sanik_offer.contains("5. (X) Sanık"), "{sanik_offer}");
    assert!(sanik_offer.contains("1. ( ) Mağdur/Müşteki/Katılan"));
    assert!(sanik_offer.contains("6. ( ) Sanığın Kanunî Temsilcisi"));
    let temsilci_offer = docx_text(&offer_path(&temsilci));
    assert!(temsilci_offer.contains("6. (X) Sanığın Kanunî Temsilcisi"), "{temsilci_offer}");
    assert!(temsilci_offer.contains("1. ( ) Mağdur/Müşteki/Katılan"));
    assert!(temsilci_offer.contains("Mehmet Yılmaz"));
    assert!(!temsilci_offer.contains("1. (X)"));
    let magdur_offer = docx_text(&offer_path(&magdur));
    assert!(magdur_offer.contains("1. (X) Mağdur"), "{magdur_offer}");
    assert_eq!(magdur_offer.matches("(X)").count(), 1);

    configure_report(&mut c);
    assert!(c.generate_report(), "message={} errors={:?}", c.message, c.errors);
    let report_record = store
        .list_documents(case_id)
        .unwrap()
        .into_iter()
        .find(|d| d.kind == "Rapor")
        .expect("report record missing");
    let report_path = PathBuf::from(report_record.docx_path);
    assert_eq!(
        signature_rows(&report_path),
        vec![
            ("Sanık".to_string(), "Ahmet Yılmaz".to_string()),
            ("Sanığın Kanuni Temsilcisi".to_string(), "Mehmet Yılmaz".to_string()),
            ("Mağdur".to_string(), "Ayşe Kaya".to_string()),
            ("Uzlaştırmacı".to_string(), "Ayşe Uzlaştırmacı".to_string()),
        ]
    );
    let report_text = docx_text(&report_path);
    assert!(!report_text.contains('$'), "unresolved token:\n{report_text}");
}

#[test]
fn controller_child_guardian_offer_marks_guardian_row_and_report_signatures() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut c) = new_controller_in(&dir);
    save_profile(&mut c, "+90 506 056 83 08");
    new_valid_case(&mut c, "2026/021");
    let case_id = c.current_case.as_ref().unwrap().id;

    fill_party(&mut c, PartyRoleCode::AdliSurectekiCocuk, "Deniz", "Öz", "10000000016");
    c.party_form.birth_date_text = "02.01.2015".into();
    c.party_form.phone = "+90 506 056 83 08".into();
    c.party_form.guardian_first_name = "Veli".into();
    c.party_form.guardian_last_name = "Öz".into();
    c.party_form.guardian_tc_kimlik_no = "10000000024".into();
    c.party_form.guardian_address = "Veli adres".into();
    let outcome = c.fill_guardian_phone_from_child().expect("child phone available");
    assert_eq!(outcome.value, "+90 506 056 83 08");
    assert!(c.add_party(), "message={} errors={:?}", c.message, c.errors);

    let parties = store.list_parties(case_id).unwrap();
    let child = parties.iter().find(|p| p.role_code == PartyRoleCode::AdliSurectekiCocuk).unwrap();
    let guardian = parties
        .iter()
        .find(|p| p.role_code == PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi)
        .unwrap();
    assert_eq!(child.legal_representative_id, Some(guardian.id));
    assert_eq!(guardian.represented_party_id, Some(child.id));
    assert_eq!(guardian.phone, "+90 506 056 83 08");

    assert!(c.generate_offers(), "message={} errors={:?}", c.message, c.errors);
    let offers = store.list_offers(case_id).unwrap();
    assert_eq!(offers.len(), 1, "only the guardian receives an offer");
    let offer = &offers[0];
    assert_eq!(offer.recipient_party_id, guardian.id);
    assert_eq!(offer.selected_role_code, PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi);
    let offer_path = PathBuf::from(offer.docx_path.clone().unwrap());
    let text = docx_text(&offer_path);
    assert!(text.contains("1. ( ) Mağdur/Müşteki/Katılan"), "{text}");
    assert!(
        text.contains("2. (X) Mağdurun/Müştekinin/Katılanın Kanunî Temsilcisi"),
        "guardian row must be marked:\n{text}"
    );
    assert!(!text.contains("Adli Süreçteki Çocuğun Kanuni Temsilcisi"), "role leaked into B rows:\n{text}");
    assert!(text.contains("(Deniz Öz’ün Kanuni Temsilcisi)"), "representation line missing:\n{text}");
    assert!(text.contains("+90 506 056 83 08"), "quick-filled guardian phone missing:\n{text}");
    assert_eq!(text.matches("(X)").count(), 1);

    configure_report(&mut c);
    assert!(c.generate_report(), "message={} errors={:?}", c.message, c.errors);
    let report_path = PathBuf::from(
        store
            .list_documents(case_id)
            .unwrap()
            .into_iter()
            .find(|d| d.kind == "Rapor")
            .unwrap()
            .docx_path,
    );
    assert_eq!(
        signature_rows(&report_path),
        vec![
            (
                "Adli Süreçteki Çocuğun Kanuni Temsilcisi".to_string(),
                "Veli Öz".to_string()
            ),
            ("Uzlaştırmacı".to_string(), "Ayşe Uzlaştırmacı".to_string()),
        ]
    );
}

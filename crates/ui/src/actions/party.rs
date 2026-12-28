use uzlastirma_app_core::{Controller, LiveField};
use uzlastirma_domain::PartyRoleCode;

use super::{focus_first_invalid, set_live_field};
use crate::dialogs::{show_dialog, PendingDialog};
use crate::sync::{sync_editor_status, sync_party_form, sync_view};
use crate::{view, AppState, MainWindow};

pub(crate) fn action_add_party(ui: &MainWindow, st: &mut AppState) {
    let added = st.controller.add_party();
    if added {
        sync_party_form(ui, &st.controller);
    }
    sync_view(ui, st);
    if !added {
        focus_first_invalid(ui, &st.controller);
    }
}

pub(crate) fn action_cancel_party_edit(ui: &MainWindow, st: &mut AppState) {
    st.controller.reset_party_form();
    sync_party_form(ui, &st.controller);
    sync_view(ui, st);
    focus_first_name(ui);
}

/// Boşalan formu açan düğme ekrandan kalkar; odak kaybolmasın, kullanıcı yazmaya başlayabilsin.
fn focus_first_name(ui: &MainWindow) {
    let v = view(ui);
    v.set_focus_field("PartyFirstName".into());
    v.set_focus_revision(v.get_focus_revision().wrapping_add(1));
}

/// Formu boşaltır veya başka bir kişiyi açar. Formda kaydedilmemiş bilgi varsa önce sorar.
pub(crate) fn action_replace_party_form(
    ui: &MainWindow,
    st: &mut AppState,
    target: Option<uuid::Uuid>,
) {
    if !st.controller.party_form_dirty() {
        perform_replace_party_form(ui, st, target);
        return;
    }
    let form = &st.controller.party_form;
    let name = format!("{} {}", form.first_name.trim(), form.last_name.trim());
    let subject = if name.trim().is_empty() {
        "Formdaki kişi".to_string()
    } else {
        name.trim().to_string()
    };
    show_dialog(
        ui,
        st,
        PendingDialog::ReplacePartyForm(target),
        "Taraf formu kaydedilmedi",
        format!(
            "{subject} için yazdıklarınız henüz kaydedilmedi. Kaydetmeden devam ederseniz silinir."
        ),
        "Kaydet ve devam et",
        "Kaydetmeden devam et",
        "Vazgeç",
    );
}

pub(crate) fn perform_replace_party_form(
    ui: &MainWindow,
    st: &mut AppState,
    target: Option<uuid::Uuid>,
) {
    match target {
        Some(id) if st.controller.parties.iter().any(|party| party.id == id) => {
            st.controller.edit_party(id)
        }
        Some(_) => return,
        None => {
            st.controller.reset_party_form();
            focus_first_name(ui);
        }
    }
    sync_party_form(ui, &st.controller);
    sync_view(ui, st);
}

pub(crate) fn action_request_delete_party(ui: &MainWindow, st: &mut AppState, id: String) {
    if let Ok(uuid) = uuid::Uuid::parse_str(&id) {
        st.controller.request_delete_party(uuid);
        let description = st.controller.party_delete_description();
        if !description.is_empty() {
            show_dialog(
                ui,
                st,
                PendingDialog::DeleteParty,
                "Tarafı sil",
                description,
                "Evet, sil",
                "",
                "Vazgeç",
            );
        }
    }
}

/// Refreshes the related-party phone transfer controls without touching any other field.
/// Only the child <-> legal representative (inline), Vekil <-> müvekkil and linked legal
/// representative <-> represented party pairs are ever offered; the profile phone is never
/// copied into party forms.
pub(crate) fn refresh_party_phone_transfer(ui: &MainWindow, c: &Controller) {
    view(ui).set_can_child_phone_from_guardian(c.child_can_take_guardian_phone());
    view(ui).set_can_guardian_phone_from_child(c.guardian_can_take_child_phone());
    let role = c.party_form.role_index;
    let is_child = role == PartyRoleCode::AdliSurectekiCocuk as usize;
    view(ui).set_show_linked_phone_transfer_slot(
        !is_child && (c.editing_party.is_some() || role == PartyRoleCode::Vekil as usize),
    );
    let label = c
        .linked_phone_transfer()
        .map(|transfer| transfer.label)
        .unwrap_or_default();
    view(ui).set_linked_phone_transfer_label(label.into());
}

/// Child's phone field: take the phone from the representative's phone field (inline child form).
pub(crate) fn action_transfer_guardian_phone(ui: &MainWindow, st: &mut AppState) {
    let Some(outcome) = st.controller.fill_child_phone_from_guardian() else {
        refresh_party_phone_transfer(ui, &st.controller);
        return;
    };
    set_live_field(ui, LiveField::PartyPhone, &outcome.value, &outcome.error);
    refresh_party_phone_transfer(ui, &st.controller);
}

/// Representative's phone field: take the phone from the child's phone field (inline child form).
pub(crate) fn action_transfer_child_phone(ui: &MainWindow, st: &mut AppState) {
    let Some(outcome) = st.controller.fill_guardian_phone_from_child() else {
        refresh_party_phone_transfer(ui, &st.controller);
        return;
    };
    set_live_field(ui, LiveField::GuardianPhone, &outcome.value, &outcome.error);
    refresh_party_phone_transfer(ui, &st.controller);
}

/// Linked party phone transfer (Vekil <-> müvekkil, legal representative <-> represented party).
pub(crate) fn action_transfer_linked_phone(ui: &MainWindow, st: &mut AppState) {
    let Some(outcome) = st.controller.fill_linked_phone() else {
        refresh_party_phone_transfer(ui, &st.controller);
        return;
    };
    set_live_field(ui, LiveField::PartyPhone, &outcome.value, &outcome.error);
    refresh_party_phone_transfer(ui, &st.controller);
}

/// Role picker changed: keep the offer checkbox rule (Müdafi unchecked, child disabled/unchecked)
/// and refresh the role-dependent blocks (attorney / guardian fields).
pub(crate) fn action_party_role_changed(ui: &MainWindow, st: &mut AppState) {
    let index = view(ui).get_pf_role_index().clamp(0, 21) as usize;
    st.controller.set_party_role_index(index);
    if index == PartyRoleCode::AdliSurectekiCocuk as usize {
        st.controller.party_form.offer_required = false;
    }
    view(ui).set_pf_offer_required(st.controller.party_form.offer_required);
    sync_editor_status(ui, &st.controller);
}

pub(crate) fn action_copy_guardian_address(ui: &MainWindow, st: &mut AppState) {
    st.controller.party_form.guardian_address = st.controller.party_form.address.clone();
    view(ui).set_pf_guardian_address(st.controller.party_form.guardian_address.as_str().into());
    sync_editor_status(ui, &st.controller);
}

pub(crate) fn action_fill_attorney(ui: &MainWindow, st: &mut AppState) {
    let editing_id = st.controller.editing_party.as_ref().map(|p| p.id);
    let Some((bar, reg)) = st
        .controller
        .parties
        .iter()
        .rev()
        .find(|p| {
            p.role_code == PartyRoleCode::Vekil
                && Some(p.id) != editing_id
                && !(p.bar_association.trim().is_empty() && p.bar_registration_no.trim().is_empty())
        })
        .map(|p| (p.bar_association.clone(), p.bar_registration_no.clone()))
    else {
        return;
    };
    st.controller.party_form.attorney_bar_association = bar;
    st.controller.party_form.attorney_bar_registration_no = reg;
    st.controller.errors.remove("AttorneyBarAssociation");
    st.controller.errors.remove("AttorneyBarRegistrationNo");
    view(ui).set_pf_attorney_bar(
        st.controller
            .party_form
            .attorney_bar_association
            .as_str()
            .into(),
    );
    view(ui).set_pf_attorney_reg_no(
        st.controller
            .party_form
            .attorney_bar_registration_no
            .as_str()
            .into(),
    );
    sync_editor_status(ui, &st.controller);
}

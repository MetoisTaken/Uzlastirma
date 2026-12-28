mod analytics;
mod backup;
mod case;
mod dashboard;
mod documents;
mod party;
mod profile;
mod update;
mod uyap;

pub(crate) use analytics::*;
pub(crate) use backup::*;
pub(crate) use case::*;
pub(crate) use dashboard::*;
pub(crate) use documents::*;
pub(crate) use party::*;
pub(crate) use profile::*;
pub(crate) use update::*;
pub(crate) use uyap::*;

use std::path::Path;

use slint::{ComponentHandle, SharedString};
use uzlastirma_app_core::{Controller, LiveField};

use crate::dialogs::{hide_dialog, show_dialog, PendingDialog};
use crate::notification::sync_message;
use crate::sync::{
    picker_date_for, sync_case_form, sync_petition_date, sync_profile_form, sync_view,
};
use crate::window::save_window;
use crate::{view, platform, AppState, MainWindow};

pub(crate) enum LeaveAction {
    Home,
    Analytics,
    NewCase,
    Backups,
    EditProfile,
    ProfileBack,
    OpenCase(String),
    About,
    FocusSearch,
    Quit,
    RestartForUpdate,
}

fn has_supplementary_draft(c: &Controller) -> bool {
    c.is_case_editor_visible
        && (!c.supplementary_prison.trim().is_empty() || !c.supplementary_authority.trim().is_empty())
}

pub(crate) fn requires_leave_confirmation(c: &Controller) -> bool {
    c.has_unsaved_work() || has_supplementary_draft(c)
}

/// Hem sistem kapatma olayında (`Alt+F4`, görev çubuğu) hem özel başlık çubuğundaki
/// `×` düğmesinde aynı kapatma korumasını uygular.
pub(crate) fn handle_window_close_request(
    ui: &MainWindow,
    st: &mut AppState,
) -> slint::CloseRequestResponse {
    crate::collect::collect_visible(ui, &mut st.controller);
    if st.generation.is_some() {
        ui.window().set_minimized(false);
        ask_quit_during_generation(ui, st);
        return slint::CloseRequestResponse::KeepWindowShown;
    }
    if requires_leave_confirmation(&st.controller) {
        ui.window().set_minimized(false);
        request_leave(ui, st, LeaveAction::Quit);
        return slint::CloseRequestResponse::KeepWindowShown;
    }
    action_cancel_update(st);
    shutdown_uyap_session(st);
    save_window(ui, &st.base_dir);
    slint::CloseRequestResponse::HideWindow
}

/// Ekrandan veya programdan ayrılır; kaydedilmemiş iş varsa önce sorar.
pub(crate) fn request_leave(ui: &MainWindow, st: &mut AppState, action: LeaveAction) {
    let c = &st.controller;
    let stays = match action {
        LeaveAction::EditProfile => !st.about_visible && c.is_profile_visible(),
        LeaveAction::About => st.about_visible,
        LeaveAction::Quit | LeaveAction::RestartForUpdate => false,
        // Profil hiç kaydedilmemişse form ekranda kalır; kaybolacak bir şey yoktur.
        _ => c.is_first_run && c.profile.is_none(),
    };
    let can_save = !st.about_visible && c.has_unsaved_work();
    let has_supplementary_draft = !st.about_visible && has_supplementary_draft(c);
    if stays || !(can_save || has_supplementary_draft) {
        perform_leave(ui, st, action);
        return;
    }
    let mut message = if !can_save {
        String::new()
    } else if c.is_case_editor_visible {
        let number = c.case_form.conciliation_no.trim();
        let subject = if number.is_empty() {
            "Yeni dosyadaki".to_string()
        } else {
            format!("{number} numaralı dosyadaki")
        };
        format!("{subject} değişiklikler henüz kaydedilmedi. Kaydetmeden çıkarsanız kaybolur.")
    } else {
        "Uzlaştırmacı bilgilerindeki değişiklikler henüz kaydedilmedi. Kaydetmeden çıkarsanız kaybolur.".to_string()
    };
    if c.is_case_editor_visible && c.party_form_dirty() {
        message.push_str(" Taraflar bölümündeki form da bu değişikliklere dahil.");
    }
    if has_supplementary_draft {
        if !message.is_empty() {
            message.push(' ');
        }
        message.push_str("Çıkarsanız ek belge formunda yazdığınız bilgiler temizlenecek.");
    }
    st.controller.cancel_delete_party();
    show_dialog(
        ui,
        st,
        PendingDialog::Leave(action),
        "Kaydedilmemiş değişiklikler var",
        message,
        if can_save { "Kaydet ve çık" } else { "" },
        "Kaydetmeden çık",
        "Vazgeç",
    );
}

pub(crate) fn perform_leave(ui: &MainWindow, st: &mut AppState, action: LeaveAction) {
    hide_dialog(ui, st);
    let focus_search = matches!(action, LeaveAction::FocusSearch);
    match action {
        LeaveAction::Home => {
            st.about_visible = false;
            st.controller.cancel_case();
        }
        LeaveAction::Analytics => {
            st.about_visible = false;
            st.controller.open_analytics();
        }
        LeaveAction::NewCase => {
            st.about_visible = false;
            if st.controller.is_first_run && st.controller.profile.is_some() {
                st.controller.profile_back();
            }
            st.controller.new_case();
            if st.controller.is_case_editor_visible {
                sync_case_form(ui, &st.controller);
            }
        }
        LeaveAction::Backups => {
            st.about_visible = false;
            st.controller.open_backups();
        }
        LeaveAction::EditProfile => {
            st.about_visible = false;
            if !st.controller.is_profile_visible() {
                st.controller.edit_profile();
                if st.controller.is_profile_visible() {
                    sync_profile_form(ui, &st.controller);
                }
            }
        }
        LeaveAction::ProfileBack => {
            st.about_visible = false;
            st.controller.profile_back();
        }
        LeaveAction::OpenCase(id) => {
            st.about_visible = false;
            if let Ok(uuid) = uuid::Uuid::parse_str(&id) {
                if st.controller.open_case(uuid) {
                    sync_case_form(ui, &st.controller);
                }
            }
        }
        LeaveAction::About => {
            // İlk kurulum veya veri hatası ekranında kayıt durumu bozulmaz; geri dönünce kaldığı yer açılır.
            if !(st.controller.is_first_run && st.controller.profile.is_none())
                && !st.controller.is_data_error_visible()
            {
                st.controller.cancel_case();
            }
            st.about_visible = true;
        }
        LeaveAction::FocusSearch => {
            st.about_visible = false;
            st.controller.cancel_case();
            if st.controller.is_dashboard_visible() {
                view(ui).set_focus_search_on_open(true);
            }
        }
        LeaveAction::Quit | LeaveAction::RestartForUpdate => {
            st.update_restart = matches!(action, LeaveAction::RestartForUpdate);
            action_cancel_update(st);
            shutdown_uyap_session(st);
            save_window(ui, &st.base_dir);
            let _ = ui.hide();
            return;
        }
    }
    sync_view(ui, st);
    if focus_search && st.controller.is_dashboard_visible() {
        let next = view(ui).get_search_focus_seq().wrapping_add(1);
        view(ui).set_search_focus_seq(next);
    }
}

pub(crate) fn action_close_about(ui: &MainWindow, st: &mut AppState) {
    if !st.about_visible {
        return;
    }
    st.about_visible = false;
    sync_view(ui, st);
}

pub(crate) fn action_focus_search(ui: &MainWindow, st: &mut AppState) {
    if !st.about_visible && st.controller.is_dashboard_visible() {
        let next = view(ui).get_search_focus_seq().wrapping_add(1);
        view(ui).set_search_focus_seq(next);
        return;
    }
    request_leave(ui, st, LeaveAction::FocusSearch);
}

/// Applies the accepted text and inline error of a live edit to the matching Slint properties.
fn set_live_field(ui: &MainWindow, field: LiveField, value: &str, error: &str) {
    let value: SharedString = value.to_string().into();
    let error: SharedString = error.to_string().into();
    match field {
        LiveField::ProfileIdentity => {
            view(ui).set_pf_tc_kimlik_no(value);
            view(ui).set_err_tc_kimlik_no(error);
        }
        LiveField::ProfilePhone => {
            view(ui).set_pf_phone(value);
            view(ui).set_err_phone(error);
        }
        LiveField::ProfileIban => {
            view(ui).set_pf_iban(value);
            view(ui).set_err_iban(error);
        }
        LiveField::CaseAssignmentDate => {
            view(ui).set_cf_assignment_date(value);
            view(ui).set_err_assignment_date(error);
        }
        LiveField::CaseDocumentsReceivedDate => {
            view(ui).set_cf_received_date(value);
            view(ui).set_err_received_date(error);
        }
        LiveField::CaseProcessStartDate => {
            view(ui).set_cf_start_date(value);
            view(ui).set_err_start_date(error);
        }
        LiveField::CaseReportDate => {
            view(ui).set_cf_report_date(value);
            view(ui).set_err_report_date(error);
        }
        LiveField::PartyIdentity => {
            view(ui).set_pf_party_tc_kimlik_no(value);
            view(ui).set_err_party_tckn(error);
        }
        LiveField::PartyPhone => {
            view(ui).set_pf_party_phone(value);
            view(ui).set_err_party_phone(error);
        }
        LiveField::PartyBirthDate => {
            view(ui).set_pf_birth_date(value);
            view(ui).set_err_party_birth_date(error);
        }
        LiveField::GuardianIdentity => {
            view(ui).set_pf_guardian_tc_kimlik_no(value);
            view(ui).set_err_guardian_tckn(error);
        }
        LiveField::GuardianPhone => {
            view(ui).set_pf_guardian_phone(value);
            view(ui).set_err_guardian_phone(error);
        }
        LiveField::GuardianBirthDate => {
            view(ui).set_pf_guardian_birth_date(value);
            view(ui).set_err_guardian_birth_date(error);
        }
        LiveField::PetitionDays => {
            view(ui).set_petition_days_text(value);
            view(ui).set_err_petition_days(error);
        }
        LiveField::PetitionDate => {
            view(ui).set_petition_date_text(value);
            view(ui).set_err_petition_date(error);
        }
    }
}

fn sync_picker_mirror(ui: &MainWindow, field: LiveField, text: &str) {
    let (view, date) = (view(ui), picker_date_for(text));
    match field {
        LiveField::CaseAssignmentDate => view.set_cal_cf_assignment(date),
        LiveField::CaseDocumentsReceivedDate => view.set_cal_cf_received(date),
        LiveField::CaseProcessStartDate => view.set_cal_cf_start(date),
        LiveField::CaseReportDate => view.set_cal_cf_report(date),
        LiveField::PartyBirthDate => view.set_cal_party_birth(date),
        LiveField::GuardianBirthDate => view.set_cal_guardian_birth(date),
        LiveField::PetitionDate => view.set_cal_petition_date(date),
        _ => {}
    }
}

pub(crate) fn action_live_edited(ui: &MainWindow, st: &mut AppState, key: &str, text: &str) {
    let Some(field) = LiveField::from_ui_key(key) else {
        return;
    };
    // Rejected edits return the previous text, which reverts the field in the UI; accepted edits
    // return the masked/validated text and the inline error (empty when valid).
    let outcome = st.controller.live_edit(field, text);
    set_live_field(ui, field, &outcome.value, &outcome.error);
    sync_picker_mirror(ui, field, &outcome.value);
    if matches!(field, LiveField::PartyPhone | LiveField::GuardianPhone) {
        refresh_party_phone_transfer(ui, &st.controller);
    }
    if field == LiveField::CaseProcessStartDate {
        sync_petition_date(ui, &st.controller);
    }
    if st.controller.is_case_editor_visible {
        action_check_dirty(ui, st);
    }
}

pub(crate) fn open_target(st: &mut AppState, target: impl AsRef<std::ffi::OsStr>) {
    if platform::open(target).is_err() {
        st.controller
            .notify_kind(uzlastirma_app_core::MessageKind::Error, "Dosya açılamadı.");
    }
}

pub(crate) fn open_folder(ui: &MainWindow, st: &mut AppState, folder: &Path) {
    if folder.is_dir() {
        open_target(st, folder);
    } else {
        st.controller.notify_kind(
            uzlastirma_app_core::MessageKind::Error,
            "Klasöre erişilemedi. Klasör henüz oluşturulmamış olabilir.",
        );
    }
    sync_message(ui, st);
}

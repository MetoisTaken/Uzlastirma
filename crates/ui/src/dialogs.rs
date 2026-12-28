use std::path::Path;
use uzlastirma_persistence::CaseDeletionMode;

use crate::actions::{
    cancel_generation_and_quit, focus_first_invalid, open_folder, perform_leave, perform_remove_extension,
    perform_replace_party_form, run_generate_action, GenerateAction, LeaveAction,
};
use crate::notification::sync_message;
use crate::sync::{sync_party_form, sync_view};
use crate::{view, AppState, MainWindow};

pub(crate) enum PendingDialog {
    DeleteCase,
    DeleteParty,
    DeleteBackup(String),
    Leave(LeaveAction),
    /// Yazılmakta olan taraf formu değişecek; `None` boş forma, kimlik o kişinin formuna geçer.
    ReplacePartyForm(Option<uuid::Uuid>),
    RestoreBackup,
    ConfirmOverwrite(GenerateAction),
    RemoveExtension,
    QuitDuringGeneration,
    DocumentResult(Option<String>),
    InstallWebView2,
}

pub(crate) fn show_dialog(
    ui: &MainWindow,
    st: &mut AppState,
    pending: PendingDialog,
    title: &str,
    message: impl Into<String>,
    primary: &str,
    secondary: &str,
    cancel: &str,
) {
    let kind = match &pending {
        PendingDialog::DeleteCase
        | PendingDialog::DeleteParty
        | PendingDialog::DeleteBackup(_)
        | PendingDialog::RemoveExtension => "danger",
        PendingDialog::RestoreBackup => "error",
        PendingDialog::Leave(_)
        | PendingDialog::ReplacePartyForm(_)
        | PendingDialog::QuitDuringGeneration
        | PendingDialog::ConfirmOverwrite(_)
        | PendingDialog::InstallWebView2 => "warning",
        PendingDialog::DocumentResult(_) => "doc",
    };
    // Enter yalnız kaydeden düğmede doğrudan çalışır; ötekilerde ilk odak vazgeçmededir.
    let focus_primary = matches!(
        pending,
        PendingDialog::Leave(_) | PendingDialog::ReplacePartyForm(_)
    );
    let primary_danger =
        matches!(kind, "danger" | "error") || matches!(pending, PendingDialog::ConfirmOverwrite(_));
    st.dialog = Some(pending);
    view(ui).set_dialog_kind(kind.into());
    view(ui).set_dialog_title(title.into());
    view(ui).set_dialog_message(message.into().into());
    view(ui).set_dialog_primary_text(primary.into());
    view(ui).set_dialog_secondary_text(secondary.into());
    view(ui).set_dialog_cancel_text(cancel.into());
    view(ui).set_dialog_focus_primary(focus_primary);
    view(ui).set_dialog_primary_danger(primary_danger);
    view(ui).set_dialog_revision(view(ui).get_dialog_revision().wrapping_add(1));
    view(ui).set_dialog_visible(true);
    sync_message(ui, st);
}

pub(crate) fn hide_dialog(ui: &MainWindow, st: &mut AppState) {
    st.dialog = None;
    view(ui).set_dialog_visible(false);
}

pub(crate) fn dialog_primary(ui: &MainWindow, st: &mut AppState) {
    let Some(pending) = st.dialog.take() else {
        return;
    };
    match pending {
        PendingDialog::DeleteCase => {
            hide_dialog(ui, st);
            st.controller
                .delete_current_case(CaseDeletionMode::WithOutputs);
            sync_view(ui, st);
        }
        PendingDialog::DeleteParty => {
            hide_dialog(ui, st);
            let editing = st.controller.editing_party.is_some();
            if st.controller.confirm_delete_party()
                && editing
                && st.controller.editing_party.is_none()
            {
                sync_party_form(ui, &st.controller);
            }
            sync_view(ui, st);
        }
        PendingDialog::DeleteBackup(path) => {
            hide_dialog(ui, st);
            crate::actions::perform_delete_backup(ui, st, &path);
        }
        PendingDialog::Leave(action) => {
            let dirty_party =
                st.controller.is_case_editor_visible && st.controller.party_form_dirty();
            let saved = st.controller.save_unsaved_work();
            if dirty_party && !st.controller.party_form_dirty() {
                sync_party_form(ui, &st.controller);
            }
            if saved {
                perform_leave(ui, st, action);
            } else {
                // Eksik bilgi var: ekranda kalınır, eksik alan işaretlenir.
                hide_dialog(ui, st);
                sync_view(ui, st);
                focus_first_invalid(ui, &st.controller);
            }
        }
        PendingDialog::ReplacePartyForm(target) => {
            hide_dialog(ui, st);
            if st.controller.add_party() {
                perform_replace_party_form(ui, st, target);
            } else {
                sync_view(ui, st);
            }
        }
        PendingDialog::ConfirmOverwrite(action) => {
            hide_dialog(ui, st);
            st.controller.overwrite_prompt = None;
            st.controller.confirm_overwrite = true;
            run_generate_action(ui, st, action);
        }
        PendingDialog::RemoveExtension => {
            hide_dialog(ui, st);
            perform_remove_extension(ui, st);
        }
        PendingDialog::QuitDuringGeneration => {
            hide_dialog(ui, st);
            cancel_generation_and_quit(ui, st);
        }
        PendingDialog::RestoreBackup => {
            hide_dialog(ui, st);
            crate::actions::confirm_restore(ui, st);
            sync_view(ui, st);
        }
        PendingDialog::DocumentResult(folder) => {
            hide_dialog(ui, st);
            if let Some(folder) = folder {
                open_folder(ui, st, Path::new(&folder));
                return;
            }
            sync_view(ui, st);
        }
        PendingDialog::InstallWebView2 => {
            hide_dialog(ui, st);
            crate::actions::action_install_webview2_runtime(ui, st);
        }
    }
}

pub(crate) fn dialog_secondary(ui: &MainWindow, st: &mut AppState) {
    let Some(pending) = st.dialog.take() else {
        return;
    };
    match pending {
        PendingDialog::DeleteCase => {
            hide_dialog(ui, st);
            st.controller
                .delete_current_case(CaseDeletionMode::ApplicationOnly);
            sync_view(ui, st);
        }
        PendingDialog::DeleteParty => {
            hide_dialog(ui, st);
            st.controller.cancel_delete_party();
            sync_view(ui, st);
        }
        PendingDialog::Leave(action) => {
            perform_leave(ui, st, action);
        }
        PendingDialog::ReplacePartyForm(target) => {
            hide_dialog(ui, st);
            perform_replace_party_form(ui, st, target);
        }
        PendingDialog::ConfirmOverwrite(_) => {
            hide_dialog(ui, st);
            st.controller.overwrite_prompt = None;
            st.controller.confirm_overwrite = false;
            sync_view(ui, st);
        }
        PendingDialog::RestoreBackup => {
            hide_dialog(ui, st);
            st.controller.cancel_restore_backup();
            sync_view(ui, st);
        }
        PendingDialog::InstallWebView2 => {
            hide_dialog(ui, st);
            crate::actions::open_target(
                st,
                "https://developer.microsoft.com/microsoft-edge/webview2/",
            );
            sync_view(ui, st);
        }
        PendingDialog::RemoveExtension
        | PendingDialog::DeleteBackup(_)
        | PendingDialog::QuitDuringGeneration
        | PendingDialog::DocumentResult(_) => {
            hide_dialog(ui, st);
            sync_view(ui, st);
        }
    }
}

pub(crate) fn dialog_cancel(ui: &MainWindow, st: &mut AppState) {
    let pending = st.dialog.take();
    hide_dialog(ui, st);
    match pending {
        Some(PendingDialog::DeleteParty) => st.controller.cancel_delete_party(),
        Some(PendingDialog::RestoreBackup) => st.controller.cancel_restore_backup(),
        Some(PendingDialog::ConfirmOverwrite(_)) => {
            st.controller.overwrite_prompt = None;
            st.controller.confirm_overwrite = false;
        }
        _ => {}
    }
    sync_view(ui, st);
}

use slint::SharedString;
use uzlastirma_app_core::MessageKind;

use super::blocked_by_generation;
use crate::dialogs::{show_dialog, PendingDialog};
use crate::notification::sync_message;
use crate::sync::{sync_backups, sync_view};
use crate::{view, AppState, MainWindow};

pub(crate) fn action_toggle_auto_backup(ui: &MainWindow, st: &mut AppState) {
    if blocked_by_generation(ui, st, "Otomatik yedek ayarını değiştirmek") {
        return;
    }
    let next = !st.controller.is_auto_backup_enabled();
    if let Err(error) = st.controller.set_auto_backup_enabled(next) {
        st.controller.notify_kind(MessageKind::Error, error);
    }
    sync_view(ui, st);
}

pub(crate) fn action_request_delete_backup(ui: &MainWindow, st: &mut AppState, path: String) {
    if blocked_by_generation(ui, st, "Yedek silmek") {
        return;
    }
    let label = st
        .controller
        .backup_items
        .iter()
        .find(|item| item.full_path == path)
        .map(|item| format!("{}\n{}", item.title, item.file_name))
        .unwrap_or_else(|| {
            std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone())
        });
    show_dialog(
        ui,
        st,
        PendingDialog::DeleteBackup(path),
        "Yedek silinsin mi?",
        format!(
            "{label}\n\nBu yedek dosyası diskten kalıcı olarak silinecek. Bu işlem geri alınamaz."
        ),
        "Evet, sil",
        "",
        "Vazgeç",
    );
}

pub(crate) fn perform_delete_backup(ui: &MainWindow, st: &mut AppState, path: &str) {
    if view(ui).get_backup_archive_path().as_str() == path {
        view(ui).set_backup_archive_path(SharedString::new());
    }
    st.controller.delete_backup(path);
    sync_view(ui, st);
}

/// Üretim belgeleri ve kaydı birlikte değiştirir; arada alınan yedek ikisinden birini eksik
/// bırakırdı. Denetim üretim bitince yapılır.
pub(crate) fn automatic_backup_tick(ui: &MainWindow, st: &mut AppState) {
    st.auto_backup_pending = st.generation.is_some();
    if st.auto_backup_pending {
        return;
    }
    st.controller.run_automatic_backup();
    // Yalnız ilgili bölümler yenilenir; o sırada yazılan alanlara dokunulmaz.
    if st.controller.is_backup_visible {
        sync_backups(ui, &st.controller);
    }
    sync_message(ui, st);
}

pub(crate) fn deferred_backup_tick(ui: &MainWindow, st: &mut AppState) {
    if st.auto_backup_pending && st.generation.is_none() {
        automatic_backup_tick(ui, st);
    }
}

pub(crate) fn action_manual_backup(ui: &MainWindow, st: &mut AppState) {
    if blocked_by_generation(ui, st, "Yedek almak") {
        return;
    }
    st.controller.manual_backup();
    sync_view(ui, st);
}

pub(crate) fn action_choose_backup(ui: &MainWindow, st: &mut AppState) {
    if let Some(path) = rfd::FileDialog::new()
        .add_filter("ZIP arşivi", &["zip"])
        .set_title("Geri yüklenecek yedeği seç")
        .pick_file()
    {
        let text = path.to_string_lossy().to_string();
        st.controller.choose_backup_file(&text);
        view(ui).set_backup_archive_path(text.into());
        sync_view(ui, st);
    }
}

fn begin_restore(ui: &MainWindow, st: &mut AppState, path: String) {
    if blocked_by_generation(ui, st, "Yedeği geri yüklemek") {
        return;
    }
    st.controller.set_backup_archive_path(&path);
    if let Some(summary) = st.controller.prepare_restore_backup() {
        show_dialog(
            ui,
            st,
            PendingDialog::RestoreBackup,
            "Yedek geri yüklensin mi?",
            summary.confirmation_text(),
            "Geri yükle",
            "",
            "Vazgeç",
        );
    }
    sync_view(ui, st);
}

pub(crate) fn action_start_restore_row(ui: &MainWindow, st: &mut AppState, path: String) {
    begin_restore(ui, st, path);
}

pub(crate) fn action_restore_backup(ui: &MainWindow, st: &mut AppState) {
    let path = view(ui).get_backup_archive_path().to_string();
    begin_restore(ui, st, path);
}

pub(crate) fn confirm_restore(ui: &MainWindow, st: &mut AppState) {
    st.controller.confirm_restore_backup();
    sync_view(ui, st);
}

pub(crate) fn action_backup_path_edited(ui: &MainWindow, st: &mut AppState, path: String) {
    st.controller.set_backup_archive_path(&path);
    view(ui).set_backup_archive_path(path.into());
}

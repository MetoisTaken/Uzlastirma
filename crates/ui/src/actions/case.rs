use uzlastirma_app_core::Controller;

use super::blocked_by_generation;
use crate::collect::read_editor_forms;
use crate::dialogs::{show_dialog, PendingDialog};
use crate::sync::{sync_agency_suggestions, sync_editor_status, sync_nav, sync_view};
use crate::{view, AppState, MainWindow};

/// Doğrulamada ilk hatalı alana gitmek için ekrana hedef alanın anahtarını ve yeni bir istek
/// numarası yazar. Sekme değişikliği ve hata yazıları sync_view içinde eşitlenmiş olmalıdır.
pub(crate) fn focus_first_invalid(ui: &MainWindow, c: &Controller) {
    if let Some(target) = c.first_invalid_target() {
        let v = view(ui);
        v.set_focus_field(target.field.to_string().into());
        v.set_focus_revision(v.get_focus_revision().wrapping_add(1));
    }
}

pub(crate) fn action_save_case(ui: &MainWindow, st: &mut AppState) {
    let saved = st.controller.save_case();
    sync_view(ui, st);
    if !saved {
        focus_first_invalid(ui, &st.controller);
    }
}

pub(crate) fn action_check_dirty(ui: &MainWindow, st: &mut AppState) {
    if !st.controller.is_case_editor_visible {
        return;
    }
    // Canlı maske (live_edited) önceki değeri okuduğu için kontrol sonrasında formlar geri konur.
    let saved_case = st.controller.case_form.clone();
    let saved_party = st.controller.party_form.clone();
    let saved_report = st.controller.report_form.clone();
    let saved_errors = st.controller.errors.clone();
    read_editor_forms(ui, &mut st.controller);
    let dirty = st.controller.has_unsaved_changes();
    let party_dirty = st.controller.party_form_dirty();
    st.controller.case_form = saved_case;
    st.controller.party_form = saved_party;
    st.controller.report_form = saved_report;
    st.controller.errors = saved_errors;
    if view(ui).get_is_case_dirty() != dirty {
        view(ui).set_is_case_dirty(dirty);
    }
    if view(ui).get_has_edited_party_changes() != party_dirty {
        view(ui).set_has_edited_party_changes(party_dirty);
    }
}

pub(crate) fn action_tab_changed(ui: &MainWindow, st: &mut AppState, index: i32) {
    st.controller.selected_tab = index.clamp(0, 4) as usize;
    sync_nav(ui, &st.controller, st.about_visible, false);
    sync_editor_status(ui, &st.controller);
}

pub(crate) fn action_agency_query_changed(ui: &MainWindow, st: &AppState, query: String) {
    sync_agency_suggestions(ui, &st.controller, &query);
}

pub(crate) fn action_agency_selected(ui: &MainWindow, st: &mut AppState, value: String) {
    st.controller.case_form.agency_name = value.trim().to_string();
    st.controller.errors.remove("AgencyName");
    view(ui).set_err_agency("".into());
    action_check_dirty(ui, st);
}

pub(crate) fn action_process_type_changed(ui: &MainWindow, st: &mut AppState) {
    let new_index = view(ui).get_cf_process_type_index().clamp(0, 1) as usize;
    let old_index = st.controller.case_form.process_type_index;
    if new_index != old_index {
        // Ekrandaki numara eski türe aittir ve collect_visible onu eski türe kaydetti.
        st.controller.case_form.process_type_index = new_index;
        let new_no = st.controller.case_form.active_process_no().to_string();
        view(ui).set_cf_process_no(new_no.into());
        view(ui).set_is_case_dirty(st.controller.has_unsaved_changes());
    }
}

pub(crate) fn action_close_case(ui: &MainWindow, st: &mut AppState) {
    if blocked_by_generation(ui, st, "Dosyayı kapatmak") {
        return;
    }
    let closed = st.controller.close_case();
    sync_view(ui, st);
    if !closed {
        focus_first_invalid(ui, &st.controller);
    }
}

pub(crate) fn action_reopen_case(ui: &MainWindow, st: &mut AppState) {
    st.controller.reopen_case();
    sync_view(ui, st);
}

pub(crate) fn action_delete_case(ui: &MainWindow, st: &mut AppState) {
    let Some(case) = st.controller.current_case.clone() else {
        return;
    };
    if blocked_by_generation(ui, st, "Dosyayı silmek") {
        return;
    }
    let mut message = format!(
        "{} numaralı dosyanın kaydı kalıcı olarak silinecek.",
        case.conciliation_no
    );
    if st.controller.has_unsaved_changes() {
        message.push_str(" Kaydedilmemiş değişiklikler de silinecek.");
    }
    message.push_str(
        "\n\nYalnız kaydı silerseniz Word, PDF ve diğer dosyalar klasörde kalır. Belgeleri de silerseniz dosyanın belge klasörü tümüyle silinir.",
    );
    show_dialog(
        ui,
        st,
        PendingDialog::DeleteCase,
        "Dosyayı sil",
        message,
        "Kaydı ve belgeleri sil",
        "Yalnız kaydı sil",
        "Vazgeç",
    );
}

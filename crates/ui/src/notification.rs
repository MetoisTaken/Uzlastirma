use uzlastirma_app_core::MessageKind;

use crate::{view, AppState, MainWindow};

/// Ne kadar süre açık kalacağına bildirim kutusu karar verir (overlays.slint).
pub(crate) fn kind_name(kind: MessageKind) -> &'static str {
    match kind {
        MessageKind::Error => "error",
        MessageKind::Warning => "warning",
        MessageKind::Success | MessageKind::Info => "success",
    }
}

pub(crate) fn sync_message(ui: &MainWindow, st: &mut AppState) {
    let c = &st.controller;
    if st.message_revision != Some(c.message_revision) {
        st.message_revision = Some(c.message_revision);
        view(ui).set_message(c.message.as_str().into());
        view(ui).set_message_kind(kind_name(c.message_kind).into());
        view(ui).set_message_revision(c.message_revision as i32);
    }
    // Açık soru veya sonuç penceresinin arkasında bildirim durmaz; pencere kapanınca görünür.
    view(ui).set_has_message(st.dialog.is_none() && !c.message.is_empty());
}

pub(crate) fn dismiss_message(ui: &MainWindow, st: &mut AppState) {
    st.controller.clear_message();
    sync_message(ui, st);
}

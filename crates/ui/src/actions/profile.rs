use super::focus_first_invalid;
use crate::sync::sync_view;
use crate::{AppState, MainWindow};

pub(crate) fn action_save_profile(ui: &MainWindow, st: &mut AppState) {
    let saved = st.controller.save_profile();
    sync_view(ui, st);
    if !saved {
        focus_first_invalid(ui, &st.controller);
    }
}

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, TimerMode};
use uzlastirma_app_core::CaseListSort;

use crate::startup;
use crate::sync::{sync_dashboard, sync_view};
use crate::{view, AppState, MainWindow};

const SORT_FILE: &str = ".uzlastirma-sort";
const SEARCH_DEBOUNCE_THRESHOLD: usize = 100;
const SEARCH_DEBOUNCE_MS: u64 = 75;

pub(crate) fn initial_case_sort(base_dir: &Path) -> CaseListSort {
    startup::read_preference(base_dir, SORT_FILE)
        .map(|text| CaseListSort::from_preference(&text))
        .unwrap_or_default()
}

pub(crate) fn flush_pending_search(st: &mut AppState) {
    st.search_timer.stop();
    if let Some(text) = st.pending_search.take() {
        st.controller.set_search_text(&text);
    }
}

pub(crate) fn action_restore_case(ui: &MainWindow, st: &mut AppState, id: String) {
    if let Ok(uuid) = uuid::Uuid::parse_str(&id) {
        st.controller.restore_deleted_case(uuid);
    }
    sync_view(ui, st);
}

pub(crate) fn action_dashboard_search(
    ui: &MainWindow,
    state: &Rc<RefCell<AppState>>,
    text: String,
) {
    let mut st = match state.try_borrow_mut() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    st.search_timer.stop();
    if st.controller.cases_count() <= SEARCH_DEBOUNCE_THRESHOLD || text.is_empty() {
        st.pending_search = None;
        st.controller.set_search_text(&text);
        sync_dashboard(ui, &st.controller);
        return;
    }
    // Çok dosyalı listelerde her tuşta tüm satırları yeniden oluşturmamak için kısa gecikme.
    st.pending_search = Some(text);
    let weak = ui.as_weak();
    let timer_state = state.clone();
    st.search_timer.start(
        TimerMode::SingleShot,
        Duration::from_millis(SEARCH_DEBOUNCE_MS),
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let Ok(mut st) = timer_state.try_borrow_mut() else {
                return;
            };
            if let Some(pending) = st.pending_search.take() {
                st.controller.set_search_text(&pending);
                sync_dashboard(&ui, &st.controller);
            }
        },
    );
}

pub(crate) fn action_clear_search(ui: &MainWindow, st: &mut AppState) {
    st.search_timer.stop();
    st.pending_search = None;
    st.controller.set_search_text("");
    let v = view(ui);
    v.set_search_text("".into());
    // "Aramayı temizle" düğmesi ekrandan kalkarken odak arama kutusuna döner.
    v.set_search_focus_seq(v.get_search_focus_seq().wrapping_add(1));
    sync_dashboard(ui, &st.controller);
}

pub(crate) fn action_dashboard_filter(ui: &MainWindow, st: &mut AppState) {
    flush_pending_search(st);
    let index = view(ui).get_filter_index().clamp(0, 3) as usize;
    st.controller.set_case_filter_index(index);
    sync_dashboard(ui, &st.controller);
}

pub(crate) fn action_dashboard_sort(ui: &MainWindow, st: &mut AppState) {
    flush_pending_search(st);
    let index = view(ui).get_sort_index().clamp(0, 2) as usize;
    let sort = CaseListSort::from_index(index);
    st.controller.set_case_sort(sort);
    startup::write_preference(&st.base_dir, SORT_FILE, sort.as_preference());
    sync_dashboard(ui, &st.controller);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn siralama_tercihi_kaydedilir_ve_geri_okunur() {
        let root = std::env::temp_dir().join(format!("uzl-sort-{}", uuid::Uuid::new_v4().simple()));
        let base_dir = root.join("data");
        std::fs::create_dir_all(base_dir.join("Veriler")).unwrap();

        assert_eq!(initial_case_sort(&base_dir), CaseListSort::Deadline);
        startup::write_preference(&base_dir, SORT_FILE, CaseListSort::CaseNumber.as_preference());
        assert_eq!(initial_case_sort(&base_dir), CaseListSort::CaseNumber);
        startup::write_preference(&base_dir, SORT_FILE, CaseListSort::AddedAt.as_preference());
        assert_eq!(initial_case_sort(&base_dir), CaseListSort::AddedAt);

        let _ = std::fs::remove_dir_all(&root);
    }
}

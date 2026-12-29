use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use slint::ComponentHandle;
use uzlastirma_app_core::Controller;

use crate::actions::*;
use crate::collect::collect_visible;
use crate::dialogs::{dialog_cancel, dialog_primary, dialog_secondary};
use crate::notification::dismiss_message;
use crate::sync::{sync_editor_status, sync_profile_form, sync_view};
use crate::theme::action_theme_selected;
use crate::{view, inputs, AppState, MainWindow};

pub(crate) fn register_callbacks(ui: &MainWindow, state: Rc<RefCell<AppState>>) {
    inputs::register(ui);
    fn person_key(case: &str, id: &str) -> Option<(Option<uuid::Uuid>, uuid::Uuid)> {
        let case = if case.is_empty() { None } else { Some(uuid::Uuid::parse_str(case).ok()?) };
        Some((case, uuid::Uuid::parse_str(id).ok()?))
    }
    let lookup = state.clone();
    ui.global::<crate::PersonInfo>().on_lookup(move |case, id| {
        let Ok(st) = lookup.try_borrow() else { return Default::default() };
        let Some((case, id)) = person_key(&case, &id) else { return Default::default() };
        let rows = st.controller.party_info(case, id).into_iter().map(|(label, value)| {
            crate::PersonField { label: label.into(), value: value.into(), identity: label == "T.C. kimlik no" }
        }).collect::<Vec<_>>();
        slint::ModelRc::new(slint::VecModel::from(rows))
    });
    let lookup = state.clone();
    ui.global::<crate::PersonInfo>().on_identity_for_copy(move |case, id| {
        let Ok(st) = lookup.try_borrow() else { return Default::default() };
        let Some((case, id)) = person_key(&case, &id) else { return Default::default() };
        st.controller.identity_for_copy(case, id).unwrap_or_default().into()
    });
    // Ekrandan gelen her olay buradan geçer. Varsayılan biçim, işlemden önce ekranda yazılı
    // olanları toplar. `raw` biçimi yalnız toplamanın yanlış olacağı olaylar içindir.
    macro_rules! on {
        (raw $event:ident, |$ui:ident, $st:ident $(, $arg:ident)*| $body:expr) => {
            on!(@bind $event, |_, _| {}, |$ui, $st $(, $arg)*| $body)
        };
        (@bind $event:ident, $before:expr, |$ui:ident, $st:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = ui.as_weak();
            let state = state.clone();
            view(ui).$event(move |$($arg),*| {
                let Some(window) = weak.upgrade() else { return };
                let Ok(mut guard) = state.try_borrow_mut() else { return };
                guard.touch_activity();
                let ($ui, $st) = (&window, &mut *guard);
                let before: fn(&MainWindow, &mut Controller) = $before;
                before($ui, &mut $st.controller);
                $body;
            });
        }};
        ($event:ident, |$ui:ident, $st:ident $(, $arg:ident)*| $body:expr) => {
            on!(@bind $event, collect_visible, |$ui, $st $(, $arg)*| $body)
        };
    }

    // Ekranlar arası geçiş
    on!(on_home, |ui, st| request_leave(ui, st, LeaveAction::Home));
    on!(raw on_start_manual_setup, |ui, st| {
        st.welcome_mode = false;
        sync_profile_form(ui, &st.controller);
        sync_view(ui, st);
        let v = view(ui);
        v.set_focus_field("FullName".into());
        v.set_focus_revision(v.get_focus_revision().wrapping_add(1));
    });
    on!(raw on_return_to_welcome, |ui, st| {
        if st.controller.profile.is_none() {
            st.welcome_mode = true;
            sync_view(ui, st);
        }
    });
    on!(on_new_case, |ui, st| request_leave(
        ui,
        st,
        LeaveAction::NewCase
    ));
    on!(on_edit_profile, |ui, st| request_leave(
        ui,
        st,
        LeaveAction::EditProfile
    ));
    on!(on_open_backups, |ui, st| request_leave(
        ui,
        st,
        LeaveAction::Backups
    ));
    on!(on_open_analytics, |ui, st| request_leave(
        ui,
        st,
        LeaveAction::Analytics
    ));
    on!(raw on_analytics_year_changed, |ui, st, idx| action_analytics_year_changed(ui, st, idx));
    on!(raw on_analytics_agency_changed, |ui, st, idx| action_analytics_agency_changed(ui, st, idx));
    on!(raw on_analytics_status_changed, |ui, st, idx| action_analytics_status_changed(ui, st, idx));
    on!(raw on_analytics_search_edited, |ui, st, text| action_analytics_search_edited(ui, st, text.to_string()));
    on!(raw on_export_analytics_csv, |ui, st| action_export_analytics_csv(ui, st));
    on!(on_open_case, |ui, st, id| request_leave(
        ui,
        st,
        LeaveAction::OpenCase(id.to_string())
    ));
    on!(on_profile_back, |ui, st| request_leave(
        ui,
        st,
        LeaveAction::ProfileBack
    ));
    {
        let weak = ui.as_weak();
        let uyap_state = state.clone();
        view(ui).on_open_uyap(move || {
            if let Some(ui) = weak.upgrade() {
                if let Ok(mut st) = uyap_state.try_borrow_mut() {
                    st.touch_activity();
                }
                action_open_uyap(&ui, &uyap_state);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let uyap_state = state.clone();
        view(ui).on_sync_uyap(move || {
            if let Some(ui) = weak.upgrade() {
                if let Ok(mut st) = uyap_state.try_borrow_mut() {
                    st.touch_activity();
                }
                action_sync_uyap(&ui, &uyap_state);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let uyap_state = state.clone();
        view(ui).on_sync_uyap_full_history(move || {
            if let Some(ui) = weak.upgrade() {
                if let Ok(mut st) = uyap_state.try_borrow_mut() {
                    st.touch_activity();
                }
                action_sync_uyap_full_history(&ui, &uyap_state);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let uyap_state = state.clone();
        view(ui).on_uyap_poll(move || {
            if let Some(ui) = weak.upgrade() {
                action_drain_uyap_inbox(&ui, &uyap_state);
            }
        });
    }
    {
        let act_state = state.clone();
        view(ui).on_record_activity(move || {
            if let Ok(mut st) = act_state.try_borrow_mut() {
                st.touch_activity();
            }
        });
    }
    on!(on_theme_selected, |ui, st, mode| action_theme_selected(
        ui, st, mode
    ));
    on!(on_open_about, |ui, st| request_leave(
        ui,
        st,
        LeaveAction::About
    ));
    on!(raw on_close_about, |ui, st| action_close_about(ui, st));
    on!(on_focus_search, |ui, st| action_focus_search(ui, st));
    on!(raw on_check_dirty, |ui, st| action_check_dirty(ui, st));
    on!(on_retry_data, |ui, st| {
        if st.controller.retry_data() && st.controller.is_profile_visible() {
            sync_profile_form(ui, &st.controller);
        }
        sync_view(ui, st)
    });
    on!(on_open_data_folder, |ui, st| {
        let folder = st.controller.store.root().to_path_buf();
        open_folder(ui, st, &folder)
    });
    on!(on_open_templates_folder, |ui, st| {
        let folder = st.controller.templates_dir.clone();
        open_folder(ui, st, &folder)
    });

    // Anasayfa: yazılacak form alanı yoktur; arama her tuşta çalıştığı için hafif tutulur.
    {
        let weak = ui.as_weak();
        let search_state = state.clone();
        view(ui).on_search_edited(move |text| {
            if let Some(ui) = weak.upgrade() {
                if let Ok(mut st) = search_state.try_borrow_mut() {
                    st.touch_activity();
                }
                action_dashboard_search(&ui, &search_state, text.to_string());
            }
        });
    }
    on!(raw on_clear_search, |ui, st| action_clear_search(ui, st));
    on!(raw on_filter_changed, |ui, st, _index| action_dashboard_filter(ui, st));
    on!(raw on_sort_changed, |ui, st, _index| action_dashboard_sort(ui, st));
    on!(on_restore_case, |ui, st, id| action_restore_case(
        ui,
        st,
        id.to_string()
    ));

    // Profil
    on!(on_save_profile, |ui, st| action_save_profile(ui, st));

    // Dosya
    on!(on_tab_changed, |ui, st, index| action_tab_changed(
        ui, st, index
    ));
    on!(raw on_agency_query_changed, |ui, st, query| {
        action_agency_query_changed(ui, st, query.to_string())
    });
    on!(raw on_agency_selected, |ui, st, value| {
        action_agency_selected(ui, st, value.to_string())
    });
    on!(on_process_type_changed, |ui, st, _index| {
        action_process_type_changed(ui, st)
    });
    on!(on_save_case, |ui, st| action_save_case(ui, st));
    on!(on_close_case, |ui, st| action_close_case(ui, st));
    on!(on_reopen_case, |ui, st| action_reopen_case(ui, st));
    on!(on_delete_case, |ui, st| action_delete_case(ui, st));
    on!(on_open_case_folder, |ui, st| {
        let folder = PathBuf::from(&st.controller.case_folder_path);
        open_folder(ui, st, &folder)
    });

    // Taraflar
    on!(on_add_party, |ui, st| action_add_party(ui, st));
    on!(on_cancel_party_edit, |ui, st| action_cancel_party_edit(
        ui, st
    ));
    on!(on_new_party, |ui, st| action_replace_party_form(
        ui, st, None
    ));
    on!(on_edit_party, |ui, st, id| {
        if let Ok(id) = uuid::Uuid::parse_str(&id) {
            action_replace_party_form(ui, st, Some(id));
        }
    });
    on!(on_request_delete_party, |ui, st, id| {
        action_request_delete_party(ui, st, id.to_string())
    });
    // Seçilen kişi collect_visible ile alındı; yalnız ona bağlı telefon aktarımı yenilenir.
    on!(on_attorney_client_changed, |ui, st| {
        refresh_party_phone_transfer(ui, &st.controller)
    });
    on!(on_party_role_changed, |ui, st| action_party_role_changed(
        ui, st
    ));
    on!(on_copy_guardian_address, |ui, st| {
        action_copy_guardian_address(ui, st)
    });
    on!(on_fill_attorney, |ui, st| action_fill_attorney(ui, st));
    on!(on_transfer_guardian_phone, |ui, st| {
        action_transfer_guardian_phone(ui, st)
    });
    on!(on_transfer_child_phone, |ui, st| {
        action_transfer_child_phone(ui, st)
    });
    on!(on_transfer_linked_phone, |ui, st| {
        action_transfer_linked_phone(ui, st)
    });

    // Belgeler
    on!(on_generate_offers, |ui, st| action_generate_offers(ui, st));
    on!(on_generate_report, |ui, st| action_generate_report(ui, st));
    on!(on_generate_additional_document, |ui, st| {
        action_generate_additional(ui, st)
    });
    on!(on_remove_recorded_extension, |ui, st| {
        action_remove_extension(ui, st)
    });
    on!(on_additional_type_changed, |ui, st, _index| {
        action_additional_type_changed(ui, st)
    });
    on!(on_supplementary_party_changed, |ui, st| {
        sync_editor_status(ui, &st.controller)
    });
    on!(raw on_supp_authority_query_changed, |ui, st, query| {
        action_supp_authority_query_changed(ui, st, query.to_string())
    });
    on!(raw on_supp_authority_selected, |ui, st, value| {
        action_supp_authority_selected(ui, st, value.to_string())
    });
    on!(on_petition_type_changed, |ui, st| {
        action_petition_type_changed(ui, st)
    });
    on!(on_report_result_changed, |ui, st| {
        action_report_result_changed(ui, st)
    });
    on!(on_toggle_service_party, |ui, st, id| {
        action_toggle_service_party(ui, st, id.to_string())
    });
    on!(on_open_docx, |ui, st, id| action_open_doc(
        ui,
        st,
        id.to_string(),
        false
    ));
    on!(on_open_pdf, |ui, st, id| action_open_doc(
        ui,
        st,
        id.to_string(),
        true
    ));

    // Yedekleme
    on!(on_manual_backup, |ui, st| action_manual_backup(ui, st));
    on!(raw on_toggle_auto_backup, |ui, st| action_toggle_auto_backup(ui, st));
    on!(raw on_request_delete_backup, |ui, st, path| action_request_delete_backup(ui, st, path.to_string()));
    on!(on_choose_backup, |ui, st| action_choose_backup(ui, st));
    on!(on_restore_backup, |ui, st| action_restore_backup(ui, st));
    on!(raw on_start_restore_row, |ui, st, path| action_start_restore_row(ui, st, path.to_string()));
    on!(raw on_backup_path_edited, |ui, st, path| action_backup_path_edited(ui, st, path.to_string()));
    on!(on_open_backup_folder, |ui, st| {
        let folder = st.controller.store.backup_directory().to_path_buf();
        let _ = std::fs::create_dir_all(&folder);
        open_folder(ui, st, &folder)
    });

    // Yazarken denetim: önceki değerle karşılaştırdığı için toplama ondan önce yapılamaz.
    on!(raw on_live_edited, |ui, st, key, text| action_live_edited(ui, st, &key, &text));

    // İletişim kutusu ve bildirim
    on!(on_dialog_primary, |ui, st| dialog_primary(ui, st));
    on!(on_dialog_secondary, |ui, st| dialog_secondary(ui, st));
    on!(on_dialog_cancel, |ui, st| dialog_cancel(ui, st));
    on!(raw on_generation_tick, |ui, st| generation_tick(ui, st));
    on!(on_cancel_generation, |ui, st| cancel_generation(ui, st));
    on!(raw on_dismiss_message, |ui, st| dismiss_message(ui, st));

    // Özel pencere başlık çubuğu düğmeleri
    on!(raw on_window_minimize, |ui, _st| crate::window::minimize_window(ui));
    on!(raw on_window_toggle_maximize, |ui, _st| crate::window::toggle_maximize_window(ui));
    on!(raw on_window_close, |ui, st| {
        if matches!(
            handle_window_close_request(ui, st),
            slint::CloseRequestResponse::HideWindow
        ) {
            let _ = ui.hide();
        }
    });

    // GitHub Releases güncelleyici ve açık kaynak bağlantıları
    on!(raw on_check_updates, |ui, st| action_check_updates(ui, st));
    on!(raw on_install_update, |ui, st| action_install_update(ui, st));
    {
        // Ağ iş parçacığından gelir; kullanıcı hareketi sayılmaz.
        let weak = ui.as_weak();
        let update_state = state.clone();
        view(ui).on_update_poll(move || {
            if let (Some(ui), Ok(mut st)) = (weak.upgrade(), update_state.try_borrow_mut()) {
                action_update_poll(&ui, &mut st);
            }
        });
    }
    on!(raw on_restart_for_update, |ui, st| {
        collect_visible(ui, &mut st.controller);
        action_restart_for_update(ui, st)
    });
    on!(raw on_auto_update_changed, |ui, st| action_auto_update_changed(ui, st));
    on!(raw on_cancel_update, |_ui, st| action_cancel_update(st));
    on!(raw on_open_update_release, |ui, st| action_open_update_release(ui, st));
    on!(raw on_open_link, |ui, st, link| action_open_link(ui, st, &link));
    on!(raw on_open_guide, |ui, st| action_open_text(ui, st, crate::startup::EmbeddedText::Guide));
    on!(raw on_open_licenses, |ui, st| action_open_text(ui, st, crate::startup::EmbeddedText::Licenses));
}

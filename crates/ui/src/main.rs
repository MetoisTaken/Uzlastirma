//! Slint desktop entry point: wires the UI to the Rust controller.
//! All data stays in the portable layout next to the executable (Veriler\ + Dosyalar\).

// Yayın sürümünde siyah konsol penceresi açılmaz.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod callbacks;
mod choices;
mod collect;
mod dialogs;
mod inputs;
mod notification;
mod platform;
#[cfg(test)]
mod popup_tests;
mod startup;
mod sync;
mod theme;
mod uyap_window;
mod window;

slint::include_modules!();

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use slint::ComponentHandle;
use uzlastirma_app_core::Controller;
use uzlastirma_persistence::Store;

use actions::{handle_window_close_request, RunningGeneration};
use callbacks::register_callbacks;
use dialogs::PendingDialog;
use startup::{ensure_templates, load_app_icon, runtime_paths};
use sync::{
    init_editor_options, sync_case_form, sync_profile_form, sync_storage_warning,
    sync_view,
};
use theme::{
    apply_theme, apply_title_theme, initial_theme_mode, select_backend, start_theme_watcher,
    theme_snapshot,
};
use window::{install_window_chrome_hooks, prepare_window};

const THIRD_PARTY_LICENSES: &str = include_str!("../assets/third-party-licenses.txt");

struct AppState {
    controller: Controller,
    base_dir: PathBuf,
    about_visible: bool,
    dialog: Option<PendingDialog>,
    theme_mode: usize, // 0 system, 1 light, 2 dark
    /// Last applied (dark, Windows accent base) pair; the theme watcher re-applies the
    /// palette when Windows switches theme or accent while the app is open.
    theme_snapshot: (bool, [u8; 3]),
    message_revision: Option<u64>,
    generation: Option<RunningGeneration>,
    /// Otomatik yedek denetimi üretim sürdüğü için ertelendi.
    auto_backup_pending: bool,
    search_timer: slint::Timer,
    pending_search: Option<String>,
    /// Ekrandaki kalan sürelerin hesaplandığı gün.
    day: chrono::NaiveDate,
    /// Gömülü UYAP Portalı penceresi ve yerel oturum durumu.
    welcome_mode: bool,
    uyap: Option<uyap_window::UyapPortalHandle>,
    uyap_cdp_cancel: Option<uzlastirma_uyap::CdpCancelToken>,
    uyap_inbox: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<actions::UyapInboxMsg>>>,
    uyap_cookie: uzlastirma_uyap::SecretString,
    uyap_login_only: bool,
    uyap_was_connected_on_open: bool,
    uyap_session_ready: bool,
    uyap_syncing: bool,
    uyap_status_text: String,
    uyap_last_sync_text: String,
    uyap_incoming_count: usize,
    uyap_pending_sync: Option<uzlastirma_uyap::UyapSyncOptions>,
    uyap_accept_timer: slint::Timer,
    last_user_activity: std::time::Instant,
    last_uyap_keepalive: std::time::Instant,
    /// GitHub Releases güncelleyici durumu.
    auto_update_enabled: bool,
    update_checking: bool,
    update_downloading: bool,
    update_available: Option<uzlastirma_app_core::updater::UpdateInfo>,
    update_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    update_inbox: Arc<std::sync::Mutex<std::collections::VecDeque<actions::UpdateInboxMsg>>>,
    /// İndirilip doğrulanmış, yerine konmayı bekleyen güncelleme.
    update_staged: Option<uzlastirma_app_core::updater::StagedUpdate>,
    /// Kullanıcı "Şimdi güncelle" dedi: hazır olunca boşta kalması beklenmez.
    update_restart_when_ready: bool,
    /// Program kapanınca yeni sürümle yeniden açılsın.
    update_restart: bool,
    /// Bu süreç güncelleyici tarafından yeniden başlatıldı.
    started_by_updater: bool,
    started_at: std::time::Instant,
}

impl AppState {
    fn touch_activity(&mut self) {
        self.last_user_activity = std::time::Instant::now();
    }

    fn new(
        controller: Controller,
        base_dir: PathBuf,
        theme_mode: usize,
        theme_snapshot: (bool, [u8; 3]),
    ) -> Self {
        let auto_update_enabled = actions::initial_auto_update_enabled(&base_dir);
        let skip_welcome = std::env::var("UZ_SKIP_WELCOME")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let welcome_mode = !skip_welcome && controller.is_first_run && controller.profile.is_none();
        let started_at = std::time::Instant::now();
        Self {
            controller,
            base_dir,
            about_visible: false,
            dialog: None,
            theme_mode,
            theme_snapshot,
            message_revision: None,
            generation: None,
            auto_backup_pending: false,
            search_timer: slint::Timer::default(),
            pending_search: None,
            day: chrono::Local::now().date_naive(),
            welcome_mode,
            uyap: None,
            uyap_cdp_cancel: None,
            uyap_inbox: std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())),
            uyap_cookie: uzlastirma_uyap::SecretString::default(),
            uyap_login_only: false,
            uyap_was_connected_on_open: false,
            uyap_session_ready: false,
            uyap_syncing: false,
            uyap_status_text: String::new(),
            uyap_last_sync_text: String::new(),
            uyap_incoming_count: 0,
            uyap_pending_sync: None,
            uyap_accept_timer: slint::Timer::default(),
            last_user_activity: started_at,
            last_uyap_keepalive: std::time::Instant::now(),
            auto_update_enabled,
            update_checking: false,
            update_downloading: false,
            update_available: None,
            update_cancel: None,
            update_inbox: Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())),
            update_staged: None,
            update_restart_when_ready: false,
            update_restart: false,
            started_by_updater: false,
            started_at,
        }
    }
}

/// Ekranların okuyup yazdığı küresel durum.
fn view(ui: &MainWindow) -> ViewState<'_> {
    ui.global::<ViewState>()
}

fn main() {
    if let Some(code) = uzlastirma_app_core::doc_perf::start_pdf_worker() {
        std::process::exit(code);
    }
    let startup_args = runtime_paths();
    if let Some(pid) = startup_args.wait_pid {
        uzlastirma_app_core::updater::wait_for_parent_pid(pid);
    }
    platform::install_crash_report(&startup_args.base_dir);
    if let Err(error) = run(&startup_args) {
        platform::show_error(&format!(
            "Program açılamadı. Kayıtlarınıza dokunulmadı.\n\n{error}"
        ));
        std::process::exit(1);
    }
}

fn run(startup_args: &startup::StartupArgs) -> Result<(), Box<dyn std::error::Error>> {
    let exe_dir = &startup_args.exe_dir;
    let base_dir = &startup_args.base_dir;
    let Some(instance) = platform::SingleInstance::acquire(base_dir) else {
        return Ok(());
    };
    let templates_dir = ensure_templates(exe_dir, base_dir);
    let store = loop {
        // Veritabanı burada açılmaz; okunamazsa program kurtarma ekranıyla açılır.
        match Store::attach_portable(base_dir) {
            Ok(store) => break Arc::new(store),
            Err(error) => {
                let folder = platform::data_folder(base_dir);
                if !platform::ask_retry(&format!(
                    "Kayıt klasörü kullanılamıyor. Kayıtlarınıza dokunulmadı.\n\n{}\n{error}",
                    folder.display()
                )) {
                    return Ok(());
                }
            }
        }
    };
    startup::hide_internal_files(base_dir, &templates_dir);
    let mut controller = Controller::new(store, templates_dir);
    controller.set_case_sort(actions::initial_case_sort(base_dir));
    let initial_mode = initial_theme_mode(base_dir);
    let initial_snapshot = theme_snapshot(initial_mode);
    let state = Rc::new(RefCell::new(AppState::new(
        controller,
        base_dir.to_path_buf(),
        initial_mode,
        initial_snapshot,
    )));

    select_backend(initial_snapshot.0)?;
    let ui = MainWindow::new()?;
    view(&ui).set_app_version(env!("CARGO_PKG_VERSION").into());
    view(&ui).set_data_folder_path(
        state
            .borrow()
            .controller
            .store
            .root()
            .to_string_lossy()
            .as_ref()
            .into(),
    );
    view(&ui).set_third_party_licenses(THIRD_PARTY_LICENSES.into());
    init_editor_options(&ui);
    if let Some(icon) = load_app_icon() {
        view(&ui).set_app_icon(icon);
    }
    prepare_window(&ui, base_dir);
    install_window_chrome_hooks(&ui);
    {
        let weak = ui.as_weak();
        let close_state = state.clone();
        ui.window().on_close_requested(move || {
            let Some(ui) = weak.upgrade() else {
                return slint::CloseRequestResponse::HideWindow;
            };
            // Durum başka bir işlemin elindeyse o işlem yarıda bırakılmaz.
            let Ok(mut st) = close_state.try_borrow_mut() else {
                return slint::CloseRequestResponse::KeepWindowShown;
            };
            handle_window_close_request(&ui, &mut st)
        });
    }
    apply_theme(&ui, initial_mode, initial_snapshot.0, initial_snapshot.1);
    // Development/QA hook: open the first visible case and jump to a tab for visual checks.
    startup::open_start_editor(&mut state.borrow_mut());
    // Development/QA hook: jump to a top-level screen without clicking through the UI.
    if let Ok(screen) = std::env::var("UZ_START_SCREEN") {
        let mut st = state.borrow_mut();
        match screen.as_str() {
            "profile" => {
                st.welcome_mode = false;
                st.controller.edit_profile();
            }
            "welcome" => {
                st.welcome_mode = true;
            }
            "analytics" => st.controller.open_analytics(),
            "backup" => st.controller.open_backups(),
            "new" => st.controller.new_case(),
            "about" => st.about_visible = true,
            _ => {}
        }
    }
    {
        let mut st = state.borrow_mut();
        if st.controller.is_case_editor_visible {
            sync_case_form(&ui, &st.controller);
        }
        if st.controller.is_profile_visible() {
            sync_profile_form(&ui, &st.controller);
        }
        sync_view(&ui, &mut st);
        // Elle ilk kurulumda kullanıcı doğrudan Ad ve soyad alanına yazabilsin.
        if !st.welcome_mode
            && st.controller.is_profile_visible()
            && st.controller.profile.is_none()
            && !st.about_visible
        {
            let v = view(&ui);
            v.set_focus_field("FullName".into());
            v.set_focus_revision(v.get_focus_revision().wrapping_add(1));
        }
    }
    register_callbacks(&ui, state.clone());
    {
        let mut st = state.borrow_mut();
        st.started_by_updater = startup_args.wait_pid.is_some();
        // Eski sürümün dosyası, yeni sürüm penceresini kurabildikten sonra silinir.
        let updated = std::env::current_exe()
            .is_ok_and(|exe| uzlastirma_app_core::updater::cleanup_previous_executable(&exe));
        if updated {
            st.controller.notify_kind(
                uzlastirma_app_core::MessageKind::Success,
                format!("Program {} sürümüne güncellendi.", env!("CARGO_PKG_VERSION")),
            );
            notification::sync_message(&ui, &mut st);
        }
        actions::sync_update_ui(&ui, &st);
        actions::start_startup_update_check(&ui, &mut st);
    }
    actions::init_saved_uyap_session(&ui, &state);
    // Her 60 saniyede bir hareketsizlik kontrolü:
    // - 30 dakika boyunca uygulamada tepki yoksa UYAP oturumunu sunucuda otomatik kapatır.
    // - Kullanıcı aktif çalışıyorsa 10 dakikada bir hafif canlı tutma kontrolü yapar.
    let _uyap_session_timer = {
        let weak = ui.as_weak();
        let session_state = state.clone();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(60),
            move || {
                if let Some(ui) = weak.upgrade() {
                    actions::action_uyap_session_tick(&ui, &session_state);
                }
            },
        );
        timer
    };
    instance.on_second_start(|| {
        let _ = slint::invoke_from_event_loop(platform::bring_to_front);
    });
    // Hourly automatic backup check while the application stays open.
    let _backup_timer = {
        let weak = ui.as_weak();
        let timer_state = state.clone();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            std::env::var("UZ_QA_BACKUP_INTERVAL_MS")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|ms| (1000..=60000).contains(ms))
                .map_or(Duration::from_secs(3600), Duration::from_millis),
            move || {
                if let Some(ui) = weak.upgrade() {
                    let Ok(mut st) = timer_state.try_borrow_mut() else {
                        return;
                    };
                    actions::automatic_backup_tick(&ui, &mut st);
                }
            },
        );
        timer
    };
    // Poll portable storage access every 2 s; warning becomes visible after the grace period.
    let _storage_timer = {
        let weak = ui.as_weak();
        let poll_state = state.clone();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(2),
            move || {
                if let Some(ui) = weak.upgrade() {
                    let Ok(mut st) = poll_state.try_borrow_mut() else {
                        return;
                    };
                    st.controller.refresh_storage_access();
                    sync_storage_warning(&ui, &st.controller);
                    actions::deferred_backup_tick(&ui, &mut st);
                    actions::pending_update_tick(&ui, &mut st);
                    sync::refresh_day(&ui, &mut st);
                }
            },
        );
        timer
    };
    // Follow Windows theme & accent changes instantaneously while the app is open
    // (kernel RegNotifyChangeKeyValue watcher on Windows: 0% idle CPU).
    {
        let weak = ui.as_weak();
        let watch_state = state.clone();
        ui.global::<AppTheme>().on_system_theme_changed(move || {
            if let Some(ui) = weak.upgrade() {
                let Ok(mut st) = watch_state.try_borrow_mut() else {
                    return;
                };
                let snapshot = theme_snapshot(st.theme_mode);
                if snapshot != st.theme_snapshot {
                    if snapshot.0 != st.theme_snapshot.0 {
                        apply_title_theme(&ui, snapshot.0);
                    }
                    st.theme_snapshot = snapshot;
                    apply_theme(&ui, st.theme_mode, snapshot.0, snapshot.1);
                }
            }
        });
    }
    let _theme_watcher = start_theme_watcher(&ui);
    ui.run()?;
    // Hangi yoldan kapanırsa kapansın UYAP sunucu oturumunun ve yerel artıkların
    // kapatıldığını garanti altına al (yinelenmeye güvenli).
    let (staged, restart) = if let Ok(mut st) = state.try_borrow_mut() {
        actions::shutdown_uyap_session(&mut st);
        (st.update_staged.take(), st.update_restart)
    } else {
        (None, false)
    };
    instance.release();
    actions::finish_update(staged, restart, startup_args.explicit_data_dir.as_deref());
    Ok(())
}

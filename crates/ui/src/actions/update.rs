//! GitHub Releases güncellemesi: açılışta denetler, arka planda indirip doğrular, uygun anda
//! programı yeni sürümle yeniden başlatır. Kullanıcı çalışıyorsa araya girmez; güncelleme
//! program kapanınca yerine konur.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use slint::ComponentHandle;
use uzlastirma_app_core::updater::{
    apply_staged_update, check_for_updates, download_update, spawn_updated_executable,
    DownloadProgress, StagedUpdate, UpdateCheckOutcome, GITHUB_RELEASES_URL, GITHUB_REPO_URL,
};

use crate::actions::{perform_leave, request_leave, requires_leave_confirmation, LeaveAction};
use crate::notification::sync_message;
use crate::startup::{read_preference, write_preference, EmbeddedText};
use crate::{platform, view, AppState, MainWindow};

const UPDATE_PREF_FILE: &str = ".uzlastirma-update";
/// Kullanıcı açılıştan sonra programa dokunduysa, kendiliğinden yeniden başlatma için gereken boşta süre.
const IDLE_BEFORE_RESTART: Duration = Duration::from_secs(60);

pub(crate) enum UpdateInboxMsg {
    CheckDone {
        silent: bool,
        current_version: String,
        outcome: Result<UpdateCheckOutcome, String>,
    },
    DownloadProgress(DownloadProgress),
    DownloadDone(Result<StagedUpdate, String>),
}

pub(crate) fn initial_auto_update_enabled(base_dir: &std::path::Path) -> bool {
    match read_preference(base_dir, UPDATE_PREF_FILE)
        .as_deref()
        .map(str::trim)
    {
        Some("0") | Some("false") | Some("off") => false,
        _ => true,
    }
}

pub(crate) fn sync_update_ui(ui: &MainWindow, st: &AppState) {
    let v = view(ui);
    v.set_auto_update_enabled(st.auto_update_enabled);
    v.set_update_checking(st.update_checking);
    v.set_update_downloading(st.update_downloading);
    if let Some(info) = &st.update_available {
        v.set_update_available(true);
        v.set_update_latest_version(info.version.as_str().into());
        v.set_update_published_at(info.published_at.as_str().into());
        v.set_update_notes(info.notes.as_str().into());
    } else {
        v.set_update_available(false);
        v.set_update_latest_version("".into());
        v.set_update_published_at("".into());
        v.set_update_notes("".into());
    }
}

/// Açılış denetimi. Ağ işi ayrı iş parçacığında yürür; pencerenin açılmasını bekletmez.
pub(crate) fn start_startup_update_check(ui: &MainWindow, st: &mut AppState) {
    let disabled_by_env = std::env::var("UZ_DISABLE_UPDATE_CHECK")
        .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if st.auto_update_enabled && !disabled_by_env {
        start_update_check(ui, st, true);
    }
}

pub(crate) fn action_auto_update_changed(ui: &MainWindow, st: &mut AppState) {
    st.auto_update_enabled = view(ui).get_auto_update_enabled();
    write_preference(
        &st.base_dir,
        UPDATE_PREF_FILE,
        if st.auto_update_enabled { "1" } else { "0" },
    );
}

pub(crate) fn action_check_updates(ui: &MainWindow, st: &mut AppState) {
    start_update_check(ui, st, false);
}

fn push_inbox_and_wake(
    inbox: &Arc<std::sync::Mutex<std::collections::VecDeque<UpdateInboxMsg>>>,
    weak: &slint::Weak<MainWindow>,
    msg: UpdateInboxMsg,
) {
    if let Ok(mut queue) = inbox.lock() {
        queue.push_back(msg);
    }
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            view(&ui).invoke_update_poll();
        }
    });
}

fn start_update_check(ui: &MainWindow, st: &mut AppState, silent: bool) {
    if st.update_checking || st.update_downloading {
        return;
    }
    st.update_checking = true;
    if !silent {
        let v = view(ui);
        v.set_update_checking(true);
        v.set_update_status_kind("idle".into());
        v.set_update_status_text("GitHub üzerinden yeni sürümler denetleniyor…".into());
    }

    let weak = ui.as_weak();
    let inbox = st.update_inbox.clone();
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    std::thread::spawn(move || {
        let outcome = check_for_updates(&current_version);
        push_inbox_and_wake(
            &inbox,
            &weak,
            UpdateInboxMsg::CheckDone {
                silent,
                current_version,
                outcome,
            },
        );
    });
}

pub(crate) fn action_install_update(ui: &MainWindow, st: &mut AppState) {
    if st.update_downloading || st.update_checking {
        return;
    }
    if st.generation.is_some() {
        st.controller
            .error("Güncellemeden önce devam eden belge üretiminin bitmesini bekleyin.");
        sync_message(ui, st);
        return;
    }
    if requires_leave_confirmation(&st.controller) {
        st.controller
            .error("Güncellemeden önce kaydedilmemiş değişikliklerinizi kaydedin.");
        sync_message(ui, st);
        return;
    }
    st.update_restart_when_ready = true;
    start_download(ui, st);
}

fn start_download(ui: &MainWindow, st: &mut AppState) {
    if st.update_staged.is_some() {
        restart_or_wait(ui, st);
        return;
    }
    let Some(info) = st.update_available.clone() else {
        return;
    };
    let Ok(current_exe) = std::env::current_exe() else {
        let v = view(ui);
        v.set_update_status_kind("error".into());
        v.set_update_status_text("Çalışan uygulama yolu belirlenemedi.".into());
        return;
    };

    let cancel = Arc::new(AtomicBool::new(false));
    st.update_downloading = true;
    st.update_cancel = Some(cancel.clone());
    let v = view(ui);
    v.set_update_downloading(true);
    v.set_update_progress_pct(0);
    v.set_update_progress_text("Bağlanılıyor…".into());
    v.set_update_status_kind("idle".into());
    v.set_update_status_text(format!("Sürüm {} indiriliyor…", info.version).into());
    v.set_update_bar_ready(false);
    v.set_update_bar_text(format!("Yeni sürüm {} indiriliyor…", info.version).into());

    let weak = ui.as_weak();
    let inbox = st.update_inbox.clone();
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    std::thread::spawn(move || {
        let mut last_pct: i32 = -1;
        let result = download_update(
            &info,
            &current_version,
            &current_exe,
            &cancel,
            |progress| {
                let pct = i32::from(progress.percent());
                if pct == last_pct && progress.downloaded_bytes < progress.total_bytes {
                    return;
                }
                last_pct = pct;
                push_inbox_and_wake(&inbox, &weak, UpdateInboxMsg::DownloadProgress(progress));
            },
        );
        push_inbox_and_wake(&inbox, &weak, UpdateInboxMsg::DownloadDone(result));
    });
}

pub(crate) fn action_update_poll(ui: &MainWindow, st: &mut AppState) {
    let messages: Vec<UpdateInboxMsg> = {
        let Ok(mut queue) = st.update_inbox.lock() else {
            return;
        };
        queue.drain(..).collect()
    };
    for msg in messages {
        match msg {
            UpdateInboxMsg::CheckDone {
                silent,
                current_version,
                outcome,
            } => {
                st.update_checking = false;
                let v = view(ui);
                match outcome {
                    Ok(UpdateCheckOutcome::UpdateAvailable(info)) => {
                        let text = format!("Yeni sürüm {} yayınlandı.", info.version);
                        st.update_available = Some(info);
                        v.set_update_status_kind("available".into());
                        v.set_update_status_text(text.into());
                        // Güncellemeden hemen sonraki açılışta yeniden kurulum denenmez; hatalı
                        // etiketlenmiş bir yayın programı sonsuz döngüye sokamaz.
                        if silent && cfg!(windows) && !st.started_by_updater {
                            start_download(ui, st);
                        }
                    }
                    Ok(UpdateCheckOutcome::UpToDate { current, .. }) => {
                        st.update_available = None;
                        v.set_update_status_kind("ok".into());
                        v.set_update_status_text(
                            format!("En güncel sürümü ({current}) kullanıyorsunuz.").into(),
                        );
                    }
                    Ok(UpdateCheckOutcome::NoReleaseYet) => {
                        st.update_available = None;
                        if !silent {
                            v.set_update_status_kind("ok".into());
                            v.set_update_status_text(
                                format!(
                                    "Sürüm {current_version} güncel. Daha yeni bir yayın yok."
                                )
                                .into(),
                            );
                        }
                    }
                    Err(err) => {
                        if !silent {
                            v.set_update_status_kind("error".into());
                            v.set_update_status_text(err.into());
                        }
                    }
                }
                sync_update_ui(ui, st);
            }
            UpdateInboxMsg::DownloadProgress(progress) => {
                if !st.update_downloading {
                    continue;
                }
                let pct = i32::from(progress.percent());
                let done_mb = progress.downloaded_bytes as f64 / (1024.0 * 1024.0);
                let label = if progress.total_bytes > 0 {
                    let total_mb = progress.total_bytes as f64 / (1024.0 * 1024.0);
                    format!("%{pct}  ·  {done_mb:.1} / {total_mb:.1} MB")
                } else {
                    format!("{done_mb:.1} MB")
                };
                let v = view(ui);
                v.set_update_progress_pct(pct);
                v.set_update_progress_text(label.into());
            }
            UpdateInboxMsg::DownloadDone(result) => {
                st.update_downloading = false;
                st.update_cancel = None;
                let v = view(ui);
                v.set_update_downloading(false);
                match result {
                    Ok(staged) => {
                        st.update_staged = Some(staged);
                        restart_or_wait(ui, st);
                    }
                    Err(err) => {
                        st.update_restart_when_ready = false;
                        v.set_update_bar_text("".into());
                        v.set_update_status_kind("error".into());
                        v.set_update_status_text(err.into());
                    }
                }
            }
        }
    }
}

/// Güncelleme hazır: kullanıcı istediyse veya programda bir iş yapmıyorsa hemen yeniden başlatır,
/// yoksa hazır olduğunu bildirir ve bekler.
fn restart_or_wait(ui: &MainWindow, st: &mut AppState) {
    if try_restart(ui, st) {
        return;
    }
    let Some(staged) = &st.update_staged else {
        return;
    };
    let v = view(ui);
    v.set_update_ready(true);
    v.set_update_status_kind("available".into());
    v.set_update_status_text(
        format!("Sürüm {} hazır. Program kapanınca kurulur.", staged.version).into(),
    );
    v.set_update_bar_ready(true);
    v.set_update_bar_text(
        format!("Sürüm {} hazır. Program kapanınca kurulur.", staged.version).into(),
    );
}

fn try_restart(ui: &MainWindow, st: &mut AppState) -> bool {
    crate::collect::collect_visible(ui, &mut st.controller);
    let unsafe_now = st.generation.is_some()
        || st.dialog.is_some()
        || requires_leave_confirmation(&st.controller);
    if unsafe_now || !(st.update_restart_when_ready || user_is_away(st)) {
        return false;
    }
    perform_leave(ui, st, LeaveAction::RestartForUpdate);
    true
}

/// Kendiliğinden yeniden başlatma yalnız kullanıcı programa hiç dokunmadıysa veya bir süredir
/// boştaysa ve açık dosyası, profil düzenlemesi ya da UYAP oturumu yoksa yapılır.
fn user_is_away(st: &AppState) -> bool {
    let c = &st.controller;
    let untouched = st.last_user_activity == st.started_at;
    (untouched || st.last_user_activity.elapsed() >= IDLE_BEFORE_RESTART)
        && !c.is_case_editor_visible
        && !(c.is_profile_visible() && c.profile_form_dirty())
        && !st.uyap_syncing
        && !st.uyap_session_ready
        && st.uyap.is_none()
        && st.uyap_cdp_cancel.is_none()
}

/// Hazır bekleyen güncelleme için boşta kalma denetimi (2 saniyede bir çağrılır).
pub(crate) fn pending_update_tick(ui: &MainWindow, st: &mut AppState) {
    if st.update_staged.is_some() && user_is_away(st) {
        try_restart(ui, st);
    }
}

pub(crate) fn action_restart_for_update(ui: &MainWindow, st: &mut AppState) {
    if st.update_staged.is_none() {
        return;
    }
    if st.generation.is_some() {
        st.controller
            .error("Güncellemeden önce devam eden belge üretiminin bitmesini bekleyin.");
        sync_message(ui, st);
        return;
    }
    request_leave(ui, st, LeaveAction::RestartForUpdate);
}

/// Pencere kapandıktan sonra hazır güncellemeyi yerine koyar; istenmişse programı yeniden açar.
/// Yerine koyma başarısızsa eski sürüm geri gelmiştir ve o açılır.
pub(crate) fn finish_update(
    staged: Option<StagedUpdate>,
    restart: bool,
    data_dir: Option<&std::path::Path>,
) {
    let (Some(staged), Ok(exe)) = (staged, std::env::current_exe()) else {
        return;
    };
    let applied = apply_staged_update(staged, &exe);
    if restart {
        if let Err(err) = spawn_updated_executable(&exe, data_dir) {
            platform::show_error(&applied.err().unwrap_or(err));
        }
    }
}

pub(crate) fn action_cancel_update(st: &mut AppState) {
    if let Some(cancel) = &st.update_cancel {
        cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) fn action_open_update_release(ui: &MainWindow, st: &mut AppState) {
    let url = st
        .update_available
        .as_ref()
        .map(|i| i.html_url.as_str())
        .unwrap_or(GITHUB_RELEASES_URL);
    if let Err(err) = platform::open(url) {
        st.controller.error(&format!("Tarayıcı açılamadı: {err}"));
        sync_message(ui, st);
    }
}

/// "Hakkında" ekranındaki bağlantılar. Adresler yalnız burada tanımlıdır.
pub(crate) fn action_open_link(ui: &MainWindow, st: &mut AppState, link: &str) {
    let url = match link {
        "website" => "https://metehanbeyaz.com/",
        "github" => "https://github.com/MetoisTaken",
        "linkedin" => "https://www.linkedin.com/in/metehanbyz/",
        "repo" => GITHUB_REPO_URL,
        "slint" => "https://slint.dev/",
        _ => return,
    };
    if let Err(err) = platform::open(url) {
        st.controller.error(&format!("Tarayıcı açılamadı: {err}"));
        sync_message(ui, st);
    }
}

pub(crate) fn action_open_text(ui: &MainWindow, st: &mut AppState, text: EmbeddedText) {
    let opened = text
        .write_temp()
        .map_err(|error| error.to_string())
        .and_then(platform::open);
    if let Err(err) = opened {
        st.controller.error(&format!("Metin açılamadı: {err}"));
        sync_message(ui, st);
    }
}

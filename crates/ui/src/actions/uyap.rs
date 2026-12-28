use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use slint::ComponentHandle;
use uzlastirma_app_core::MessageKind;
use uzlastirma_uyap::{
    check_session_http, fetch_snapshot_http, find_chromium_browser, has_valid_session_cookie,
    is_webview2_runtime_installed, logout_session_http, run_cdp_login,
    wipe_browser_session_artifacts, CdpCancelToken, CdpLoginOutcome, SecretString, UyapEvent,
    UyapHttpError, UyapSnapshot, UyapSyncOptions,
};

use crate::dialogs::{show_dialog, PendingDialog};
use crate::notification::sync_message;
use crate::platform;
use crate::sync::{sync_case_form, sync_profile_form, sync_view};
use crate::uyap_window::{uyap_cdp_profile_dir, uyap_session_directory, UyapPortalHandle};
use crate::{view, AppState, MainWindow};

const WEBVIEW2_BOOTSTRAPPER_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
const UYAP_IDLE_LOGOUT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const UYAP_ACTIVE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10 * 60);

pub(crate) enum UyapInboxMsg {
    Event(UyapEvent),
    CookiesCaptured {
        cookie_header: SecretString,
        auto_sync: bool,
    },
    WebView2Unavailable {
        login_only: bool,
    },
    CdpFinished {
        outcome: CdpLoginOutcome,
        login_only: bool,
    },
    WebView2InstallerResult(Result<String, String>),
    HttpProgress {
        detail: String,
    },
    HttpCompleted {
        snapshot: UyapSnapshot,
        cookie_header: SecretString,
    },
    HttpSessionExpired,
    HttpError {
        message: String,
        warning: bool,
    },
    KeepaliveResult {
        alive: bool,
        cookie_header: SecretString,
    },
    Closed,
}

pub(crate) fn sync_uyap_state(ui: &MainWindow, st: &AppState) {
    let v = view(ui);
    v.set_uyap_syncing(st.uyap_syncing);
    v.set_uyap_status_text(st.uyap_status_text.as_str().into());
    v.set_uyap_last_sync_text(st.uyap_last_sync_text.as_str().into());
    v.set_uyap_incoming_count(st.uyap_incoming_count as i32);
    v.set_uyap_connected(has_valid_session_cookie(st.uyap_cookie.as_str()));
}

/// Varsayılan nazik eşitleme kapsamı: aktif dosyalar + son 2 yıl.
/// Tüm 20 yıllık arşiv yalnızca kullanıcı Analiz ekranından açıkça istediğinde taranır.
fn default_sync_options(_st: &AppState) -> UyapSyncOptions {
    UyapSyncOptions {
        include_history: true,
        history_years: 2,
        only_dosya_id: None,
    }
}

/// Uygulama açılışında önceki oturumlardan kalmış olabilecek tüm UYAP oturum
/// dosyalarını ve tarayıcı çerez artıklarını güvenlik gereği temizler.
/// Oturum çerezi yalnızca uygulama açıkken bellekte (RAM) tutulur.
pub(crate) fn init_saved_uyap_session(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let base_dir = state.borrow().base_dir.clone();
    wipe_browser_session_artifacts(&uyap_session_directory(&base_dir));
    wipe_browser_session_artifacts(&uyap_cdp_profile_dir(&base_dir));
    sync_uyap_state(ui, &state.borrow());
}

/// Uygulama kapatılırken tüm açık UYAP pencerelerini kapatır, sunucu tarafındaki
/// UYAP oturumunu (`POST /kill_session.uyap`) sonlandırır, bellek içi çerezi
/// sıfırlar ve diskteki tüm tarayıcı/oturum artıklarını temizler.
pub(crate) fn shutdown_uyap_session(st: &mut AppState) {
    st.uyap_accept_timer.stop();
    if let Some(handle) = st.uyap.take() {
        handle.close();
    }
    if let Some(cancel) = st.uyap_cdp_cancel.take() {
        cancel.cancel();
    }
    let cookie = std::mem::take(&mut st.uyap_cookie);
    if has_valid_session_cookie(cookie.as_str()) {
        let _ = logout_session_http(cookie.as_str());
    }
    drop(cookie);
    st.uyap_session_ready = false;
    st.uyap_syncing = false;
    st.uyap_pending_sync = None;
    wipe_browser_session_artifacts(&uyap_session_directory(&st.base_dir));
    wipe_browser_session_artifacts(&uyap_cdp_profile_dir(&st.base_dir));
}

/// Her 60 saniyede bir çalışır:
/// - Uygulamada 30 dakika boyunca kullanıcı tepkisi yoksa UYAP oturumunu sunucuda otomatik kapatır.
/// - Kullanıcı aktif çalışıyorsa 10 dakikada bir 1 KB'lık hafif canlı tutma kontrolü yapar.
pub(crate) fn action_uyap_session_tick(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let mut should_keepalive = None;
    let mut idle_logout_cookie = None;
    let mut base_dir_for_wipe = None;

    {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        if st.uyap_syncing || st.generation.is_some() {
            st.touch_activity();
            return;
        }
        let uyap_connected = has_valid_session_cookie(st.uyap_cookie.as_str());
        if !uyap_connected {
            return;
        }

        if st.last_user_activity.elapsed() >= UYAP_IDLE_LOGOUT_TIMEOUT {
            st.uyap_accept_timer.stop();
            if let Some(handle) = st.uyap.take() {
                handle.close();
            }
            if let Some(cancel) = st.uyap_cdp_cancel.take() {
                cancel.cancel();
            }
            idle_logout_cookie = Some(std::mem::take(&mut st.uyap_cookie));
            base_dir_for_wipe = Some(st.base_dir.clone());
            st.uyap_session_ready = false;
            st.uyap_pending_sync = None;
            st.uyap_status_text.clear();
            st.controller.notify_kind(
                MessageKind::Info,
                "30 dakika boyunca işlem yapılmadığı için UYAP oturumunuz güvenlik amacıyla kapatıldı.",
            );
            sync_message(ui, &mut st);
            sync_uyap_state(ui, &st);
        } else if st.last_uyap_keepalive.elapsed() >= UYAP_ACTIVE_KEEPALIVE_INTERVAL {
            st.last_uyap_keepalive = std::time::Instant::now();
            should_keepalive = Some((st.uyap_cookie.clone(), st.uyap_inbox.clone()));
        }
    }

    if let Some(cookie) = idle_logout_cookie {
        let base_dir = base_dir_for_wipe;
        let _ = std::thread::Builder::new()
            .name("uyap-idle-logout".to_string())
            .spawn(move || {
                let _ = logout_session_http(cookie.as_str());
                drop(cookie);
                if let Some(dir) = base_dir {
                    wipe_browser_session_artifacts(&uyap_session_directory(&dir));
                    wipe_browser_session_artifacts(&uyap_cdp_profile_dir(&dir));
                }
            });
        return;
    }

    if let Some((cookie, inbox)) = should_keepalive {
        let weak = ui.as_weak();
        let _ = std::thread::Builder::new()
            .name("uyap-keepalive".to_string())
            .spawn(move || {
                let msg = match check_session_http(cookie.as_str()) {
                    Ok((Some(_), updated)) => UyapInboxMsg::KeepaliveResult {
                        alive: true,
                        cookie_header: SecretString::new(updated),
                    },
                    Ok((None, _)) => UyapInboxMsg::KeepaliveResult {
                        alive: false,
                        cookie_header: SecretString::default(),
                    },
                    Err(_) => return,
                };
                push_inbox(&inbox, &weak, msg);
            });
    }
}

fn push_inbox(
    inbox: &std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<UyapInboxMsg>>>,
    weak: &slint::Weak<MainWindow>,
    msg: UyapInboxMsg,
) {
    {
        let mut q = inbox.lock().unwrap_or_else(|e| e.into_inner());
        q.push_back(msg);
    }
    let weak_inner = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak_inner.upgrade() {
            view(&ui).invoke_uyap_poll();
        }
    });
}

fn start_http_sync(
    ui: &MainWindow,
    st: &mut AppState,
    cookie_header: SecretString,
    options: UyapSyncOptions,
) {
    if st.uyap_syncing {
        return;
    }
    st.uyap_syncing = true;
    st.uyap_status_text = "UYAP bilgileriniz alınıyor…".to_string();
    let inbox = st.uyap_inbox.clone();
    let weak = ui.as_weak();
    sync_uyap_state(ui, st);

    let _ = std::thread::Builder::new()
        .name("uyap-http-sync".to_string())
        .spawn(move || {
            let inbox_prog = inbox.clone();
            let weak_prog = weak.clone();
            let result = fetch_snapshot_http(
                cookie_header.as_str(),
                options,
                &move |_stage, _cur, _tot, detail| {
                    push_inbox(
                        &inbox_prog,
                        &weak_prog,
                        UyapInboxMsg::HttpProgress {
                            detail: detail.to_string(),
                        },
                    );
                },
            );

            let final_msg = match result {
                Ok((snapshot, updated_cookie)) => UyapInboxMsg::HttpCompleted {
                    snapshot,
                    cookie_header: SecretString::new(updated_cookie),
                },
                Err(UyapHttpError::SessionExpired) => UyapInboxMsg::HttpSessionExpired,
                Err(UyapHttpError::ServerUnavailable(message))
                | Err(UyapHttpError::RateLimited(message))
                | Err(UyapHttpError::SchemaChanged(message)) => UyapInboxMsg::HttpError {
                    message,
                    warning: true,
                },
                Err(UyapHttpError::Network(message)) => UyapInboxMsg::HttpError {
                    message,
                    warning: false,
                },
            };
            push_inbox(&inbox, &weak, final_msg);
        });
}

/// 3 kademeli otomatik giriş / portal yönlendiricisi (teknik ayrıntılar kullanıcıya gizlenir).
fn open_portal_or_fallback(
    ui: &MainWindow,
    st: &mut AppState,
    login_only: bool,
    pending_sync: Option<UyapSyncOptions>,
) {
    if let Some(opts) = pending_sync {
        st.uyap_pending_sync = Some(opts);
    }
    st.uyap_login_only = login_only;
    st.uyap_was_connected_on_open = has_valid_session_cookie(st.uyap_cookie.as_str());

    if let Some(handle) = st.uyap.as_ref().filter(|h| h.is_alive()).cloned() {
        handle.bring_to_front();
        sync_uyap_state(ui, st);
        return;
    }

    if is_webview2_runtime_installed() {
        open_webview2_tier1(ui, st, login_only);
    } else {
        launch_tier2_or_tier3(ui, st, login_only);
    }
}

fn open_webview2_tier1(ui: &MainWindow, st: &mut AppState, login_only: bool) {
    st.uyap = None;
    st.uyap_session_ready = false;
    st.uyap_status_text = if login_only {
        "e-Devlet giriş penceresi açılıyor…".to_string()
    } else {
        "UYAP Portal penceresi açılıyor…".to_string()
    };

    let session_dir = uyap_session_directory(&st.base_dir);
    let dark = st.theme_snapshot.0;

    let inbox_ev = st.uyap_inbox.clone();
    let weak_ev = ui.as_weak();
    let inbox_ck = st.uyap_inbox.clone();
    let weak_ck = ui.as_weak();
    let inbox_unavail = st.uyap_inbox.clone();
    let weak_unavail = ui.as_weak();
    let inbox_cl = st.uyap_inbox.clone();
    let weak_cl = ui.as_weak();

    let handle = UyapPortalHandle::spawn(
        session_dir,
        dark,
        login_only,
        st.uyap_cookie.clone(),
        move |event| push_inbox(&inbox_ev, &weak_ev, UyapInboxMsg::Event(event)),
        move |cookie_header, auto_sync| {
            push_inbox(
                &inbox_ck,
                &weak_ck,
                UyapInboxMsg::CookiesCaptured {
                    cookie_header,
                    auto_sync,
                },
            );
        },
        move || {
            push_inbox(
                &inbox_unavail,
                &weak_unavail,
                UyapInboxMsg::WebView2Unavailable { login_only },
            );
        },
        move || push_inbox(&inbox_cl, &weak_cl, UyapInboxMsg::Closed),
    );

    st.uyap = Some(handle);
    sync_uyap_state(ui, st);
}

fn launch_tier2_or_tier3(ui: &MainWindow, st: &mut AppState, login_only: bool) {
    if st.uyap_cdp_cancel.is_some() {
        st.uyap_status_text = "e-Devlet giriş penceresi zaten açık.".to_string();
        sync_uyap_state(ui, st);
        return;
    }

    if let Some(browser_exe) = find_chromium_browser() {
        let cancel = CdpCancelToken::new();
        st.uyap_cdp_cancel = Some(cancel.clone());
        st.uyap_status_text = if login_only {
            "e-Devlet giriş penceresi açılıyor…".to_string()
        } else {
            "UYAP Portal penceresi açılıyor…".to_string()
        };
        sync_uyap_state(ui, st);

        let profile_dir = uyap_cdp_profile_dir(&st.base_dir);
        let seed_cookie = st.uyap_cookie.clone();
        let inbox = st.uyap_inbox.clone();
        let weak = ui.as_weak();

        let _ = std::thread::Builder::new()
            .name("uyap-cdp-login".to_string())
            .spawn(move || {
                let outcome = run_cdp_login(
                    &browser_exe,
                    &profile_dir,
                    login_only,
                    seed_cookie.as_str(),
                    &cancel,
                );
                push_inbox(
                    &inbox,
                    &weak,
                    UyapInboxMsg::CdpFinished {
                        outcome,
                        login_only,
                    },
                );
            });
    } else {
        st.uyap_status_text.clear();
        sync_uyap_state(ui, st);
        show_dialog(
            ui,
            st,
            PendingDialog::InstallWebView2,
            "Giriş bileşeni gerekli",
            "e-Devlet giriş ekranını açmak için küçük bir Microsoft bileşeni gerekiyor.\n\n\
             Kurulum tek tıkla başlar ve bilgisayarınıza yeni bir tarayıcı kurmaz.",
            "Bileşeni indir ve kur",
            "İndirme sayfasını aç",
            "Vazgeç",
        );
    }
}

/// Resmi giriş bileşenini indirir, dijital imzasını doğrular ve kurulumu başlatır.
pub(crate) fn action_install_webview2_runtime(ui: &MainWindow, st: &mut AppState) {
    st.uyap_status_text = "Giriş bileşeni hazırlanıyor…".to_string();
    sync_uyap_state(ui, st);

    let inbox = st.uyap_inbox.clone();
    let weak = ui.as_weak();
    let _ = std::thread::Builder::new()
        .name("webview2-installer".to_string())
        .spawn(move || {
            let result = download_and_launch_webview2_bootstrapper();
            push_inbox(&inbox, &weak, UyapInboxMsg::WebView2InstallerResult(result));
        });
}

#[cfg(windows)]
fn verify_authenticode_signature(path: &Path) -> Result<(), String> {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct WinTrustFileInfo {
        cb_struct: u32,
        pcwsz_file_path: *const u16,
        h_file: *mut c_void,
        pg_known_subject: *const Guid,
    }

    #[repr(C)]
    struct WinTrustData {
        cb_struct: u32,
        p_policy_callback_data: *mut c_void,
        p_sip_client_data: *mut c_void,
        dw_ui_choice: u32,
        fdw_revocation_checks: u32,
        dw_union_choice: u32,
        p_file: *mut WinTrustFileInfo,
        dw_state_action: u32,
        h_wvt_state_data: *mut c_void,
        pwsz_url_reference: *const u16,
        dw_prov_flags: u32,
        dw_ui_context: u32,
        p_signature_settings: *mut c_void,
    }

    const WTD_UI_NONE: u32 = 2;
    const WTD_REVOKE_WHOLECHAIN: u32 = 1;
    const WTD_CHOICE_FILE: u32 = 1;
    const WTD_STATEACTION_VERIFY: u32 = 1;
    const WTD_STATEACTION_CLOSE: u32 = 2;

    // WINTRUST_ACTION_GENERIC_VERIFY_V2: {00AAC56B-CD44-11d0-8CC2-00C04FC295EE}
    let mut action_guid = Guid {
        data1: 0x00AA_C56B,
        data2: 0xCD44,
        data3: 0x11D0,
        data4: [0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE],
    };

    #[link(name = "wintrust")]
    extern "system" {
        fn WinVerifyTrust(hwnd: *mut c_void, action_id: *mut Guid, data: *mut c_void) -> i32;
    }

    let wide_path: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
    let mut file_info = WinTrustFileInfo {
        cb_struct: std::mem::size_of::<WinTrustFileInfo>() as u32,
        pcwsz_file_path: wide_path.as_ptr(),
        h_file: std::ptr::null_mut(),
        pg_known_subject: std::ptr::null(),
    };
    let mut trust_data = WinTrustData {
        cb_struct: std::mem::size_of::<WinTrustData>() as u32,
        p_policy_callback_data: std::ptr::null_mut(),
        p_sip_client_data: std::ptr::null_mut(),
        dw_ui_choice: WTD_UI_NONE,
        fdw_revocation_checks: WTD_REVOKE_WHOLECHAIN,
        dw_union_choice: WTD_CHOICE_FILE,
        p_file: &mut file_info,
        dw_state_action: WTD_STATEACTION_VERIFY,
        h_wvt_state_data: std::ptr::null_mut(),
        pwsz_url_reference: std::ptr::null(),
        dw_prov_flags: 0,
        dw_ui_context: 0,
        p_signature_settings: std::ptr::null_mut(),
    };

    // SAFETY: tüm yapılar çağrı süresince geçerli ve standart WinVerifyTrust düzenindedir.
    let status = unsafe {
        WinVerifyTrust(
            std::ptr::null_mut(),
            &mut action_guid,
            (&mut trust_data as *mut WinTrustData).cast::<c_void>(),
        )
    };
    trust_data.dw_state_action = WTD_STATEACTION_CLOSE;
    unsafe {
        let _ = WinVerifyTrust(
            std::ptr::null_mut(),
            &mut action_guid,
            (&mut trust_data as *mut WinTrustData).cast::<c_void>(),
        );
    }

    if status == 0 {
        Ok(())
    } else {
        Err("İndirilen kurulum dosyasının dijital imzası doğrulanamadı; güvenlik nedeniyle çalıştırılmadı.".to_string())
    }
}

fn download_and_launch_webview2_bootstrapper() -> Result<String, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let unique_dir = std::env::temp_dir().join(format!(
            "uzlastirma-setup-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&unique_dir)
            .map_err(|_| "Geçici kurulum klasörü oluşturulamadı.".to_string())?;
        let target = unique_dir.join("MicrosoftEdgeWebview2Setup.exe");

        let curl_exe = std::env::var_os("SystemRoot")
            .map(|root| std::path::PathBuf::from(root).join("System32\\curl.exe"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| std::path::PathBuf::from("curl.exe"));

        let status = std::process::Command::new(curl_exe)
            .args([
                "-fL",
                "--proto",
                "=https",
                "--tlsv1.2",
                "--silent",
                "--show-error",
                "--max-time",
                "60",
                "-o",
            ])
            .arg(&target)
            .arg(WEBVIEW2_BOOTSTRAPPER_URL)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|_| "Kurulum dosyası indirilemedi. İnternet bağlantınızı kontrol edin.".to_string())?;
        if !status.success() || !target.is_file() {
            let _ = std::fs::remove_dir_all(&unique_dir);
            return Err(
                "Kurulum dosyası indirilemedi. İnternet bağlantınızı kontrol edin veya indirme sayfasını kullanın."
                    .to_string(),
            );
        }
        if let Err(err) = verify_authenticode_signature(&target) {
            let _ = std::fs::remove_file(&target);
            let _ = std::fs::remove_dir_all(&unique_dir);
            return Err(err);
        }
        platform::open(&target)?;
        Ok("Giriş bileşeni kurulumu başlatıldı. Kurulum bitince yeniden UYAP'a bağlanabilirsiniz.".to_string())
    }

    #[cfg(not(windows))]
    {
        Err("Giriş için sisteminizde Chrome, Brave, Edge veya Chromium kurulu olmalıdır.".to_string())
    }
}

/// Sol menüdeki "Portal" düğmesi: mevcut oturumla etkileşimli portal penceresini açar.
pub(crate) fn action_open_uyap(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let mut st = state.borrow_mut();
    open_portal_or_fallback(ui, &mut st, false, None);
}

/// "UYAP'a Bağlan" / "Eşitle":
/// - Geçerli oturum varsa tarayıcı açmadan arka planda nazik hızla (aktif + son 2 yıl) eşitler.
/// - Oturum yoksa e-Devlet giriş penceresini açar, giriş bitince otomatik eşitler.
pub(crate) fn action_sync_uyap(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let mut st = state.borrow_mut();
    if st.uyap_syncing {
        return;
    }
    st.touch_activity();
    let opts = default_sync_options(&st);
    if has_valid_session_cookie(st.uyap_cookie.as_str()) {
        let cookie = st.uyap_cookie.clone();
        st.uyap_pending_sync = Some(opts);
        start_http_sync(ui, &mut st, cookie, opts);
    } else {
        open_portal_or_fallback(ui, &mut st, true, Some(opts));
    }
}

/// Analiz ekranından kullanıcının açık isteğiyle 20 yıllık tüm geçmiş dosya ve reddiyatları
/// nazik hız sınırıyla tek seferlik aktarır.
pub(crate) fn action_sync_uyap_full_history(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let mut st = state.borrow_mut();
    if st.uyap_syncing {
        return;
    }
    st.touch_activity();
    let opts = UyapSyncOptions {
        include_history: true,
        history_years: 20,
        only_dosya_id: None,
    };
    if has_valid_session_cookie(st.uyap_cookie.as_str()) {
        let cookie = st.uyap_cookie.clone();
        st.uyap_pending_sync = Some(opts);
        start_http_sync(ui, &mut st, cookie, opts);
    } else {
        open_portal_or_fallback(ui, &mut st, true, Some(opts));
    }
}

/// Arka plan iş parçacıklarından gelen tüm UYAP olaylarını UI iş parçacığında işler.
pub(crate) fn action_drain_uyap_inbox(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let messages: Vec<UyapInboxMsg> = {
        let Ok(st) = state.try_borrow() else {
            return;
        };
        let mut q = st.uyap_inbox.lock().unwrap_or_else(|e| e.into_inner());
        q.drain(..).collect()
    };

    for msg in messages {
        match msg {
            UyapInboxMsg::Event(event) => handle_webview_event(ui, state, event),
            UyapInboxMsg::WebView2Unavailable { login_only } => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                st.uyap = None;
                launch_tier2_or_tier3(ui, &mut st, login_only);
            }
            UyapInboxMsg::CdpFinished {
                outcome,
                login_only,
            } => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                st.uyap_cdp_cancel = None;
                match outcome {
                    CdpLoginOutcome::Authenticated { cookie_header } => {
                        let newly_connected = !st.uyap_was_connected_on_open;
                        if has_valid_session_cookie(&cookie_header) {
                            st.uyap_cookie = SecretString::new(cookie_header);
                        }
                        if (login_only || newly_connected)
                            && has_valid_session_cookie(st.uyap_cookie.as_str())
                        {
                            let opts = st
                                .uyap_pending_sync
                                .take()
                                .unwrap_or_else(|| default_sync_options(&st));
                            let cookie = st.uyap_cookie.clone();
                            start_http_sync(ui, &mut st, cookie, opts);
                        } else {
                            st.uyap_status_text.clear();
                            sync_uyap_state(ui, &st);
                        }
                    }
                    CdpLoginOutcome::Cancelled => {
                        st.uyap_status_text.clear();
                        sync_uyap_state(ui, &st);
                    }
                    CdpLoginOutcome::Failed(err) => {
                        st.uyap_status_text.clear();
                        st.controller.notify_kind(MessageKind::Error, err);
                        sync_message(ui, &mut st);
                        sync_uyap_state(ui, &st);
                    }
                }
            }
            UyapInboxMsg::WebView2InstallerResult(res) => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                st.uyap_status_text.clear();
                match res {
                    Ok(info) => st.controller.notify_kind(MessageKind::Info, info),
                    Err(err) => st.controller.notify_kind(MessageKind::Error, err),
                }
                sync_message(ui, &mut st);
                sync_uyap_state(ui, &st);
            }
            UyapInboxMsg::CookiesCaptured {
                cookie_header,
                auto_sync,
            } => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                if has_valid_session_cookie(cookie_header.as_str()) {
                    st.uyap_cookie = cookie_header;
                }
                if (auto_sync || st.uyap_pending_sync.is_some())
                    && has_valid_session_cookie(st.uyap_cookie.as_str())
                {
                    let opts = st
                        .uyap_pending_sync
                        .take()
                        .unwrap_or_else(|| default_sync_options(&st));
                    let cookie = st.uyap_cookie.clone();
                    start_http_sync(ui, &mut st, cookie, opts);
                } else {
                    sync_uyap_state(ui, &st);
                }
            }
            UyapInboxMsg::HttpProgress { detail } => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                st.uyap_syncing = true;
                st.uyap_status_text = detail;
                sync_uyap_state(ui, &st);
            }
            UyapInboxMsg::HttpCompleted {
                snapshot,
                cookie_header,
            } => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                if has_valid_session_cookie(cookie_header.as_str()) {
                    st.uyap_cookie = cookie_header;
                }
                apply_completed_snapshot(ui, &mut st, snapshot);
            }
            UyapInboxMsg::HttpSessionExpired => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                st.uyap_syncing = false;
                st.uyap_session_ready = false;
                st.uyap_cookie.clear();
                let pending = st
                    .uyap_pending_sync
                    .or_else(|| Some(default_sync_options(&st)));
                open_portal_or_fallback(ui, &mut st, true, pending);
            }
            UyapInboxMsg::HttpError { message, warning } => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                st.uyap_syncing = false;
                st.uyap_status_text.clear();
                st.controller.notify_kind(
                    if warning {
                        MessageKind::Warning
                    } else {
                        MessageKind::Error
                    },
                    message,
                );
                sync_message(ui, &mut st);
                sync_uyap_state(ui, &st);
            }
            UyapInboxMsg::KeepaliveResult {
                alive,
                cookie_header,
            } => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                if alive {
                    if has_valid_session_cookie(cookie_header.as_str()) {
                        st.uyap_cookie = cookie_header;
                    }
                } else {
                    let was_connected = has_valid_session_cookie(st.uyap_cookie.as_str());
                    st.uyap_cookie.clear();
                    if was_connected {
                        st.controller.notify_kind(
                            MessageKind::Info,
                            "UYAP oturumunuz zaman aşımına uğradı. Sol menüden yeniden bağlanabilirsiniz.",
                        );
                        sync_message(ui, &mut st);
                    }
                }
                sync_uyap_state(ui, &st);
            }
            UyapInboxMsg::Closed => {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                st.uyap = None;
                st.uyap_session_ready = false;
                if !st.uyap_syncing && st.uyap_cdp_cancel.is_none() {
                    st.uyap_status_text.clear();
                }
                st.uyap_accept_timer.stop();
                sync_uyap_state(ui, &st);
            }
        }
    }
}

fn apply_completed_snapshot(ui: &MainWindow, st: &mut AppState, snapshot: UyapSnapshot) {
    st.uyap_syncing = false;
    st.uyap_status_text.clear();
    st.uyap_incoming_count = snapshot.incoming_count;
    st.uyap_last_sync_text = chrono::Local::now().format("%H:%M").to_string();
    st.touch_activity();
    st.last_uyap_keepalive = std::time::Instant::now();

    let was_first_setup = st.welcome_mode || (st.controller.is_first_run && st.controller.profile.is_none());

    // Açık formda kullanıcının elle yazdığı kaydedilmemiş değerleri eşitlemeden önce topla ki
    // kirli form tespit edilsin ve hiçbir elle girilmiş alan ezilmesin.
    crate::collect::collect_visible(ui, &mut st.controller);

    match st.controller.apply_uyap_sync(&snapshot) {
        Ok(summary) => {
            if st.controller.profile.is_some() {
                st.welcome_mode = false;
            }
            if was_first_setup && st.controller.profile.is_some() {
                let active_added = summary.cases_added.saturating_sub(summary.closed_cases_added);
                let mut parts = Vec::new();
                if active_added > 0 {
                    parts.push(format!("{active_added} aktif dosya"));
                }
                if summary.closed_cases_added > 0 {
                    parts.push(format!("{} geçmiş dosya", summary.closed_cases_added));
                }
                if summary.disbursements_added > 0 {
                    parts.push(format!("{} reddiyat", summary.disbursements_added));
                }
                let detail = if parts.is_empty() {
                    "Kurulum tamamlandı: profiliniz hazırlandı.".to_string()
                } else {
                    format!("Kurulum tamamlandı: {} aktarıldı.", parts.join(", "))
                };
                let kind = if summary.warnings.is_empty() {
                    MessageKind::Success
                } else {
                    MessageKind::Warning
                };
                let final_msg = if summary.warnings.is_empty() {
                    detail
                } else {
                    format!("{detail} ({})", summary.warnings.join(" "))
                };
                st.controller.notify_kind(kind, final_msg);
            }
            if st.controller.is_profile_visible() && !st.welcome_mode {
                sync_profile_form(ui, &st.controller);
            }
            if st.controller.is_case_editor_visible && !st.controller.has_unsaved_work() {
                sync_case_form(ui, &st.controller);
            }
            ui.global::<crate::TooltipState>().invoke_clear();
            sync_view(ui, st);
        }
        Err(error) => {
            st.controller.notify_kind(MessageKind::Error, error);
            sync_message(ui, st);
        }
    }
    sync_uyap_state(ui, st);
}

fn handle_webview_event(ui: &MainWindow, state: &Rc<RefCell<AppState>>, event: UyapEvent) {
    let Ok(mut st) = state.try_borrow_mut() else {
        return;
    };
    match event {
        UyapEvent::SessionReady { .. } => {
            st.uyap_session_ready = true;
            if let Some(handle) = st.uyap.as_ref().filter(|h| h.is_alive()).cloned() {
                let close_after = st.uyap_login_only;
                // Hem doğrudan giriş kipinde hem de oturumsuz açılan Portal'da giriş bitince
                // veriler otomatik çekilir — kullanıcıdan ikinci bir eşitleme tuşu beklenmez.
                let auto_sync = close_after || !st.uyap_was_connected_on_open;
                st.uyap_was_connected_on_open = true;
                if auto_sync {
                    st.uyap_status_text = "Giriş tamamlandı, bilgileriniz alınıyor…".to_string();
                }
                if close_after {
                    handle.capture_cookies(true);
                } else {
                    // Portal açık kalırken çerezleri yakala ve yeni girişse hemen eşitle.
                    handle.capture_cookies(false);
                    if auto_sync && st.uyap_pending_sync.is_none() {
                        st.uyap_pending_sync = Some(default_sync_options(&st));
                    }
                    // `capture_cookies(false)` `auto_sync = false` gönderir; yeni girişte
                    // hemen tetiklemek için doğrudan pending_sync'i CookiesCaptured'da kontrol edelim.
                }
            }
            sync_uyap_state(ui, &st);
        }
        UyapEvent::CaseAccepted { dosya_id, .. } => {
            let parsed_id = dosya_id.trim().parse::<u64>().ok();
            st.uyap_status_text =
                "Yeni onaylanan dosya algılandı, taraflarla birlikte aktarılıyor…".to_string();
            if let Some(handle) = st.uyap.as_ref().filter(|h| h.is_alive()).cloned() {
                handle.capture_cookies(false);
            }
            sync_uyap_state(ui, &st);

            let weak = ui.as_weak();
            let timer_state = state.clone();
            st.uyap_accept_timer.start(
                slint::TimerMode::SingleShot,
                Duration::from_millis(1500),
                move || {
                    let Some(ui) = weak.upgrade() else {
                        return;
                    };
                    let Ok(mut st) = timer_state.try_borrow_mut() else {
                        return;
                    };
                    if st.uyap_syncing || !has_valid_session_cookie(st.uyap_cookie.as_str()) {
                        return;
                    }
                    let cookie = st.uyap_cookie.clone();
                    start_http_sync(
                        &ui,
                        &mut st,
                        cookie,
                        UyapSyncOptions {
                            include_history: false,
                            history_years: 1,
                            only_dosya_id: parsed_id,
                        },
                    );
                },
            );
        }
        UyapEvent::Error { message } => {
            st.uyap_syncing = false;
            st.uyap_status_text.clear();
            st.controller.notify_kind(MessageKind::Error, message);
            sync_message(ui, &mut st);
            sync_uyap_state(ui, &st);
        }
    }
}

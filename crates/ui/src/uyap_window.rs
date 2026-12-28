//! Gömülü Windows WebView2 UYAP giriş / portal penceresi.
//!
//! İki kipte çalışır:
//! 1. **Giriş kipi (`login_only = true`)**: Kullanıcı e-Devlet + OTP ile giriş
//!    yaptığı an `cookies_for_url` ile oturum çerezlerini alır, Rust'a teslim
//!    eder ve pencereyi otomatik kapatır (763 MB Chromium belleği 0 MB'a iner).
//! 2. **Etkileşimli portal kipi (`login_only = false`)**: Kullanıcı portalı
//!    görmek istediğinde açılır; kapatılırken güncel çerezleri teslim eder ve
//!    tüm WebView2 kaynaklarını serbest bırakır.

use std::path::{Path, PathBuf};

fn platform_local_app_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let trimmed = local_app_data.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed).join("Uzlastirma"));
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return Some(
                    PathBuf::from(trimmed)
                        .join("Library")
                        .join("Application Support")
                        .join("Uzlastirma"),
                );
            }
        }
        None
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CACHE_HOME").or_else(|_| std::env::var("XDG_DATA_HOME")) {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed).join("uzlastirma"));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed).join(".local").join("share").join("uzlastirma"));
            }
        }
        None
    }
}

/// WebView2 profil klasörü (yedeklenen `Veriler\` dışında, makineye özel).
pub fn uyap_session_directory(base_dir: &Path) -> PathBuf {
    if let Some(dir) = platform_local_app_dir() {
        return dir.join("uyap-oturum");
    }
    base_dir.join(".uyap-oturum")
}

/// WebView2 bulunmadığında kullanılan izole Chromium/Chrome/Brave/Edge profil klasörü.
pub fn uyap_cdp_profile_dir(base_dir: &Path) -> PathBuf {
    if let Some(dir) = platform_local_app_dir() {
        return dir.join("uyap-cdp-profile");
    }
    base_dir.join(".uyap-cdp-profile")
}

#[cfg(windows)]
mod imp {
    use std::collections::VecDeque;
    use std::ffi::{c_void, OsStr};
    use std::num::NonZeroIsize;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Arc, Mutex, Once};

    use raw_window_handle::{
        HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    };
    use uzlastirma_uyap::{
        has_valid_session_cookie, is_allowed_portal_url, is_trusted_ipc_origin,
        prepare_edevlet_login_http, wipe_browser_session_artifacts, SecretString, UyapEvent,
        UYAP_INIT_SCRIPT, UYAP_PORTAL_URL,
    };
    use wry::dpi::{PhysicalPosition, PhysicalSize};
    use wry::{Rect, Theme, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows};

    type Handle = *mut c_void;

    const WM_DESTROY: u32 = 0x0002;
    const WM_SIZE: u32 = 0x0005;
    const WM_CLOSE: u32 = 0x0010;
    const WM_APP_COMMAND: u32 = 0x8001;
    const GWLP_USERDATA: i32 = -21;
    const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const WS_CLIPCHILDREN: u32 = 0x0200_0000;
    const CW_USEDEFAULT: i32 = -2147483648;
    const SW_SHOW: i32 = 5;
    const SW_RESTORE: i32 = 9;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const COLOR_WINDOW: usize = 5;
    const IDC_ARROW: usize = 32512;

    #[repr(C)]
    struct RectWin {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct PointWin {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct MsgWin {
        hwnd: Handle,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: PointWin,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: unsafe extern "system" fn(Handle, u32, usize, isize) -> isize,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: Handle,
        h_icon: Handle,
        h_cursor: Handle,
        hbr_background: Handle,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: Handle,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Handle;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *const c_void, flags: u32) -> i32;
        fn CoUninitialize();
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: Handle,
            attribute: u32,
            value: *const c_void,
            size: u32,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(cls: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: Handle,
            menu: Handle,
            instance: Handle,
            param: *mut c_void,
        ) -> Handle;
        fn DefWindowProcW(hwnd: Handle, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn GetMessageW(msg: *mut MsgWin, hwnd: Handle, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const MsgWin) -> i32;
        fn DispatchMessageW(msg: *const MsgWin) -> isize;
        fn PostMessageW(hwnd: Handle, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn PostQuitMessage(code: i32);
        fn DestroyWindow(hwnd: Handle) -> i32;
        fn ShowWindow(hwnd: Handle, cmd: i32) -> i32;
        fn IsIconic(hwnd: Handle) -> i32;
        fn SetForegroundWindow(hwnd: Handle) -> i32;
        fn GetClientRect(hwnd: Handle, rect: *mut RectWin) -> i32;
        fn LoadCursorW(instance: Handle, name: *const u16) -> Handle;
        fn LoadIconW(instance: Handle, name: *const u16) -> Handle;
        fn SetWindowLongPtrW(hwnd: Handle, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: Handle, index: i32) -> isize;
    }

    fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain(Some(0)).collect()
    }

    fn apply_dark_titlebar(hwnd: Handle, dark: bool) {
        let value: i32 = i32::from(dark);
        // SAFETY: geçerli pencere tutamacı ve 4 baytlık BOOL değeri.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&value as *const i32).cast::<c_void>(),
                std::mem::size_of::<i32>() as u32,
            );
        }
    }

    struct RawHwnd(NonZeroIsize);

    impl HasWindowHandle for RawHwnd {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let handle = Win32WindowHandle::new(self.0);
            // SAFETY: pencere tutamacı `RawHwnd` ömrü boyunca geçerlidir.
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
        }
    }

    enum PortalCommand {
        Show,
        CaptureCookies { close_after: bool },
        SetDark(bool),
        Close,
    }

    struct WindowUserData {
        webview: Option<WebView>,
        queue: Arc<Mutex<VecDeque<PortalCommand>>>,
        on_cookies: Arc<dyn Fn(SecretString, bool) + Send + Sync>,
        session_ready: bool,
        cookies_captured: bool,
    }

    fn extract_cookie_header(webview: &WebView) -> String {
        let Ok(cookies) = webview.cookies_for_url(UYAP_PORTAL_URL) else {
            return String::new();
        };
        cookies
            .into_iter()
            .filter(|c| !c.name().is_empty())
            .map(|c| format!("{}={}", c.name(), c.value()))
            .collect::<Vec<_>>()
            .join("; ")
    }

    static REGISTER_CLASS: Once = Once::new();
    const CLASS_NAME: &str = "UzlastirmaUyapPortalWindow";

    fn ensure_window_class(h_instance: Handle) {
        REGISTER_CLASS.call_once(|| {
            let class_name = wide(CLASS_NAME);
            // SAFETY: sınıf adı sıfırla biter ve pencere prosedürü bu modülde tanımlıdır.
            unsafe {
                let app_icon = LoadIconW(h_instance, 1usize as *const u16);
                let wc = WndClassExW {
                    cb_size: std::mem::size_of::<WndClassExW>() as u32,
                    style: 0,
                    lpfn_wnd_proc: portal_wnd_proc,
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance,
                    h_icon: app_icon,
                    h_cursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW as *const u16),
                    hbr_background: (COLOR_WINDOW + 1) as Handle,
                    lpsz_menu_name: std::ptr::null(),
                    lpsz_class_name: class_name.as_ptr(),
                    h_icon_sm: app_icon,
                };
                RegisterClassExW(&wc);
            }
        });
    }

    fn client_bounds(hwnd: Handle) -> Rect {
        let mut rc = RectWin {
            left: 0,
            top: 0,
            right: 1120,
            bottom: 760,
        };
        // SAFETY: `hwnd` geçerli pencere, `rc` geçerli bellek.
        unsafe {
            GetClientRect(hwnd, &mut rc);
        }
        let w = (rc.right - rc.left).max(1) as u32;
        let h = (rc.bottom - rc.top).max(1) as u32;
        Rect {
            position: PhysicalPosition::new(0, 0).into(),
            size: PhysicalSize::new(w, h).into(),
        }
    }

    unsafe extern "system" fn portal_wnd_proc(
        hwnd: Handle,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        match msg {
            WM_SIZE => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowUserData;
                if !ptr.is_null() {
                    if let Some(webview) = (*ptr).webview.as_ref() {
                        let _ = webview.set_bounds(client_bounds(hwnd));
                    }
                }
                0
            }
            WM_CLOSE => {
                // Yalnızca doğrulanmış oturumun JSESSIONID çerezini kaydet;
                // giriş yapılmamış veya iptal edilmiş pencere kayıtlı oturumu asla ezmez.
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowUserData;
                if !ptr.is_null() && (*ptr).session_ready && !(*ptr).cookies_captured {
                    if let Some(webview) = (*ptr).webview.as_ref() {
                        let header = extract_cookie_header(webview);
                        if has_valid_session_cookie(&header) {
                            (*ptr).cookies_captured = true;
                            ((*ptr).on_cookies)(SecretString::new(header), false);
                        }
                    }
                }
                DestroyWindow(hwnd);
                0
            }
            WM_APP_COMMAND => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowUserData;
                if !ptr.is_null() {
                    let pending: Vec<PortalCommand> = {
                        let mut q = (*ptr).queue.lock().unwrap_or_else(|e| e.into_inner());
                        q.drain(..).collect()
                    };
                    for cmd in pending {
                        match cmd {
                            PortalCommand::Show => {
                                if IsIconic(hwnd) != 0 {
                                    ShowWindow(hwnd, SW_RESTORE);
                                } else {
                                    ShowWindow(hwnd, SW_SHOW);
                                }
                                SetForegroundWindow(hwnd);
                            }
                            PortalCommand::CaptureCookies { close_after } => {
                                (*ptr).session_ready = true;
                                if let Some(webview) = (*ptr).webview.as_ref() {
                                    let header = extract_cookie_header(webview);
                                    if has_valid_session_cookie(&header) {
                                        (*ptr).cookies_captured = true;
                                        ((*ptr).on_cookies)(SecretString::new(header), close_after);
                                    }
                                }
                                if close_after {
                                    DestroyWindow(hwnd);
                                    return 0;
                                }
                            }
                            PortalCommand::SetDark(dark) => {
                                apply_dark_titlebar(hwnd, dark);
                            }
                            PortalCommand::Close => {
                                DestroyWindow(hwnd);
                                return 0;
                            }
                        }
                    }
                }
                0
            }
            WM_DESTROY => {
                let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut WindowUserData;
                if !ptr.is_null() {
                    let _ = Box::from_raw(ptr);
                }
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    /// Açık gömülü UYAP penceresine komut göndermek için hafif tutamaç.
    #[derive(Clone)]
    pub struct UyapPortalHandle {
        hwnd: Arc<AtomicIsize>,
        alive: Arc<AtomicBool>,
        queue: Arc<Mutex<VecDeque<PortalCommand>>>,
    }

    impl UyapPortalHandle {
        pub fn spawn(
            session_dir: PathBuf,
            dark: bool,
            login_only: bool,
            seed_cookie_header: SecretString,
            on_event: impl Fn(UyapEvent) + Send + Sync + 'static,
            on_cookies: impl Fn(SecretString, bool) + Send + Sync + 'static,
            on_unavailable: impl Fn() + Send + 'static,
            on_closed: impl Fn() + Send + 'static,
        ) -> Self {
            let hwnd_cell = Arc::new(AtomicIsize::new(0));
            let alive = Arc::new(AtomicBool::new(true));
            let queue = Arc::new(Mutex::new(VecDeque::new()));

            let hwnd_thread = hwnd_cell.clone();
            let alive_thread = alive.clone();
            let queue_thread = queue.clone();
            let on_event = Arc::new(on_event);
            let on_cookies: Arc<dyn Fn(SecretString, bool) + Send + Sync> = Arc::new(on_cookies);

            let _ = std::thread::Builder::new()
                .name("uyap-webview".to_string())
                .spawn(move || {
                    let _ = std::fs::create_dir_all(&session_dir);
                    let com_ok = unsafe {
                        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED) >= 0
                    };

                    let h_instance = unsafe { GetModuleHandleW(std::ptr::null()) };
                    ensure_window_class(h_instance);

                    let class_name = wide(CLASS_NAME);
                    let title_str = if login_only {
                        "UYAP e-Devlet Girişi — Giriş tamamlanınca otomatik kapanır"
                    } else {
                        "UYAP Uzlaştırmacı Portalı"
                    };
                    let title = wide(title_str);
                    let hwnd = unsafe {
                        CreateWindowExW(
                            0,
                            class_name.as_ptr(),
                            title.as_ptr(),
                            WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN,
                            CW_USEDEFAULT,
                            CW_USEDEFAULT,
                            if login_only { 980 } else { 1160 },
                            if login_only { 720 } else { 780 },
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            h_instance,
                            std::ptr::null_mut(),
                        )
                    };

                    if hwnd.is_null() {
                        on_event(UyapEvent::Error {
                            message: "UYAP penceresi oluşturulamadı.".to_string(),
                        });
                        if com_ok {
                            unsafe { CoUninitialize() };
                        }
                        alive_thread.store(false, Ordering::SeqCst);
                        on_closed();
                        return;
                    }

                    apply_dark_titlebar(hwnd, dark);
                    let has_seed = has_valid_session_cookie(seed_cookie_header.as_str());
                    if login_only && !has_seed {
                        wipe_browser_session_artifacts(&session_dir);
                    }
                    // Giriş kipinde WinHTTP ile doğrudan e-Devlet adresini önceden hazırla (~150 ms);
                    // böylece kullanıcı UYAP giriş sayfasını hiç görmeden doğrudan e-Devlet ekranını görür.
                    let direct_bootstrap = if login_only && !has_seed {
                        prepare_edevlet_login_http().ok()
                    } else {
                        None
                    };

                    let mut web_context = WebContext::new(Some(session_dir.clone()));
                    let ipc_event = on_event.clone();
                    let raw_hwnd = RawHwnd(NonZeroIsize::new(hwnd as isize).unwrap());
                    let bounds = client_bounds(hwnd);

                    let init_script = if login_only && !has_seed && direct_bootstrap.is_none() {
                        format!("window.__uzAutoEdevlet = true;\n{UYAP_INIT_SCRIPT}")
                    } else {
                        UYAP_INIT_SCRIPT.to_string()
                    };
                    let initial_url = if has_seed || direct_bootstrap.is_some() {
                        "about:blank"
                    } else {
                        UYAP_PORTAL_URL
                    };

                    let webview_res = WebViewBuilder::new_with_web_context(&mut web_context)
                        .with_url(initial_url)
                        .with_bounds(bounds)
                        .with_theme(if dark { Theme::Dark } else { Theme::Light })
                        .with_initialization_script(&init_script)
                        .with_navigation_handler(|url| is_allowed_portal_url(&url))
                        .with_ipc_handler(move |request| {
                            let origin = request.uri().to_string();
                            if !is_trusted_ipc_origin(&origin) {
                                return;
                            }
                            if let Ok(event) = serde_json::from_str::<UyapEvent>(request.body()) {
                                ipc_event(event);
                            }
                        })
                        .build_as_child(&raw_hwnd);

                    let webview = match webview_res {
                        Ok(wv) => wv,
                        Err(_err) => {
                            unsafe { DestroyWindow(hwnd) };
                            if com_ok {
                                unsafe { CoUninitialize() };
                            }
                            alive_thread.store(false, Ordering::SeqCst);
                            on_unavailable();
                            on_closed();
                            return;
                        }
                    };

                    let seed_for_wv = |wv: &WebView, hdr: &str| {
                        for part in hdr.split(';') {
                            if let Some((name, val)) = part.split_once('=') {
                                let name = name.trim();
                                let val = val.trim();
                                if !name.is_empty() && !val.is_empty() {
                                    let c = cookie::Cookie::build((name.to_string(), val.to_string()))
                                        .domain("uzlastirmaci.uyap.gov.tr")
                                        .path("/")
                                        .secure(true)
                                        .http_only(name.eq_ignore_ascii_case("JSESSIONID"))
                                        .build();
                                    let _ = wv.set_cookie(&c);
                                }
                            }
                        }
                    };

                    // Mevcut geçerli UYAP oturum çerezlerini WebView2'ye aktar (yeniden giriş istemez!)
                    // veya ön-oturum çerezlerini yükleyip doğrudan e-Devlet girişine yönlendir.
                    if has_seed {
                        seed_for_wv(&webview, seed_cookie_header.as_str());
                        let _ = webview.load_url(UYAP_PORTAL_URL);
                    } else if let Some(boot) = direct_bootstrap {
                        seed_for_wv(&webview, &boot.cookie_header);
                        let _ = webview.load_url(&boot.edevlet_url);
                    }

                    let user_data = Box::new(WindowUserData {
                        webview: Some(webview),
                        queue: queue_thread.clone(),
                        on_cookies,
                        session_ready: has_seed,
                        cookies_captured: false,
                    });
                    unsafe {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(user_data) as isize);
                    }
                    hwnd_thread.store(hwnd as isize, Ordering::SeqCst);

                    unsafe {
                        PostMessageW(hwnd, WM_APP_COMMAND, 0, 0);
                    }

                    let mut msg = MsgWin {
                        hwnd: std::ptr::null_mut(),
                        message: 0,
                        wparam: 0,
                        lparam: 0,
                        time: 0,
                        pt: PointWin { x: 0, y: 0 },
                    };
                    unsafe {
                        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }

                    hwnd_thread.store(0, Ordering::SeqCst);
                    alive_thread.store(false, Ordering::SeqCst);
                    drop(web_context);
                    // Oturum çerezi yalnızca RAM'de tutulur; hem giriş hem etkileşimli portal
                    // penceresi kapandığında diskteki tarayıcı çerez/oturum artıkları temizlenir.
                    wipe_browser_session_artifacts(&session_dir);
                    if com_ok {
                        unsafe { CoUninitialize() };
                    }
                    on_closed();
                });

            Self {
                hwnd: hwnd_cell,
                alive,
                queue,
            }
        }

        pub fn is_alive(&self) -> bool {
            self.alive.load(Ordering::SeqCst)
        }

        fn send(&self, cmd: PortalCommand) {
            if !self.is_alive() {
                return;
            }
            {
                let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
                q.push_back(cmd);
            }
            let raw = self.hwnd.load(Ordering::SeqCst);
            if raw != 0 {
                unsafe {
                    PostMessageW(raw as Handle, WM_APP_COMMAND, 0, 0);
                }
            }
        }

        pub fn bring_to_front(&self) {
            self.send(PortalCommand::Show);
        }

        pub fn capture_cookies(&self, close_after: bool) {
            self.send(PortalCommand::CaptureCookies { close_after });
        }

        pub fn set_dark(&self, dark: bool) {
            self.send(PortalCommand::SetDark(dark));
        }

        pub fn close(&self) {
            self.send(PortalCommand::Close);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::PathBuf;
    use uzlastirma_uyap::{SecretString, UyapEvent};

    #[derive(Clone)]
    pub struct UyapPortalHandle;

    impl UyapPortalHandle {
        pub fn spawn(
            _session_dir: PathBuf,
            _dark: bool,
            _login_only: bool,
            _seed_cookie_header: SecretString,
            _on_event: impl Fn(UyapEvent) + Send + Sync + 'static,
            _on_cookies: impl Fn(SecretString, bool) + Send + Sync + 'static,
            on_unavailable: impl Fn() + Send + 'static,
            on_closed: impl Fn() + Send + 'static,
        ) -> Self {
            on_unavailable();
            on_closed();
            Self
        }
        pub fn is_alive(&self) -> bool { false }
        pub fn bring_to_front(&self) {}
        pub fn capture_cookies(&self, _close_after: bool) {}
        pub fn set_dark(&self, _dark: bool) {}
        pub fn close(&self) {}
    }
}

pub use imp::UyapPortalHandle;

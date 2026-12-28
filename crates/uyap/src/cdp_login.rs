//! WebView2 bulunmayan sistemler (ör. Windows 10 IoT LTSC, macOS veya Linux) için
//! sıfır ek bağımlılıklı izole Chromium/Chrome/Brave/Edge/Vivaldi CDP giriş yedeği.
//!
//! Kullanıcının mevcut tarayıcı profiline ve açık oturumlarına HİÇ dokunmaz:
//! ayrı bir `--user-data-dir` klasöründe sade `--app` penceresi açar, doğrudan
//! e-Devlet girişine yönlendirir, giriş doğrulandığı saniye `JSESSIONID` çerezini
//! yerel `127.0.0.1` CDP bağlantısından alıp tarayıcıyı kapatır.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::http_client::{
    check_session_http, has_valid_session_cookie, prepare_edevlet_login_http, EdevletLoginBootstrap,
};
use crate::script::UYAP_PORTAL_URL;
use crate::session_store::wipe_browser_session_artifacts;

/// Bilgisayarda kurulu Chromium tabanlı tarayıcı ikilisini tespit eder.
pub fn find_chromium_browser() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("UZ_CHROMIUM_PATH") {
        let p = PathBuf::from(custom.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    #[cfg(windows)]
    {
        let mut candidates: Vec<PathBuf> = Vec::new();
        for env_key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                let root = PathBuf::from(base);
                for rel in [
                    r"Google\Chrome\Application\chrome.exe",
                    r"BraveSoftware\Brave-Browser\Application\brave.exe",
                    r"Microsoft\Edge\Application\msedge.exe",
                    r"Vivaldi\Application\vivaldi.exe",
                    r"Chromium\Application\chrome.exe",
                    r"Programs\Opera\opera.exe",
                ] {
                    candidates.push(root.join(rel));
                }
            }
        }
        return candidates.into_iter().find(|p| p.is_file());
    }

    #[cfg(target_os = "macos")]
    {
        for path in [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ] {
            let p = PathBuf::from(path);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for path in [
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/usr/bin/brave-browser",
            "/usr/bin/microsoft-edge",
            "/snap/bin/chromium",
        ] {
            let p = PathBuf::from(path);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }
}

/// WebView2 Runtime'ın Windows'ta kurulu olup olmadığını hızlıca denetler.
pub fn is_webview2_runtime_installed() -> bool {
    if std::env::var("UZ_FORCE_CDP_FALLBACK")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return false;
    }

    #[cfg(windows)]
    {
        use std::ffi::{c_void, OsStr};
        use std::os::windows::ffi::OsStrExt;

        type Hkey = *mut c_void;
        const HKEY_LOCAL_MACHINE: Hkey = 0xFFFF_FFFF_8000_0002usize as Hkey;
        const HKEY_CURRENT_USER: Hkey = 0xFFFF_FFFF_8000_0001usize as Hkey;
        const RRF_RT_REG_SZ: u32 = 0x0000_0002;

        #[link(name = "advapi32")]
        extern "system" {
            fn RegGetValueW(
                hkey: Hkey,
                subkey: *const u16,
                value: *const u16,
                flags: u32,
                out_type: *mut u32,
                data: *mut c_void,
                data_len: *mut u32,
            ) -> i32;
        }

        fn wide(s: &str) -> Vec<u16> {
            OsStr::new(s).encode_wide().chain(Some(0)).collect()
        }

        fn read_pv(root: Hkey, subkey: &str) -> Option<String> {
            let sub = wide(subkey);
            let val = wide("pv");
            let mut buf = [0u16; 128];
            let mut bytes = (buf.len() * 2) as u32;
            let status = unsafe {
                RegGetValueW(
                    root,
                    sub.as_ptr(),
                    val.as_ptr(),
                    RRF_RT_REG_SZ,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr().cast::<c_void>(),
                    &mut bytes,
                )
            };
            if status != 0 || bytes < 2 {
                return None;
            }
            let len = (bytes as usize / 2).min(buf.len());
            let s = String::from_utf16_lossy(&buf[..len])
                .trim_end_matches('\0')
                .trim()
                .to_string();
            (!s.is_empty() && s != "0.0.0.0").then_some(s)
        }

        const GUID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
        let paths = [
            (
                HKEY_LOCAL_MACHINE,
                format!(r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{GUID}"),
            ),
            (
                HKEY_LOCAL_MACHINE,
                format!(r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{GUID}"),
            ),
            (
                HKEY_CURRENT_USER,
                format!(r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{GUID}"),
            ),
        ];
        paths.iter().any(|(root, sub)| read_pv(*root, sub).is_some())
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// Windows Job Object: ana uygulama beklenmedik biçimde çökerse veya kapanırsa
/// izole tarayıcı alt sürecini otomatik sonlandırır (yetim süreç bırakmaz).
#[cfg(windows)]
struct ChildJobGuard {
    handle: *mut std::ffi::c_void,
}

#[cfg(windows)]
impl ChildJobGuard {
    fn attach(child: &Child) -> Option<Self> {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawHandle;

        const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

        #[repr(C)]
        #[derive(Default)]
        struct JobObjectBasicLimitInformation {
            per_process_user_time_limit: i64,
            per_job_user_time_limit: i64,
            limit_flags: u32,
            minimum_working_set_size: usize,
            maximum_working_set_size: usize,
            active_process_limit: u32,
            affinity: usize,
            priority_class: u32,
            scheduling_class: u32,
        }

        #[repr(C)]
        #[derive(Default)]
        struct IoCounters {
            read_operation_count: u64,
            write_operation_count: u64,
            other_operation_count: u64,
            read_transfer_count: u64,
            write_transfer_count: u64,
            other_transfer_count: u64,
        }

        #[repr(C)]
        #[derive(Default)]
        struct JobObjectExtendedLimitInformation {
            basic_limit_information: JobObjectBasicLimitInformation,
            io_info: IoCounters,
            process_memory_limit: usize,
            job_memory_limit: usize,
            peak_process_memory_used: usize,
            peak_job_memory_used: usize,
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
            fn SetInformationJobObject(
                job: *mut c_void,
                class: u32,
                info: *const c_void,
                len: u32,
            ) -> i32;
            fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }

        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info = JobObjectExtendedLimitInformation::default();
            info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                (&info as *const JobObjectExtendedLimitInformation).cast::<c_void>(),
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            );
            if ok == 0 {
                CloseHandle(job);
                return None;
            }
            let proc_handle = child.as_raw_handle().cast::<c_void>();
            if AssignProcessToJobObject(job, proc_handle) == 0 {
                CloseHandle(job);
                return None;
            }
            Some(Self { handle: job })
        }
    }
}

#[cfg(windows)]
impl Drop for ChildJobGuard {
    fn drop(&mut self) {
        #[link(name = "kernel32")]
        extern "system" {
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(not(windows))]
struct ChildJobGuard;

#[cfg(not(windows))]
impl ChildJobGuard {
    fn attach(_child: &Child) -> Option<Self> {
        Some(Self)
    }
}

/// CDP giriş akışı sonucu.
#[derive(Debug, Clone)]
pub enum CdpLoginOutcome {
    Authenticated { cookie_header: String },
    Cancelled,
    Failed(String),
}

/// İzole tarayıcı penceresini kapatmak için iptal tutamacı.
#[derive(Clone)]
pub struct CdpCancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CdpCancelToken {
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl Default for CdpCancelToken {
    fn default() -> Self {
        Self::new()
    }
}

/// İzole bir Chromium/Chrome/Brave/Edge penceresi açıp doğrudan UYAP e-Devlet
/// girişini başlatır, giriş doğrulandığı saniye `JSESSIONID` çerezini alır,
/// pencereyi kapatır ve izole profil çerez artıklarını temizler.
pub fn run_cdp_login(
    browser_exe: &Path,
    profile_dir: &Path,
    login_only: bool,
    seed_cookie_header: &str,
    cancel: &CdpCancelToken,
) -> CdpLoginOutcome {
    if let Err(_) = std::fs::create_dir_all(profile_dir) {
        return CdpLoginOutcome::Failed(
            "Giriş penceresi hazırlanamadı. Klasör yazma iznini kontrol edin.".to_string(),
        );
    }

    let has_seed = has_valid_session_cookie(seed_cookie_header);
    // Giriş kipinde eski tarayıcı çerez artıkları yeni e-Devlet girişini bozmamalı.
    if login_only && !has_seed {
        wipe_browser_session_artifacts(profile_dir);
    }

    let port_file = profile_dir.join("DevToolsActivePort");
    let _ = std::fs::remove_file(&port_file);

    // Giriş kipinde tarayıcı açılmadan ÖNCE (~150 ms) doğrudan e-Devlet OAuth2 adresini
    // ve ön-oturum JSESSIONID çerezini hazırla; böylece Chrome hiç "Yeni Sekme" veya
    // UYAP giriş sayfasını göstermeden doğrudan e-Devlet giriş ekranıyla açılır.
    let pre_bootstrap = if login_only && !has_seed {
        prepare_edevlet_login_http().ok()
    } else {
        None
    };

    let initial_url: String = if has_seed {
        "data:text/html,<title>UYAP%20Portal</title>".to_string()
    } else if let Some(ref boot) = pre_bootstrap {
        boot.edevlet_url.clone()
    } else {
        UYAP_PORTAL_URL.to_string()
    };

    let mut cmd = Command::new(browser_exe);
    cmd.arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--remote-debugging-address=127.0.0.1")
        .arg("--remote-debugging-port=0")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-background-networking")
        .arg("--disable-extensions")
        .arg("--disable-sync")
        .arg("--disable-default-apps")
        .arg("--disable-component-update")
        .arg("--no-service-autorun")
        .arg("--disable-features=Translate,OptimizationHints,MediaRouter")
        .arg("--window-size=980,740")
        .arg(format!("--app={initial_url}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            return CdpLoginOutcome::Failed(
                "Giriş penceresi başlatılamadı. Lütfen tekrar deneyin.".to_string(),
            );
        }
    };

    // Uygulama çökerse veya kapanırsa tarayıcı alt süreci otomatik sonlandırılır.
    let _job_guard = ChildJobGuard::attach(&child);

    let outcome = drive_cdp_session(
        &mut child,
        &port_file,
        login_only,
        seed_cookie_header,
        has_seed,
        pre_bootstrap,
        cancel,
    );

    if login_only || cancel.is_cancelled() {
        let _ = child.kill();
        let _ = child.wait();
    }
    // Tarayıcı kapandığında (etkileşimli portal kipi dahil) çerez artıkları diskte bırakılmaz.
    wipe_browser_session_artifacts(profile_dir);
    outcome
}

fn inject_uyap_cookies(ws: &mut MinimalWs, next_id: &mut u64, cookie_header: &str) {
    for part in cookie_header.split(';') {
        if let Some((name, val)) = part.split_once('=') {
            let name = name.trim();
            let val = val.trim();
            if !name.is_empty() && !val.is_empty() {
                let _ = ws.cdp_call(
                    next_id,
                    "Network.setCookie",
                    json!({
                        "name": name,
                        "value": val,
                        "url": UYAP_PORTAL_URL,
                        "path": "/",
                        "secure": true,
                        "httpOnly": name.eq_ignore_ascii_case("JSESSIONID")
                    }),
                );
            }
        }
    }
}

fn drive_cdp_session(
    child: &mut Child,
    port_file: &Path,
    login_only: bool,
    seed_cookie_header: &str,
    has_seed: bool,
    pre_bootstrap: Option<EdevletLoginBootstrap>,
    cancel: &CdpCancelToken,
) -> CdpLoginOutcome {
    let port = match wait_for_devtools_port(child, port_file, cancel, Duration::from_secs(12)) {
        Ok(p) => p,
        Err(msg) => return msg,
    };

    let ws_path = match wait_for_page_ws_path(port, child, cancel, Duration::from_secs(8)) {
        Ok(path) => path,
        Err(msg) => return msg,
    };

    let mut ws = match MinimalWs::connect(port, &ws_path) {
        Ok(w) => w,
        Err(_) => {
            return CdpLoginOutcome::Failed(
                "Giriş penceresi başlatılamadı. Lütfen tekrar deneyin.".to_string(),
            )
        }
    };

    let mut next_id: u64 = 1;
    let _ = ws.cdp_call(&mut next_id, "Network.enable", json!({}));

    let mut redirected_to_edevlet = false;
    let mut pre_login_sid = String::new();

    if has_seed {
        inject_uyap_cookies(&mut ws, &mut next_id, seed_cookie_header);
        let _ = ws.cdp_call(&mut next_id, "Page.navigate", json!({ "url": UYAP_PORTAL_URL }));
    } else if login_only {
        if let Some(boot) = pre_bootstrap {
            // Chrome zaten doğrudan `boot.edevlet_url` ile açıldı; yalnız UYAP alanının
            // ön-oturum çerezlerini arka planda yerleştir (e-Devlet çerezlerine dokunma).
            pre_login_sid = extract_jsessionid(&boot.cookie_header);
            inject_uyap_cookies(&mut ws, &mut next_id, &boot.cookie_header);
            redirected_to_edevlet = true;
        }
    }

    let mut last_verified_cookie = if has_seed {
        seed_cookie_header.to_string()
    } else {
        String::new()
    };
    let mut last_checked_sid = String::new();
    let started = Instant::now();

    loop {
        if cancel.is_cancelled() {
            return CdpLoginOutcome::Cancelled;
        }
        if let Ok(Some(_)) = child.try_wait() {
            return if !last_verified_cookie.is_empty() {
                CdpLoginOutcome::Authenticated {
                    cookie_header: last_verified_cookie,
                }
            } else {
                CdpLoginOutcome::Cancelled
            };
        }

        if login_only
            && !has_seed
            && !redirected_to_edevlet
            && started.elapsed() >= Duration::from_millis(450)
        {
            if let Ok(Some(url_val)) = ws.cdp_call(
                &mut next_id,
                "Runtime.evaluate",
                json!({ "expression": "location.href", "returnByValue": true }),
            ) {
                let href = url_val
                    .pointer("/result/value")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if href.starts_with("https://uzlastirmaci.uyap.gov.tr") {
                    redirected_to_edevlet = true;
                    let redirect_js = r#"(async function(){
                        try {
                            var u = await fetch('/kullanici_bilgileri.uyap', {credentials:'include'}).then(r=>r.json()).catch(()=>null);
                            if (u && !u.errorCode && (u.tcKimlikNo || u.adi)) return;
                            await fetch('/portal_baslangic.uyap?param=user&value=u&login_type=t', {credentials:'include'});
                            var d = await fetch('/kullanici_bilgileri.uyap?edevleturlparams=y', {credentials:'include'}).then(r=>r.json());
                            if (d && d.random) {
                                var idx = (d.login_type === 't') ? 1 : 2;
                                location.href = 'https://giris.turkiye.gov.tr/OAuth2AuthorizationServer/AuthorizationController?response_type=code&scope=Kimlik-Dogrula&redirect_uri=https://uzlastirmaci.uyap.gov.tr/login.uyap&client_id=e4f75ee0-d6ba-41d5-aabd-ed5a377a708f&state=' + encodeURIComponent(String(d.random)) + '&loginTypeIndex=' + idx;
                            }
                        } catch(_) {}
                    })();"#;
                    let _ = ws.cdp_call(
                        &mut next_id,
                        "Runtime.evaluate",
                        json!({ "expression": redirect_js }),
                    );
                }
            }
        }

        let on_uyap = ws
            .cdp_call(
                &mut next_id,
                "Runtime.evaluate",
                json!({ "expression": "location.hostname", "returnByValue": true }),
            )
            .ok()
            .flatten()
            .and_then(|v| {
                v.pointer("/result/value")
                    .and_then(Value::as_str)
                    .map(|s| s == "uzlastirmaci.uyap.gov.tr")
            })
            .unwrap_or(false);

        if on_uyap {
            if let Ok(Some(resp)) = ws.cdp_call(
                &mut next_id,
                "Network.getCookies",
                json!({ "urls": [UYAP_PORTAL_URL] }),
            ) {
                if let Some(cookies) = resp.get("cookies").and_then(Value::as_array) {
                    let header = cookies
                        .iter()
                        .filter_map(|c| {
                            let n = c.get("name")?.as_str()?;
                            let v = c.get("value")?.as_str()?;
                            (!n.is_empty() && !v.is_empty()).then(|| format!("{n}={v}"))
                        })
                        .collect::<Vec<_>>()
                        .join("; ");

                    if has_valid_session_cookie(&header) {
                        let current_sid = extract_jsessionid(&header);
                        let sid_changed = current_sid != last_checked_sid;
                        if sid_changed || login_only || current_sid == pre_login_sid {
                            if let Ok((Some(_user), updated)) = check_session_http(&header) {
                                let best = if has_valid_session_cookie(&updated) {
                                    updated
                                } else {
                                    header
                                };
                                last_checked_sid = current_sid;
                                last_verified_cookie = best.clone();
                                if login_only {
                                    let _ = ws.cdp_call(
                                        &mut next_id,
                                        "Network.clearBrowserCookies",
                                        json!({}),
                                    );
                                    let _ = ws.cdp_call(&mut next_id, "Browser.close", json!({}));
                                    return CdpLoginOutcome::Authenticated {
                                        cookie_header: best,
                                    };
                                }
                            }
                        }
                    }
                }
            }
        }

        // Etkileşimli portal kipinde doğrulama tamamlandıktan sonra CPU kullanımını sıfıra yakın tutmak
        // için 1,5 sn aralıkla (iptal/kapanma kontrolünü 300 ms dilimlerle koruyarak) bekle.
        if !login_only && !last_verified_cookie.is_empty() {
            for _ in 0..5 {
                if cancel.is_cancelled() || matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        } else {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

fn extract_jsessionid(header: &str) -> String {
    for part in header.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            if k.trim().eq_ignore_ascii_case("JSESSIONID") {
                return v.trim().to_string();
            }
        }
    }
    String::new()
}

fn wait_for_devtools_port(
    child: &mut Child,
    port_file: &Path,
    cancel: &CdpCancelToken,
    timeout: Duration,
) -> Result<u16, CdpLoginOutcome> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cancel.is_cancelled() {
            return Err(CdpLoginOutcome::Cancelled);
        }
        if let Ok(Some(_)) = child.try_wait() {
            return Err(CdpLoginOutcome::Cancelled);
        }
        if let Ok(text) = std::fs::read_to_string(port_file) {
            if let Some(first_line) = text.lines().next() {
                if let Ok(port) = first_line.trim().parse::<u16>() {
                    if port > 0 {
                        return Ok(port);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err(CdpLoginOutcome::Failed(
        "Giriş penceresi başlatılamadı. Lütfen tekrar deneyin.".to_string(),
    ))
}

fn wait_for_page_ws_path(
    port: u16,
    child: &mut Child,
    cancel: &CdpCancelToken,
    timeout: Duration,
) -> Result<String, CdpLoginOutcome> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cancel.is_cancelled() {
            return Err(CdpLoginOutcome::Cancelled);
        }
        if let Ok(Some(_)) = child.try_wait() {
            return Err(CdpLoginOutcome::Cancelled);
        }
        if let Ok(body) = http_get_localhost(port, "/json/list") {
            if let Ok(Value::Array(targets)) = serde_json::from_str::<Value>(&body) {
                for t in targets {
                    if t.get("type").and_then(Value::as_str) == Some("page") {
                        if let Some(ws_url) = t.get("webSocketDebuggerUrl").and_then(Value::as_str) {
                            if let Some(idx) = ws_url.find("/devtools/") {
                                return Ok(ws_url[idx..].to_string());
                            }
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Err(CdpLoginOutcome::Failed(
        "Giriş penceresi başlatılamadı. Lütfen tekrar deneyin.".to_string(),
    ))
}

fn http_get_localhost(port: u16, path: &str) -> Result<String, String> {
    let mut stream =
        TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("Bağlantı hatası: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;

    // Chrome DevTools HTTP sunucusu `Connection: close` başlığına rağmen bağlantıyı açık
    // tutabilir; `Content-Length` kadar okuyup anında dönerek 3 sn zaman aşımı beklemesini önle.
    let mut raw = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        let n = stream.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("Geçersiz HTTP yanıtı".to_string());
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if raw.len() > 64 * 1024 {
            return Err("HTTP başlığı çok büyük".to_string());
        }
    };

    let header_text = String::from_utf8_lossy(&raw[..header_end]);
    let content_length: Option<usize> = header_text.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| v.trim().parse::<usize>().ok())
            .flatten()
    });

    let body_start = header_end + 4;
    if let Some(expected_len) = content_length {
        if expected_len > 8 * 1024 * 1024 {
            return Err("HTTP yanıtı çok büyük".to_string());
        }
        let target_total = body_start + expected_len;
        if raw.len() < target_total {
            let mut rest = vec![0u8; target_total - raw.len()];
            stream.read_exact(&mut rest).map_err(|e| e.to_string())?;
            raw.extend_from_slice(&rest);
        }
        Ok(String::from_utf8_lossy(&raw[body_start..target_total]).to_string())
    } else {
        let _ = stream.read_to_end(&mut raw);
        Ok(String::from_utf8_lossy(&raw[body_start..]).to_string())
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// RFC 6455 `Sec-WebSocket-Accept` doğrulaması için minimal SHA-1 (RFC 3174).
fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

fn expected_ws_accept(key: &str) -> String {
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut input = Vec::with_capacity(key.len() + GUID.len());
    input.extend_from_slice(key.as_bytes());
    input.extend_from_slice(GUID.as_bytes());
    base64_encode(&sha1_digest(&input))
}

/// Sıfır dış bağımlılıklı, yalnızca yerel `127.0.0.1` CDP iletişimi için minimal RFC 6455 WebSocket istemcisi.
struct MinimalWs {
    stream: TcpStream,
    mask_seed: u64,
}

impl MinimalWs {
    fn connect(port: u16, path: &str) -> Result<Self, String> {
        let mut stream =
            TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(4)));

        let nonce = *uuid::Uuid::new_v4().as_bytes();
        let ws_key = base64_encode(&nonce);
        let expected_accept = expected_ws_accept(&ws_key);

        let req = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {ws_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;

        // HTTP 101 yanıt başlığının sonuna (`\r\n\r\n`) kadar oku.
        let mut header_bytes = Vec::with_capacity(256);
        let mut byte = [0u8; 1];
        while header_bytes.len() < 8192 {
            stream.read_exact(&mut byte).map_err(|e| e.to_string())?;
            header_bytes.push(byte[0]);
            if header_bytes.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let header_str = String::from_utf8_lossy(&header_bytes);
        let mut lines = header_str.lines();
        let status_line = lines.next().unwrap_or("");
        if !status_line.contains(" 101") {
            return Err("WebSocket el sıkışması reddedildi.".to_string());
        }
        let accept_ok = lines.any(|line| {
            if let Some((k, v)) = line.split_once(':') {
                k.trim().eq_ignore_ascii_case("sec-websocket-accept")
                    && v.trim() == expected_accept
            } else {
                false
            }
        });
        if !accept_ok {
            return Err("WebSocket doğrulama başlığı eşleşmedi.".to_string());
        }

        let seed_bytes = *uuid::Uuid::new_v4().as_bytes();
        let seed = u64::from_le_bytes([
            seed_bytes[0],
            seed_bytes[1],
            seed_bytes[2],
            seed_bytes[3],
            seed_bytes[4],
            seed_bytes[5],
            seed_bytes[6],
            seed_bytes[7],
        ]) ^ 0x9E37_79B9_7F4A_7C15;

        Ok(Self {
            stream,
            mask_seed: if seed == 0 { 0x5A3C_91E7_D4B1_8023 } else { seed },
        })
    }

    fn next_mask(&mut self) -> [u8; 4] {
        // xorshift64*
        let mut x = self.mask_seed;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.mask_seed = x;
        let mixed = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((mixed >> 32) as u32).to_be_bytes()
    }

    fn send_text(&mut self, text: &str) -> Result<(), String> {
        let payload = text.as_bytes();
        let len = payload.len();
        let mut frame = Vec::with_capacity(len + 14);
        frame.push(0x81); // FIN + text frame
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask = self.next_mask();
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        self.stream.write_all(&frame).map_err(|e| e.to_string())
    }

    fn recv_text(&mut self) -> Result<String, String> {
        loop {
            let mut h2 = [0u8; 2];
            self.stream.read_exact(&mut h2).map_err(|e| e.to_string())?;
            let opcode = h2[0] & 0x0F;
            let masked = (h2[1] & 0x80) != 0;
            let len7 = (h2[1] & 0x7F) as usize;
            let payload_len = match len7 {
                126 => {
                    let mut b = [0u8; 2];
                    self.stream.read_exact(&mut b).map_err(|e| e.to_string())?;
                    u16::from_be_bytes(b) as usize
                }
                127 => {
                    let mut b = [0u8; 8];
                    self.stream.read_exact(&mut b).map_err(|e| e.to_string())?;
                    u64::from_be_bytes(b) as usize
                }
                n => n,
            };
            let mask_key = if masked {
                let mut m = [0u8; 4];
                self.stream.read_exact(&mut m).map_err(|e| e.to_string())?;
                Some(m)
            } else {
                None
            };
            if payload_len > 16 * 1024 * 1024 {
                return Err("CDP çerçevesi çok büyük.".to_string());
            }
            let mut data = vec![0u8; payload_len];
            if payload_len > 0 {
                self.stream.read_exact(&mut data).map_err(|e| e.to_string())?;
            }
            if let Some(m) = mask_key {
                for (i, b) in data.iter_mut().enumerate() {
                    *b ^= m[i & 3];
                }
            }
            match opcode {
                0x1 => return Ok(String::from_utf8_lossy(&data).to_string()),
                0x8 => return Err("Tarayıcı bağlantısı kapandı.".to_string()),
                0x9 => {
                    let mut pong = vec![0x8A, 0x80];
                    pong.extend_from_slice(&self.next_mask());
                    let _ = self.stream.write_all(&pong);
                }
                _ => continue,
            }
        }
    }

    fn cdp_call(
        &mut self,
        next_id: &mut u64,
        method: &str,
        params: Value,
    ) -> Result<Option<Value>, String> {
        let id = *next_id;
        *next_id += 1;
        let msg = json!({ "id": id, "method": method, "params": params });
        self.send_text(&msg.to_string())?;
        for _ in 0..64 {
            let text = self.recv_text()?;
            if let Ok(val) = serde_json::from_str::<Value>(&text) {
                if val.get("id").and_then(Value::as_u64) == Some(id) {
                    return Ok(val.get("result").cloned());
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_jsessionid_finds_session_id_case_insensitively() {
        assert_eq!(
            extract_jsessionid("TS019dc1b0=abc; jsessionid=XYZ999; foo=bar"),
            "XYZ999"
        );
        assert_eq!(extract_jsessionid("TS019dc1b0=abc"), "");
    }

    #[test]
    fn rfc6455_ws_accept_matches_spec_test_vector() {
        // RFC 6455 Section 1.3 resmi test vektörü
        assert_eq!(
            expected_ws_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn cancel_token_defaults_false_and_flips_cleanly() {
        let token = CdpCancelToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn http_get_localhost_returns_immediately_on_content_length_without_waiting_for_eof() {
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 512];
            let _ = sock.read(&mut req_buf);
            let body = r#"[{"type":"page","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/page/1"}]"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes());
            // Chrome DevTools gibi bağlantıyı keep-alive açık tut; istemci EOF beklememeli.
            std::thread::sleep(Duration::from_secs(2));
        });

        let t0 = Instant::now();
        let body = http_get_localhost(port, "/json/list").unwrap();
        assert!(body.contains("/devtools/page/1"));
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "Content-Length okunup hemen dönmeli; elapsed={:?}",
            t0.elapsed()
        );
        drop(server);
    }
}

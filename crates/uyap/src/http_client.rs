//! Sıfır ek bağımlılıklı yerel UYAP HTTPS istemcisi.
//!
//! - Windows üzerinde yerleşik `WinHTTP` (SChannel TLS 1.2/1.3 + sistem proxy).
//! - macOS / Linux üzerinde yerleşik `curl` (`--config -` stdin üzerinden başlık aktarımı;
//!   oturum çerezleri hiçbir zaman komut satırı argümanlarında görünmez).
//! - Eşzamanlı istek havuzu en fazla 4 açık istekle sınırlıdır ve geçici `429`/`5xx`/ağ
//!   hatalarında üstel geri çekilmeli tekrar dener.
//! - Bakım/HTML/şema hataları oturum sonu sayılmaz; aktif oturum korunur.

use std::collections::hash_map::RandomState;
use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Local, Utc};
use serde_json::{json, Value};

use crate::models::{
    UyapAddressInfo, UyapCaseDetail, UyapCaseSummary, UyapDisbursementRaw, UyapIbanInfo,
    UyapPartyAddress, UyapPartyRaw, UyapPrisonInfo, UyapProfilePayload, UyapRequestRaw,
    UyapSnapshot, UyapSyncOptions, UyapUserInfo,
};

const MAX_CONCURRENT_REQUESTS: usize = 2;
/// İstekler arası insan hızında rastgele bekleme aralığı (üçgensel dağılım: ort. ~390 ms).
const PACER_MIN_MS: u64 = 240;
const PACER_MAX_MS: u64 = 540;
/// Rastgele her 6–11 istekte bir uygulanan doğal kısa duraklama (okuma/tıklama ritmi).
const PACER_PAUSE_MIN_MS: u64 = 650;
const PACER_PAUSE_MAX_MS: u64 = 1150;
const PACER_PAUSE_EVERY_MIN: u64 = 6;
const PACER_PAUSE_EVERY_MAX: u64 = 11;
const RETRY_DELAYS_MS: [u64; 2] = [800, 1800];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UyapHttpError {
    SessionExpired,
    ServerUnavailable(String),
    RateLimited(String),
    SchemaChanged(String),
    Network(String),
}

impl UyapHttpError {
    fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::ServerUnavailable(_) | Self::RateLimited(_) | Self::Network(_)
        )
    }
}

impl std::fmt::Display for UyapHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SessionExpired => write!(f, "UYAP oturumu sona erdi."),
            Self::ServerUnavailable(msg)
            | Self::RateLimited(msg)
            | Self::SchemaChanged(msg)
            | Self::Network(msg) => write!(f, "{msg}"),
        }
    }
}

pub type UyapProgressCallback<'a> = &'a (dyn Fn(&str, usize, usize, &str) + Sync);

/// HTTP başlıklarında satır sonu / NUL enjeksiyonunu önlemek için güvenli temizleme.
pub(crate) fn sanitize_header_value(value: &str) -> String {
    value
        .chars()
        .filter(|c| !matches!(*c, '\r' | '\n' | '\0'))
        .collect::<String>()
        .trim()
        .to_string()
}

/// Oturum çerez başlığının gerçek bir UYAP `JSESSIONID` içerip içermediğini kontrol eder.
pub fn has_valid_session_cookie(header: &str) -> bool {
    header.split(';').any(|part| {
        if let Some((k, v)) = part.split_once('=') {
            let clean_v = sanitize_header_value(v);
            k.trim().eq_ignore_ascii_case("JSESSIONID") && !clean_v.is_empty()
        } else {
            false
        }
    })
}

/// Sıfır ek bağımlılıklı, işletim sistemi entropisiyle tohumlanan hafif sözde-rastgele
/// zamanlayıcı. Robotik sabit aralık yerine insan tıklama ritmine yakın değişken
/// aralıklar (240–540 ms üçgensel dağılım + 6–11 istekte bir 650–1150 ms kısa mola) üretir.
struct HumanPacer {
    state: u64,
    next_slot: Instant,
    until_pause: u64,
}

impl HumanPacer {
    fn new() -> Self {
        let mut hasher = RandomState::new().build_hasher();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        hasher.write_u128(nanos);
        let mut seed = hasher.finish();
        if seed == 0 {
            seed = 0x9E37_79B9_7F4A_7C15;
        }
        Self::from_seed(seed)
    }

    fn from_seed(seed: u64) -> Self {
        let mut pacer = Self {
            state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed },
            next_slot: Instant::now(),
            until_pause: 0,
        };
        pacer.until_pause = pacer.range_inclusive(PACER_PAUSE_EVERY_MIN, PACER_PAUSE_EVERY_MAX);
        pacer
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn range_inclusive(&mut self, min: u64, max: u64) -> u64 {
        if max <= min {
            return min;
        }
        let span = (max - min) + 1;
        min + (self.next_u64() % span)
    }

    /// Bir sonraki istek için doğal değişken bekleme süresi üretir.
    fn next_interval(&mut self) -> Duration {
        if self.until_pause <= 1 {
            self.until_pause = self.range_inclusive(PACER_PAUSE_EVERY_MIN, PACER_PAUSE_EVERY_MAX);
            let ms = self.range_inclusive(PACER_PAUSE_MIN_MS, PACER_PAUSE_MAX_MS);
            return Duration::from_millis(ms);
        }
        self.until_pause -= 1;
        // İki bağımsız örneğin ortalaması: uçlara yığılmayan, ~390 ms merkezli doğal dağılım.
        let a = self.range_inclusive(PACER_MIN_MS, PACER_MAX_MS);
        let b = self.range_inclusive(PACER_MIN_MS, PACER_MAX_MS);
        Duration::from_millis((a + b) / 2)
    }

    /// Tekrar deneme (retry) beklemesine ±%20 rastgele sapma ekler.
    fn jittered_retry_ms(&mut self, base_ms: u64) -> Duration {
        let delta = base_ms / 5;
        let ms = self.range_inclusive(base_ms.saturating_sub(delta), base_ms.saturating_add(delta));
        Duration::from_millis(ms)
    }
}

/// Aynı anda en fazla `max` açık HTTP isteğine izin veren ve istekler arasına
/// insan hızına yakın değişken bekleme süreleri koyan hafif hız sınırlayıcı.
struct ConcurrencyLimiter {
    max: usize,
    in_flight: Mutex<usize>,
    pacer: Mutex<HumanPacer>,
    cv: Condvar,
}

struct Permit<'a>(&'a ConcurrencyLimiter);

impl ConcurrencyLimiter {
    fn new(max: usize) -> Self {
        Self {
            max: max.max(1),
            in_flight: Mutex::new(0),
            pacer: Mutex::new(HumanPacer::new()),
            cv: Condvar::new(),
        }
    }

    fn acquire(&self) -> Permit<'_> {
        let mut count = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        while *count >= self.max {
            count = self.cv.wait(count).unwrap_or_else(|e| e.into_inner());
        }
        *count += 1;
        drop(count);

        let wait = {
            let mut pacer = self.pacer.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let scheduled = if pacer.next_slot > now {
                pacer.next_slot
            } else {
                now
            };
            let interval = pacer.next_interval();
            pacer.next_slot = scheduled + interval;
            scheduled.saturating_duration_since(now)
        };
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        Permit(self)
    }

    fn retry_delay(&self, attempt: usize) -> Duration {
        let base = RETRY_DELAYS_MS.get(attempt).copied().unwrap_or(1800);
        let mut pacer = self.pacer.lock().unwrap_or_else(|e| e.into_inner());
        pacer.jittered_retry_ms(base)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut count = self.0.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        *count = count.saturating_sub(1);
        self.0.cv.notify_one();
    }
}

/// `Cookie` başlığından isim->değer haritası çıkarır ve `Set-Cookie` ile güvenli günceller.
#[derive(Debug, Clone, Default)]
struct CookieJar {
    pairs: BTreeMap<String, String>,
}

impl CookieJar {
    fn from_header(header: &str) -> Self {
        let mut pairs = BTreeMap::new();
        for part in header.split(';') {
            if let Some((k, v)) = part.split_once('=') {
                let k = sanitize_header_value(k);
                let v = sanitize_header_value(v);
                if !k.is_empty() && !v.is_empty() {
                    pairs.insert(k, v);
                }
            }
        }
        Self { pairs }
    }

    fn apply_set_cookie(&mut self, set_cookie: &str) {
        let lower = set_cookie.to_ascii_lowercase();
        let is_expiring = lower.contains("max-age=0") || lower.contains("1970");
        if let Some(first) = set_cookie.split(';').next() {
            if let Some((k, v)) = first.split_once('=') {
                let k = sanitize_header_value(k);
                let v = sanitize_header_value(v.trim().trim_matches('"'));
                if k.is_empty() {
                    return;
                }
                // JSESSIONID'i yanlışlıkla boş veya süresi dolmuş alt-yol çereziyle silme.
                if k.eq_ignore_ascii_case("JSESSIONID") && (v.is_empty() || is_expiring) {
                    return;
                }
                if v.is_empty() || is_expiring {
                    self.pairs.remove(&k);
                } else {
                    self.pairs.insert(k, v);
                }
            }
        }
    }

    fn to_header(&self) -> String {
        self.pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

#[cfg(windows)]
mod transport {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    use super::sanitize_header_value;

    type HInternet = *mut c_void;

    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const INTERNET_DEFAULT_HTTPS_PORT: u16 = 443;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_ADDREQ_FLAG_ADD: u32 = 0x2000_0000;
    const WINHTTP_ADDREQ_FLAG_REPLACE: u32 = 0x8000_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_QUERY_SET_COOKIE: u32 = 43;
    const WINHTTP_OPTION_DISABLE_FEATURE: u32 = 63;
    const WINHTTP_OPTION_SECURE_PROTOCOLS: u32 = 84;
    const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2: u32 = 0x0000_0800;
    const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3: u32 = 0x0000_2000;
    const WINHTTP_DISABLE_COOKIES: u32 = 0x0000_0001;
    const WINHTTP_DISABLE_REDIRECTS: u32 = 0x0000_0002;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            agent: *const u16,
            access_type: u32,
            proxy: *const u16,
            proxy_bypass: *const u16,
            flags: u32,
        ) -> HInternet;
        fn WinHttpConnect(
            session: HInternet,
            server_name: *const u16,
            server_port: u16,
            reserved: u32,
        ) -> HInternet;
        fn WinHttpOpenRequest(
            connect: HInternet,
            verb: *const u16,
            object_name: *const u16,
            version: *const u16,
            referrer: *const u16,
            accept_types: *const *const u16,
            flags: u32,
        ) -> HInternet;
        fn WinHttpSetOption(
            internet: HInternet,
            option: u32,
            buffer: *const c_void,
            buffer_len: u32,
        ) -> i32;
        fn WinHttpSetTimeouts(
            internet: HInternet,
            resolve_ms: i32,
            connect_ms: i32,
            send_ms: i32,
            receive_ms: i32,
        ) -> i32;
        fn WinHttpAddRequestHeaders(
            request: HInternet,
            headers: *const u16,
            headers_len: u32,
            modifiers: u32,
        ) -> i32;
        fn WinHttpSendRequest(
            request: HInternet,
            headers: *const u16,
            headers_len: u32,
            optional: *const c_void,
            optional_len: u32,
            total_len: u32,
            context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(request: HInternet, reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            request: HInternet,
            info_level: u32,
            name: *const u16,
            buffer: *mut c_void,
            buffer_len: *mut u32,
            index: *mut u32,
        ) -> i32;
        fn WinHttpQueryDataAvailable(request: HInternet, available: *mut u32) -> i32;
        fn WinHttpReadData(
            request: HInternet,
            buffer: *mut c_void,
            to_read: u32,
            read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(internet: HInternet) -> i32;
    }

    fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain(Some(0)).collect()
    }

    pub struct RawResponse {
        pub status: u32,
        pub body: Vec<u8>,
        pub set_cookies: Vec<String>,
    }

    pub struct Client {
        session: HInternet,
        connect: HInternet,
    }

    // SAFETY: WinHTTP HINTERNET tutamaçları eşzamanlı istek açmak için iş parçacığı güvenlidir.
    unsafe impl Send for Client {}
    unsafe impl Sync for Client {}

    impl Client {
        pub fn new() -> Result<Self, String> {
            Self::new_with_timeouts(10_000, 15_000, 20_000, 35_000)
        }

        pub fn new_with_timeouts(
            resolve_ms: i32,
            connect_ms: i32,
            send_ms: i32,
            receive_ms: i32,
        ) -> Result<Self, String> {
            let ua = wide("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36 Edg/134.0.0.0");
            let mut session = unsafe {
                WinHttpOpen(
                    ua.as_ptr(),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                )
            };
            if session.is_null() {
                session = unsafe {
                    WinHttpOpen(
                        ua.as_ptr(),
                        WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                        std::ptr::null(),
                        std::ptr::null(),
                        0,
                    )
                };
            }
            if session.is_null() {
                return Err("UYAP bağlantısı başlatılamadı.".to_string());
            }
            unsafe {
                WinHttpSetTimeouts(session, resolve_ms, connect_ms, send_ms, receive_ms);
                // Minimum TLS 1.2 zorunlu kıl (TLS 1.3 destekleniyorsa ikisini birden aç).
                let tls12_13 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
                if WinHttpSetOption(
                    session,
                    WINHTTP_OPTION_SECURE_PROTOCOLS,
                    (&tls12_13 as *const u32).cast::<c_void>(),
                    std::mem::size_of::<u32>() as u32,
                ) == 0
                {
                    let tls12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
                    let _ = WinHttpSetOption(
                        session,
                        WINHTTP_OPTION_SECURE_PROTOCOLS,
                        (&tls12 as *const u32).cast::<c_void>(),
                        std::mem::size_of::<u32>() as u32,
                    );
                }
            }
            let host = wide("uzlastirmaci.uyap.gov.tr");
            let connect =
                unsafe { WinHttpConnect(session, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0) };
            if connect.is_null() {
                unsafe { WinHttpCloseHandle(session) };
                return Err("UYAP sunucusuna bağlanılamadı.".to_string());
            }
            Ok(Self { session, connect })
        }

        pub fn request(
            &self,
            method: &str,
            path: &str,
            cookie_header: &str,
            content_type: Option<&str>,
            body: &[u8],
        ) -> Result<RawResponse, String> {
            let verb = wide(method);
            let obj = wide(path);
            let req = unsafe {
                WinHttpOpenRequest(
                    self.connect,
                    verb.as_ptr(),
                    obj.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    WINHTTP_FLAG_SECURE,
                )
            };
            if req.is_null() {
                return Err("UYAP isteği oluşturulamadı.".to_string());
            }

            let disable = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS;
            unsafe {
                WinHttpSetOption(
                    req,
                    WINHTTP_OPTION_DISABLE_FEATURE,
                    (&disable as *const u32).cast::<c_void>(),
                    std::mem::size_of::<u32>() as u32,
                );
            }

            let mut header_block = String::from(
                "Accept: application/json, text/plain, */*\r\n\
                 Cache-Control: no-cache\r\n\
                 Pragma: no-cache\r\n\
                 Origin: https://uzlastirmaci.uyap.gov.tr\r\n\
                 Referer: https://uzlastirmaci.uyap.gov.tr/\r\n",
            );
            if let Some(ct) = content_type {
                let clean_ct = sanitize_header_value(ct);
                if !clean_ct.is_empty() {
                    header_block.push_str(&format!("Content-Type: {clean_ct}\r\n"));
                }
            }
            let clean_cookie = sanitize_header_value(cookie_header);
            if !clean_cookie.is_empty() {
                header_block.push_str(&format!("Cookie: {clean_cookie}\r\n"));
            }
            let mut headers_w = wide(&header_block);
            unsafe {
                WinHttpAddRequestHeaders(
                    req,
                    headers_w.as_ptr(),
                    u32::MAX,
                    WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
                );
            }
            crate::session_store::zeroize_string(&mut header_block);
            for u in &mut headers_w {
                // SAFETY: geçerli dilim elemanı üzerine volatile sıfır yazılır.
                unsafe { std::ptr::write_volatile(u, 0) };
            }

            let body_ptr = if body.is_empty() {
                std::ptr::null()
            } else {
                body.as_ptr().cast::<c_void>()
            };
            let body_len = u32::try_from(body.len()).unwrap_or(0);
            let sent = unsafe {
                WinHttpSendRequest(req, std::ptr::null(), 0, body_ptr, body_len, body_len, 0)
            };
            if sent == 0 {
                let err = std::io::Error::last_os_error();
                unsafe { WinHttpCloseHandle(req) };
                return Err(format!("UYAP sunucusuna istek gönderilemedi: {err}"));
            }

            let received = unsafe { WinHttpReceiveResponse(req, std::ptr::null_mut()) };
            if received == 0 {
                let err = std::io::Error::last_os_error();
                unsafe { WinHttpCloseHandle(req) };
                return Err(format!("UYAP sunucusundan yanıt alınamadı: {err}"));
            }

            let mut status: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            unsafe {
                WinHttpQueryHeaders(
                    req,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    std::ptr::null(),
                    (&mut status as *mut u32).cast::<c_void>(),
                    &mut status_len,
                    std::ptr::null_mut(),
                );
            }

            let mut set_cookies = Vec::new();
            let mut index: u32 = 0;
            loop {
                let mut byte_len: u32 = 0;
                let ok = unsafe {
                    WinHttpQueryHeaders(
                        req,
                        WINHTTP_QUERY_SET_COOKIE,
                        std::ptr::null(),
                        std::ptr::null_mut(),
                        &mut byte_len,
                        &mut index,
                    )
                };
                if ok != 0 || byte_len == 0 {
                    break;
                }
                let last_err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
                if last_err != ERROR_INSUFFICIENT_BUFFER {
                    break;
                }
                let mut buf = vec![0u16; (byte_len as usize / 2) + 1];
                let ok2 = unsafe {
                    WinHttpQueryHeaders(
                        req,
                        WINHTTP_QUERY_SET_COOKIE,
                        std::ptr::null(),
                        buf.as_mut_ptr().cast::<c_void>(),
                        &mut byte_len,
                        &mut index,
                    )
                };
                if ok2 == 0 {
                    break;
                }
                let len_u16 = (byte_len as usize / 2).min(buf.len());
                let text = String::from_utf16_lossy(&buf[..len_u16])
                    .trim_end_matches('\0')
                    .to_string();
                if !text.is_empty() {
                    set_cookies.push(text);
                }
            }

            let mut out = Vec::new();
            loop {
                let mut avail: u32 = 0;
                if unsafe { WinHttpQueryDataAvailable(req, &mut avail) } == 0 || avail == 0 {
                    break;
                }
                if out.len().saturating_add(avail as usize) > 32 * 1024 * 1024 {
                    break;
                }
                let mut chunk = vec![0u8; avail as usize];
                let mut read: u32 = 0;
                if unsafe {
                    WinHttpReadData(req, chunk.as_mut_ptr().cast::<c_void>(), avail, &mut read)
                } == 0
                    || read == 0
                {
                    break;
                }
                out.extend_from_slice(&chunk[..read as usize]);
            }

            unsafe { WinHttpCloseHandle(req) };
            Ok(RawResponse {
                status,
                body: out,
                set_cookies,
            })
        }
    }

    impl Drop for Client {
        fn drop(&mut self) {
            unsafe {
                if !self.connect.is_null() {
                    WinHttpCloseHandle(self.connect);
                }
                if !self.session.is_null() {
                    WinHttpCloseHandle(self.session);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod transport {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use super::sanitize_header_value;

    pub struct RawResponse {
        pub status: u32,
        pub body: Vec<u8>,
        pub set_cookies: Vec<String>,
    }

    pub struct Client {
        timeout_secs: u32,
    }

    impl Client {
        pub fn new() -> Result<Self, String> {
            Ok(Self { timeout_secs: 35 })
        }

        pub fn new_with_timeouts(
            _resolve_ms: i32,
            _connect_ms: i32,
            _send_ms: i32,
            receive_ms: i32,
        ) -> Result<Self, String> {
            let secs = ((receive_ms.max(2_000) + 999) / 1000) as u32;
            Ok(Self { timeout_secs: secs })
        }

        pub fn request(
            &self,
            method: &str,
            path: &str,
            cookie_header: &str,
            content_type: Option<&str>,
            body: &[u8],
        ) -> Result<RawResponse, String> {
            let url = format!("https://uzlastirmaci.uyap.gov.tr{path}");
            let mut config = String::new();
            config.push_str("silent\nshow-error\ninclude\n");
            config.push_str(&format!("max-time = {}\n", self.timeout_secs));
            config.push_str("proto = \"=https\"\n");
            config.push_str("tlsv1.2\n");
            config.push_str(&format!("request = \"{}\"\n", sanitize_header_value(method)));
            config.push_str(&format!("url = \"{}\"\n", sanitize_header_value(&url).replace('"', "\\\"")));
            config.push_str("header = \"Accept: application/json, text/plain, */*\"\n");
            config.push_str("header = \"Cache-Control: no-cache\"\n");
            config.push_str("header = \"Pragma: no-cache\"\n");
            config.push_str("header = \"Origin: https://uzlastirmaci.uyap.gov.tr\"\n");
            config.push_str("header = \"Referer: https://uzlastirmaci.uyap.gov.tr/\"\n");
            if let Some(ct) = content_type {
                let clean = sanitize_header_value(ct).replace('"', "\\\"");
                if !clean.is_empty() {
                    config.push_str(&format!("header = \"Content-Type: {clean}\"\n"));
                }
            }
            let clean_cookie = sanitize_header_value(cookie_header).replace('"', "\\\"");
            if !clean_cookie.is_empty() {
                config.push_str(&format!("header = \"Cookie: {clean_cookie}\"\n"));
            }

            let mut temp_body = None;
            if !body.is_empty() {
                let tmp = std::env::temp_dir().join(format!(
                    "uzl-req-{}.bin",
                    uuid::Uuid::new_v4().simple()
                ));
                {
                    let mut opts = std::fs::OpenOptions::new();
                    opts.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        opts.mode(0o600);
                    }
                    let mut f = opts
                        .open(&tmp)
                        .map_err(|e| format!("UYAP isteği hazırlanamadı: {e}"))?;
                    f.write_all(body)
                        .map_err(|e| format!("UYAP isteği hazırlanamadı: {e}"))?;
                }
                let escaped = tmp.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
                config.push_str(&format!("data-binary = \"@{escaped}\"\n"));
                temp_body = Some(tmp);
            }

            let mut child = Command::new("curl")
                .args(["--config", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|_| "UYAP bağlantısı kurulamadı (sistem ağ aracı bulunamadı).".to_string())?;

            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(config.as_bytes());
            }
            crate::session_store::zeroize_string(&mut config);
            let output = child.wait_with_output();
            if let Some(tmp) = temp_body {
                if let Ok(meta) = std::fs::metadata(&tmp) {
                    let len = usize::try_from(meta.len()).unwrap_or(0).min(1024 * 1024);
                    if len > 0 {
                        let _ = std::fs::write(&tmp, vec![0u8; len]);
                    }
                }
                let _ = std::fs::remove_file(tmp);
            }
            let output = output.map_err(|e| format!("UYAP sunucusundan yanıt alınamadı: {e}"))?;
            if !output.status.success() {
                return Err("UYAP sunucusuna bağlanılamadı.".to_string());
            }

            let raw = output.stdout;
            let split_pos = raw
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|p| (p, 4))
                .or_else(|| raw.windows(2).position(|w| w == b"\n\n").map(|p| (p, 2)));
            let (header_bytes, body_bytes) = match split_pos {
                Some((pos, sep)) => (&raw[..pos], raw[pos + sep..].to_vec()),
                None => (&raw[..], Vec::new()),
            };

            let header_text = String::from_utf8_lossy(header_bytes);
            let mut status = 0u32;
            let mut set_cookies = Vec::new();
            for (idx, line) in header_text.lines().enumerate() {
                let line = line.trim_end_matches('\r');
                if idx == 0 {
                    status = line
                        .split_whitespace()
                        .nth(1)
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(0);
                } else if let Some((k, v)) = line.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("set-cookie") {
                        let val = v.trim();
                        if !val.is_empty() {
                            set_cookies.push(val.to_string());
                        }
                    }
                }
            }
            Ok(RawResponse {
                status,
                body: body_bytes,
                set_cookies,
            })
        }
    }
}

fn check_error_code(value: &Value) -> Result<(), UyapHttpError> {
    if let Some(code) = value.get("errorCode").and_then(Value::as_str) {
        if code.starts_with("PRTL_GNL_100026") {
            return Err(UyapHttpError::SessionExpired);
        }
    }
    Ok(())
}

fn jar_header(jar: &Mutex<CookieJar>) -> String {
    jar.lock().unwrap_or_else(|e| e.into_inner()).to_header()
}

fn jar_apply(jar: &Mutex<CookieJar>, set_cookies: &[String]) {
    if set_cookies.is_empty() {
        return;
    }
    let mut g = jar.lock().unwrap_or_else(|e| e.into_inner());
    for sc in set_cookies {
        g.apply_set_cookie(sc);
    }
}

/// Sunucu yanıtını kesin hata sınıflarına ayırır.
/// HTML bakım sayfaları, 5xx sunucu hataları, 429 hız sınırları ve JSON şema değişiklikleri
/// asla `SessionExpired` sayılmaz — böylece aktif oturum gereksiz yere kapatılmaz.
fn classify_json_response(
    status: u32,
    body: &[u8],
    strict_json: bool,
) -> Result<Option<Value>, UyapHttpError> {
    if matches!(status, 301 | 302 | 303 | 307 | 308 | 401 | 403) {
        return Err(UyapHttpError::SessionExpired);
    }
    if status == 429 {
        return Err(UyapHttpError::RateLimited(
            "UYAP geçici olarak çok fazla istek uyarısı verdi. Lütfen biraz sonra tekrar deneyin."
                .to_string(),
        ));
    }
    if status >= 500 || status == 0 {
        return Err(UyapHttpError::ServerUnavailable(
            "UYAP sunucusu geçici olarak yanıt vermiyor. Lütfen biraz sonra tekrar deneyin."
                .to_string(),
        ));
    }
    if !(200..300).contains(&status) {
        return Err(UyapHttpError::ServerUnavailable(format!(
            "UYAP sunucusu beklenmeyen bir yanıt döndürdü (HTTP {status})."
        )));
    }
    if body.is_empty() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return Ok(None);
    }
    if trimmed.starts_with('<') {
        let lower = trimmed.to_ascii_lowercase();
        let is_login_page = lower.contains("giris.turkiye.gov.tr")
            || lower.contains("login.uyap")
            || lower.contains("portal_baslangic")
            || lower.contains("oturumunuz sona")
            || lower.contains("prtl_gnl_100026");
        return if is_login_page {
            Err(UyapHttpError::SessionExpired)
        } else {
            Err(UyapHttpError::ServerUnavailable(
                "UYAP geçici olarak bakım veya hata sayfası döndürdü. Oturumunuz korundu; lütfen biraz sonra tekrar deneyin."
                    .to_string(),
            ))
        };
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(val) => {
            check_error_code(&val)?;
            Ok(Some(val))
        }
        Err(_) => {
            if strict_json {
                Err(UyapHttpError::SchemaChanged(
                    "UYAP yanıt biçimi beklenenden farklı geldi; mevcut kayıtlarınız korundu."
                        .to_string(),
                ))
            } else {
                Ok(None)
            }
        }
    }
}

fn execute_with_retry(
    client: &transport::Client,
    jar: &Mutex<CookieJar>,
    limiter: Option<&ConcurrencyLimiter>,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    body: &[u8],
    strict_json: bool,
) -> Result<Option<Value>, UyapHttpError> {
    let mut attempt = 0usize;
    loop {
        let result = {
            let _permit = limiter.map(ConcurrencyLimiter::acquire);
            let hdr = jar_header(jar);
            match client.request(method, path, &hdr, content_type, body) {
                Ok(resp) => {
                    jar_apply(jar, &resp.set_cookies);
                    classify_json_response(resp.status, &resp.body, strict_json)
                }
                Err(msg) => Err(UyapHttpError::Network(msg)),
            }
        };
        match result {
            Ok(val) => return Ok(val),
            Err(err) if err.is_retryable() && attempt < RETRY_DELAYS_MS.len() => {
                let delay = limiter
                    .map(|l| l.retry_delay(attempt))
                    .unwrap_or_else(|| Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                std::thread::sleep(delay);
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

fn api_get_json(
    client: &transport::Client,
    jar: &Mutex<CookieJar>,
    limiter: Option<&ConcurrencyLimiter>,
    path: &str,
) -> Result<Option<Value>, UyapHttpError> {
    execute_with_retry(client, jar, limiter, "GET", path, None, &[], true)
}

fn api_post_json(
    client: &transport::Client,
    jar: &Mutex<CookieJar>,
    limiter: Option<&ConcurrencyLimiter>,
    path: &str,
    payload: &Value,
) -> Result<Option<Value>, UyapHttpError> {
    let bytes = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
    execute_with_retry(
        client,
        jar,
        limiter,
        "POST",
        path,
        Some("application/json;charset=UTF-8"),
        &bytes,
        false,
    )
}

fn api_post_multipart(
    client: &transport::Client,
    jar: &Mutex<CookieJar>,
    limiter: Option<&ConcurrencyLimiter>,
    path: &str,
    fields: &[(&str, &str)],
) -> Result<Option<Value>, UyapHttpError> {
    let boundary = format!("----Uzlastirma{}", uuid::Uuid::new_v4().simple());
    let mut body = Vec::new();
    for (name, value) in fields {
        let clean_name = sanitize_header_value(name).replace('"', "");
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{clean_name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let ct = format!("multipart/form-data; boundary={boundary}");
    execute_with_retry(client, jar, limiter, "POST", path, Some(&ct), &body, false)
}

fn parse_user(val: &Value) -> Option<UyapUserInfo> {
    if val.get("errorCode").is_some() {
        return None;
    }
    let user: UyapUserInfo = serde_json::from_value(val.clone()).ok()?;
    if user.tc_kimlik_no.trim().is_empty() && user.adi.trim().is_empty() {
        return None;
    }
    Some(user)
}

fn parse_expected_array<T: serde::de::DeserializeOwned>(
    val: Option<Value>,
    endpoint_label: &str,
) -> Result<Vec<T>, UyapHttpError> {
    match val {
        None => Ok(Vec::new()),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                if let Ok(parsed) = serde_json::from_value::<T>(item) {
                    out.push(parsed);
                }
            }
            Ok(out)
        }
        Some(Value::Object(map)) if map.is_empty() => Ok(Vec::new()),
        Some(_) => Err(UyapHttpError::SchemaChanged(format!(
            "UYAP {endpoint_label} veri biçimi değişmiş olabilir; mevcut kayıtlarınız korundu."
        ))),
    }
}

fn resolve_province_names(address: &mut UyapAddressInfo, il_list: &Value) {
    let Some(arr) = il_list.as_array() else {
        return;
    };
    for il in arr {
        let il_code = il
            .get("il")
            .map(|v| v.to_string().trim_matches('"').to_string())
            .unwrap_or_default();
        if il_code == address.adres_il_kodu {
            if let Some(ad) = il.get("ad").and_then(Value::as_str) {
                address.il_adi = ad.to_string();
            }
            if let Some(ilceler) = il.get("ilceler").and_then(Value::as_array) {
                for ilce in ilceler {
                    let ilce_code = ilce
                        .get("ilcekod")
                        .map(|v| v.to_string().trim_matches('"').to_string())
                        .unwrap_or_default();
                    if ilce_code == address.adres_ilce_kodu {
                        if let Some(ad) = ilce
                            .get("ad")
                            .or_else(|| ilce.get("ilcead"))
                            .and_then(Value::as_str)
                        {
                            address.ilce_adi = ad.to_string();
                        }
                        break;
                    }
                }
            }
            break;
        }
    }
}

fn value_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Tarayıcı açılmadan önce yerel HTTP ile hazırlanan doğrudan e-Devlet giriş bilgileri.
#[derive(Debug, Clone)]
pub struct EdevletLoginBootstrap {
    pub edevlet_url: String,
    pub cookie_header: String,
}

/// e-Devlet OAuth2 yetkilendirme adresini üretir.
pub fn build_edevlet_oauth_url(state: &str, login_type: &str) -> String {
    let idx = if login_type == "t" { 1 } else { 2 };
    let safe_state: String = state
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    format!(
        "https://giris.turkiye.gov.tr/OAuth2AuthorizationServer/AuthorizationController\
         ?response_type=code&scope=Kimlik-Dogrula\
         &redirect_uri=https://uzlastirmaci.uyap.gov.tr/login.uyap\
         &client_id=e4f75ee0-d6ba-41d5-aabd-ed5a377a708f\
         &state={safe_state}&loginTypeIndex={idx}"
    )
}

/// Tarayıcı açılmadan önce ~150 ms içinde doğrudan e-Devlet giriş adresini ve
/// ön-oturum çerezlerini hazırlar (UYAP giriş sayfasını atlar).
pub fn prepare_edevlet_login_http() -> Result<EdevletLoginBootstrap, String> {
    let client = transport::Client::new_with_timeouts(4_000, 5_000, 5_000, 7_000)?;
    let jar = Mutex::new(CookieJar::default());

    let r1 = client.request(
        "GET",
        "/portal_baslangic.uyap?param=user&value=u&login_type=t",
        "",
        None,
        &[],
    )?;
    jar_apply(&jar, &r1.set_cookies);

    let hdr = jar_header(&jar);
    let r2 = client.request(
        "GET",
        "/kullanici_bilgileri.uyap?edevleturlparams=y",
        &hdr,
        None,
        &[],
    )?;
    jar_apply(&jar, &r2.set_cookies);

    let text = String::from_utf8_lossy(&r2.body);
    let val: Value = serde_json::from_str(text.trim())
        .map_err(|_| "e-Devlet giriş parametreleri alınamadı.".to_string())?;
    let random = value_str(val.get("random"));
    let login_type = value_str(val.get("login_type"));
    let final_cookie = jar_header(&jar);
    if random.trim().is_empty() || !has_valid_session_cookie(&final_cookie) {
        return Err("e-Devlet ön-oturum bilgisi eksik döndü.".to_string());
    }
    Ok(EdevletLoginBootstrap {
        edevlet_url: build_edevlet_oauth_url(
            &random,
            if login_type.is_empty() { "t" } else { &login_type },
        ),
        cookie_header: final_cookie,
    })
}

/// Uygulama kapatılırken UYAP sunucu tarafındaki oturumu (`POST /kill_session.uyap`)
/// kesin olarak sonlandırır. Çevrimdışı durumda kapanışı engellememek için kısa
/// zaman aşımı (2,5 sn) kullanır.
pub fn logout_session_http(cookie_header: &str) -> bool {
    if !has_valid_session_cookie(cookie_header) {
        return false;
    }
    let Ok(client) = transport::Client::new_with_timeouts(2_000, 2_500, 2_500, 2_500) else {
        return false;
    };
    client
        .request(
            "POST",
            "/kill_session.uyap",
            cookie_header,
            Some("application/json;charset=UTF-8"),
            b"{}",
        )
        .is_ok()
}

/// 1 KB'lık hafif oturum kontrolü / canlı tutma (keepalive) isteği.
/// Geçici ağ/5xx/bakım hataları `Err(...)` döner; yalnızca gerçek oturum bitimi `Ok((None, _))` döner.
pub fn check_session_http(
    cookie_header: &str,
) -> Result<(Option<UyapUserInfo>, String), UyapHttpError> {
    if !has_valid_session_cookie(cookie_header) {
        return Ok((None, String::new()));
    }
    let client = transport::Client::new().map_err(UyapHttpError::Network)?;
    let jar = Mutex::new(CookieJar::from_header(cookie_header));
    match api_get_json(&client, &jar, None, "/kullanici_bilgileri.uyap") {
        Ok(Some(val)) => {
            if let Some(user) = parse_user(&val) {
                Ok((Some(user), jar_header(&jar)))
            } else {
                Ok((None, String::new()))
            }
        }
        Ok(None) | Err(UyapHttpError::SessionExpired) => Ok((None, String::new())),
        Err(err) => Err(err),
    }
}

/// Tek bir tarafın 5 ek uç noktasını eşzamanlılık sınırına (en fazla 4) uyarak çeker.
fn fetch_party_details_parallel(
    client: &transport::Client,
    jar: &Mutex<CookieJar>,
    limiter: &ConcurrencyLimiter,
    dosya_param: &Value,
    rp: &Value,
) -> UyapPartyRaw {
    let kisi_val = rp.get("guncelKisiKurumNo").cloned().unwrap_or(Value::Null);
    let kisi_str = value_str(Some(&kisi_val));
    let mut party = UyapPartyRaw {
        guncel_kisi_kurum_no: kisi_str.clone(),
        adi: value_str(rp.get("adi")),
        rol: value_str(rp.get("rol")),
        tc_no: value_str(rp.get("tcNo")),
        ..Default::default()
    };
    if kisi_str.is_empty() {
        return party;
    }

    let params = json!({"dosyaId": dosya_param, "guncelKisiKurumNo": kisi_val});
    let (detay, btk, addr, guards, prison) = std::thread::scope(|s| {
        let p = &params;
        let t1 = s.spawn(|| api_post_json(client, jar, Some(limiter), "/uzl_taraf_detaylari_getir.ajx", p));
        let t2 =
            s.spawn(|| api_post_json(client, jar, Some(limiter), "/uzl_taraf_cep_telefonu_bilgileri.ajx", p));
        let t3 =
            s.spawn(|| api_post_json(client, jar, Some(limiter), "/uzl_taraf_adresleri_bilgileri.ajx", p));
        let t4 = s.spawn(|| api_post_json(client, jar, Some(limiter), "/uzl_vasiVeli_bilgileri.ajx", p));
        let t5 = s.spawn(|| api_post_json(client, jar, Some(limiter), "/uzl_cezaevi_bilgileri.ajx", p));
        (
            t1.join().ok().and_then(Result::ok).flatten(),
            t2.join().ok().and_then(Result::ok).flatten(),
            t3.join().ok().and_then(Result::ok).flatten(),
            t4.join().ok().and_then(Result::ok).flatten(),
            t5.join().ok().and_then(Result::ok).flatten(),
        )
    });

    if let Some(d) = detay {
        let row = d.as_array().and_then(|a| a.first()).unwrap_or(&d);
        party.cep_telefon = value_str(row.get("cepTelefon"));
        party.telefon = value_str(row.get("telefon"));
        party.eposta_adres = value_str(row.get("epostaAdres"));
    }
    if let Some(b) = btk {
        if let Some(list) = b.get("gsmBtkDonenTelefonList").and_then(Value::as_array) {
            party.btk_phones = list
                .iter()
                .map(|e| value_str(e.get("oparty")))
                .filter(|s| !s.is_empty())
                .collect();
        }
    }
    if let Some(a) = addr {
        party.addresses = serde_json::from_value::<Vec<UyapPartyAddress>>(a).unwrap_or_default();
    }
    if let Some(Value::Array(g)) = guards {
        party.guardians = g
            .iter()
            .map(|row| value_str(row.get("ilgilisiAdiSoyadi")))
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(pr) = prison {
        party.prisons = serde_json::from_value::<Vec<UyapPrisonInfo>>(pr).unwrap_or_default();
    }
    party
}

/// Tarayıcı açmadan doğrudan yerel HTTP + sınırlı (max 4) paralel iş parçacıklarıyla hızlı eşitleme.
pub fn fetch_snapshot_http(
    cookie_header: &str,
    options: UyapSyncOptions,
    progress: UyapProgressCallback<'_>,
) -> Result<(UyapSnapshot, String), UyapHttpError> {
    if !has_valid_session_cookie(cookie_header) {
        return Err(UyapHttpError::SessionExpired);
    }

    let client = transport::Client::new().map_err(UyapHttpError::Network)?;
    let jar = Mutex::new(CookieJar::from_header(cookie_header));
    let limiter = ConcurrencyLimiter::new(MAX_CONCURRENT_REQUESTS);
    let mut warnings = Vec::new();

    progress("session", 0, 1, "UYAP oturumu doğrulanıyor…");
    let raw_user = api_get_json(&client, &jar, Some(&limiter), "/kullanici_bilgileri.uyap")?
        .ok_or(UyapHttpError::SessionExpired)?;
    let user = parse_user(&raw_user).ok_or(UyapHttpError::SessionExpired)?;

    // 1) Profil, IBAN, Gelen İşler ve Aktif Görevlendirmeleri en fazla 4 eşzamanlı istekle çek.
    progress("profile", 0, 1, "Profil ve aktif dosyalar alınıyor…");
    let (addr_res, iban_res, incoming_res, active_res) = std::thread::scope(|s| {
        let t_addr = s.spawn(|| {
            let addr = api_post_json(
                &client,
                &jar,
                Some(&limiter),
                "/uzl_adres_bilgileri.ajx",
                &json!({"adresTuru": "ADRTR00019"}),
            )?;
            let Some(val) = addr else {
                return Ok(None);
            };
            let Ok(mut parsed) = serde_json::from_value::<UyapAddressInfo>(val) else {
                return Ok(None);
            };
            if !parsed.adres_il_kodu.is_empty() || !parsed.adres_ilce_kodu.is_empty() {
                if let Ok(Some(iller)) = api_post_json(
                    &client,
                    &jar,
                    Some(&limiter),
                    "/il_ilce_getir.ajx",
                    &json!({"uzlastirmaciId": 2}),
                ) {
                    resolve_province_names(&mut parsed, &iller);
                }
            }
            Ok(Some(parsed))
        });
        let t_iban = s.spawn(|| {
            api_post_json(
                &client,
                &jar,
                Some(&limiter),
                "/uzlastirmaci_tanimli_iban_listesi.ajx",
                &json!({}),
            )
        });
        let t_inc = s.spawn(|| {
            api_post_json(
                &client,
                &jar,
                Some(&limiter),
                "/uzl_gelen_isleri_sorgula.ajx",
                &json!({"data": 36}),
            )
        });
        let t_act = s.spawn(|| {
            api_post_json(
                &client,
                &jar,
                Some(&limiter),
                "/getUzlTumDosyalar.ajx",
                &json!({"data": 36}),
            )
        });
        (
            t_addr.join().unwrap_or(Ok(None)),
            t_iban.join().unwrap_or(Ok(None)),
            t_inc.join().unwrap_or(Ok(None)),
            t_act.join().unwrap_or(Ok(None)),
        )
    });

    let address = match addr_res {
        Ok(a) => a,
        Err(UyapHttpError::SessionExpired) => return Err(UyapHttpError::SessionExpired),
        Err(_) => {
            warnings.push("Adres bilgileri alınamadı.".to_string());
            None
        }
    };
    let ibans: Vec<UyapIbanInfo> = match iban_res {
        Ok(v) => match parse_expected_array(v, "IBAN listesi") {
            Ok(list) => list,
            Err(UyapHttpError::SchemaChanged(msg)) => {
                warnings.push(msg);
                Vec::new()
            }
            Err(_) => Vec::new(),
        },
        Err(UyapHttpError::SessionExpired) => return Err(UyapHttpError::SessionExpired),
        Err(_) => {
            warnings.push("IBAN bilgileri alınamadı.".to_string());
            Vec::new()
        }
    };
    let incoming_count = match incoming_res {
        Ok(Some(Value::Array(arr))) => arr.len(),
        Err(UyapHttpError::SessionExpired) => return Err(UyapHttpError::SessionExpired),
        _ => 0,
    };
    let active_list: Vec<UyapCaseSummary> = match active_res {
        Ok(v) => match parse_expected_array(v, "aktif dosya listesi") {
            Ok(list) => list,
            Err(UyapHttpError::SchemaChanged(msg)) => {
                warnings.push(msg);
                Vec::new()
            }
            Err(err) => return Err(err),
        },
        Err(UyapHttpError::SessionExpired) => return Err(UyapHttpError::SessionExpired),
        Err(err) => {
            warnings.push(format!("Aktif dosyalar alınamadı: {err}"));
            Vec::new()
        }
    };

    let only_id_str = options.only_dosya_id.map(|id| id.to_string());
    let targets: Vec<UyapCaseSummary> = match &only_id_str {
        Some(target) => active_list
            .into_iter()
            .filter(|c| c.dosya_id.trim() == target)
            .collect(),
        None => active_list,
    };

    // 2) Aktif dosyaların taraf + talep detayları
    let mut active_details = Vec::with_capacity(targets.len());
    for (idx, item) in targets.iter().enumerate() {
        progress(
            "active_cases",
            idx + 1,
            targets.len().max(1),
            &format!(
                "Aktif dosya tarafları alınıyor ({}/{}): {}",
                idx + 1,
                targets.len(),
                item.dosya_no
            ),
        );

        let mut parties_out = Vec::new();
        let mut requests_out = Vec::new();
        let can_inspect = matches!(item.uzlastirmaci_dosya_durum_kod, Some(1..=4));

        if can_inspect && !item.dosya_id.trim().is_empty() {
            let dosya_param: Value = item
                .dosya_id
                .trim()
                .parse::<i64>()
                .map(Value::from)
                .unwrap_or_else(|_| Value::String(item.dosya_id.clone()));

            let (raw_parties_res, req_res) = std::thread::scope(|s| {
                let c_ref = &client;
                let j_ref = &jar;
                let lim = Some(&limiter);
                let dp = &dosya_param;
                let t1 = s.spawn(move || {
                    api_post_json(
                        c_ref,
                        j_ref,
                        lim,
                        "/uzl_dosya_taraflari_getir_brd.ajx",
                        &json!({"dosyaId": dp}),
                    )
                });
                let t2 = s.spawn(move || {
                    api_post_json(
                        c_ref,
                        j_ref,
                        lim,
                        "/uzl_dosya_talep_sonuc_brd.ajx",
                        &json!({"dosyaId": dp}),
                    )
                });
                (t1.join().unwrap_or(Ok(None)), t2.join().unwrap_or(Ok(None)))
            });

            if let Err(UyapHttpError::SessionExpired) = raw_parties_res {
                return Err(UyapHttpError::SessionExpired);
            }
            if let Ok(Some(Value::Array(raw_parties))) = raw_parties_res {
                for rp in &raw_parties {
                    parties_out.push(fetch_party_details_parallel(
                        &client,
                        &jar,
                        &limiter,
                        &dosya_param,
                        rp,
                    ));
                }
            }
            if let Err(UyapHttpError::SessionExpired) = req_res {
                return Err(UyapHttpError::SessionExpired);
            }
            if let Ok(Some(req_val)) = req_res {
                requests_out =
                    serde_json::from_value::<Vec<UyapRequestRaw>>(req_val).unwrap_or_default();
            }
        }

        active_details.push(UyapCaseDetail {
            summary: item.clone(),
            parties: parties_out,
            requests: requests_out,
        });
    }

    // 3) Geçmiş dosyalar + Reddiyatlar (en fazla 4 eşzamanlı istek sınırı içinde paralel tarama)
    let mut historical_cases: Vec<UyapCaseSummary> = Vec::new();
    let mut disbursements: Vec<UyapDisbursementRaw> = Vec::new();

    if options.include_history && only_id_str.is_none() {
        let today = Local::now().date_naive();
        let current_year = today.year();
        let max_years = options.history_years.clamp(1, 25) as i32;
        let years: Vec<i32> = (0..max_years).map(|o| current_year - o).collect();

        let mut empty_cases_streak = 0usize;
        let mut empty_reddiyat_streak = 0usize;
        let mut fetch_cases = true;
        let mut fetch_reddiyat = true;

        for chunk in years.chunks(2) {
            if !fetch_cases && !fetch_reddiyat {
                break;
            }
            let first_y = chunk[0];
            let last_y = *chunk.last().unwrap_or(&first_y);
            let label = if first_y == last_y {
                format!("Geçmiş dosyalar ve reddiyatlar taranıyor ({first_y})…")
            } else {
                format!("Geçmiş dosyalar ve reddiyatlar taranıyor ({first_y}–{last_y})…")
            };
            progress("history", 0, 1, &label);

            let c_ref = &client;
            let j_ref = &jar;
            let lim_ref = &limiter;
            let chunk_results: Vec<(
                i32,
                Option<Result<Vec<UyapCaseSummary>, UyapHttpError>>,
                Option<Result<Vec<UyapDisbursementRaw>, UyapHttpError>>,
            )> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .copied()
                    .map(|year| {
                        let do_cases = fetch_cases;
                        let do_red = fetch_reddiyat;
                        let start_str = format!("01.01.{year}");
                        let end_str = if year == current_year {
                            format!("{:02}.{:02}.{:04}", today.day(), today.month(), today.year())
                        } else {
                            format!("31.12.{year}")
                        };
                        s.spawn(move || {
                            let c_res = if do_cases {
                                Some(
                                    api_post_multipart(
                                        c_ref,
                                        j_ref,
                                        Some(lim_ref),
                                        "/uzl_rapor_getir.ajx",
                                        &[
                                            ("baslangicTarihi", &start_str),
                                            ("bitisTarihi", &end_str),
                                        ],
                                    )
                                    .and_then(|opt| {
                                        parse_expected_array::<UyapCaseSummary>(
                                            opt,
                                            "geçmiş görevlendirme listesi",
                                        )
                                    }),
                                )
                            } else {
                                None
                            };
                            let r_res = if do_red {
                                Some(
                                    api_post_multipart(
                                        c_ref,
                                        j_ref,
                                        Some(lim_ref),
                                        "/getUzlDosyaReddiyatlariGetir.ajx",
                                        &[
                                            ("baslangicTarihi", &start_str),
                                            ("bitisTarihi", &end_str),
                                        ],
                                    )
                                    .and_then(|opt| {
                                        let mut rows = parse_expected_array::<UyapDisbursementRaw>(
                                            opt,
                                            "reddiyat listesi",
                                        )?;
                                        for r in &mut rows {
                                            if r.period_year.is_none() {
                                                r.period_year = Some(year);
                                            }
                                        }
                                        Ok(rows)
                                    }),
                                )
                            } else {
                                None
                            };
                            (year, c_res, r_res)
                        })
                    })
                    .collect();

                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or((0, None, None)))
                    .collect()
            });

            for (year, c_res, r_res) in chunk_results {
                if let Some(res) = c_res {
                    match res {
                        Ok(rows) if !rows.is_empty() => {
                            empty_cases_streak = 0;
                            historical_cases.extend(rows);
                        }
                        Ok(_) => {
                            empty_cases_streak += 1;
                            if current_year - year >= 2 && empty_cases_streak >= 3 {
                                fetch_cases = false;
                            }
                        }
                        Err(UyapHttpError::SessionExpired) => {
                            return Err(UyapHttpError::SessionExpired);
                        }
                        Err(UyapHttpError::SchemaChanged(msg)) => {
                            if !warnings.contains(&msg) {
                                warnings.push(msg);
                            }
                        }
                        Err(_) => {
                            warnings.push(format!("{year} yılı geçmiş görevlendirmeleri alınamadı."))
                        }
                    }
                }
                if let Some(res) = r_res {
                    match res {
                        Ok(rows) if !rows.is_empty() => {
                            empty_reddiyat_streak = 0;
                            disbursements.extend(rows);
                        }
                        Ok(_) => {
                            empty_reddiyat_streak += 1;
                            if current_year - year >= 2 && empty_reddiyat_streak >= 3 {
                                fetch_reddiyat = false;
                            }
                        }
                        Err(UyapHttpError::SessionExpired) => {
                            return Err(UyapHttpError::SessionExpired);
                        }
                        Err(UyapHttpError::SchemaChanged(msg)) => {
                            if !warnings.contains(&msg) {
                                warnings.push(msg);
                            }
                        }
                        Err(_) => warnings.push(format!("{year} yılı reddiyatları alınamadı.")),
                    }
                }
            }
        }
    }

    let snapshot = UyapSnapshot {
        profile: UyapProfilePayload {
            user,
            address,
            ibans,
        },
        active_cases: active_details,
        historical_cases,
        disbursements,
        incoming_count,
        include_history: options.include_history,
        warnings,
        fetched_at: Utc::now().to_rfc3339(),
    };

    Ok((snapshot, jar_header(&jar)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_store::zeroize_string;

    #[test]
    fn cookie_jar_preserves_jsessionid_and_sanitizes_crlf() {
        assert!(!has_valid_session_cookie("TS019dc1b0=abc123"));
        assert!(!has_valid_session_cookie("JSESSIONID="));
        assert!(has_valid_session_cookie(
            "TS019dc1b0=abc123; JSESSIONID=REAL_SID_123"
        ));

        let mut jar = CookieJar::from_header("JSESSIONID=REAL_SID\r\nEvil: 1; TS019dc1b0=old");
        let hdr = jar.to_header();
        assert!(!hdr.contains('\r'));
        assert!(!hdr.contains('\n'));

        jar.apply_set_cookie("TS019dc1b0=new_val; Path=/; Domain=.uzlastirmaci.uyap.gov.tr");
        jar.apply_set_cookie("JSESSIONID=; Max-Age=0; Path=/other");
        let hdr2 = jar.to_header();
        assert!(hdr2.contains("TS019dc1b0=new_val"));
    }

    #[test]
    fn classifies_maintenance_html_5xx_429_and_schema_without_expiring_session() {
        // Bakım HTML sayfası -> ServerUnavailable (SessionExpired DEĞİL!)
        let html = b"<html><body>Sistem bakimdadir, lutfen bekleyiniz</body></html>";
        assert!(matches!(
            classify_json_response(200, html, true),
            Err(UyapHttpError::ServerUnavailable(_))
        ));

        // Login yönlendirmeli HTML -> SessionExpired
        let login_html = b"<html><script>location='https://giris.turkiye.gov.tr/'</script></html>";
        assert_eq!(
            classify_json_response(200, login_html, true),
            Err(UyapHttpError::SessionExpired)
        );

        // 503 -> ServerUnavailable
        assert!(matches!(
            classify_json_response(503, b"Service Unavailable", true),
            Err(UyapHttpError::ServerUnavailable(_))
        ));

        // 429 -> RateLimited
        assert!(matches!(
            classify_json_response(429, b"Too Many Requests", true),
            Err(UyapHttpError::RateLimited(_))
        ));

        // 401 -> SessionExpired
        assert_eq!(
            classify_json_response(401, b"", true),
            Err(UyapHttpError::SessionExpired)
        );

        // Geçersiz JSON (200 OK) -> SchemaChanged (SessionExpired DEĞİL!)
        assert!(matches!(
            classify_json_response(200, b"unexpected plain text", true),
            Err(UyapHttpError::SchemaChanged(_))
        ));

        // Dizi beklenirken beklenmeyen JSON objesi -> SchemaChanged
        let unexpected = Some(json!({"unexpectedField": 123}));
        assert!(matches!(
            parse_expected_array::<UyapCaseSummary>(unexpected, "aktif dosya"),
            Err(UyapHttpError::SchemaChanged(_))
        ));
    }

    #[test]
    fn builds_edevlet_oauth_url_and_zeroizes_cookie_buffer() {
        let url = build_edevlet_oauth_url("98765", "t");
        assert!(url.starts_with(
            "https://giris.turkiye.gov.tr/OAuth2AuthorizationServer/AuthorizationController?"
        ));
        assert!(url.contains("&state=98765&loginTypeIndex=1"));
        assert!(build_edevlet_oauth_url("1234", "m").ends_with("&state=1234&loginTypeIndex=2"));

        let mut secret = String::from("JSESSIONID=SECRET_TEST_TOKEN");
        zeroize_string(&mut secret);
        assert!(secret.is_empty());
    }

    #[test]
    fn human_pacer_produces_variable_delays_and_natural_micro_pauses() {
        let mut pacer = HumanPacer::from_seed(0xCAFE_BABE_1234_5678);
        let samples: Vec<u64> = (0..40)
            .map(|_| pacer.next_interval().as_millis() as u64)
            .collect();

        // Sabit robotik aralık olmamalı: en az 15 farklı milisaniye değeri üretilmeli.
        let unique: std::collections::BTreeSet<u64> = samples.iter().copied().collect();
        assert!(
            unique.len() >= 15,
            "Bekleme süreleri değişken olmalı, benzersiz adet={}",
            unique.len()
        );

        let normal_count = samples
            .iter()
            .filter(|&&ms| (PACER_MIN_MS..=PACER_MAX_MS).contains(&ms))
            .count();
        let pause_count = samples
            .iter()
            .filter(|&&ms| (PACER_PAUSE_MIN_MS..=PACER_PAUSE_MAX_MS).contains(&ms))
            .count();

        assert_eq!(normal_count + pause_count, samples.len());
        assert!(normal_count >= 30, "Çoğu istek normal aralıkta olmalı: {normal_count}");
        assert!(
            (3..=8).contains(&pause_count),
            "40 istekte 3-8 arası doğal kısa mola beklenir, gelen={pause_count}"
        );

        let retry_ms = pacer.jittered_retry_ms(800).as_millis() as u64;
        assert!((640..=960).contains(&retry_ms), "retry_ms={retry_ms}");
    }
}

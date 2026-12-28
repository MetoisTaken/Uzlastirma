//! İşletim sistemiyle ilgili küçük işler: hata kutusu, çökme kaydı, tek kopya çalışma ve
//! dosya/klasör açma. Mevcut düzene uygun olarak ek paket kullanılmaz.

use std::io::Write;
use std::path::{Path, PathBuf};

const APP_TITLE: &str = "Uzlaştırma Programı";
const CRASH_LOG_NAME: &str = "hata-gunlugu.txt";
const CRASH_LOG_LIMIT: u64 = 256 * 1024;

/// Çökmeyi sessiz bırakmaz: kişisel veriden arındırılmış nedeni `Veriler\hata-gunlugu.txt`
/// dosyasına yazar ve kullanıcıya kayıtlarının durumunu söyler.
pub fn install_crash_report(base_dir: &Path) {
    let data_dir = data_folder(base_dir);
    let log = if data_dir.is_dir() {
        data_dir.join(CRASH_LOG_NAME)
    } else {
        base_dir.join(CRASH_LOG_NAME)
    };
    std::panic::set_hook(Box::new(move |info| {
        let safe_detail = uzlastirma_app_core::sanitize_log_detail(&info.to_string());
        let written = write_crash_log(&log, &safe_detail).is_ok();
        let mut text = String::from(
            "Program beklenmeyen bir hata nedeniyle kapanacak.\n\n\
             Kaydettiğiniz bilgiler ve belgeler duruyor. Son kayıttan sonra yazdıklarınız kaybolmuş olabilir.",
        );
        if written {
            text.push_str(&format!("\n\nHatanın ayrıntısı şu dosyada:\n{}", log.display()));
        }
        show_error(&text);
    }));
}

fn write_crash_log(log: &Path, detail: &str) -> std::io::Result<()> {
    let too_big = std::fs::metadata(log).map(|m| m.len() > CRASH_LOG_LIMIT).unwrap_or(false);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!too_big)
        .truncate(too_big)
        .open(log)?;
    writeln!(
        file,
        "{} · sürüm {} · {detail}\r",
        chrono::Local::now().format("%d.%m.%Y %H:%M:%S"),
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    type Handle = *mut c_void;

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const MB_OK: u32 = 0;
    const MB_RETRYCANCEL: u32 = 5;
    const MB_ICONERROR: u32 = 0x10;
    const MB_TASKMODAL: u32 = 0x2000;
    const MB_SETFOREGROUND: u32 = 0x1_0000;
    const IDRETRY: i32 = 4;
    const SW_SHOWNORMAL: i32 = 1;
    const SW_RESTORE: i32 = 9;
    const ASFW_ANY: u32 = u32::MAX;
    const INFINITE: u32 = u32::MAX;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attributes: *const c_void, initial_owner: i32, name: *const u16) -> Handle;
        fn CreateEventW(attributes: *const c_void, manual_reset: i32, initial_state: i32, name: *const u16) -> Handle;
        fn SetEvent(event: Handle) -> i32;
        fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetCurrentProcessId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(window: Handle, text: *const u16, caption: *const u16, style: u32) -> i32;
        fn AllowSetForegroundWindow(process_id: u32) -> i32;
        fn SetForegroundWindow(window: Handle) -> i32;
        fn FindWindowExW(parent: Handle, after: Handle, class: *const u16, title: *const u16) -> Handle;
        fn GetWindowThreadProcessId(window: Handle, process_id: *mut u32) -> u32;
        fn IsIconic(window: Handle) -> i32;
        fn ShowWindow(window: Handle, command: i32) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            window: Handle,
            verb: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *const c_void, flags: u32) -> i32;
        fn CoUninitialize();
    }

    fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain(Some(0)).collect()
    }

    fn message_box(text: &str, style: u32) -> i32 {
        let (text, title) = (wide(text), wide(APP_TITLE));
        // SAFETY: iki metin de sıfırla biter ve çağrı süresince yaşar.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                style | MB_ICONERROR | MB_TASKMODAL | MB_SETFOREGROUND,
            )
        }
    }

    pub fn show_error(text: &str) {
        message_box(text, MB_OK);
    }

    pub fn ask_retry(text: &str) -> bool {
        message_box(text, MB_RETRYCANCEL) == IDRETRY
    }

    /// Dosya, klasör veya web adresini Windows'taki varsayılan programla açar. Yol komut
    /// satırından geçmediği için boşluklar ve `&`, `%`, `^` işaretleri yolun parçası kalır.
    pub fn open(target: impl AsRef<OsStr>) -> Result<(), String> {
        let (verb, target) = (wide("open"), wide(target));
        // SAFETY: metinler sıfırla biter ve çağrı süresince yaşar.
        let code = unsafe {
            let initialized = CoInitializeEx(std::ptr::null(), 0x2 | 0x4) >= 0;
            let result = ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
            if initialized {
                CoUninitialize();
            }
            result
        };
        match code {
            33.. => Ok(()),
            31 => Err("Bu dosya türünü açacak bir program bulunamadı.".to_string()),
            2 | 3 => Err("Dosya veya klasör bulunamadı.".to_string()),
            5 => Err("Dosyayı açma izni yok.".to_string()),
            code => Err(format!("Windows hata kodu {code}.")),
        }
    }

    /// Aynı veri klasörünü aynı anda tek pencere kullanır; iki pencere birbirinin
    /// kaydettiğinin üzerine yazabilirdi.
    pub struct SingleInstance {
        mutex: Handle,
        event: Handle,
    }

    impl SingleInstance {
        /// Bu klasör için program zaten açıksa onun penceresini öne getirir ve `None` döner.
        pub fn acquire(base_dir: &Path) -> Option<Self> {
            let key = instance_key(base_dir);
            let mutex_name = wide(format!("Local\\Uzlastirma-{key}"));
            let event_name = wide(format!("Local\\Uzlastirma-goster-{key}"));
            // SAFETY: adlar sıfırla biter; tutamaçlar bu yapının ömrü boyunca açık kalır.
            unsafe {
                let mutex = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
                let already_running =
                    std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32);
                let event = CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr());
                if !mutex.is_null() && already_running {
                    AllowSetForegroundWindow(ASFW_ANY);
                    SetEvent(event);
                    CloseHandle(event);
                    CloseHandle(mutex);
                    return None;
                }
                Some(Self { mutex, event })
            }
        }

        /// İkinci kez açılmak istendiğinde `action` çalışır.
        pub fn on_second_start(&self, action: impl Fn() + Send + 'static) {
            if self.event.is_null() {
                return;
            }
            let event = self.event as usize;
            std::thread::spawn(move || {
                // SAFETY: olay tutamacı süreç sonuna kadar kapatılmaz.
                while unsafe { WaitForSingleObject(event as Handle, INFINITE) } == 0 {
                    action();
                }
            });
        }

        /// Pencere kapanır kapanmaz çağrılır; program hemen yeniden açılabilsin.
        pub fn release(self) {
            if !self.mutex.is_null() {
                // SAFETY: tutamaç `acquire` içinde alındı ve yalnız burada kapatılır.
                unsafe { CloseHandle(self.mutex) };
            }
        }
    }

    fn instance_key(base_dir: &Path) -> String {
        use std::hash::{Hash, Hasher};
        let path = std::fs::canonicalize(base_dir).unwrap_or_else(|_| base_dir.to_path_buf());
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        path.to_string_lossy().to_lowercase().hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    /// Bu sürecin ana penceresini öne getirir; simge durumundaysa geri açar.
    pub fn bring_to_front() {
        let title = wide(APP_TITLE);
        // SAFETY: yalnız bu sürece ait, sistemin döndürdüğü pencere tutamaçları kullanılır.
        unsafe {
            let own = GetCurrentProcessId();
            let mut window = std::ptr::null_mut();
            loop {
                window = FindWindowExW(std::ptr::null_mut(), window, std::ptr::null(), title.as_ptr());
                if window.is_null() {
                    return;
                }
                let mut process = 0;
                GetWindowThreadProcessId(window, &mut process);
                if process == own {
                    if IsIconic(window) != 0 {
                        ShowWindow(window, SW_RESTORE);
                    }
                    SetForegroundWindow(window);
                    return;
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::os::unix::io::AsRawFd;

    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;

    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }

    pub fn show_error(text: &str) {
        eprintln!("{APP_TITLE}: {text}");
    }

    pub fn ask_retry(text: &str) -> bool {
        show_error(text);
        false
    }

    pub fn open(target: impl AsRef<OsStr>) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        let launcher = "open";
        #[cfg(not(target_os = "macos"))]
        let launcher = "xdg-open";

        std::process::Command::new(launcher)
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// Aynı veri klasöründe birden fazla kopyanın SQLite veritabanına aynı anda
    /// yazmasını önleyen POSIX `flock` kilit dosyası (çökme hâlinde çekirdek kilidi otomatik bırakır).
    pub struct SingleInstance {
        _lock_file: File,
    }

    impl SingleInstance {
        pub fn acquire(base_dir: &Path) -> Option<Self> {
            let _ = std::fs::create_dir_all(base_dir);
            let lock_path = base_dir.join(".uzlastirma.lock");
            let file = OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .open(lock_path)
                .ok()?;
            // SAFETY: geçerli dosya tanımlayıcısı üzerinde standart non-blocking `flock`.
            let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
            if rc == 0 {
                Some(Self { _lock_file: file })
            } else {
                None
            }
        }
        pub fn on_second_start(&self, _action: impl Fn() + Send + 'static) {}
        pub fn release(self) {
            drop(self._lock_file);
        }
    }

    pub fn bring_to_front() {}
}

pub use imp::*;

/// Kullanıcıya gösterilecek veri klasörü yolu.
pub fn data_folder(base_dir: &Path) -> PathBuf {
    base_dir.join("Veriler")
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn ozel_karakterli_olmayan_yol_anlasilir_hata_verir_ve_komut_calistirmaz() {
        let root = std::env::temp_dir().join(format!("uzl-v6-{}", uuid::Uuid::new_v4().simple()));
        let marker = root.join("calisti.txt");
        let tricky = format!(
            "{}\\İş dosyası & echo x > {} ^ %TEMP%\\belge.pdf",
            root.display(),
            marker.display()
        );
        let err = open(&tricky).expect_err("olmayan yol hata vermeli");
        assert!(!err.is_empty());
        assert!(!marker.exists(), "kabuk komutu çalıştırılmamalı");
    }
}

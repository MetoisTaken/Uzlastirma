//! Bellek içi hassas oturum metni güvenliği ve tarayıcı oturum artığı temizliği.
//!
//! UYAP oturum çerezi hiçbir zaman diske yazılmaz; yalnızca uygulama açıkken
//! RAM'de (`SecretString`) tutulur ve düşerken (`Drop`) sıfır baytla silinir.

use std::fmt;
use std::fs;
use std::path::Path;

/// Hassas oturum çerezi metnini bellekten sıfırlayarak temizler.
pub fn zeroize_string(secret: &mut String) {
    // SAFETY: `as_mut_vec` yalnızca sıfır baytları yazar (geçerli UTF-8) ve hemen `clear()` edilir.
    unsafe {
        let bytes = secret.as_mut_vec();
        for b in bytes.iter_mut() {
            std::ptr::write_volatile(b, 0);
        }
        bytes.clear();
    }
}

/// Bellekten düşerken (`Drop`) içeriğini `write_volatile` ile sıfırlayan hassas metin sarmalayıcısı.
/// Klonlanan tüm oturum çerezleri iş parçacıkları arasında taşındıktan sonra otomatik sıfırlanır.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        zeroize_string(&mut self.0);
    }
}

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for SecretString {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl AsRef<str> for SecretString {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            write!(f, "SecretString(empty)")
        } else {
            write!(f, "SecretString([REDACTED])")
        }
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        zeroize_string(&mut self.0);
    }
}

fn secure_wipe_file(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        let len = usize::try_from(meta.len()).unwrap_or(0).min(1024 * 1024);
        if len > 0 {
            let zeros = vec![0u8; len];
            let _ = fs::write(path, zeros);
        }
    }
    let _ = fs::remove_file(path);
}

/// WebView2 veya izole Chromium profil klasöründe kalabilecek hassas çerez,
/// oturum deposu, geçmiş ve yerel hata ayıklama port dosyalarını temizler.
pub fn wipe_browser_session_artifacts(root: &Path) {
    if !root.exists() {
        return;
    }
    const SENSITIVE_FILES: &[&str] = &[
        "Cookies",
        "Cookies-journal",
        "DevToolsActivePort",
        "Login Data",
        "Login Data-journal",
        "Login Data For Account",
        "Login Data For Account-journal",
        "Web Data",
        "Web Data-journal",
        "History",
        "History-journal",
        "TransportSecurity",
        "Network Persistent State",
        "Current Session",
        "Current Tabs",
        "Last Session",
        "Last Tabs",
    ];
    const SENSITIVE_DIRS: &[&str] = &[
        "Session Storage",
        "Local Storage",
        "Sessions",
        "IndexedDB",
        "Service Worker",
    ];

    fn walk(dir: &Path, depth: usize) {
        if depth > 6 {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if path.is_dir() {
                if SENSITIVE_DIRS
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(name_str))
                {
                    let _ = fs::remove_dir_all(&path);
                } else {
                    walk(&path, depth + 1);
                }
            } else if SENSITIVE_FILES
                .iter()
                .any(|f| f.eq_ignore_ascii_case(name_str))
            {
                secure_wipe_file(&path);
            }
        }
    }

    walk(root, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_session_artifacts_are_wiped_recursively() {
        let dir = std::env::temp_dir().join(format!(
            "uyap-wipe-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let net_dir = dir.join("Default").join("Network");
        let sess_dir = dir.join("Default").join("Session Storage");
        fs::create_dir_all(&net_dir).unwrap();
        fs::create_dir_all(&sess_dir).unwrap();
        let cookies = net_dir.join("Cookies");
        fs::write(&cookies, b"fake-cookie-db").unwrap();
        fs::write(sess_dir.join("000003.log"), b"session-data").unwrap();
        fs::write(dir.join("DevToolsActivePort"), b"9222\n").unwrap();

        wipe_browser_session_artifacts(&dir);
        assert!(!cookies.exists());
        assert!(!sess_dir.exists());
        assert!(!dir.join("DevToolsActivePort").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}

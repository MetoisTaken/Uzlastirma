//! GitHub Releases tabanlı, sıfır ek bağımlılıklı güvenli güncelleme motoru.
//!
//! - Yalnızca resmî GitHub deposunun (`MetoisTaken/uzlastirma`) HTTPS yayınlarını okur.
//! - İndirilen paketin SHA-256 özetini `SHA256SUMS.txt` ile zorunlu olarak doğrular.
//! - Paket içinden yalnız `Uzlastirma.exe` dosyasını alır; `Veriler\`, `Dosyalar\` ve
//!   `Templates\` klasörlerine asla dokunmaz.
//! - Windows üzerinde çalışan ikiliyi harici betik veya konsol penceresi açmadan atomik yeniden
//!   adlandırma ve geri alma (rollback) korumasıyla günceller.

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use serde::Deserialize;
use uzlastirma_persistence::backup::sha256_file;

pub const GITHUB_REPO: &str = "MetoisTaken/uzlastirma";
pub const GITHUB_REPO_URL: &str = "https://github.com/MetoisTaken/uzlastirma";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/MetoisTaken/uzlastirma/releases";
pub const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/MetoisTaken/uzlastirma/releases/latest";
pub const PORTABLE_ZIP_ASSET_NAME: &str = "Uzlastirma-Portable-win-x64.zip";
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

/// 1.1.0 paketinde ayrı duran metinler ve ilk sözcükleri. İçerikleri artık programın içindedir.
const RETIRED_PACKAGE_TEXTS: [(&str, &str); 3] = [
    ("KULLANIM.txt", "UZLAŞTIRMA PROGRAMI"),
    ("LICENSE.TXT", "GNU AFFERO GENERAL PUBLIC LICENSE"),
    ("LISANSLAR.txt", "Slint "),
];
const MAX_API_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: u64 = 64 * 1024;
const MAX_PACKAGE_BYTES: u64 = 120 * 1024 * 1024;
const MAX_REDIRECTS: usize = 6;
const MIN_REAL_EXE_BYTES: u64 = 512 * 1024;
const EXE_FILE: &str = "Uzlastirma.exe";
const BACKUP_EXE_SUFFIX: &str = ".onceki";
const STAGE_DIR_PREFIX: &str = ".uzl-update-stage-";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub tag_name: String,
    pub title: String,
    pub notes: String,
    pub published_at: String,
    pub html_url: String,
    pub download_url: String,
    pub download_size: u64,
    pub checksums_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate { current: String, latest: String },
    UpdateAvailable(UpdateInfo),
    NoReleaseYet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

impl DownloadProgress {
    pub fn percent(self) -> u8 {
        if self.total_bytes == 0 {
            return 0;
        }
        ((self.downloaded_bytes.saturating_mul(100)) / self.total_bytes).min(100) as u8
    }
}

/// İndirilmiş, doğrulanmış ve açılmış güncelleme. Program klasöründe bekler; yerine konması
/// yalnız yeniden adlandırma olduğu için milisaniyeler sürer.
#[derive(Debug, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: String,
    dir: PathBuf,
}

impl StagedUpdate {
    pub fn discard(self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// SemVer parsing and ordering
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreIdent {
    Num(u64),
    Alpha(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Num(_), Self::Alpha(_)) => Ordering::Less,
            (Self::Alpha(_), Self::Num(_)) => Ordering::Greater,
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let without_build = without_v.split('+').next().unwrap_or("");
        let (core, pre_part) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts.next()?.parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        let mut pre = Vec::new();
        if let Some(p) = pre_part {
            if p.is_empty() {
                return None;
            }
            for seg in p.split('.') {
                if seg.is_empty() {
                    return None;
                }
                if seg.bytes().all(|b| b.is_ascii_digit()) {
                    pre.push(PreIdent::Num(seg.parse::<u64>().ok()?));
                } else {
                    pre.push(PreIdent::Alpha(seg.to_string()));
                }
            }
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn display_clean(&self) -> String {
        if self.pre.is_empty() {
            format!("{}.{}.{}", self.major, self.minor, self.patch)
        } else {
            let pre_str = self
                .pre
                .iter()
                .map(|p| match p {
                    PreIdent::Num(n) => n.to_string(),
                    PreIdent::Alpha(s) => s.clone(),
                })
                .collect::<Vec<_>>()
                .join(".");
            format!("{}.{}.{}-{pre_str}", self.major, self.minor, self.patch)
        }
    }
}

// ---------------------------------------------------------------------------
// Strict HTTPS URL parsing & GitHub host allowlist
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedHttpsUrl {
    host: String,
    port: u16,
    path_and_query: String,
}

fn is_allowed_github_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "api.github.com"
            | "github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com"
            | "uploads.github.com"
            | "codeload.github.com"
    )
}

fn parse_allowed_github_https_url(raw: &str) -> Result<ParsedHttpsUrl, String> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .ok_or_else(|| "Güncelleme adresi güvenli HTTPS biçiminde değil.".to_string())?;
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let path_and_query = path_and_query.split('#').next().unwrap_or("/");
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('\\')
        || authority.contains(char::is_whitespace)
        || path_and_query.contains('\r')
        || path_and_query.contains('\n')
    {
        return Err("Güncelleme adresi geçersiz karakterler içeriyor.".to_string());
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => {
            let port = p
                .parse::<u16>()
                .map_err(|_| "Güncelleme adresindeki port geçersiz.".to_string())?;
            if port != 443 {
                return Err("Güncelleme adresinde yalnızca 443 HTTPS portu desteklenir.".to_string());
            }
            (h, port)
        }
        None => (authority, 443),
    };
    if !is_allowed_github_host(host) {
        return Err(format!(
            "Güvenilmeyen güncelleme sunucusu reddedildi: {host}"
        ));
    }
    Ok(ParsedHttpsUrl {
        host: host.to_ascii_lowercase(),
        port,
        path_and_query: path_and_query.to_string(),
    })
}

// ---------------------------------------------------------------------------
// GitHub Release JSON parsing & SHA256SUMS parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn format_published_date(iso: Option<&str>) -> String {
    let Some(raw) = iso.map(str::trim).filter(|s| !s.is_empty()) else {
        return String::new();
    };
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return dt.format("%d.%m.%Y").to_string();
    }
    raw.chars().take(10).collect()
}

fn summarize_release_notes(body: Option<&str>) -> String {
    let Some(raw) = body else {
        return String::new();
    };
    let mut lines = Vec::new();
    for line in raw.lines() {
        // Programda düz metin gösterilir; çizgiden sonrası indirme sayfasına özgü kurulum notudur.
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        let trimmed = trimmed.trim_start_matches('#').trim_start().replace(['*', '`'], "");
        if trimmed.is_empty() && lines.last().map(|l: &String| l.is_empty()).unwrap_or(true) {
            continue;
        }
        lines.push(trimmed);
        if lines.len() >= 18 {
            break;
        }
    }
    let joined = lines.join("\n").trim().to_string();
    if joined.chars().count() > 900 {
        let truncated: String = joined.chars().take(900).collect();
        format!("{}…", truncated.trim_end())
    } else {
        joined
    }
}

pub fn evaluate_release_json(
    current_version: &str,
    json_bytes: &[u8],
) -> Result<UpdateCheckOutcome, String> {
    let current = SemVer::parse(current_version)
        .ok_or_else(|| format!("Geçersiz uygulama sürümü: {current_version}"))?;
    let release: GitHubRelease = serde_json::from_slice(json_bytes)
        .map_err(|_| "GitHub sürüm bilgisi okunamadı.".to_string())?;
    if release.draft || release.prerelease {
        return Ok(UpdateCheckOutcome::NoReleaseYet);
    }
    let latest = SemVer::parse(&release.tag_name)
        .ok_or_else(|| format!("Geçersiz yayın etiketi: {}", release.tag_name))?;
    if latest <= current {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current.display_clean(),
            latest: latest.display_clean(),
        });
    }

    let zip_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(PORTABLE_ZIP_ASSET_NAME))
        .ok_or_else(|| {
            format!(
                "Yeni sürüm ({}) bulundu ancak {PORTABLE_ZIP_ASSET_NAME} paketi henüz yayınlanmamış.",
                latest.display_clean()
            )
        })?;
    let checksum_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME))
        .ok_or_else(|| {
            format!(
                "Yeni sürüm ({}) bulundu ancak doğrulama dosyası ({CHECKSUMS_ASSET_NAME}) eksik.",
                latest.display_clean()
            )
        })?;

    // Tüm URL'lerin güvenilir GitHub HTTPS adresleri olduğunu doğrula.
    parse_allowed_github_https_url(&zip_asset.browser_download_url)?;
    parse_allowed_github_https_url(&checksum_asset.browser_download_url)?;
    let html_url = release
        .html_url
        .as_deref()
        .filter(|u| parse_allowed_github_https_url(u).is_ok())
        .unwrap_or(GITHUB_RELEASES_URL)
        .to_string();

    if zip_asset.size > MAX_PACKAGE_BYTES {
        return Err("Güncelleme paketi izin verilen azami boyutu aşıyor.".to_string());
    }

    let title = release
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&release.tag_name)
        .to_string();

    Ok(UpdateCheckOutcome::UpdateAvailable(UpdateInfo {
        version: latest.display_clean(),
        tag_name: release.tag_name,
        title,
        notes: summarize_release_notes(release.body.as_deref()),
        published_at: format_published_date(release.published_at.as_deref()),
        html_url,
        download_url: zip_asset.browser_download_url.clone(),
        download_size: zip_asset.size,
        checksums_url: checksum_asset.browser_download_url.clone(),
    }))
}

pub fn parse_sha256_for_asset(content: &str, asset_name: &str) -> Result<String, String> {
    let cleaned = content.trim_start_matches('\u{feff}');
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(rest) = parts.next() else {
            continue;
        };
        let file = rest
            .trim()
            .trim_start_matches('*')
            .trim_start_matches("./")
            .trim_start_matches(".\\");
        let base_name = file.rsplit(['/', '\\']).next().unwrap_or(file);
        if base_name.eq_ignore_ascii_case(asset_name) {
            if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Ok(hash.to_ascii_lowercase());
            }
            return Err("SHA256SUMS.txt içindeki özet biçimi geçersiz.".to_string());
        }
    }
    Err(format!(
        "SHA256SUMS.txt içinde {asset_name} kaydı bulunamadı."
    ))
}

// ---------------------------------------------------------------------------
// Public network operations
// ---------------------------------------------------------------------------

pub fn check_for_updates(current_version: &str) -> Result<UpdateCheckOutcome, String> {
    let cancel = AtomicBool::new(false);
    let user_agent = format!("Uzlastirma/{current_version} (+{GITHUB_REPO_URL})");
    let response = https_get_bytes(
        LATEST_RELEASE_API_URL,
        &user_agent,
        true,
        MAX_API_BYTES,
        &cancel,
    )?;
    match response.status {
        200 => evaluate_release_json(current_version, &response.body),
        404 => Ok(UpdateCheckOutcome::NoReleaseYet),
        403 | 429 => Err("GitHub istek sınırına ulaşıldı. Bir süre sonra tekrar deneyin.".to_string()),
        code => Err(format!("GitHub güncelleme sunucusu yanıt vermedi (HTTP {code}).")),
    }
}

/// Paketi indirir, SHA-256 özetini doğrular ve program klasöründeki geçici bir klasöre açar.
/// Çalışan programa dokunmaz; yerine koymayı `apply_staged_update` yapar.
pub fn download_update<F>(
    info: &UpdateInfo,
    current_version: &str,
    current_exe: &Path,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<StagedUpdate, String>
where
    F: FnMut(DownloadProgress),
{
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "Uygulama klasörü belirlenemedi.".to_string())?;
    verify_directory_writable(exe_dir)?;

    let user_agent = format!("Uzlastirma/{current_version} (+{GITHUB_REPO_URL})");
    // Program klasöründe durur; indirme yarıda kesilirse sonraki açılışta silinir.
    let temp_zip = exe_dir.join(format!("{STAGE_DIR_PREFIX}{}.zip", uuid::Uuid::new_v4().simple()));

    // Özet dosyası ve paket aynı anda indirilir; özet gelmeden paket açılmaz.
    let result = std::thread::scope(|scope| {
        let checksum = scope.spawn(|| fetch_expected_sha256(info, &user_agent, cancel));
        let download = https_download_to_file(
            &info.download_url,
            &user_agent,
            &temp_zip,
            info.download_size,
            MAX_PACKAGE_BYTES,
            cancel,
            &mut on_progress,
        );
        let expected = checksum
            .join()
            .map_err(|_| "Doğrulama dosyası okunamadı.".to_string())?;
        download?;
        let actual = sha256_file(&temp_zip)
            .map_err(|_| "İndirilen güncelleme paketi okunamadı.".to_string())?;
        if !actual.eq_ignore_ascii_case(&expected?) {
            return Err("İndirilen güncelleme paketinin SHA-256 doğrulaması başarısız oldu. Güvenlik nedeniyle kurulum durduruldu.".to_string());
        }
        if cancel.load(AtomicOrdering::Relaxed) {
            return Err("Güncelleme iptal edildi.".to_string());
        }
        stage_update_from_zip(&temp_zip, exe_dir, &info.version, MIN_REAL_EXE_BYTES)
    });
    let _ = fs::remove_file(&temp_zip);
    result
}

fn fetch_expected_sha256(
    info: &UpdateInfo,
    user_agent: &str,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let response = https_get_bytes(
        &info.checksums_url,
        user_agent,
        false,
        MAX_CHECKSUM_BYTES,
        cancel,
    )?;
    if response.status != 200 {
        return Err(format!(
            "Doğrulama dosyası (SHA256SUMS.txt) indirilemedi (HTTP {}).",
            response.status
        ));
    }
    let text = String::from_utf8(response.body)
        .map_err(|_| "SHA256SUMS.txt dosyası UTF-8 değil.".to_string())?;
    parse_sha256_for_asset(&text, PORTABLE_ZIP_ASSET_NAME)
}

// ---------------------------------------------------------------------------
// Safe extraction, atomic self-replace, rollback & startup cleanup
// ---------------------------------------------------------------------------

fn verify_directory_writable(dir: &Path) -> Result<(), String> {
    let probe = dir.join(format!(".uzl-write-test-{}", uuid::Uuid::new_v4().simple()));
    match File::create(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(_) => Err(
            "Uygulama klasörü salt okunur olduğu için otomatik güncelleme yapılamıyor. Yeni sürümü GitHub sayfasından indirip değiştirebilirsiniz."
                .to_string(),
        ),
    }
}

/// Paketin kökündeki veya tek üst klasöründeki `Uzlastirma.exe` mi?
fn is_program_entry(entry_name: &str) -> bool {
    let normalized = entry_name.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains("..") {
        return false;
    }
    let parts: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    matches!(parts.as_slice(), [file] | [_, file] if file.eq_ignore_ascii_case(EXE_FILE))
}

fn stage_update_from_zip(
    zip_path: &Path,
    exe_dir: &Path,
    version: &str,
    min_exe_bytes: u64,
) -> Result<StagedUpdate, String> {
    let dir = exe_dir.join(format!("{STAGE_DIR_PREFIX}{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&dir)
        .map_err(|_| "Güncelleme hazırlık klasörü oluşturulamadı.".to_string())?;
    match extract_package(zip_path, &dir, min_exe_bytes) {
        Ok(()) => Ok(StagedUpdate {
            version: version.to_string(),
            dir,
        }),
        Err(err) => {
            let _ = fs::remove_dir_all(&dir);
            Err(err)
        }
    }
}

fn extract_package(
    zip_path: &Path,
    dir: &Path,
    min_exe_bytes: u64,
) -> Result<(), String> {
    let zip_file = File::open(zip_path)
        .map_err(|_| "İndirilen güncelleme arşivi açılamadı.".to_string())?;
    let mut archive = zip::ZipArchive::new(zip_file)
        .map_err(|_| "İndirilen güncelleme arşivi bozuk.".to_string())?;

    let exe = dir.join(EXE_FILE);
    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|_| "Güncelleme arşivindeki bir dosya okunamadı.".to_string())?;
        if entry.is_dir() {
            continue;
        }
        let Ok(entry_name) = entry.name() else {
            continue;
        };
        if !is_program_entry(entry_name.as_ref()) {
            continue;
        }
        let mut out = File::create(&exe)
            .map_err(|_| format!("Güncelleme dosyası yazılamadı: {EXE_FILE}"))?;
        let copied = io::copy(&mut entry.take(MAX_PACKAGE_BYTES + 1), &mut out)
            .map_err(|_| format!("Güncelleme dosyası açılamadı: {EXE_FILE}"))?;
        if copied > MAX_PACKAGE_BYTES {
            return Err("Güncelleme arşivindeki dosya beklenenden büyük.".to_string());
        }
        out.sync_all()
            .map_err(|_| format!("Güncelleme dosyası yazılamadı: {EXE_FILE}"))?;
    }

    if !exe.is_file() {
        return Err("Güncelleme paketinde Uzlastirma.exe bulunamadı.".to_string());
    }
    validate_pe_executable(&exe, min_exe_bytes)
}

/// Hazır bekleyen güncellemeyi yerine koyar. Yeni exe yerleşemezse eskisi geri konur;
/// `Veriler\`, `Dosyalar\` ve `Templates\` klasörlerine dokunulmaz.
pub fn apply_staged_update(staged: StagedUpdate, current_exe: &Path) -> Result<(), String> {
    let result = swap_files(&staged, current_exe);
    staged.discard();
    result
}

fn swap_files(staged: &StagedUpdate, current_exe: &Path) -> Result<(), String> {
    let backup_exe = backup_exe_path(current_exe);
    let _ = fs::remove_file(&backup_exe);
    fs::rename(current_exe, &backup_exe).map_err(|_| {
        "Mevcut uygulama dosyası güncelleme için yeniden adlandırılamadı. Antivirüs veya dosya kilidini kontrol edin."
            .to_string()
    })?;
    if let Err(err) = move_file_replacing(&staged.dir.join(EXE_FILE), current_exe) {
        let _ = fs::rename(&backup_exe, current_exe);
        return Err(format!("Yeni uygulama dosyası yerleştirilemedi: {err}"));
    }
    Ok(())
}

fn validate_pe_executable(path: &Path, min_bytes: u64) -> Result<(), String> {
    let meta = fs::metadata(path)
        .map_err(|_| "Yeni uygulama dosyası okunamadı.".to_string())?;
    if meta.len() < min_bytes {
        return Err("Yeni uygulama dosyası eksik veya bozuk görünüyor.".to_string());
    }
    let mut header = [0u8; 2];
    let mut file = File::open(path)
        .map_err(|_| "Yeni uygulama dosyası doğrulanamadı.".to_string())?;
    file.read_exact(&mut header)
        .map_err(|_| "Yeni uygulama dosyası okunamadı.".to_string())?;
    if &header != b"MZ" {
        return Err("İndirilen dosya geçerli bir Windows uygulaması değil.".to_string());
    }
    Ok(())
}

fn move_file_replacing(src: &Path, dst: &Path) -> io::Result<()> {
    let incoming = dst.with_extension(format!(
        "{}.yeni",
        dst.extension().and_then(|s| s.to_str()).unwrap_or("tmp")
    ));
    let _ = fs::remove_file(&incoming);
    if fs::rename(src, &incoming).is_err() {
        fs::copy(src, &incoming)?;
        let _ = fs::remove_file(src);
    }
    if dst.exists() {
        let _ = fs::remove_file(dst);
    }
    match fs::rename(&incoming, dst) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&incoming);
            Err(err)
        }
    }
}

pub fn backup_exe_path(current_exe: &Path) -> PathBuf {
    let mut os = current_exe.as_os_str().to_os_string();
    os.push(BACKUP_EXE_SUFFIX);
    PathBuf::from(os)
}

/// Önceki güncellemeden kalan `.onceki` ikilisini ve yarım kalan geçici klasörleri sessizce
/// temizler. Program az önce güncellendiyse `true` döner.
pub fn cleanup_previous_executable(current_exe: &Path) -> bool {
    let backup = backup_exe_path(current_exe);
    let updated = backup.is_file();
    if updated {
        let _ = fs::remove_file(&backup);
    }
    if let Some(dir) = current_exe.parent() {
        if updated {
            remove_retired_texts(dir);
        }
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if name.starts_with(STAGE_DIR_PREFIX) {
                        let path = entry.path();
                        let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
                    }
                }
            }
        }
    }
    updated
}

/// Eski paketin bıraktığı metinleri siler. Aynı adlı ama başka içerikli dosyaya dokunmaz.
fn remove_retired_texts(dir: &Path) {
    for (name, opening) in RETIRED_PACKAGE_TEXTS {
        let path = dir.join(name);
        let mut head = Vec::new();
        let read = File::open(&path).and_then(|file| file.take(256).read_to_end(&mut head));
        let text = String::from_utf8_lossy(&head);
        if read.is_ok() && text.trim_start_matches('\u{feff}').trim_start().starts_with(opening) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Güncelleme sonrası yeni sürümün, eski sürüm kapanana kadar en fazla 10 saniye beklemesini sağlar.
pub fn wait_for_parent_pid(pid: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        const SYNCHRONIZE: u32 = 0x0010_0000;
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
            fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }
        unsafe {
            let handle = OpenProcess(SYNCHRONIZE, 0, pid);
            if !handle.is_null() {
                WaitForSingleObject(handle, 10_000);
                CloseHandle(handle);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
}

/// Güncellenmiş uygulamayı eski `--data-dir` argümanını koruyarak ve `--wait-pid` ile başlatır.
pub fn spawn_updated_executable(exe_path: &Path, explicit_data_dir: Option<&Path>) -> Result<(), String> {
    let mut cmd = std::process::Command::new(exe_path);
    cmd.arg("--wait-pid").arg(std::process::id().to_string());
    if let Some(data_dir) = explicit_data_dir {
        cmd.arg("--data-dir").arg(data_dir);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|_| "Yeni sürüm otomatik başlatılamadı; uygulamayı elle yeniden açabilirsiniz.".to_string())
}

// ---------------------------------------------------------------------------
// Minimal HTTPS transport (Windows WinHTTP / non-Windows curl)
// ---------------------------------------------------------------------------

/// Yalnız geliştirme derlemesinde: `UZ_QA_UPDATE_DIR` verilirse ağ yerine o klasördeki aynı adlı
/// dosyalar okunur (`scripts/qa-guncelleme.ps1`). Yayın derlemesinde bu kod bulunmaz.
#[cfg(debug_assertions)]
fn local_test_source(url: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("UZ_QA_UPDATE_DIR")?;
    Some(Path::new(&dir).join(url.rsplit('/').next()?))
}

struct RawHttpResponse {
    status: u32,
    body: Vec<u8>,
}

fn https_get_bytes(
    url: &str,
    user_agent: &str,
    github_api: bool,
    max_bytes: u64,
    cancel: &AtomicBool,
) -> Result<RawHttpResponse, String> {
    #[cfg(debug_assertions)]
    if let Some(path) = local_test_source(url) {
        let body = fs::read(path).map_err(|err| err.to_string())?;
        return Ok(RawHttpResponse { status: 200, body });
    }
    let mut body = Vec::new();
    let status = https_stream_request(
        url,
        user_agent,
        github_api,
        max_bytes,
        cancel,
        |chunk, _downloaded, _total| {
            body.extend_from_slice(chunk);
            Ok(())
        },
    )?;
    Ok(RawHttpResponse { status, body })
}

fn https_download_to_file<F>(
    url: &str,
    user_agent: &str,
    dest: &Path,
    expected_size: u64,
    max_bytes: u64,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(DownloadProgress),
{
    #[cfg(debug_assertions)]
    if let Some(path) = local_test_source(url) {
        let bytes = fs::copy(path, dest).map_err(|err| err.to_string())?;
        on_progress(DownloadProgress { downloaded_bytes: bytes, total_bytes: bytes });
        return Ok(());
    }
    let mut file = File::create(dest)
        .map_err(|_| "Geçici güncelleme dosyası oluşturulamadı.".to_string())?;
    let status = https_stream_request(
        url,
        user_agent,
        false,
        max_bytes,
        cancel,
        |chunk, downloaded, total_header| {
            file.write_all(chunk)
                .map_err(|_| "Güncelleme dosyası diske yazılamadı.".to_string())?;
            let total = if total_header > 0 {
                total_header
            } else {
                expected_size
            };
            on_progress(DownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes: total,
            });
            Ok(())
        },
    )?;
    if status != 200 {
        return Err(format!("Güncelleme paketi indirilemedi (HTTP {status})."));
    }
    file.flush()
        .map_err(|_| "Güncelleme dosyası tamamlanamadı.".to_string())?;
    Ok(())
}

#[cfg(windows)]
fn https_stream_request<F>(
    initial_url: &str,
    user_agent: &str,
    github_api: bool,
    max_bytes: u64,
    cancel: &AtomicBool,
    mut on_chunk: F,
) -> Result<u32, String>
where
    F: FnMut(&[u8], u64, u64) -> Result<(), String>,
{
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    type HInternet = *mut c_void;

    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_ADDREQ_FLAG_ADD: u32 = 0x2000_0000;
    const WINHTTP_ADDREQ_FLAG_REPLACE: u32 = 0x8000_0000;
    const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_LOCATION: u32 = 33;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_OPTION_DISABLE_FEATURE: u32 = 63;
    const WINHTTP_OPTION_SECURE_PROTOCOLS: u32 = 84;
    const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2: u32 = 0x0000_0800;
    const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3: u32 = 0x0000_2000;
    const WINHTTP_DISABLE_REDIRECTS: u32 = 0x0000_0002;
    const WINHTTP_DISABLE_COOKIES: u32 = 0x0000_0001;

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

    struct HandleGuard(HInternet);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain(Some(0)).collect()
    }

    fn query_header_string(request: HInternet, level: u32) -> Option<String> {
        let mut len: u32 = 0;
        let mut idx: u32 = 0;
        unsafe {
            WinHttpQueryHeaders(
                request,
                level,
                std::ptr::null(),
                std::ptr::null_mut(),
                &mut len,
                &mut idx,
            );
        }
        if len < 2 || len > 16_384 {
            return None;
        }
        let mut buf = vec![0u16; (len as usize) / 2 + 1];
        idx = 0;
        let ok = unsafe {
            WinHttpQueryHeaders(
                request,
                level,
                std::ptr::null(),
                buf.as_mut_ptr().cast::<c_void>(),
                &mut len,
                &mut idx,
            )
        };
        if ok == 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    let ua = wide(user_agent);
    let mut raw_session = unsafe {
        WinHttpOpen(
            ua.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if raw_session.is_null() {
        raw_session = unsafe {
            WinHttpOpen(
                ua.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
    }
    if raw_session.is_null() {
        return Err("İnternet bağlantısı başlatılamadı.".to_string());
    }
    let session = HandleGuard(raw_session);
    unsafe {
        WinHttpSetTimeouts(session.0, 8_000, 12_000, 15_000, 30_000);
        let tls12_13 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        if WinHttpSetOption(
            session.0,
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            (&tls12_13 as *const u32).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        ) == 0
        {
            let tls12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
            let _ = WinHttpSetOption(
                session.0,
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                (&tls12 as *const u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    let mut current_url = initial_url.to_string();
    for _hop in 0..=MAX_REDIRECTS {
        if cancel.load(AtomicOrdering::Relaxed) {
            return Err("Güncelleme iptal edildi.".to_string());
        }
        let parsed = parse_allowed_github_https_url(&current_url)?;
        let host_w = wide(&parsed.host);
        let connect_raw = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), parsed.port, 0) };
        if connect_raw.is_null() {
            return Err("GitHub sunucusuna bağlanılamadı.".to_string());
        }
        let connect = HandleGuard(connect_raw);

        let verb_w = wide("GET");
        let path_w = wide(&parsed.path_and_query);
        let req_raw = unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        if req_raw.is_null() {
            return Err("Güncelleme isteği oluşturulamadı.".to_string());
        }
        let req = HandleGuard(req_raw);

        unsafe {
            let disable = WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES;
            let _ = WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&disable as *const u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
        }
        if github_api && parsed.host == "api.github.com" {
            let hdr = wide("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n");
            unsafe {
                WinHttpAddRequestHeaders(
                    req.0,
                    hdr.as_ptr(),
                    u32::MAX,
                    WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
                );
            }
        }

        let sent = unsafe {
            WinHttpSendRequest(
                req.0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                0,
                0,
            )
        };
        if sent == 0 {
            return Err("İnternet bağlantısı kurulamadı. Ağ bağlantınızı kontrol edin.".to_string());
        }
        if unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) } == 0 {
            return Err("GitHub sunucusundan yanıt alınamadı.".to_string());
        }

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let mut idx: u32 = 0;
        if unsafe {
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&mut status as *mut u32).cast::<c_void>(),
                &mut status_len,
                &mut idx,
            )
        } == 0
        {
            return Err("Sunucu durum kodu okunamadı.".to_string());
        }

        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let Some(location) = query_header_string(req.0, WINHTTP_QUERY_LOCATION) else {
                return Err("Yönlendirme adresi eksik.".to_string());
            };
            current_url = location.trim().to_string();
            continue;
        }

        let content_length = query_header_string(req.0, WINHTTP_QUERY_CONTENT_LENGTH)
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        if content_length > max_bytes {
            return Err("İndirilecek dosya izin verilen azami boyutu aşıyor.".to_string());
        }

        let mut downloaded: u64 = 0;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            if cancel.load(AtomicOrdering::Relaxed) {
                return Err("Güncelleme iptal edildi.".to_string());
            }
            let mut available: u32 = 0;
            if unsafe { WinHttpQueryDataAvailable(req.0, &mut available) } == 0 {
                return Err("Veri aktarımı sırasında bağlantı kesildi.".to_string());
            }
            if available == 0 {
                break;
            }
            let to_read = (available as usize).min(buf.len()) as u32;
            let mut read_now: u32 = 0;
            if unsafe {
                WinHttpReadData(
                    req.0,
                    buf.as_mut_ptr().cast::<c_void>(),
                    to_read,
                    &mut read_now,
                )
            } == 0
            {
                return Err("Veri okunurken bağlantı kesildi.".to_string());
            }
            if read_now == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(read_now as u64);
            if downloaded > max_bytes {
                return Err("İndirilen veri izin verilen azami boyutu aşıyor.".to_string());
            }
            on_chunk(&buf[..read_now as usize], downloaded, content_length)?;
        }

        return Ok(status);
    }

    Err("Çok fazla yönlendirme nedeniyle güncelleme alınamadı.".to_string())
}

#[cfg(not(windows))]
fn https_stream_request<F>(
    initial_url: &str,
    user_agent: &str,
    github_api: bool,
    max_bytes: u64,
    cancel: &AtomicBool,
    mut on_chunk: F,
) -> Result<u32, String>
where
    F: FnMut(&[u8], u64, u64) -> Result<(), String>,
{
    parse_allowed_github_https_url(initial_url)?;
    if cancel.load(AtomicOrdering::Relaxed) {
        return Err("Güncelleme iptal edildi.".to_string());
    }
    let mut cmd = std::process::Command::new("curl");
    cmd.args([
        "--silent",
        "--show-error",
        "--location",
        "--max-redirs",
        "5",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--tlsv1.2",
        "--connect-timeout",
        "12",
        "--max-time",
        "180",
        "--user-agent",
        user_agent,
        "--write-out",
        "\n%{http_code}",
    ]);
    if github_api {
        cmd.args([
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
        ]);
    }
    cmd.arg(initial_url);
    let output = cmd
        .output()
        .map_err(|_| "curl ile bağlantı kurulamadı.".to_string())?;
    if !output.status.success() {
        return Err("GitHub sunucusuna bağlanılamadı.".to_string());
    }
    let raw = output.stdout;
    let Some(split_pos) = raw.iter().rposition(|&b| b == b'\n') else {
        return Err("Sunucu yanıtı okunamadı.".to_string());
    };
    let status = std::str::from_utf8(&raw[split_pos + 1..])
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .ok_or_else(|| "Sunucu durum kodu okunamadı.".to_string())?;
    let body = &raw[..split_pos];
    if body.len() as u64 > max_bytes {
        return Err("İndirilen veri izin verilen azami boyutu aşıyor.".to_string());
    }
    on_chunk(body, body.len() as u64, body.len() as u64)?;
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    #[test]
    fn semver_ordering_and_v_prefix() {
        assert_eq!(SemVer::parse("v1.1.0"), SemVer::parse("1.1.0"));
        assert!(SemVer::parse("1.2.0").unwrap() > SemVer::parse("1.1.0").unwrap());
        assert!(SemVer::parse("1.10.0").unwrap() > SemVer::parse("1.2.0").unwrap());
        assert!(SemVer::parse("2.0.0").unwrap() > SemVer::parse("1.9.9").unwrap());
        assert!(SemVer::parse("1.2.0").unwrap() > SemVer::parse("1.2.0-beta.1").unwrap());
        assert!(SemVer::parse("1.2.0-beta.2").unwrap() > SemVer::parse("1.2.0-beta.1").unwrap());
        assert!(SemVer::parse("1.2").is_none());
        assert!(SemVer::parse("not-a-version").is_none());
    }

    #[test]
    fn github_url_allowlist_blocks_http_and_foreign_hosts() {
        assert!(parse_allowed_github_https_url(LATEST_RELEASE_API_URL).is_ok());
        assert!(parse_allowed_github_https_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123?sig=abc"
        )
        .is_ok());
        assert!(parse_allowed_github_https_url("http://github.com/MetoisTaken/uzlastirma").is_err());
        assert!(parse_allowed_github_https_url("https://evil.example.com/a.zip").is_err());
        assert!(parse_allowed_github_https_url("https://evil.example.com@github.com/a.zip").is_err());
        assert!(parse_allowed_github_https_url("https://github.com:8443/a.zip").is_err());
    }

    #[test]
    fn evaluate_release_json_detects_newer_version_and_validates_assets() {
        let json = r###"{
            "tag_name": "v1.2.0",
            "name": "Uzlaştırma v1.2.0",
            "body": "## Yenilikler\n- **Otomatik** güncelleme eklendi\n- Hata düzeltmeleri\n\n---\n\nKurulum notu",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-28T15:00:00Z",
            "html_url": "https://github.com/MetoisTaken/uzlastirma/releases/tag/v1.2.0",
            "assets": [
                {
                    "name": "Uzlastirma-Portable-win-x64.zip",
                    "browser_download_url": "https://github.com/MetoisTaken/uzlastirma/releases/download/v1.2.0/Uzlastirma-Portable-win-x64.zip",
                    "size": 10485760
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/MetoisTaken/uzlastirma/releases/download/v1.2.0/SHA256SUMS.txt",
                    "size": 120
                }
            ]
        }"###;
        let outcome = evaluate_release_json("1.1.0", json.as_bytes()).unwrap();
        let UpdateCheckOutcome::UpdateAvailable(info) = outcome else {
            panic!("expected UpdateAvailable, got {outcome:?}");
        };
        assert_eq!(info.version, "1.2.0");
        assert_eq!(info.published_at, "28.12.2026");
        assert_eq!(info.download_size, 10_485_760);
        assert_eq!(info.notes, "Yenilikler\n- Otomatik güncelleme eklendi\n- Hata düzeltmeleri");

        // Same version => UpToDate
        let same = evaluate_release_json("1.2.0", json.as_bytes()).unwrap();
        assert!(matches!(same, UpdateCheckOutcome::UpToDate { .. }));
    }

    #[test]
    fn parse_sha256_handles_standard_and_bom_formats() {
        let hash = "a".repeat(64);
        let text = format!("\u{feff}{hash}  Uzlastirma-Portable-win-x64.zip\r\n");
        assert_eq!(
            parse_sha256_for_asset(&text, PORTABLE_ZIP_ASSET_NAME).unwrap(),
            hash
        );
        let star_text = format!("{} *dist/Uzlastirma-Portable-win-x64.zip\n", hash.to_uppercase());
        assert_eq!(
            parse_sha256_for_asset(&star_text, PORTABLE_ZIP_ASSET_NAME).unwrap(),
            hash
        );
        assert!(parse_sha256_for_asset("short  Uzlastirma-Portable-win-x64.zip", PORTABLE_ZIP_ASSET_NAME).is_err());
    }

    #[test]
    fn install_from_zip_replaces_app_files_and_never_touches_user_data() {
        let root = std::env::temp_dir().join(format!("uzl-upd-{}", uuid::Uuid::new_v4().simple()));
        let app_dir = root.join("app");
        let veriler_dir = app_dir.join("Veriler").join("data");
        let dosyalar_dir = app_dir.join("Dosyalar");
        let templates_dir = app_dir.join("Templates");
        fs::create_dir_all(&veriler_dir).unwrap();
        fs::create_dir_all(&dosyalar_dir).unwrap();
        fs::create_dir_all(&templates_dir).unwrap();

        let current_exe = app_dir.join("Uzlastirma.exe");
        fs::write(&current_exe, b"MZ-OLD-BINARY").unwrap();
        fs::write(veriler_dir.join("uzlastirma.db"), b"user-db").unwrap();
        fs::write(dosyalar_dir.join("belge.docx"), b"user-doc").unwrap();
        fs::write(templates_dir.join("custom.docx"), b"user-tpl").unwrap();
        fs::write(app_dir.join("KULLANIM.txt"), "UZLAŞTIRMA PROGRAMI — KULLANIM KILAVUZU").unwrap();
        fs::write(app_dir.join("LISANSLAR.txt"), "\u{feff}Slint 1.19.1").unwrap();
        fs::write(app_dir.join("LICENSE.TXT"), "kullanıcının kendi notu").unwrap();

        let zip_path = root.join("release.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("Uzlastirma-Portable-win-x64/Uzlastirma.exe", opts)
                .unwrap();
            let mut new_exe = b"MZ-NEW-BINARY-".to_vec();
            new_exe.resize(4096, b'X');
            zip.write_all(&new_exe).unwrap();

            zip.start_file("Uzlastirma-Portable-win-x64/KULLANIM.txt", opts)
                .unwrap();
            zip.write_all(b"yeni kilavuz").unwrap();

            // Kötü niyetli / istenmeyen girişler yok sayılmalı:
            zip.start_file("Uzlastirma-Portable-win-x64/Veriler/data/uzlastirma.db", opts)
                .unwrap();
            zip.write_all(b"evil-db").unwrap();
            zip.start_file("../escape.txt", opts).unwrap();
            zip.write_all(b"evil-escape").unwrap();
            zip.finish().unwrap();
        }

        let staged = stage_update_from_zip(&zip_path, &app_dir, "1.2.0", 1024).unwrap();
        let stage_dir = staged.dir.clone();
        assert_eq!(staged.version, "1.2.0");
        // Hazırlık sırasında çalışan programa dokunulmaz.
        assert_eq!(fs::read(&current_exe).unwrap(), b"MZ-OLD-BINARY");
        apply_staged_update(staged, &current_exe).unwrap();
        assert!(!stage_dir.exists());
        assert!(fs::read(&current_exe).unwrap().starts_with(b"MZ-NEW-BINARY-"));
        // Kullanıcı verileri kesinlikle dokunulmamış:
        assert_eq!(fs::read(veriler_dir.join("uzlastirma.db")).unwrap(), b"user-db");
        assert_eq!(fs::read(dosyalar_dir.join("belge.docx")).unwrap(), b"user-doc");
        assert_eq!(fs::read(templates_dir.join("custom.docx")).unwrap(), b"user-tpl");
        assert!(!root.join("escape.txt").exists());
        assert!(backup_exe_path(&current_exe).is_file());

        // Sonraki açılış temizliği .onceki dosyasını siler.
        assert!(cleanup_previous_executable(&current_exe));
        assert!(!backup_exe_path(&current_exe).exists());
        // Eski paketin metinleri gider, kullanıcının aynı adlı dosyası kalır.
        assert!(!app_dir.join("KULLANIM.txt").exists());
        assert!(!app_dir.join("LISANSLAR.txt").exists());
        assert!(app_dir.join("LICENSE.TXT").is_file());
        assert!(!cleanup_previous_executable(&current_exe));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_swap_restores_the_running_executable() {
        let dir = tempfile::tempdir().unwrap();
        let current_exe = dir.path().join(EXE_FILE);
        fs::write(&current_exe, b"MZ-OLD-BINARY").unwrap();
        let staged = StagedUpdate {
            version: "1.2.0".into(),
            dir: dir.path().join("silinmis-hazirlik-klasoru"),
        };
        assert!(apply_staged_update(staged, &current_exe).is_err());
        assert_eq!(fs::read(&current_exe).unwrap(), b"MZ-OLD-BINARY");
    }
}

use std::path::{Path, PathBuf};

use uzlastirma_app_core::CaseListSort;

use crate::AppState;

/// QA/geliştirme kancası: ilk görünen dosyayı eklenme sırasına göre açar.
pub(crate) fn open_start_editor(st: &mut AppState) {
    if !std::env::var("UZ_START_EDITOR")
        .map(|v| v != "0")
        .unwrap_or(false)
    {
        return;
    }
    let sort = st.controller.case_sort();
    st.controller.set_case_sort(CaseListSort::AddedAt);
    let case_id = st.controller.dashboard().rows.first().map(|row| row.id);
    st.controller.set_case_sort(sort);
    if let Some(id) = case_id {
        st.controller.open_case(id);
        if let Ok(tab) = std::env::var("UZ_START_TAB") {
            st.controller.selected_tab = tab.parse::<usize>().unwrap_or(0).min(4);
        }
    }
}

pub(crate) fn read_preference(base_dir: &Path, name: &str) -> Option<String> {
    let path = crate::platform::data_folder(base_dir).join(name);
    std::fs::read_to_string(&path).ok()
}

pub(crate) fn write_preference(base_dir: &Path, name: &str, text: &str) {
    let _ = std::fs::write(crate::platform::data_folder(base_dir).join(name), text);
}

/// Word templates embedded into the executable so the portable app is fully
/// self-contained: a single exe is enough. When `Templates\` next to the exe (or in the
/// portable data folder) is missing or incomplete, only the missing templates are written;
/// an existing template (for example a user-customized one) is never changed.
const EMBEDDED_TEMPLATES: [(&str, &[u8]); 7] = [
    (
        "Ek_Süre_Talep_Dilekce_Sablon.docx",
        include_bytes!("../../../templates/Ek_Süre_Talep_Dilekce_Sablon.docx"),
    ),
    (
        "Istinabe_Dilekcesi_Sablon.docx",
        include_bytes!("../../../templates/Istinabe_Dilekcesi_Sablon.docx"),
    ),
    (
        "Muhtira_Mektup_Sablon.docx",
        include_bytes!("../../../templates/Muhtira_Mektup_Sablon.docx"),
    ),
    (
        "Segbis_Dilekce_Sablon.docx",
        include_bytes!("../../../templates/Segbis_Dilekce_Sablon.docx"),
    ),
    (
        "Tebligat_Talebi_Dilekce_Sablon.docx",
        include_bytes!("../../../templates/Tebligat_Talebi_Dilekce_Sablon.docx"),
    ),
    (
        "Uzlastirma_Raporu_Sablon.docx",
        include_bytes!("../../../templates/Uzlastirma_Raporu_Sablon.docx"),
    ),
    (
        "Uzlastirma_Teklif_Formu_Sablon.docx",
        include_bytes!("../../../templates/Uzlastirma_Teklif_Formu_Sablon.docx"),
    ),
];

fn has_any_template(dir: &Path) -> bool {
    EMBEDDED_TEMPLATES
        .iter()
        .any(|(name, _)| dir.join(name).is_file())
}

/// Yalnız eksik şablonları yazar. Yarım kalan yazım şablon sanılmasın diye önce geçici ada yazılır.
fn write_missing_templates(dir: &Path) -> std::io::Result<()> {
    for (name, bytes) in EMBEDDED_TEMPLATES {
        let target = dir.join(name);
        if target.exists() {
            continue;
        }
        let temp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
        let written = std::fs::write(&temp, bytes).and_then(|_| std::fs::rename(&temp, &target));
        if let Err(error) = written {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
    }
    Ok(())
}

const APP_ICON_RGBA_DEFLATE: &[u8] = include_bytes!("../assets/app-icon.rgba.df");

/// Decodes the embedded 256×256 RGBA app icon (deflate-compressed raw pixels, ~13 KB) so the
/// window/taskbar icon matches the executable icon without linking an image decoder.
pub(crate) fn load_app_icon() -> Option<slint::Image> {
    use std::io::Read as _;
    let mut rgba = Vec::with_capacity(256 * 256 * 4);
    flate2::read::DeflateDecoder::new(APP_ICON_RGBA_DEFLATE)
        .read_to_end(&mut rgba)
        .ok()?;
    if rgba.len() != 256 * 256 * 4 {
        return None;
    }
    let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&rgba, 256, 256);
    Some(slint::Image::from_rgba8(buffer))
}

pub(crate) struct StartupArgs {
    pub exe_dir: PathBuf,
    pub base_dir: PathBuf,
    pub explicit_data_dir: Option<PathBuf>,
    pub wait_pid: Option<u32>,
}

pub(crate) fn runtime_paths() -> StartupArgs {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let mut args = std::env::args().skip(1);
    let mut explicit_data_dir = None;
    let mut wait_pid = None;
    while let Some(arg) = args.next() {
        if arg == "--data-dir" {
            if let Some(value) = args.next() {
                explicit_data_dir = Some(PathBuf::from(value));
            }
        } else if arg == "--wait-pid" {
            if let Some(value) = args.next() {
                wait_pid = value.parse::<u32>().ok();
            }
        }
    }
    let base_dir = explicit_data_dir.clone().unwrap_or_else(|| exe_dir.clone());
    StartupArgs {
        exe_dir,
        base_dir,
        explicit_data_dir,
        wait_pid,
    }
}

/// Finds an existing `Templates\` folder (next to the exe or in the portable data folder);
/// existing user-customized templates are kept and only missing ones are added.
/// When no folder exists, the templates embedded in the exe are extracted once so the app
/// stays a single self-contained file.
pub(crate) fn ensure_templates(exe_dir: &Path, base_dir: &Path) -> PathBuf {
    for candidate in [
        exe_dir.join("Templates"),
        base_dir.join("Templates"),
        base_dir.join("templates"),
    ] {
        if has_any_template(&candidate) {
            // Klasör salt okunursa var olan şablonlar yine kullanılır.
            let _ = write_missing_templates(&candidate);
            return candidate;
        }
    }
    let fallback = std::env::var_os("LOCALAPPDATA")
        .map(|dir| PathBuf::from(dir).join("Uzlastirma").join("Templates"));
    let targets = [base_dir.join("Templates"), exe_dir.join("Templates")];
    for dir in targets.into_iter().chain(fallback.into_iter()) {
        if std::fs::create_dir_all(&dir).is_err() {
            continue;
        }
        if write_missing_templates(&dir).is_ok() {
            return dir;
        }
    }
    base_dir.join("Templates")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tercih_veriler_altinda_okunur_ve_yazilamayan_klasor_sorun_cikarmaz() {
        let root = std::env::temp_dir().join(format!("uzl-pref-{}", uuid::Uuid::new_v4().simple()));
        let base_dir = root.join("data");
        let data_dir = base_dir.join("Veriler");
        std::fs::create_dir_all(&data_dir).unwrap();

        write_preference(&base_dir, ".uzlastirma-theme", "dark");
        assert_eq!(
            read_preference(&base_dir, ".uzlastirma-theme").as_deref(),
            Some("dark")
        );

        // Mevcut olmayan hedefe yazma sessizce atlanır, çökmez.
        let missing = root.join("olmayan");
        write_preference(&missing, ".uzlastirma-theme", "light");
        assert!(!missing.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gomulu_sablonlar_kaynak_temiz_kopyayla_ayni() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
        for (name, bytes) in EMBEDDED_TEMPLATES {
            let disk = std::fs::read(source.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(disk, bytes, "{name}: gömülü sürüm kaynak şablonla aynı olmalı");
        }
    }

    #[test]
    fn eksik_sablon_tamamlanir_var_olana_dokunulmaz() {
        let root = std::env::temp_dir().join(format!("uzl-sablon-{}", uuid::Uuid::new_v4().simple()));
        let dir = root.join("Templates");
        std::fs::create_dir_all(&dir).unwrap();
        let own = dir.join(EMBEDDED_TEMPLATES[0].0);
        std::fs::write(&own, "kullanıcının şablonu").unwrap();
        assert_eq!(ensure_templates(&root, &root), dir);
        assert_eq!(std::fs::read_to_string(&own).unwrap(), "kullanıcının şablonu");
        for (name, bytes) in &EMBEDDED_TEMPLATES[1..] {
            assert_eq!(std::fs::read(dir.join(name)).unwrap(), *bytes, "{name}");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), EMBEDDED_TEMPLATES.len(), "geçici dosya kalmaz");
        let _ = std::fs::remove_dir_all(&root);
    }
}

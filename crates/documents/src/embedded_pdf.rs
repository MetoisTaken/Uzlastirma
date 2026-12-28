//! Gömülü motoru uygulamanın kısa ömürlü alt sürecinde çalıştırır.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::OnceLock;
use std::time::Duration;

use docxide_pdf::display::{Item, Segment};
use docxide_pdf::{Compression, ConvertOptions};
use serde::{Deserialize, Serialize};

use crate::pdf::{hidden, wait_for, ProcessExit};

type RenderResult = Result<Rendered, String>;

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Rendered {
    /// Bilgisayarda bulunamayan yazı tipleri.
    pub(crate) fonts: Vec<String>,
    /// Yalnız ölçümde doldurulur: her sayfadaki en alt çizginin sayfa altına uzaklığı (punto).
    #[serde(default)]
    bottoms: Vec<f32>,
}

static WORKER_EXE: OnceLock<PathBuf> = OnceLock::new();

#[derive(Serialize, Deserialize)]
struct Batch {
    documents: Vec<PathBuf>,
    #[serde(default)]
    font_cache: bool,
    /// PDF yazmadan yalnız sayfaların doluluğunu ölçer.
    #[serde(default)]
    measure: bool,
}

/// Uygulama bu işlevi veritabanını açmadan ve tek kopya kilidinden önce çağırır.
pub fn start_pdf_worker() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some("--pdf".as_ref()) {
        if let Ok(exe) = std::env::current_exe() {
            let _ = WORKER_EXE.set(exe);
        }
        return None;
    }
    let Some(manifest) = args.next() else { return Some(2) };
    if args.next().is_some() {
        return Some(2);
    }
    Some(if run_batch(Path::new(&manifest)).is_ok() { 0 } else { 1 })
}

fn run_batch(manifest: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let batch: Batch = serde_json::from_slice(&fs::read(manifest)?)?;
    let directory = manifest.parent().ok_or("Liste klasörü bulunamadı.")?;
    for (index, document) in batch.documents.iter().enumerate() {
        let result = if batch.measure {
            measure(document, batch.font_cache)
        } else {
            render(document, &directory.join(format!("{index}.pdf")), batch.font_cache)
        };
        let path = directory.join(format!("{index}.json"));
        serde_json::to_writer(fs::File::options().write(true).create_new(true).open(path)?, &result)?;
    }
    Ok(())
}

fn render(docx: &Path, pdf: &Path, font_cache: bool) -> RenderResult {
    use std::io::Write;

    let bytes = fs::read(docx).map_err(|error| error.to_string())?;
    let result = docxide_pdf::convert(&bytes, &ConvertOptions::new().font_cache(font_cache))
        .map_err(|error| error.to_string())?;
    fs::File::options().write(true).create_new(true).open(pdf)
        .and_then(|mut output| output.write_all(&result.pdf))
        .map_err(|error| error.to_string())?;
    let mut fonts: Vec<String> = result.missing_fonts.into_iter().map(|font| font.name).collect();
    fonts.sort();
    fonts.dedup();
    Ok(Rendered { fonts, bottoms: Vec::new() })
}

fn measure(docx: &Path, font_cache: bool) -> RenderResult {
    let bytes = fs::read(docx).map_err(|error| error.to_string())?;
    let options = ConvertOptions::new()
        .font_cache(font_cache)
        .display_list(true)
        .compression(Compression::Fast);
    let result = docxide_pdf::convert(&bytes, &options).map_err(|error| error.to_string())?;
    let pages = result.display.map(|display| display.pages).unwrap_or_default();
    if pages.is_empty() {
        return Err("Sayfa sayısı okunamadı.".to_string());
    }
    let bottoms = pages.iter().map(|page| lowest_line(&page.items, page.height)).collect();
    Ok(Rendered { fonts: Vec::new(), bottoms })
}

fn lowest_line(items: &[Item], limit: f32) -> f32 {
    items.iter().fold(limit, |lowest, item| match item {
        Item::Group(items) => lowest_line(items, lowest),
        Item::Stroke { path, .. } | Item::Fill { path, .. } => {
            path.0.iter().fold(lowest, |lowest, segment| match *segment {
                Segment::MoveTo(_, y) | Segment::LineTo(_, y) => lowest.min(y),
                Segment::Rect(_, y, _, height) => lowest.min(y).min(y + height),
                _ => lowest,
            })
        }
        _ => lowest,
    })
}

pub(crate) fn convert_batch(
    directory: &Path,
    documents: Vec<PathBuf>,
    cancelled: &AtomicBool,
) -> Vec<RenderResult> {
    run_worker(directory, documents, false, cancelled)
}

/// Her belge için sayfa başına bir değer döner; uzunluk sayfa sayısıdır.
pub(crate) fn measure_pages(
    directory: &Path,
    documents: Vec<PathBuf>,
    cancelled: &AtomicBool,
) -> Vec<Result<Vec<f32>, String>> {
    run_worker(directory, documents, true, cancelled)
        .into_iter()
        .map(|result| result.map(|rendered| rendered.bottoms))
        .collect()
}

fn run_worker(
    directory: &Path,
    documents: Vec<PathBuf>,
    measure_only: bool,
    cancelled: &AtomicBool,
) -> Vec<RenderResult> {
    use std::sync::atomic::Ordering;

    let Some(exe) = WORKER_EXE.get() else {
        // Kütüphane örnekleri ve test çalıştırıcıları --pdf giriş noktasını taşımayabilir.
        return documents.iter().enumerate().map(|(index, docx)| {
            if cancelled.load(Ordering::Relaxed) {
                return Err("Belge üretimi iptal edildi.".to_string());
            }
            if measure_only {
                measure(docx, false)
            } else {
                render(docx, &directory.join(format!("{index}.pdf")), false)
            }
        }).collect();
    };
    let count = documents.len();
    let timeout = Duration::from_secs(20).max(Duration::from_secs((count as u64).saturating_mul(3)));
    let manifest = directory.join("liste.json");
    let batch = Batch { documents, font_cache: false, measure: measure_only };
    let started = (|| -> Result<ProcessExit, Box<dyn std::error::Error>> {
        serde_json::to_writer(fs::File::create(&manifest)?, &batch)?;
        let mut command = Command::new(exe);
        command.arg("--pdf").arg(&manifest);
        let child = hidden(&mut command).spawn()?;
        Ok(wait_for(child, timeout, cancelled, false))
    })();
    let problem = match started {
        Ok(ProcessExit::Completed(status)) if status.success() => "PDF sonucu okunamadı.".to_string(),
        Ok(exit) => exit.message("Gömülü PDF motoru"),
        Err(error) => format!("Gömülü PDF motoru başlatılamadı. {error}"),
    };
    (0..count).map(|index| {
        fs::read(directory.join(format!("{index}.json")))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| Err(problem.clone()))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_keeps_processing_after_invalid_docx() {
        let temp = tempfile::tempdir().unwrap();
        let invalid = temp.path().join("Geçersiz belge.docx");
        fs::write(&invalid, b"bozuk belge").unwrap();
        let valid = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/Uzlastirma_Teklif_Formu_Sablon.docx");
        let results = convert_batch(temp.path(), vec![invalid, valid], &AtomicBool::new(false));
        assert!(results[0].is_err());
        assert!(results[1].is_ok(), "{:?}", results[1]);
        assert!(!temp.path().join("0.pdf").exists());
        assert!(fs::read(temp.path().join("1.pdf")).unwrap().starts_with(b"%PDF-"));
    }
}

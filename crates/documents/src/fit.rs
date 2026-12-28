//! Teklif formunu ve raporu iki sayfada tutar.
//!
//! Yazıya ve yazı boyutuna dokunulmaz, yalnız boşluklar değişir.
//! - Rapor iki sayfayı aşarsa boş satırlar kademeli azaltılır: önce onay bölümü, sonra
//!   imzaların arası, en son paragraf aralıkları. Sığdıran ilk kademe seçilir.
//! - Teklif formu her zaman iki sayfanın dibine oturtulur: ilk sayfada artan pay
//!   uzlaştırmacının imza yerine, ikinci sayfada artan pay üç imza kutusuna dağıtılır.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::dom::{self, Element, Node};
use crate::parity::{has_signature_heading, is_gap_line, w_el};
use crate::pdf::{create_pdf_stage, TempFolder};
use crate::service::{read_package, write_package};
use crate::embedded_pdf::measure_pages;

const TARGET_PAGES: usize = 2;
const TWIPS: f32 = 20.0;
/// Islak imza kutusunun inebileceği en küçük yükseklik (2 cm).
const MIN_BOX_HEIGHT: i32 = 1134;
/// Onay makamının imza ve gerekçe alanlarında kalan en az boş satır.
const MIN_APPROVAL_LINES: usize = 2;
/// Word ile gömülü motor arasındaki ölçü farkı için sayfa dibinde bırakılan pay (punto).
const FIRST_PAGE_MARGIN: f32 = 3.0;
const LAST_PAGE_MARGIN: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageFit {
    /// Belge iki sayfada.
    Fits,
    /// Boşluklar azaltıldı ve belge iki sayfaya indi.
    Tightened,
    /// Boşluklar azaltılsa da sığmıyor; belge değiştirilmedi.
    TooLong,
    /// Sayfalar ölçülemedi; belge değiştirilmedi.
    Unknown,
}

type Package = Vec<(String, Vec<u8>)>;
type Pages = Result<Vec<f32>, String>;

struct Draft<'a> {
    path: &'a Path,
    parts: Package,
    root: Element,
}

/// Henüz yayımlanmamış rapor taslaklarını ölçer, taşanları yerinde sıkılaştırır.
pub fn fit_reports(documents: &[PathBuf], cancelled: &AtomicBool) -> Vec<PageFit> {
    let mut fits = vec![PageFit::Unknown; documents.len()];
    let _ = Bench::open(documents, cancelled).and_then(|bench| tighten_reports(&bench, &mut fits));
    fits
}

/// Henüz yayımlanmamış teklif taslaklarını iki sayfaya ucu ucuna yerleştirir.
pub fn fit_offers(documents: &[PathBuf], cancelled: &AtomicBool) -> Vec<PageFit> {
    let mut fits = vec![PageFit::Unknown; documents.len()];
    let _ = Bench::open(documents, cancelled).and_then(|bench| fill_offers(&bench, &mut fits));
    fits
}

/// Taslakları ve ölçüm kopyalarını tutar. Kopyalar hedef klasörde durur ve iş bitince silinir.
struct Bench<'a> {
    stage: TempFolder,
    drafts: Vec<Draft<'a>>,
    cancelled: &'a AtomicBool,
}

impl<'a> Bench<'a> {
    fn open(documents: &'a [PathBuf], cancelled: &'a AtomicBool) -> Result<Self, String> {
        let directory = documents.first().and_then(|path| path.parent()).ok_or("Belge yok.")?;
        let stage = create_pdf_stage(&[(0, directory.to_path_buf())]).map_err(|e| e.to_string())?;
        let drafts = documents
            .iter()
            .map(|path| {
                let parts = read_package(path)?;
                let root = document_root(&parts)?;
                Ok(Draft { path, parts, root })
            })
            .collect::<Result<_, String>>()?;
        Ok(Self { stage, drafts, cancelled })
    }

    /// Verilen düzenleri tek alt süreçte ölçer. Sonuçlar girişle aynı sıradadır.
    fn measure(&self, layouts: &[(usize, &Element)]) -> Result<Vec<Pages>, String> {
        if layouts.is_empty() {
            return Ok(Vec::new());
        }
        let mut paths = Vec::new();
        for (number, (draft, layout)) in layouts.iter().enumerate() {
            let path = self.stage.path().join(format!("olcum-{number}.docx"));
            write_layout(&self.drafts[*draft].parts, layout, &path)?;
            paths.push(path);
        }
        // Alt süreç sonuç dosyalarının üzerine yazmaz; her ölçüm kendi klasörünü kullanır.
        let results = TempFolder::in_dir(self.stage.path(), "tur-").map_err(|e| e.to_string())?;
        Ok(measure_pages(results.path(), paths, self.cancelled))
    }

    /// Seçilen düzen taslağın yerine tek adımda geçer; yarım yazılmış belge kalmaz.
    fn replace(&self, draft: usize, layout: &Element) -> Result<(), String> {
        let ready = self.stage.path().join(format!("secilen-{draft}.docx"));
        write_layout(&self.drafts[draft].parts, layout, &ready)?;
        fs::rename(&ready, self.drafts[draft].path).map_err(|e| e.to_string())
    }
}

fn is_two_pages(pages: &Pages) -> bool {
    matches!(pages, Ok(bottoms) if bottoms.len() <= TARGET_PAGES)
}

/// Her taslağın aday düzenlerini ölçer ve iki sayfaya sığan ilk adayın sırasını verir.
/// Hiçbiri sığmıyorsa `Ok(None)`, ölçüm yapılamadıysa hata döner.
fn first_fitting(
    bench: &Bench,
    candidates: &[(usize, Vec<Element>)],
    probe: bool,
) -> Result<Vec<Result<Option<(usize, Vec<f32>)>, String>>, String> {
    let layouts: Vec<(usize, Element)> = candidates
        .iter()
        .flat_map(|(draft, layouts)| layouts.iter().map(move |layout| (*draft, layout)))
        .map(|(draft, layout)| (draft, if probe { with_probe_line(layout) } else { layout.clone() }))
        .collect();
    let borrowed: Vec<_> = layouts.iter().map(|(draft, layout)| (*draft, layout)).collect();
    let mut measured = bench.measure(&borrowed)?.into_iter();
    Ok(candidates
        .iter()
        .map(|(_, layouts)| {
            let pages: Vec<Pages> = measured.by_ref().take(layouts.len()).collect();
            match pages.iter().position(is_two_pages) {
                Some(step) => pages.into_iter().nth(step).unwrap().map(|bottoms| Some((step, bottoms))),
                None => pages.into_iter().find_map(Result::err).map_or(Ok(None), Err),
            }
        })
        .collect())
}

fn tighten_reports(bench: &Bench, fits: &mut [PageFit]) -> Result<(), String> {
    let originals: Vec<_> = bench
        .drafts
        .iter()
        .enumerate()
        .map(|(index, draft)| (index, vec![draft.root.clone()]))
        .collect();
    let mut overflowing = Vec::new();
    for ((index, layouts), result) in originals.iter().zip(first_fitting(bench, &originals, true)?) {
        match result {
            Ok(Some(_)) => fits[*index] = PageFit::Fits,
            Ok(None) => overflowing.push((*index, tighter_layouts(&layouts[0]))),
            Err(_) => {}
        }
    }
    let results = first_fitting(bench, &overflowing, true)?;
    for ((index, layouts), result) in overflowing.iter().zip(results) {
        fits[*index] = match result {
            Ok(Some((step, _))) => {
                bench.replace(*index, &layouts[step])?;
                PageFit::Tightened
            }
            Ok(None) => PageFit::TooLong,
            Err(_) => PageFit::Unknown,
        };
    }
    Ok(())
}

fn fill_offers(bench: &Bench, fits: &mut [PageFit]) -> Result<(), String> {
    // Önce kutular en küçük hâliyle ölçülür; sayfa diplerinde kalan pay sonra dağıtılır.
    let compact: Vec<_> = bench
        .drafts
        .iter()
        .enumerate()
        .filter(|(_, draft)| signature_box_count(&draft.root) > 0)
        .map(|(index, draft)| {
            let mut smallest = draft.root.clone();
            resize_signature_boxes(&mut smallest, MIN_BOX_HEIGHT);
            let mut layouts = vec![smallest.clone()];
            layouts.extend(tighter_spacing(&smallest));
            (index, layouts)
        })
        .collect();
    let mut filled = Vec::new();
    for ((index, layouts), result) in compact.iter().zip(first_fitting(bench, &compact, false)?) {
        match result {
            Ok(Some((step, bottoms))) => {
                filled.push((*index, filled_layouts(&layouts[step], &bottoms)));
            }
            Ok(None) => fits[*index] = PageFit::TooLong,
            Err(_) => {}
        }
    }
    let results = first_fitting(bench, &filled, false)?;
    for ((index, layouts), result) in filled.iter().zip(results) {
        if let Ok(Some((step, _))) = result {
            bench.replace(*index, &layouts[step])?;
            fits[*index] = PageFit::Fits;
        }
    }
    Ok(())
}

/// Payı dağıtılmış düzenler, en dolu olandan en güvenliye doğru.
fn filled_layouts(compact: &Element, bottoms: &[f32]) -> Vec<Element> {
    let boxes = signature_box_count(compact) as f32;
    let margin = bottom_margin(compact);
    let free = |page: usize, reserve: f32| {
        bottoms.get(page).map_or(0.0, |bottom| (bottom - margin - reserve).max(0.0))
    };
    let layout = |first: f32, last: f32| {
        let mut layout = compact.clone();
        if first > 0.0 {
            extend_mediator_signature(&mut layout, (first * TWIPS) as i32);
        }
        resize_signature_boxes(&mut layout, MIN_BOX_HEIGHT + (last * TWIPS / boxes) as i32);
        layout
    };
    if bottoms.len() < TARGET_PAGES {
        return vec![compact.clone()];
    }
    let last = free(1, LAST_PAGE_MARGIN);
    vec![
        layout(free(0, FIRST_PAGE_MARGIN), last),
        layout(0.0, last),
        layout(0.0, free(1, LAST_PAGE_MARGIN + 14.0)),
        compact.clone(),
    ]
}

/// Gövdenin alt sınırı (punto). Tablodan sonraki zorunlu son paragrafın yüksekliği de sayılır.
fn bottom_margin(root: &Element) -> f32 {
    let margin = root
        .descendants_local("pgMar")
        .last()
        .and_then(|margins| number(margins, "w:bottom"))
        .unwrap_or(720);
    margin as f32 / TWIPS + 1.0
}

/// Yüksekliği en az 2 cm verilmiş ve içinde "İmza" alanı bulunan satır.
fn is_signature_box(row: &Element) -> bool {
    row.local() == "tr"
        && row
            .element_children()
            .filter(|child| child.local() == "trPr")
            .flat_map(|properties| properties.element_children())
            .any(|height| {
                height.local() == "trHeight"
                    && height.attr("w:hRule") != Some("exact")
                    && number(height, "w:val").is_some_and(|value| value >= MIN_BOX_HEIGHT)
            })
        && row.inner_text().contains("İmza")
}

fn signature_box_count(root: &Element) -> usize {
    root.descendants_local("tr").into_iter().filter(|row| is_signature_box(row)).count()
}

fn resize_signature_boxes(root: &mut Element, height: i32) {
    root.for_each_element_mut(&mut |row| {
        if !is_signature_box(row) {
            return;
        }
        for properties in row.element_children_mut().filter(|child| child.local() == "trPr") {
            for current in properties.element_children_mut().filter(|child| child.local() == "trHeight") {
                current.set_attr("w:val", &height.to_string());
            }
        }
    });
}

/// "Teklifte Bulunan Uzlaştırmacının" bölümündeki "İmzası" satırının altını açar.
fn extend_mediator_signature(root: &mut Element, twips: i32) {
    let mut done = false;
    root.for_each_element_mut(&mut |row| {
        let is_target = !done
            && row.local() == "tr"
            && row.element_children().find(|child| child.local() == "tc")
                .is_some_and(|cell| cell.inner_text().trim() == "İmzası");
        if !is_target {
            return;
        }
        done = true;
        for cell in row.element_children_mut().filter(|child| child.local() == "tc") {
            cell.for_each_element_mut(&mut |element| {
                if element.local() == "tcMar" {
                    for edge in element.element_children_mut().filter(|edge| edge.local() == "bottom") {
                        let current = number(edge, "w:w").unwrap_or(0);
                        edge.set_attr("w:w", &(current + twips).to_string());
                    }
                }
            });
        }
    });
}

fn document_root(parts: &Package) -> Result<Element, String> {
    let (_, xml) = parts
        .iter()
        .find(|(name, _)| name == "word/document.xml")
        .ok_or("DOCX ana belge bölümü bulunamadı.")?;
    dom::parse(std::str::from_utf8(xml).map_err(|e| e.to_string())?)
}

fn write_layout(parts: &Package, root: &Element, target: &Path) -> Result<(), String> {
    let mut parts = parts.clone();
    if let Some((_, xml)) = parts.iter_mut().find(|(name, _)| name == "word/document.xml") {
        *xml = dom::serialize(root).into_bytes();
    }
    write_package(&parts, target)
}

/// Ölçüm kopyasının sonuna bir satır ekler. Böylece Word'deki küçük ölçü farkları
/// tam sınırda kalan belgeyi üçüncü sayfaya taşımaz.
fn with_probe_line(root: &Element) -> Element {
    let mut root = root.clone();
    if let Some(body) = body_mut(&mut root) {
        let mut text = w_el("t", &[]);
        text.children.push(Node::Text(".".to_string()));
        let mut run = w_el("r", &[]);
        run.children.push(Node::Element(text));
        let mut paragraph = w_el("p", &[]);
        paragraph.children.push(Node::Element(run));
        let end = dom::direct_child_index(body, "sectPr").unwrap_or(body.children.len());
        body.children.insert(end, Node::Element(paragraph));
    }
    root
}

/// En az değişiklikten en sıkı düzene doğru sıralı kademeler.
fn tighter_layouts(root: &Element) -> Vec<Element> {
    let mut layouts = Vec::new();
    let mut current = root.clone();
    for step in [remove_approval_line as fn(&mut Element) -> bool, remove_signature_gap_line] {
        while step(&mut current) {
            layouts.push(current.clone());
        }
    }
    if remove_text_blank_lines(&mut current) {
        layouts.push(current.clone());
    }
    layouts.extend(tighter_spacing(&current));
    layouts
}

fn tighter_spacing(root: &Element) -> Vec<Element> {
    let mut layouts: Vec<Element> = [75, 50]
        .into_iter()
        .map(|percent| {
            let mut scaled = root.clone();
            scale_spacing(&mut scaled, percent);
            scaled
        })
        .collect();
    let mut single = layouts[1].clone();
    single_line_spacing(&mut single);
    layouts.push(single);
    layouts
}

fn body_mut(root: &mut Element) -> Option<&mut Element> {
    let index = dom::direct_child_index(root, "body")?;
    match &mut root.children[index] {
        Node::Element(body) => Some(body),
        _ => None,
    }
}

fn number(element: &Element, key: &str) -> Option<i32> {
    element.attr(key).and_then(|value| value.trim().parse().ok())
}

fn is_gap_node(node: &Node) -> bool {
    matches!(node, Node::Element(element) if is_gap_line(element))
}

/// `from..to` aralığındaki ardışık boş satır grupları: (başlangıç, satır sayısı).
fn gap_runs(children: &[Node], from: usize, to: usize) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for index in (from..to).filter(|index| is_gap_node(&children[*index])) {
        match runs.last_mut() {
            Some((start, count)) if *start + *count == index => *count += 1,
            _ => runs.push((index, 1)),
        }
    }
    runs
}

fn signature_index(body: &Element) -> Option<usize> {
    // Anlatımda tek başına "İmzalar" yazan bir satır olabilir; gerçek imza bölümü en sondakidir.
    body.children
        .iter()
        .rposition(|node| matches!(node, Node::Element(element) if has_signature_heading(element)))
}

/// Onay ve gerekçe bölümündeki en uzun boşluktan bir satır alır.
fn remove_approval_line(root: &mut Element) -> bool {
    let Some(body) = body_mut(root) else { return false };
    let Some(signature) = signature_index(body) else { return false };
    let longest = gap_runs(&body.children, signature + 1, body.children.len())
        .into_iter()
        .filter(|(start, count)| *start != signature + 1 && *count > MIN_APPROVAL_LINES)
        .max_by_key(|(start, count)| (*count, *start));
    let Some((start, _)) = longest else { return false };
    body.children.remove(start);
    true
}

/// İmzalar arasındaki ve imza tablosundan hemen sonraki boşluklardan birer satır alır; biri hep kalır.
fn remove_signature_gap_line(root: &mut Element) -> bool {
    let Some(body) = body_mut(root) else { return false };
    let Some(signature) = signature_index(body) else { return false };
    let mut changed = false;
    if let Some((start, count)) =
        gap_runs(&body.children, signature + 1, body.children.len()).first().copied()
    {
        if start == signature + 1 && count > 1 {
            body.children.remove(start);
            changed = true;
        }
    }
    if let Node::Element(table) = &mut body.children[signature] {
        table.for_each_element_mut(&mut |cell| {
            if cell.local() != "tc" {
                return;
            }
            let lines = cell.element_children().filter(|child| child.local() != "tcPr").count();
            let blank = cell.element_children().filter(|child| is_gap_line(child)).count();
            if lines > 1 && blank == lines {
                if let Some(position) = cell.children.iter().rposition(is_gap_node) {
                    cell.children.remove(position);
                    changed = true;
                }
            }
        });
    }
    changed
}

/// Anlatımda bırakılan boş satırların yerine küçük bir paragraf aralığı koyar.
fn remove_text_blank_lines(root: &mut Element) -> bool {
    let Some(body) = body_mut(root) else { return false };
    let end = signature_index(body).unwrap_or(0);
    let runs = gap_runs(&body.children, 0, end);
    for (start, count) in runs.iter().rev() {
        body.children.drain(*start..*start + *count);
        if let Some(Node::Element(previous)) = start.checked_sub(1).map(|i| &mut body.children[i]) {
            if previous.local() == "p" {
                crate::parity::set_space_after(previous, 120);
            }
        }
    }
    !runs.is_empty()
}

fn scale_spacing(root: &mut Element, percent: i32) {
    let scale = |element: &mut Element, key: &str| {
        if let Some(value) = number(element, key).filter(|value| *value > 0) {
            element.set_attr(key, &(value * percent / 100).to_string());
        }
    };
    root.for_each_element_mut(&mut |element| match element.local() {
        "spacing" => {
            scale(element, "w:before");
            scale(element, "w:after");
        }
        "tcMar" | "tblCellMar" => {
            for edge in element.element_children_mut() {
                if matches!(edge.local(), "top" | "bottom") {
                    scale(edge, "w:w");
                }
            }
        }
        _ => {}
    });
}

fn single_line_spacing(root: &mut Element) {
    root.for_each_element_mut(&mut |element| {
        if element.local() == "spacing"
            && element.attr("w:lineRule").unwrap_or("auto") == "auto"
            && number(element, "w:line").is_some_and(|line| line > 240)
        {
            element.set_attr("w:line", "240");
        }
    });
}

//! OpenXML belge düzen dönüşümleri:
//! - Teklif formunda vekil kimlik satırları (`baro_sicil`)
//! - Raporda ek süre hizalama, mahkeme etiketi, dinamik taraf tabloları, imza tablosu ve edim satırları
//! - Ek belgelerde başlık kalınlaştırma ve tebligat alıcı satırı çoğaltma

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use uzlastirma_domain::*;

use crate::dom::{self, Element, Node};
use crate::service::{
    all_paragraphs_text, find_token_pair_spans, find_tokens, for_each_outer_paragraph_mut,
    match_ci_prefix, match_token_at, optional_blank, paragraph_text_and_nodes, present_tokens,
    replace_range_in_paragraph, rewrite_paragraphs_with, set_paragraph_text, skip_spaces_tabs,
    skip_ws,
};
use crate::tokens::{self, TokenMap, Tokens};

const P_ORDER: &[&str] = &[
    "pStyle", "keepNext", "keepLines", "pageBreakBefore", "framePr", "widowControl", "numPr",
    "suppressLineNumbers", "pBdr", "shd", "tabs", "suppressAutoHyphens", "kinsoku", "wordWrap",
    "overflowPunct", "topLinePunct", "autoSpaceDE", "autoSpaceDN", "bidi", "adjustRightInd",
    "snapToGrid", "spacing", "ind", "contextualSpacing", "mirrorIndents", "suppressOverlap", "jc",
    "textDirection", "textAlignment", "textboxTightWrap", "outlineLvl", "divId", "cnfStyle",
    "rPr", "sectPr", "pPrChange",
];
const RPR_ORDER: &[&str] = &[
    "rStyle", "rFonts", "b", "bCs", "i", "iCs", "caps", "smallCaps", "strike", "dstrike",
    "outline", "shadow", "emboss", "imprint", "noProof", "snapToGrid", "vanish", "webHidden",
    "color", "spacing", "w", "kern", "position", "sz", "szCs", "highlight", "u", "effect", "bdr",
    "shd", "fitText", "vertAlign", "rtl", "cs", "em", "lang", "eastAsianLayout", "specVanish",
    "oMath",
];
const TR_ORDER: &[&str] = &[
    "cnfStyle", "divId", "gridBefore", "gridAfter", "wBefore", "wAfter", "cantSplit", "trHeight",
    "tblHeader", "tblCellSpacing", "jc", "hidden", "ins", "del", "trPrChange",
];
const TC_ORDER: &[&str] = &[
    "cnfStyle", "tcW", "gridSpan", "hMerge", "vMerge", "tcBorders", "shd", "noWrap", "tcMar",
    "textDirection", "tcFitText", "vAlign", "hideMark", "headers", "cellIns", "cellDel",
    "cellMerge", "tcPrChange",
];
const TBL_ORDER: &[&str] = &[
    "tblStyle", "tblpPr", "tblOverlap", "bidiVisual", "tblStyleRowBandSize", "tblStyleColBandSize",
    "tblW", "jc", "tblCellSpacing", "tblInd", "tblBorders", "shd", "tblLayout", "tblCellMar",
    "tblLook", "tblCaption", "tblDescription", "tblPrChange",
];

fn strip_agency_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut i = 0;
    while let Some(rel) = text[i..].find("{{") {
        let start = i + rel;
        if let Some(end) = match_token_at(text, start, "adliye.buyuk", true)
            .or_else(|| match_token_at(text, start, "adliye.ad", true))
        {
            out.push_str(&text[cursor..start]);
            cursor = end;
            i = end;
        } else {
            i = start + 2;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

fn extension_summary_label_end(text: &str) -> Option<usize> {
    match_ci_prefix(text, skip_ws(text, 0), "ek süre verilme tarihi ve süresi")
}

/// Kovuşturma dosyasında her belgede ve ekranda aynı yazı kullanılır.
const COURT_LABEL: &str = "Mahkeme Adı ve Esası: ";

fn court_field_label_end(text: &str) -> Option<usize> {
    let mut pos = skip_ws(text, 0);
    if let Some(after_cb) = match_ci_prefix(text, pos, "cumhuriyet başsavcılığı") {
        let after_ws = skip_ws(text, after_cb);
        if after_ws > after_cb {
            pos = after_ws;
        }
    }
    pos = match_token_at(text, pos, "dosya.turu", true)
        .or_else(|| match_ci_prefix(text, pos, "soruşturma"))
        .or_else(|| match_ci_prefix(text, pos, "kovuşturma"))?;
    pos = skip_spaces_tabs(text, pos);
    pos = match_ci_prefix(text, pos, "no")?;
    pos = skip_spaces_tabs(text, pos);
    if !text[pos..].starts_with(':') {
        return None;
    }
    Some(skip_spaces_tabs(text, pos + 1))
}

fn is_party_signature_role(role: &str) -> bool {
    role.strip_prefix("{{taraf_")
        .and_then(|s| s.strip_suffix(".sifat}}"))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

// ---------------------------------------------------------------------------
// Small XML helpers
// ---------------------------------------------------------------------------

pub(crate) fn w_el(local: &str, attrs: &[(&str, &str)]) -> Element {
    let mut element = Element::new(&format!("w:{local}"));
    for (key, value) in attrs {
        element.attrs.push(((*key).to_string(), (*value).to_string()));
    }
    element
}

fn attr_local<'a>(element: &'a Element, local: &str) -> Option<&'a str> {
    element
        .attrs
        .iter()
        .find(|(key, _)| key == local || key.rsplit(':').next() == Some(local))
        .map(|(_, value)| value.as_str())
}

fn remove_attr_local(element: &mut Element, local: &str) {
    element
        .attrs
        .retain(|(key, _)| !(key == local || key.rsplit(':').next() == Some(local)));
}

fn is_tab_char(element: &Element) -> bool {
    element.local() == "tab"
        && !element.attrs.iter().any(|(key, _)| {
            matches!(key.rsplit(':').next(), Some("val") | Some("pos") | Some("leader"))
        })
}

fn token_names(text: &str) -> Vec<String> {
    find_tokens(text)
        .into_iter()
        .map(|(_, _, name)| name.to_ascii_uppercase())
        .collect()
}

fn descendants_with_paths<'a>(
    element: &'a Element,
    path: &mut Vec<usize>,
    out: &mut Vec<(Vec<usize>, &'a Element)>,
) {
    for (index, node) in element.children.iter().enumerate() {
        if let Node::Element(child) = node {
            path.push(index);
            out.push((path.clone(), child));
            descendants_with_paths(child, path, out);
            path.pop();
        }
    }
}

fn descendant_list(element: &Element) -> Vec<(Vec<usize>, &Element)> {
    let mut out = Vec::new();
    descendants_with_paths(element, &mut Vec::new(), &mut out);
    out
}

fn body_child_index(document: &Element) -> Option<usize> {
    dom::direct_child_index(document, "body")
}

fn run_is_bold(run: &Element) -> bool {
    run.element_children()
        .find(|child| child.local() == "rPr")
        .and_then(|rpr| rpr.element_children().find(|child| child.local() == "b"))
        .map(|bold| !matches!(attr_local(bold, "val"), Some("0" | "false" | "off")))
        .unwrap_or(false)
}

fn make_run_bold(run: &mut Element) {
    let rpr = dom::ensure_first_child(run, "rPr");
    let bold = dom::get_or_insert_ordered(rpr, "b", RPR_ORDER);
    bold.attrs.clear();
    bold.children.clear();
}

/// Büyük harfli başlık paragrafında (`{{adliye.buyuk}} CUMHURİYET BAŞSAVCILIĞI`)
/// tüm run'ları tutarlı kalın yapar.
fn normalize_agency_heading_bold(document: &mut Element) {
    let Some(body_index) = body_child_index(document) else {
        return;
    };
    let Some(Node::Element(body)) = document.children.get_mut(body_index) else {
        return;
    };
    for_each_outer_paragraph_mut(body, &mut |paragraph| {
        let text = paragraph.inner_text();
        let rest = strip_agency_tokens(&text);
        if rest.chars().any(|c| c.is_lowercase()) {
            return;
        }
        let normalized: String = rest.split_whitespace().collect::<Vec<_>>().join(" ");
        if !normalized.contains("CUMHURİYET BAŞSAVCILIĞI") {
            return;
        }
        let runs: Vec<&Element> = paragraph
            .element_children()
            .filter(|child| child.local() == "r")
            .collect();
        let has_bold_heading_run = runs
            .iter()
            .any(|run| run_is_bold(run) && run.inner_text().chars().any(|c| !c.is_whitespace()));
        if !has_bold_heading_run {
            return;
        }
        for node in &mut paragraph.children {
            if let Node::Element(run) = node {
                if run.local() == "r" && run.inner_text().chars().any(|c| !c.is_whitespace()) {
                    make_run_bold(run);
                }
            }
        }
    });
}

fn set_paragraph_left_aligned(paragraph: &mut Element) {
    let ppr = dom::ensure_first_child(paragraph, "pPr");
    let jc = dom::get_or_insert_ordered(ppr, "jc", P_ORDER);
    jc.attrs = vec![("w:val".to_string(), "left".to_string())];
    jc.children.clear();
}

fn jc_is_justified(jc: &Element) -> bool {
    matches!(
        attr_local(jc, "val"),
        Some(
            "both"
                | "distribute"
                | "distributeD"
                | "highKashida"
                | "lowKashida"
                | "mediumKashida"
                | "thaiDistribute"
        )
    )
}

/// Kısa ek süre dilekçesinde iki yana yaslı satırlardaki aşırı kelime açılmasını önler.
pub(crate) fn left_align_justified_body_paragraphs(document: &mut Element) {
    let Some(body_index) = body_child_index(document) else {
        return;
    };
    let Some(Node::Element(body)) = document.children.get_mut(body_index) else {
        return;
    };
    for_each_outer_paragraph_mut(body, &mut |paragraph| {
        if paragraph.inner_text().trim().is_empty() {
            return;
        }
        let justified = paragraph
            .element_children()
            .find(|child| child.local() == "pPr")
            .and_then(|ppr| ppr.element_children().find(|child| child.local() == "jc"))
            .map(jc_is_justified)
            .unwrap_or(false);
        if justified {
            set_paragraph_left_aligned(paragraph);
        }
    });
}

// ---------------------------------------------------------------------------
// Offer: attorney identity rows
// ---------------------------------------------------------------------------

/// Vekil teklifi: C bölümündeki kimlik satırlarını baro/sicil/adres satırlarına dönüştürür.
pub(crate) fn prepare_attorney_identity_rows(document: &mut Element) -> Result<(), String> {
    const MESSAGE: &str =
        "Vekil teklifi: şablonun C bölümündeki kimlik satırları tanınamadı. Mevcut belge korundu.";
    let identity_tokens = [
        "TARAF.TCKN",
        "TARAF.AD",
        "TARAF.BABA_ADI",
        "TARAF.ANNE_ADI",
        "TARAF.DOGUM_YERI",
        "TARAF.ADRES",
    ];

    let table_paths = dom::collect_descendant_paths(document, &|e| e.local() == "tbl");
    let mut found: HashMap<&str, Vec<(Vec<usize>, usize)>> = HashMap::new();
    let mut all_tokens: Vec<&str> = identity_tokens.to_vec();
    all_tokens.push("TARAF.DOGUM_TARIHI");
    for token in &all_tokens {
        found.insert(token, Vec::new());
    }
    for table_path in &table_paths {
        let Some(table) = dom::element_at_path(document, table_path) else {
            continue;
        };
        let rows: Vec<&Element> = table
            .element_children()
            .filter(|e| e.local() == "tr")
            .collect();
        for (row_idx, row) in rows.iter().enumerate() {
            let cells: Vec<&Element> = row
                .element_children()
                .filter(|e| e.local() == "tc")
                .collect();
            let names: HashSet<String> = cells
                .iter()
                .flat_map(|cell| token_names(&cell.inner_text()))
                .collect();
            for token in &all_tokens {
                if names.contains(*token) {
                    found
                        .get_mut(token)
                        .unwrap()
                        .push((table_path.clone(), row_idx));
                }
            }
        }
    }

    let mut identity = Vec::new();
    for token in identity_tokens {
        let mut matches = found.get(token).cloned().unwrap_or_default();
        if matches.len() != 1 {
            return Err(MESSAGE.to_string());
        }
        identity.push(matches.remove(0));
    }
    let birth_date = found.get("TARAF.DOGUM_TARIHI").cloned().unwrap_or_default();
    if birth_date.len() != 1 {
        return Err(MESSAGE.to_string());
    }
    let table_path = identity[0].0.clone();
    if identity.iter().any(|(path, _)| *path != table_path) {
        return Err(MESSAGE.to_string());
    }
    let row_indices: Vec<usize> = identity.iter().map(|(_, row)| *row).collect();
    if row_indices.windows(2).any(|pair| pair[1] != pair[0] + 1) {
        return Err(MESSAGE.to_string());
    }
    if birth_date[0] != identity[4] {
        return Err(MESSAGE.to_string());
    }

    let table =
        dom::element_at_path_mut(document, &table_path).ok_or_else(|| MESSAGE.to_string())?;
    let row_children: Vec<usize> = table
        .children
        .iter()
        .enumerate()
        .filter_map(|(i, n)| matches!(n, Node::Element(e) if e.local() == "tr").then_some(i))
        .collect();

    {
        let name_row = match &table.children[row_children[row_indices[1]]] {
            Node::Element(row) => row,
            _ => return Err(MESSAGE.to_string()),
        };
        let name_cell = name_row
            .element_children()
            .filter(|e| e.local() == "tc")
            .last()
            .ok_or_else(|| MESSAGE.to_string())?;
        let has_pair = name_cell
            .element_children()
            .filter(|e| e.local() == "p")
            .any(|p| {
                !find_token_pair_spans(&p.inner_text(), &[("taraf.ad", "taraf.soyad")]).is_empty()
            });
        if !has_pair {
            return Err(MESSAGE.to_string());
        }
    }

    // Baro satırı = Baba Adı satırı (identity[2]); adres satırı = Adres satırı (identity[5]).
    {
        let bar_row_idx = row_children[row_indices[2]];
        let row = match &mut table.children[bar_row_idx] {
            Node::Element(row) => row,
            _ => return Err(MESSAGE.to_string()),
        };
        let cell_indices: Vec<usize> = row
            .children
            .iter()
            .enumerate()
            .filter_map(|(i, n)| matches!(n, Node::Element(e) if e.local() == "tc").then_some(i))
            .collect();
        if cell_indices.len() < 3 {
            return Err(MESSAGE.to_string());
        }
        set_cell_paragraph_with_prefix(
            match &mut row.children[cell_indices[1]] {
                Node::Element(cell) => cell,
                _ => return Err(MESSAGE.to_string()),
            },
            "3.",
            "3. Baro ve Sicil Numarası",
        )
        .ok_or_else(|| MESSAGE.to_string())?;
        set_cell_paragraph_with_prefix(
            match &mut row.children[cell_indices[2]] {
                Node::Element(cell) => cell,
                _ => return Err(MESSAGE.to_string()),
            },
            "{{",
            "{{taraf.baro_sicil}}",
        )
        .ok_or_else(|| MESSAGE.to_string())?;
    }
    {
        let address_row_idx = row_children[row_indices[5]];
        let row = match &mut table.children[address_row_idx] {
            Node::Element(row) => row,
            _ => return Err(MESSAGE.to_string()),
        };
        let cell_indices: Vec<usize> = row
            .children
            .iter()
            .enumerate()
            .filter_map(|(i, n)| matches!(n, Node::Element(e) if e.local() == "tc").then_some(i))
            .collect();
        if cell_indices.len() < 2 {
            return Err(MESSAGE.to_string());
        }
        set_cell_paragraph_with_prefix(
            match &mut row.children[cell_indices[1]] {
                Node::Element(cell) => cell,
                _ => return Err(MESSAGE.to_string()),
            },
            "6.",
            "4. Adres ve İletişim Bilgileri",
        )
        .ok_or_else(|| MESSAGE.to_string())?;
    }

    let mut remove_rows = vec![row_children[row_indices[3]], row_children[row_indices[4]]];
    remove_rows.sort_unstable_by(|a, b| b.cmp(a));
    for idx in remove_rows {
        if idx < table.children.len() {
            table.children.remove(idx);
        }
    }
    Ok(())
}

fn set_cell_paragraph_with_prefix(cell: &mut Element, prefix: &str, value: &str) -> Option<()> {
    let idx = cell.children.iter().position(|n| {
        matches!(n, Node::Element(p) if p.local() == "p" && p.inner_text().trim_start().starts_with(prefix))
    })?;
    if let Node::Element(p) = &mut cell.children[idx] {
        set_paragraph_text(p, value);
        Some(())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Report: place line and performance items
// ---------------------------------------------------------------------------

fn is_report_place_line(text: &str) -> bool {
    tokens::turkish_lower(text).contains("raporun düzenlendiği yer")
}

/// Rapor şablonunda `{{rapor.yeri}}` alanının yalnızca rapor yeri satırında
/// tek sefer kullanıldığını doğrular.
pub(crate) fn prepare_report_place(document: &mut Element) -> Result<(), String> {
    let texts = all_paragraphs_text(document);
    let place_lines: Vec<&String> = texts.iter().filter(|text| is_report_place_line(text)).collect();
    let yeri_tokens: usize = texts
        .iter()
        .map(|text| {
            find_tokens(text)
                .into_iter()
                .filter(|(_, _, name)| name.eq_ignore_ascii_case("rapor.yeri"))
                .count()
        })
        .sum();
    if place_lines.is_empty() {
        return Err(
            "Rapor şablonunda rapor yeri satırı tanınamadı. Şablonu kontrol edin veya standart rapor şablonunu kullanın. Önceki rapor korundu."
                .to_string(),
        );
    }
    if place_lines.len() > 1 {
        return Err(
            "Rapor şablonunda birden fazla rapor yeri satırı bulundu. Şablonu kontrol edin. Önceki rapor korundu."
                .to_string(),
        );
    }
    let valid = yeri_tokens == 1
        && find_tokens(place_lines[0])
            .into_iter()
            .filter(|(_, _, name)| name.eq_ignore_ascii_case("rapor.yeri"))
            .count()
            == 1
        && !find_tokens(place_lines[0]).into_iter().any(|(_, _, name)| {
            name.eq_ignore_ascii_case("adliye.ad") || name.eq_ignore_ascii_case("adliye.buyuk")
        });
    if valid {
        return Ok(());
    }
    Err(
        "Rapor şablonundaki {{rapor.yeri}} alanı yalnız rapor yeri satırında bir kez kullanılmalıdır. Şablonu kontrol edin. Önceki rapor korundu."
            .to_string(),
    )
}

fn text_run_paragraph(text: &str, bold: bool) -> Element {
    let mut paragraph = w_el("p", &[]);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    for (index, line) in normalized.split('\n').enumerate() {
        let mut run = w_el("r", &[]);
        if bold {
            let rpr = dom::ensure_first_child(&mut run, "rPr");
            let bold_el = dom::get_or_insert_ordered(rpr, "b", RPR_ORDER);
            bold_el.attrs.clear();
            bold_el.children.clear();
        }
        if index > 0 {
            run.children.push(Node::Element(w_el("br", &[])));
        }
        let mut text_el = w_el("t", &[("xml:space", "preserve")]);
        text_el.children.push(Node::Text(line.to_string()));
        run.children.push(Node::Element(text_el));
        paragraph.children.push(Node::Element(run));
    }
    paragraph
}

const PERFORMANCE_ANCHOR_ATTR: &str = "data-uzlastirma-imza-dayanagi";

pub(crate) fn has_signature_heading(element: &Element) -> bool {
    if element.local() == "p" {
        let text = tokens::turkish_lower(element.inner_text().trim());
        return text == "imzalar" || text.starts_with("imzalar ");
    }
    element.element_children().any(has_signature_heading)
}

pub(crate) fn mark_performance_anchor(document: &mut Element) -> Result<(), String> {
    let Some(body_index) = body_child_index(document) else {
        return Err(
            "Rapor şablonunun gövdesi tanınamadı. Edimler güvenle eklenemedi. Önceki rapor korundu."
                .to_string(),
        );
    };
    let Some(Node::Element(body)) = document.children.get_mut(body_index) else {
        return Err(
            "Rapor şablonunun gövdesi tanınamadı. Edimler güvenle eklenemedi. Önceki rapor korundu."
                .to_string(),
        );
    };
    let Some(anchor) = body.children.iter().position(|node| match node {
        Node::Element(child) => has_signature_heading(child),
        _ => false,
    }) else {
        return Err(
            "Rapor şablonunda imza bölümü tanınamadı. Edimler güvenle eklenemedi. Önceki rapor korundu."
                .to_string(),
        );
    };
    if let Node::Element(child) = &mut body.children[anchor] {
        child.set_attr(PERFORMANCE_ANCHOR_ATTR, "1");
    }
    Ok(())
}

pub(crate) fn insert_performance_items(
    document: &mut Element,
    items: &[PerformanceItem],
) -> Result<(), String> {
    let lines = performance_item_lines(items);
    if lines.is_empty() {
        return Ok(());
    }
    let Some(body_index) = body_child_index(document) else {
        return Err(
            "Rapor şablonunun gövdesi tanınamadı. Edimler güvenle eklenemedi. Önceki rapor korundu."
                .to_string(),
        );
    };
    let Some(Node::Element(body)) = document.children.get_mut(body_index) else {
        return Err(
            "Rapor şablonunun gövdesi tanınamadı. Edimler güvenle eklenemedi. Önceki rapor korundu."
                .to_string(),
        );
    };
    let anchor = body.children.iter().position(|node| match node {
        Node::Element(child) => child.attr(PERFORMANCE_ANCHOR_ATTR).is_some(),
        _ => false,
    });
    let Some(anchor) = anchor else {
        return Err(
            "Rapor şablonunda imza bölümü tanınamadı. Edimler güvenle eklenemedi. Önceki rapor korundu."
                .to_string(),
        );
    };
    if let Node::Element(child) = &mut body.children[anchor] {
        child.attrs.retain(|(key, _)| key != PERFORMANCE_ANCHOR_ATTR);
    }
    let heading = text_run_paragraph("Uzlaştırma Kapsamında Belirlenen Edimler", true);
    body.children.insert(anchor, Node::Element(heading));
    for (offset, line) in lines.iter().enumerate() {
        body.children.insert(
            anchor + 1 + offset,
            Node::Element(text_run_paragraph(line, false)),
        );
    }
    Ok(())
}

/// Anlatımdaki her satırı ayrı paragraf yapar. Tek paragraf içindeki satır sonları iki yana
/// yaslı metinde son satırı sayfa boyunca açıyordu; boş satırlar da Word'de silinemiyordu.
pub(crate) fn split_report_narrative(document: &mut Element, values: &mut Tokens) {
    const TOKEN: &str = "rapor.anlatim";
    let text = tokens::get(values, TOKEN)
        .unwrap_or_default()
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let lines: Vec<&str> = text.trim().split('\n').map(str::trim_end).collect();
    if lines.len() < 2 {
        return;
    }
    let Some(body_index) = body_child_index(document) else {
        return;
    };
    let Some(Node::Element(body)) = document.children.get_mut(body_index) else {
        return;
    };
    let Some(position) = body.children.iter().position(|node| match node {
        Node::Element(paragraph) if paragraph.local() == "p" => {
            let content = paragraph.inner_text();
            let content = content.trim();
            match_token_at(content, 0, TOKEN, true) == Some(content.len())
        }
        _ => false,
    }) else {
        return;
    };
    let Node::Element(prototype) = body.children.remove(position) else {
        return;
    };
    let run_properties = prototype
        .descendants_local("r")
        .first()
        .and_then(|run| run.element_children().find(|child| child.local() == "rPr"))
        .cloned();
    for (index, line) in lines.iter().enumerate() {
        let mut paragraph = prototype.clone();
        if index + 1 < lines.len() {
            set_space_after(&mut paragraph, 0);
        }
        if line.is_empty() {
            paragraph
                .children
                .retain(|node| matches!(node, Node::Element(child) if child.local() == "pPr"));
            if let Some(source) = &run_properties {
                // Boş satırın yüksekliği, metnin yazı boyutuyla aynı kalır.
                let ppr = dom::ensure_first_child(&mut paragraph, "pPr");
                let mark = dom::get_or_insert_ordered(ppr, "rPr", P_ORDER);
                mark.children = source.children.clone();
            }
        } else {
            let key = format!("{TOKEN}_{index}");
            set_paragraph_text(&mut paragraph, &format!("{{{{{key}}}}}"));
            tokens::insert(values, &key, line);
        }
        body.children.insert(position + index, Node::Element(paragraph));
    }
}

// ---------------------------------------------------------------------------
// Report: extension summary alignment / court label / party tables / signatures
// ---------------------------------------------------------------------------

pub(crate) fn align_extension_summary(document: &mut Element) {
    let Some(body_index) = body_child_index(document) else {
        return;
    };
    let body = match &mut document.children[body_index] {
        Node::Element(body) => body,
        _ => return,
    };
    for_each_outer_paragraph_mut(body, &mut |paragraph| {
        let text = paragraph.inner_text();
        if !token_names(&text).iter().any(|t| t == "DOSYA.EK_SURE") {
            return;
        }
        let Some(label_end) = extension_summary_label_end(&text) else {
            return;
        };
        let rest = &text[label_end..];
        let Some(colon_rel) = rest.find(':') else {
            return;
        };
        if !rest[..colon_rel].trim().is_empty() {
            return;
        }
        replace_range_in_paragraph(paragraph, 0, label_end, "Ek süre");
        let descendants = descendant_list(paragraph);
        let mut colon_found = false;
        let mut tabs_before: Vec<Vec<usize>> = Vec::new();
        for (path, element) in &descendants {
            if element.local() == "t" && element.inner_text().contains(':') {
                colon_found = true;
                break;
            }
            if is_tab_char(element) {
                tabs_before.push(path.clone());
            }
        }
        if !colon_found || tabs_before.len() != 3 {
            return;
        }
        let has_tabs_property = paragraph
            .element_children()
            .find(|e| e.local() == "pPr")
            .map(|p| p.element_children().any(|c| c.local() == "tabs"))
            .unwrap_or(false);
        if has_tabs_property {
            return;
        }
        dom::remove_paths(paragraph, &tabs_before[..2]);
        let ppr = dom::ensure_first_child(paragraph, "pPr");
        let tabs = dom::get_or_insert_ordered(ppr, "tabs", P_ORDER);
        tabs.children = vec![Node::Element(w_el(
            "tab",
            &[("w:val", "left"), ("w:pos", "5050")],
        ))];
    });
}

pub(crate) fn apply_court_number_label(document: &mut Element) {
    let Some(body_index) = body_child_index(document) else {
        return;
    };
    let body = match &mut document.children[body_index] {
        Node::Element(body) => body,
        _ => return,
    };
    for_each_outer_paragraph_mut(body, &mut |paragraph| {
        let (text, _) = paragraph_text_and_nodes(paragraph);
        let Some(end) = court_field_label_end(&text) else {
            return;
        };
        if !token_names(&text).iter().any(|t| t == "DOSYA.ESAS_NO") {
            return;
        }
        let has_tab_stops = paragraph
            .element_children()
            .find(|e| e.local() == "pPr")
            .and_then(|ppr| ppr.element_children().find(|c| c.local() == "tabs"))
            .is_some();
        let has_tab_char = !dom::collect_descendant_paths(paragraph, &is_tab_char).is_empty();
        if has_tab_stops && has_tab_char {
            if let Some(colon_pos) = text[..end].find(':') {
                replace_range_in_paragraph(paragraph, 0, colon_pos, "Mahkeme Adı ve Esası");
                return;
            }
        }
        replace_range_in_paragraph(paragraph, 0, end, COURT_LABEL);
        let descendants = descendant_list(paragraph);
        let Some(first_text_pos) = descendants.iter().position(|(_, e)| e.local() == "t") else {
            return;
        };
        let tabs_after: Vec<Vec<usize>> = descendants
            .iter()
            .skip(first_text_pos)
            .filter(|(_, e)| is_tab_char(e))
            .map(|(path, _)| path.clone())
            .collect();
        dom::remove_paths(paragraph, &tabs_after);
    });
}

/// Word'de silinip çoğaltılabilen boş satır. Çizgi taşıyan boş paragraflar ayraçtır, boşluk sayılmaz.
pub(crate) fn is_gap_line(paragraph: &Element) -> bool {
    paragraph.local() == "p"
        && is_plain_spacer(paragraph)
        && !paragraph
            .element_children()
            .filter(|child| child.local() == "pPr")
            .any(|ppr| ppr.element_children().any(|child| child.local() == "pBdr"))
}

pub(crate) fn set_space_after(paragraph: &mut Element, twips: i32) {
    let ppr = dom::ensure_first_child(paragraph, "pPr");
    dom::get_or_insert_ordered(ppr, "spacing", P_ORDER).set_attr("w:after", &twips.to_string());
}

fn is_plain_spacer(paragraph: &Element) -> bool {
    if !paragraph.inner_text().trim().is_empty() {
        return false;
    }
    let has_page_break = paragraph
        .element_children()
        .find(|e| e.local() == "pPr")
        .map(|p| p.element_children().any(|c| c.local() == "pageBreakBefore"))
        .unwrap_or(false);
    if has_page_break {
        return false;
    }
    fn allowed(element: &Element, within_properties: bool) -> bool {
        for child in element.element_children() {
            let local = child.local();
            if within_properties {
                if !allowed(child, true) {
                    return false;
                }
            } else if local == "pPr" || local == "rPr" {
                if !allowed(child, true) {
                    return false;
                }
            } else if local == "r" || local == "t" {
                if !allowed(child, false) {
                    return false;
                }
            } else {
                return false;
            }
        }
        true
    }
    allowed(paragraph, false)
}

fn for_each_cell_mut(element: &mut Element, callback: &mut dyn FnMut(&mut Element)) {
    let children = std::mem::take(&mut element.children);
    let mut kept = Vec::with_capacity(children.len());
    for mut node in children {
        if let Node::Element(child) = &mut node {
            if child.local() == "tc" {
                callback(child);
            }
            for_each_cell_mut(child, callback);
        }
        kept.push(node);
    }
    element.children = kept;
}

fn extend_party_heading_underline_in_cell(
    cell: &mut Element,
    paragraph_index: usize,
    template_width: i32,
) {
    let width_ok = cell
        .element_children()
        .find(|e| e.local() == "tcPr")
        .and_then(|p| p.element_children().find(|e| e.local() == "tcW"))
        .map(|tcw| {
            let kind = attr_local(tcw, "type").unwrap_or("");
            let width = attr_local(tcw, "w").and_then(|w| w.trim().parse::<i32>().ok());
            kind == "dxa" && width == Some(template_width)
        })
        .unwrap_or(false);
    if !width_ok {
        return;
    }
    if let Some(Node::Element(paragraph)) = cell.children.get_mut(paragraph_index) {
        extend_party_heading_underline(paragraph, template_width);
    }
}

fn has_nonempty_text(run: &Element) -> bool {
    run.descendants_local("t")
        .iter()
        .any(|t| !t.inner_text().is_empty())
}

fn last_label_run_path(paragraph: &Element) -> Option<Vec<usize>> {
    let mut result = None;
    fn walk(element: &Element, path: &mut Vec<usize>, result: &mut Option<Vec<usize>>) {
        if element.local() == "r" && has_nonempty_text(element) {
            *result = Some(path.clone());
        }
        for (index, child) in element.children.iter().enumerate() {
            if let Node::Element(child) = child {
                path.push(index);
                walk(child, path, result);
                path.pop();
            }
        }
    }
    walk(paragraph, &mut Vec::new(), &mut result);
    result
}

fn extend_party_heading_underline(paragraph: &mut Element, width: i32) {
    let existing = paragraph.element_children().find(|e| e.local() == "pPr");
    if let Some(ppr) = existing {
        if ppr
            .element_children()
            .any(|c| c.local() == "tabs" || c.local() == "pBdr")
        {
            return;
        }
    }
    let Some(run_path) = last_label_run_path(paragraph) else {
        return;
    };
    let underlined = dom::element_at_path(paragraph, &run_path)
        .and_then(|run| run.element_children().find(|e| e.local() == "rPr"))
        .and_then(|rpr| rpr.element_children().find(|e| e.local() == "u"))
        .and_then(|u| attr_local(u, "val"))
        .map(|v| v == "single")
        .unwrap_or(false);
    if !underlined {
        return;
    }
    {
        let ppr = dom::ensure_first_child(paragraph, "pPr");
        let tabs = dom::get_or_insert_ordered(ppr, "tabs", P_ORDER);
        tabs.children = vec![Node::Element(w_el(
            "tab",
            &[("w:val", "left"), ("w:pos", &(width - 240).to_string())],
        ))];
    }
    if let Some(run) = dom::element_at_path_mut(paragraph, &run_path) {
        run.children.push(Node::Element(Element::new("w:tab")));
    }
}

fn process_heading_paragraphs_in_clone(clone: &mut Element, details: bool) {
    for_each_cell_mut(clone, &mut |cell| {
        let paragraph_indices: Vec<usize> = cell
            .children
            .iter()
            .enumerate()
            .filter_map(|(i, n)| matches!(n, Node::Element(p) if p.local() == "p").then_some(i))
            .collect();
        for pi in paragraph_indices {
            let (is_heading, trimmed) = match &cell.children[pi] {
                Node::Element(p) => {
                    let trimmed = p.inner_text().trim().to_string();
                    (
                        trimmed.eq_ignore_ascii_case("{{taraf.sifat}}")
                            || trimmed.eq_ignore_ascii_case("{{taraf2.sifat}}"),
                        trimmed,
                    )
                }
                _ => (false, String::new()),
            };
            if !is_heading {
                continue;
            }
            if let Node::Element(p) = &mut cell.children[pi] {
                set_paragraph_text(p, &trimmed);
                let tabs = dom::collect_descendant_paths(p, &is_tab_char);
                dom::remove_paths(p, &tabs);
            }
            let non_spacers = cell
                .element_children()
                .filter(|c| c.local() == "p" && !is_plain_spacer(c))
                .count();
            if non_spacers == 1 {
                let spacers: Vec<Vec<usize>> = cell
                    .children
                    .iter()
                    .enumerate()
                    .filter_map(|(i, n)| match n {
                        Node::Element(p) if p.local() == "p" && is_plain_spacer(p) => Some(vec![i]),
                        _ => None,
                    })
                    .collect();
                dom::remove_paths(cell, &spacers);
            }
            if details {
                let current = cell.children.iter().position(|n| {
                    matches!(n, Node::Element(p) if p.local() == "p" && p.inner_text().trim() == trimmed)
                });
                if let Some(index) = current {
                    extend_party_heading_underline_in_cell(cell, index, 5070);
                }
            }
        }
    });
}

fn align_attorney_detail(table: &mut Element) {
    for_each_outer_paragraph_mut(table, &mut |paragraph| {
        let text = paragraph.inner_text();
        if text.trim_start().starts_with(':')
            && token_names(&text).iter().any(|t| t == "TARAF.AD_SOYAD")
        {
            let ppr = dom::ensure_first_child(paragraph, "pPr");
            if !ppr.element_children().any(|c| c.local() == "ind") {
                let ind = dom::get_or_insert_ordered(ppr, "ind", P_ORDER);
                ind.attrs.push(("w:left".to_string(), "120".to_string()));
                ind.attrs.push(("w:hanging".to_string(), "120".to_string()));
            }
        }
    });
}

fn is_party_token_table(table: &Element) -> bool {
    token_names(&table.inner_text())
        .iter()
        .any(|t| t == "TARAF.AD" || t == "TARAF2.AD")
}

/// Örnek taraf tablolarını dosya tarafları kadar çoğaltır (`{{taraf_0.*}}`, `{{taraf_1.*}}`, ...)
/// ve imza tablosunu hizalar.
pub(crate) fn expand_report_parties(
    document: &mut Element,
    case_id: Uuid,
    parties: &[Party],
    values: &mut Tokens,
) {
    let Some(body_index) = body_child_index(document) else {
        return;
    };
    let body = match &mut document.children[body_index] {
        Node::Element(body) => body,
        _ => return,
    };

    let represented: HashSet<Uuid> = LegalRepresentation::resolve(case_id, parties)
        .into_iter()
        .map(|pair| pair.represented_party.id)
        .collect();
    let attorney_clients: HashMap<Uuid, Option<Party>> = parties
        .iter()
        .filter(|p| p.case_id == case_id && p.role_code == PartyRoleCode::Vekil)
        .map(|p| (p.id, AttorneyRepresentation::resolve(p, parties)))
        .collect();

    for details in [true, false] {
        let group_indices: Vec<usize> = body
            .children
            .iter()
            .enumerate()
            .filter_map(|(index, node)| match node {
                Node::Element(table)
                    if table.local() == "tbl"
                        && is_party_token_table(table)
                        && (token_names(&table.inner_text())
                            .iter()
                            .any(|t| t == "TARAF.ADRES" || t == "TARAF2.ADRES")
                            == details) =>
                {
                    Some(index)
                }
                _ => None,
            })
            .collect();
        if group_indices.is_empty() {
            continue;
        }
        let prototype = match &body.children[group_indices[0]] {
            Node::Element(table) => table.clone(),
            _ => continue,
        };
        let mut clones: Vec<Element> = Vec::new();
        for (index, party) in parties.iter().enumerate() {
            if !details && represented.contains(&party.id) {
                continue;
            }
            let mut clone = prototype.clone();
            if details {
                let properties = dom::ensure_first_child(&mut clone, "tblPr");
                let layout = dom::get_or_insert_ordered(properties, "tblLayout", TBL_ORDER);
                layout.set_attr("w:type", "fixed");
            }
            process_heading_paragraphs_in_clone(&mut clone, details);

            let prefix = format!("taraf_{index}");
            let mut party_values = Tokens::new();
            TokenMap::add_party(&mut party_values, &prefix, Some(party));
            if let Some(Some(client)) = attorney_clients.get(&party.id) {
                let display_name = tokens::name_with_representation(party, Some(client), "Vekili");
                let count = rewrite_paragraphs_with(&mut clone, |text| {
                    find_token_pair_spans(
                        text,
                        &[("taraf2.ad", "taraf2.soyad"), ("taraf.ad", "taraf.soyad")],
                    )
                    .into_iter()
                    .map(|(s, e)| (s, e, "{{taraf.ad_soyad}}".to_string()))
                    .collect()
                });
                if count > 0 {
                    tokens::insert(&mut party_values, &format!("{prefix}.ad_soyad"), &display_name);
                    if details && display_name.contains('\n') {
                        align_attorney_detail(&mut clone);
                    }
                } else if let Some(line_break) = display_name.find('\n') {
                    let key = format!("{prefix}.soyad");
                    let current = tokens::get(&party_values, &key).unwrap_or("").to_string();
                    tokens::insert(
                        &mut party_values,
                        &key,
                        &(current + &display_name[line_break..]),
                    );
                }
            }

            let mut remap = Tokens::new();
            let keys: Vec<String> = party_values.keys().cloned().collect();
            for key in &keys {
                if let Some(value) = party_values.get(key) {
                    tokens::insert(values, key, value);
                }
                if let Some(pos) = key.find('.') {
                    let field = key[pos + 1..].to_ascii_lowercase();
                    let target = format!("{{{{{prefix}.{field}}}}}");
                    tokens::insert(&mut remap, &format!("taraf.{field}"), &target);
                    tokens::insert(&mut remap, &format!("taraf2.{field}"), &target);
                }
            }
            let mut ignored = Vec::new();
            crate::service::replace_all_tokens_public(&mut clone, &remap, &mut ignored);
            clones.push(clone);
        }

        let insert_pos = group_indices[0];
        let clone_count = clones.len();
        for (offset, clone) in clones.into_iter().enumerate() {
            body.children
                .insert(insert_pos + offset, Node::Element(clone));
        }
        let shifted: Vec<usize> = group_indices.iter().map(|i| i + clone_count).collect();
        let mut remove_set: HashSet<usize> = shifted.iter().copied().collect();
        for pair in shifted.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let mut k = a + 1;
            let mut spacers = Vec::new();
            while k < b {
                if let Node::Element(el) = &body.children[k] {
                    if el.local() == "p" && is_plain_spacer(el) {
                        spacers.push(k);
                        k += 1;
                        continue;
                    }
                }
                break;
            }
            if k == b {
                remove_set.extend(spacers);
            }
        }
        let mut sorted: Vec<usize> = remove_set.into_iter().collect();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        for index in sorted {
            if index < body.children.len() {
                body.children.remove(index);
            }
        }
    }

    let has_attorney_names = attorney_clients.values().any(|client| client.is_some());
    normalize_signature_table(body, has_attorney_names);
}

fn analyze_signature_table(
    table: &Element,
    widths: &Option<Vec<String>>,
) -> Option<(Vec<String>, bool)> {
    let rows: Vec<&Element> = table.element_children().filter(|e| e.local() == "tr").collect();
    if rows.len() != 1 {
        return None;
    }
    let grid: Vec<String> = table
        .element_children()
        .find(|e| e.local() == "tblGrid")?
        .element_children()
        .filter(|e| e.local() == "gridCol")
        .map(|c| attr_local(c, "w").unwrap_or("").to_string())
        .collect();
    if grid.len() != 3
        || grid
            .iter()
            .any(|w| w.trim().parse::<i32>().map(|n| n <= 0).unwrap_or(true))
    {
        return None;
    }
    if let Some(previous) = widths {
        if previous != &grid {
            return None;
        }
    }
    let cells: Vec<&Element> = rows[0].element_children().filter(|e| e.local() == "tc").collect();
    if cells.len() != 3 {
        return None;
    }
    for cell in &cells {
        let paragraphs = cell.element_children().filter(|e| e.local() == "p").count();
        if paragraphs != 1 {
            return None;
        }
        if cell
            .element_children()
            .any(|e| e.local() != "tcPr" && e.local() != "p")
        {
            return None;
        }
        if !dom::collect_descendant_paths(cell, &|e| e.local() == "br").is_empty() {
            return None;
        }
        if let Some(tcpr) = cell.element_children().find(|e| e.local() == "tcPr") {
            if tcpr
                .element_children()
                .any(|c| matches!(c.local(), "gridSpan" | "hMerge" | "vMerge" | "tcMar"))
            {
                return None;
            }
        }
    }
    let dots = cells[2].inner_text();
    let dots = dots.trim();
    if dots.chars().count() < 4 || !dots.chars().all(|c| c == '.') {
        return None;
    }
    let role = cells[0].inner_text();
    let role = role.trim();
    let mediator_row = role == "Uzlaştırmacı"
        && cells[1]
            .inner_text()
            .trim()
            .eq_ignore_ascii_case("{{uzlastirmaci.ad_soyad}}");
    if !mediator_row && !is_party_signature_role(role) {
        return None;
    }
    Some((grid, mediator_row))
}

fn normalize_signature_table(body: &mut Element, has_attorney_names: bool) {
    let Some(heading_idx) = body.children.iter().position(|n| {
        matches!(n, Node::Element(p) if p.local() == "p" && p.inner_text().trim() == "İmzalar")
    }) else {
        return;
    };

    let mut entries: Vec<usize> = Vec::new();
    let mut spacers: Vec<usize> = Vec::new();
    let mut pending: Vec<usize> = Vec::new();
    // Şablonda imza tabloları arasında duran boş satırlar; her imzanın altında yinelenir.
    let mut gap: Vec<Node> = Vec::new();
    let mut widths: Option<Vec<String>> = None;
    let mut mediator_found = false;

    for idx in (heading_idx + 1)..body.children.len() {
        let Some(Node::Element(element)) = body.children.get(idx) else {
            continue;
        };
        match element.local() {
            "p" => {
                if is_plain_spacer(element) {
                    if !entries.is_empty() {
                        pending.push(idx);
                    }
                    continue;
                }
                return;
            }
            "tbl" => {
                let Some((grid, mediator_row)) = analyze_signature_table(element, &widths) else {
                    return;
                };
                widths = Some(grid);
                entries.push(idx);
                if pending.len() > gap.len() {
                    gap = pending.iter().map(|index| body.children[*index].clone()).collect();
                }
                spacers.extend(pending.drain(..));
                if mediator_row {
                    mediator_found = true;
                    break;
                }
            }
            _ => return,
        }
    }
    if !mediator_found || entries.is_empty() {
        return;
    }
    let signature_idx = entries[0];
    let source_indices: Vec<usize> = entries[1..].to_vec();
    let layout_spec: Option<([&'static str; 3], &'static str, bool)> = match widths.as_deref() {
        Some([a, b, c]) if a == "3200" && b == "3496" && c == "3496" => Some((
            if has_attorney_names {
                ["4700", "3596", "1896"]
            } else {
                ["4700", "3296", "2196"]
            },
            "10192",
            true,
        )),
        Some([a, b, c]) if a == "3800" && b == "3838" && c == "2000" => Some((
            if has_attorney_names {
                ["3800", "3938", "1900"]
            } else {
                ["3800", "3838", "2000"]
            },
            "9638",
            false,
        )),
        _ => None,
    };
    let line_gaps = !gap.is_empty() && matches!(layout_spec, Some((_, _, false)));

    for &source_idx in &source_indices {
        let row_node = match &mut body.children[source_idx] {
            Node::Element(table) => {
                let position = table
                    .children
                    .iter()
                    .position(|n| matches!(n, Node::Element(e) if e.local() == "tr"));
                position.map(|p| table.children.remove(p))
            }
            _ => None,
        };
        if let Some(row) = row_node {
            if let Node::Element(signature) = &mut body.children[signature_idx] {
                signature.children.push(row);
            }
        }
    }

    if let Some(Node::Element(signature)) = body.children.get_mut(signature_idx) {
        let tbl_pr = dom::ensure_first_child(signature, "tblPr");
        let layout = dom::get_or_insert_ordered(tbl_pr, "tblLayout", TBL_ORDER);
        layout.attrs = vec![("w:type".to_string(), "fixed".to_string())];
        layout.children.clear();
        if let Some((wider_grid, total_w, _)) = layout_spec {
            let tbl_w = dom::get_or_insert_ordered(tbl_pr, "tblW", TBL_ORDER);
            tbl_w.attrs = vec![
                ("w:w".to_string(), total_w.to_string()),
                ("w:type".to_string(), "dxa".to_string()),
            ];
            tbl_w.children.clear();
            if let Some(grid_el) = signature
                .element_children_mut()
                .find(|e| e.local() == "tblGrid")
            {
                for (i, column) in grid_el
                    .children
                    .iter_mut()
                    .filter(|n| matches!(n, Node::Element(e) if e.local() == "gridCol"))
                    .enumerate()
                {
                    if i < 3 {
                        if let Node::Element(col) = column {
                            col.set_attr("w:w", wider_grid[i]);
                        }
                    }
                }
            }
        }
    }
    {
        let signature = match &mut body.children[signature_idx] {
            Node::Element(table) => table,
            _ => return,
        };
        let row_child_indices: Vec<usize> = signature
            .children
            .iter()
            .enumerate()
            .filter_map(|(i, n)| matches!(n, Node::Element(e) if e.local() == "tr").then_some(i))
            .collect();
        let last_row_child_idx = row_child_indices.last().copied();
        for row_child_idx in row_child_indices {
            let keep_with_next = Some(row_child_idx) != last_row_child_idx;
            let row = match &mut signature.children[row_child_idx] {
                Node::Element(row) => row,
                _ => continue,
            };
            let tr_pr = dom::ensure_first_child(row, "trPr");
            let cant_split = dom::get_or_insert_ordered(tr_pr, "cantSplit", TR_ORDER);
            cant_split.children.clear();
            remove_attr_local(cant_split, "val");
            let height = dom::get_or_insert_ordered(tr_pr, "trHeight", TR_ORDER);
            let row_height = if line_gaps {
                "380"
            } else if matches!(layout_spec, Some((_, _, false))) {
                "880"
            } else {
                "480"
            };
            height.attrs = vec![
                ("w:val".to_string(), row_height.to_string()),
                ("w:hRule".to_string(), "atLeast".to_string()),
            ];
            height.children.clear();
            let cell_indices: Vec<usize> = row
                .children
                .iter()
                .enumerate()
                .filter_map(|(i, n)| matches!(n, Node::Element(e) if e.local() == "tc").then_some(i))
                .collect();
            let mut column: usize = 0;
            for cell_index in cell_indices {
                let cell = match &mut row.children[cell_index] {
                    Node::Element(cell) => cell,
                    _ => continue,
                };
                let tc_pr = dom::ensure_first_child(cell, "tcPr");
                if let Some((wider_grid, _, _)) = layout_spec {
                    let tc_w = dom::get_or_insert_ordered(tc_pr, "tcW", TC_ORDER);
                    tc_w.attrs = vec![
                        ("w:w".to_string(), wider_grid[column].to_string()),
                        ("w:type".to_string(), "dxa".to_string()),
                    ];
                    tc_w.children.clear();
                    column += 1;
                }
                let (top_mar, bottom_mar) = match layout_spec {
                    Some((_, _, false)) if line_gaps => ("60", "60"),
                    Some((_, _, false)) => ("160", "280"),
                    Some((_, _, true)) => ("100", "100"),
                    None => ("64", "64"),
                };
                let tc_mar = dom::get_or_insert_ordered(tc_pr, "tcMar", TC_ORDER);
                tc_mar.attrs.clear();
                tc_mar.children = vec![
                    Node::Element(w_el("top", &[("w:w", top_mar), ("w:type", "dxa")])),
                    Node::Element(w_el("bottom", &[("w:w", bottom_mar), ("w:type", "dxa")])),
                ];
                let paragraph_index = cell
                    .children
                    .iter()
                    .position(|n| matches!(n, Node::Element(p) if p.local() == "p"));
                let Some(paragraph_index) = paragraph_index else {
                    continue;
                };
                let cell_text = match &cell.children[paragraph_index] {
                    Node::Element(p) => p.inner_text(),
                    _ => String::new(),
                };
                if cell_text != cell_text.trim() {
                    if let Node::Element(p) = &mut cell.children[paragraph_index] {
                        set_paragraph_text(p, cell_text.trim());
                    }
                }
                if let Node::Element(p) = &mut cell.children[paragraph_index] {
                    let tabs = dom::collect_descendant_paths(p, &is_tab_char);
                    dom::remove_paths(p, &tabs);
                }
                if matches!(layout_spec, Some((_, _, true))) && column == 1 {
                    extend_party_heading_underline_in_cell(cell, paragraph_index, 4700);
                }
                if keep_with_next {
                    for child in &mut cell.children {
                        if let Node::Element(paragraph) = child {
                            if paragraph.local() == "p" {
                                let paragraph_pr = dom::ensure_first_child(paragraph, "pPr");
                                let keep_next =
                                    dom::get_or_insert_ordered(paragraph_pr, "keepNext", P_ORDER);
                                keep_next.attrs.clear();
                                keep_next.children.clear();
                            }
                        }
                    }
                }
            }
        }
    }

    if line_gaps {
        if let Node::Element(signature) = &mut body.children[signature_idx] {
            insert_signature_gaps(signature, &gap);
        }
    }

    let mut heading_row = Element::new("w:tr");
    let tr_pr = dom::ensure_first_child(&mut heading_row, "trPr");
    dom::get_or_insert_ordered(tr_pr, "cantSplit", TR_ORDER);
    let mut cell = Element::new("w:tc");
    let cell_pr = dom::ensure_first_child(&mut cell, "tcPr");
    dom::get_or_insert_ordered(cell_pr, "gridSpan", TC_ORDER).set_attr("w:val", "3");
    let margins = dom::get_or_insert_ordered(cell_pr, "tcMar", TC_ORDER);
    for edge in ["top", "left", "bottom", "right"] {
        margins.children.push(Node::Element(w_el(
            edge,
            &[("w:w", "0"), ("w:type", "dxa")],
        )));
    }
    for node in &body.children[heading_idx..signature_idx] {
        if let Node::Element(paragraph) = node {
            let mut paragraph = paragraph.clone();
            let properties = dom::ensure_first_child(&mut paragraph, "pPr");
            let keep_next = dom::get_or_insert_ordered(properties, "keepNext", P_ORDER);
            keep_next.attrs.clear();
            keep_next.children.clear();
            cell.children.push(Node::Element(paragraph));
        }
    }
    heading_row.children.push(Node::Element(cell));
    if let Node::Element(signature) = &mut body.children[signature_idx] {
        if let Some(row) = dom::direct_child_index(signature, "tr") {
            signature.children.insert(row, Node::Element(heading_row));
        }
    }
    let mut remove_set: Vec<usize> = (heading_idx..signature_idx)
        .chain(source_indices)
        .chain(spacers)
        .collect();
    remove_set.sort_unstable();
    remove_set.dedup();
    remove_set.sort_unstable_by(|a, b| b.cmp(a));
    for index in remove_set {
        if index < body.children.len() {
            body.children.remove(index);
        }
    }
}

/// İmza satırlarının arasına, içinde yalnız boş satırlar bulunan birleşik bir satır koyar.
/// Boşluk satır yüksekliğinde veya hücre payında olsaydı Word'de silerek daraltılamazdı.
fn insert_signature_gaps(signature: &mut Element, gap: &[Node]) {
    let mut cell = Element::new("w:tc");
    let cell_pr = dom::ensure_first_child(&mut cell, "tcPr");
    dom::get_or_insert_ordered(cell_pr, "gridSpan", TC_ORDER).set_attr("w:val", "3");
    let margins = dom::get_or_insert_ordered(cell_pr, "tcMar", TC_ORDER);
    for edge in ["top", "bottom"] {
        margins.children.push(Node::Element(w_el(edge, &[("w:w", "0"), ("w:type", "dxa")])));
    }
    for node in gap {
        let mut node = node.clone();
        if let Node::Element(paragraph) = &mut node {
            let properties = dom::ensure_first_child(paragraph, "pPr");
            dom::get_or_insert_ordered(properties, "keepNext", P_ORDER);
        }
        cell.children.push(node);
    }
    let mut row = Element::new("w:tr");
    let row_pr = dom::ensure_first_child(&mut row, "trPr");
    dom::get_or_insert_ordered(row_pr, "cantSplit", TR_ORDER);
    row.children.push(Node::Element(cell));

    let rows: Vec<usize> = signature
        .children
        .iter()
        .enumerate()
        .filter_map(|(i, n)| matches!(n, Node::Element(e) if e.local() == "tr").then_some(i))
        .collect();
    for index in rows.into_iter().skip(1).rev() {
        signature.children.insert(index, Node::Element(row.clone()));
    }
}

// ---------------------------------------------------------------------------
// Supplementary documents
// ---------------------------------------------------------------------------

pub(crate) fn prepare_supplementary(
    document: &mut Element,
    doc_type: SupplementaryDocumentType,
    file: &CaseFile,
    parties: &[Party],
    values: &mut Tokens,
) -> Result<(), String> {
    const UNRECOGNIZED: &str =
        "Ek belge şablonunun ilgili alanı tanınamadı. Önceki belge korundu.";
    let present = present_tokens(document);
    let mut required = vec![
        "ADLIYE.BUYUK",
        "DOSYA.UZLASTIRMA_NO",
        "TARAF.AD",
        "TARAF.SOYAD",
        "UZLASTIRMACI.AD_SOYAD",
    ];
    if doc_type != SupplementaryDocumentType::Rogatory {
        required.push("DOSYA.ESAS_NO");
    }
    if matches!(
        doc_type,
        SupplementaryDocumentType::Notice
            | SupplementaryDocumentType::Rogatory
            | SupplementaryDocumentType::Service
    ) {
        required.push("TARAF.ADRES");
    }
    if matches!(
        doc_type,
        SupplementaryDocumentType::Segbis | SupplementaryDocumentType::Rogatory
    ) {
        required.push("TARAF.TCKN");
    }
    match doc_type {
        SupplementaryDocumentType::Segbis => required.push("EK_BELGE.CEZA_INFAZ_KURUMU"),
        SupplementaryDocumentType::Rogatory => {
            required.push("DOSYA.SONUC");
            required.push("EK_BELGE.TALIMAT_YERI");
        }
        SupplementaryDocumentType::Service => {
            required.push("TEBLIGAT.TARAF_SAYISI");
            required.push("TEBLIGAT.TEKLIF_SAYFA_SAYISI");
        }
        SupplementaryDocumentType::Notice => {}
    }
    if required.iter().any(|token| !present.contains(*token)) {
        return Err(UNRECOGNIZED.to_string());
    }

    normalize_agency_heading_bold(document);

    if file.process_type == ProcessType::Prosecution {
        apply_court_number_label(document);
    }

    if doc_type == SupplementaryDocumentType::Service {
        expand_service_recipients(document, parties, values)?;
    }
    Ok(())
}

fn expand_service_recipients(
    document: &mut Element,
    parties: &[Party],
    values: &mut Tokens,
) -> Result<(), String> {
    const BOOKMARK: &str = "UzlastirmaTebligatTaraf";
    let Some(body_index) = body_child_index(document) else {
        return Err("Tebligat şablonunun taraf satırları tanınamadı. Önceki belge korundu.".to_string());
    };
    let body = match &mut document.children[body_index] {
        Node::Element(body) => body,
        _ => {
            return Err(
                "Tebligat şablonunun taraf satırları tanınamadı. Önceki belge korundu.".to_string(),
            )
        }
    };

    let bookmark_paths: Vec<Vec<usize>> = {
        let mut all = Vec::new();
        let mut path = Vec::new();
        fn walk(
            element: &Element,
            path: &mut Vec<usize>,
            out: &mut Vec<(Vec<usize>, Element)>,
        ) {
            for (index, node) in element.children.iter().enumerate() {
                if let Node::Element(child) = node {
                    path.push(index);
                    if child.local() == "bookmarkStart"
                        && attr_local(child, "name") == Some(BOOKMARK)
                    {
                        out.push((path.clone(), child.clone()));
                    }
                    walk(child, path, out);
                    path.pop();
                }
            }
        }
        let mut found = Vec::new();
        walk(body, &mut path, &mut found);
        for (p, _) in found.into_iter().take(2) {
            all.push(p);
        }
        all
    };

    if bookmark_paths.len() != 1 {
        return Err("Tebligat şablonunda taraf satırı işareti geçersiz.".to_string());
    }
    let bookmark_path = &bookmark_paths[0];
    let parent_path = &bookmark_path[..bookmark_path.len() - 1];
    if parent_path.len() != 1 {
        return Err("Tebligat şablonunda taraf satırı işareti geçersiz.".to_string());
    }
    let marked_index = parent_path[0];
    let mut marked = match body.children.get(marked_index) {
        Some(Node::Element(p)) if p.local() == "p" => p.clone(),
        _ => return Err("Tebligat şablonunda taraf satırı işareti geçersiz.".to_string()),
    };
    set_paragraph_left_aligned(&mut marked);
    let bookmark_id = body
        .children
        .get(marked_index)
        .and_then(|n| match n {
            Node::Element(p) => Some(p),
            _ => None,
        })
        .and_then(|p| {
            dom::element_at_path(p, &bookmark_path[1..])
                .and_then(|b| attr_local(b, "id").map(str::to_string))
        });
    let marked_has_end = marked
        .element_children()
        .filter(|e| e.local() == "bookmarkEnd")
        .any(|e| attr_local(e, "id").map(str::to_string) == bookmark_id);
    if !marked_has_end {
        return Err("Tebligat şablonunda taraf satırı işareti geçersiz.".to_string());
    }
    let fields: HashSet<String> = token_names(&marked.inner_text()).into_iter().collect();
    for field in ["TARAF.SIFAT", "TARAF.AD", "TARAF.SOYAD", "TARAF.ADRES"] {
        if !fields.contains(field) {
            return Err(
                "Tebligat taraf satırında sıfat, ad, soyad ve adres alanları gerekli.".to_string(),
            );
        }
    }
    let mut rows: Vec<Element> = Vec::new();
    for (i, party) in parties.iter().enumerate() {
        let prefix = format!("ek_taraf_{i}");
        let prefix_upper = prefix.to_ascii_uppercase();
        TokenMap::add_party(values, &prefix, Some(party));
        tokens::insert(
            values,
            &format!("{prefix}.adres"),
            &optional_blank(&party.turkey_address),
        );
        let mut remap = Tokens::new();
        let keys: Vec<String> = values.keys().cloned().collect();
        for key in keys {
            if !key.starts_with(&(prefix_upper.clone() + ".")) {
                continue;
            }
            let field = key[prefix_upper.len() + 1..].to_ascii_lowercase();
            tokens::insert(
                &mut remap,
                &format!("taraf.{field}"),
                &format!("{{{{{prefix}.{field}}}}}"),
            );
        }
        let mut row = marked.clone();
        dom::remove_descendants_matching(&mut row, &|e| {
            e.local() == "bookmarkStart" || e.local() == "bookmarkEnd"
        });
        let mut ignored = Vec::new();
        crate::service::replace_all_tokens_public(&mut row, &remap, &mut ignored);
        rows.push(row);
    }
    let insert_count = rows.len();
    for (offset, row) in rows.into_iter().enumerate() {
        body.children.insert(marked_index + offset, Node::Element(row));
    }
    body.children.remove(marked_index + insert_count);
    Ok(())
}

#[cfg(test)]
mod label_tests {
    use super::court_field_label_end;

    #[test]
    fn court_label_is_recognized_in_every_supported_spelling() {
        for label in [
            "Soruşturma No:",
            "  Cumhuriyet Başsavcılığı {{dosya.turu}} No : ",
            "{{ dosya.turu }}\tNo:",
            "{{dosya.turu}}No: ",
            "KOVUŞTURMA NO:",
        ] {
            assert_eq!(
                court_field_label_end(&format!("{label}2026/55")),
                Some(label.len()),
                "{label}"
            );
        }
        for other in [
            "Uzlaştırma No: 1",
            "Soruşturma: 1",
            "Soruşturma Dosyası No: 1",
            "{{dosya.no}}: 1",
        ] {
            assert_eq!(court_field_label_end(other), None, "{other}");
        }
    }
}

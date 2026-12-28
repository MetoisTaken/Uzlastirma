use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use chrono::{Datelike, SecondsFormat, Utc};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use uzlastirma_domain::*;

use crate::dom::{self, element_at_path_mut, Element, Node};
use crate::tokens::{self, TokenMap, Tokens};

#[derive(Debug, Clone, Default)]
pub struct DocumentResult {
    pub succeeded: bool,
    pub output_path: String,
    pub unresolved_tokens: Vec<String>,
    pub errors: Vec<String>,
}

impl DocumentResult {
    pub fn success(path: impl Into<String>) -> Self {
        Self {
            succeeded: true,
            output_path: path.into(),
            unresolved_tokens: Vec::new(),
            errors: Vec::new(),
        }
    }

    pub fn failure(message: impl Into<String>, output_path: impl Into<String>) -> Self {
        Self {
            succeeded: false,
            output_path: output_path.into(),
            unresolved_tokens: Vec::new(),
            errors: vec![message.into()],
        }
    }
}

pub(crate) fn skip_ws(text: &str, mut pos: usize) -> usize {
    for c in text[pos..].chars() {
        if c.is_whitespace() {
            pos += c.len_utf8();
        } else {
            break;
        }
    }
    pos
}

pub(crate) fn skip_spaces_tabs(text: &str, mut pos: usize) -> usize {
    let bytes = text.as_bytes();
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    pos
}

pub(crate) fn match_ci_prefix(text: &str, mut pos: usize, needle_lower: &str) -> Option<usize> {
    let mut hay = text[pos..].chars();
    for expected in needle_lower.chars() {
        let actual = hay.next()?;
        let matched = actual == expected
            || (expected == 'i' && matches!(actual, 'I' | 'İ'))
            || (expected == 'ı' && actual == 'I')
            || {
                let mut lc = actual.to_lowercase();
                lc.next() == Some(expected) && lc.next().is_none()
            };
        if !matched {
            return None;
        }
        pos += actual.len_utf8();
    }
    Some(pos)
}

/// Metin içindeki tüm `{{grup.alan}}` değişkenlerini `(baslangic, bitis, ad)` olarak bulur.
pub(crate) fn find_tokens(text: &str) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let Some(rel) = text[i..].find("{{") else {
            break;
        };
        let start = i + rel;
        let name_start = skip_ws(text, start + 2);
        if name_start < bytes.len() && bytes[name_start].is_ascii_alphabetic() {
            let mut name_end = name_start + 1;
            while name_end < bytes.len()
                && (bytes[name_end].is_ascii_alphanumeric()
                    || bytes[name_end] == b'_'
                    || bytes[name_end] == b'.')
            {
                name_end += 1;
            }
            let close_start = skip_ws(text, name_end);
            if text[close_start..].starts_with("}}") {
                let end = close_start + 2;
                out.push((start, end, &text[name_start..name_end]));
                i = end;
                continue;
            }
        }
        i = start + 2;
    }
    out
}

pub(crate) fn match_token_at(
    text: &str,
    pos: usize,
    name: &str,
    ignore_case: bool,
) -> Option<usize> {
    if !text[pos..].starts_with("{{") {
        return None;
    }
    let name_start = skip_ws(text, pos + 2);
    let name_end = name_start + name.len();
    let slice = text.get(name_start..name_end)?;
    let same = if ignore_case {
        slice.eq_ignore_ascii_case(name)
    } else {
        slice == name
    };
    if !same {
        return None;
    }
    let close_start = skip_ws(text, name_end);
    text[close_start..].starts_with("}}").then_some(close_start + 2)
}

pub(crate) fn find_token_pair_spans(text: &str, pairs: &[(&str, &str)]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut i = 0;
    while let Some(rel) = text[i..].find("{{") {
        let start = i + rel;
        let mut matched_end = None;
        for &(first, second) in pairs {
            if let Some(after_first) = match_token_at(text, start, first, true) {
                let after_ws = skip_spaces_tabs(text, after_first);
                if after_ws > after_first {
                    if let Some(end) = match_token_at(text, after_ws, second, true) {
                        matched_end = Some(end);
                        break;
                    }
                }
            }
        }
        if let Some(end) = matched_end {
            spans.push((start, end));
            i = end;
        } else {
            i = start + 2;
        }
    }
    spans
}

fn match_role_row(text: &str) -> Option<(u8, usize)> {
    let bytes = text.as_bytes();
    if bytes.len() < 4 || !(b'1'..=b'6').contains(&bytes[0]) || bytes[1] != b'.' {
        return None;
    }
    let pos = skip_ws(text, 2);
    if bytes.get(pos) != Some(&b'(') {
        return None;
    }
    let close = text[pos + 1..].find(')')?;
    Some((bytes[0] - b'0', pos + 1 + close + 1))
}

fn is_word_xml_part(name: &str) -> bool {
    let Some(stem) = name.strip_prefix("word/").and_then(|s| s.strip_suffix(".xml")) else {
        return false;
    };
    matches!(stem, "document" | "footnotes" | "endnotes")
        || stem
            .strip_prefix("header")
            .or_else(|| stem.strip_prefix("footer"))
            .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
}

// ---------------------------------------------------------------------------
// Paragraph token replacement
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct TextNodeLoc {
    pub(crate) path: Vec<usize>,
    pub(crate) text: String,
}

fn collect_wt_nodes(element: &Element, path: &mut Vec<usize>, out: &mut Vec<TextNodeLoc>) {
    for (index, child) in element.children.iter().enumerate() {
        if let Node::Element(child_element) = child {
            path.push(index);
            if child_element.local() == "t" {
                out.push(TextNodeLoc {
                    path: path.clone(),
                    text: child_element.inner_text(),
                });
            } else {
                collect_wt_nodes(child_element, path, out);
            }
            path.pop();
        }
    }
}

pub(crate) fn paragraph_text_and_nodes(paragraph: &Element) -> (String, Vec<TextNodeLoc>) {
    let mut nodes = Vec::new();
    collect_wt_nodes(paragraph, &mut Vec::new(), &mut nodes);
    let text: String = nodes.iter().map(|n| n.text.as_str()).collect();
    (text, nodes)
}

fn ensure_preserve(element: &mut Element) {
    element.set_attr("xml:space", "preserve");
}

fn set_wt_text(paragraph: &mut Element, path: &[usize], text: &str) {
    if let Some(element) = element_at_path_mut(paragraph, path) {
        element.children.clear();
        if !text.is_empty() {
            element.children.push(Node::Text(text.to_string()));
        }
        ensure_preserve(element);
    }
}

pub(crate) fn set_paragraph_text(paragraph: &mut Element, value: &str) {
    let (_, nodes) = paragraph_text_and_nodes(paragraph);
    if nodes.is_empty() {
        let mut text_node = Element::new("w:t").with_attr("xml:space", "preserve");
        if !value.is_empty() {
            text_node.children.push(Node::Text(value.to_string()));
        }
        let mut run = Element::new("w:r");
        run.children.push(Node::Element(text_node));
        paragraph.children.push(Node::Element(run));
        return;
    }
    for (index, node) in nodes.iter().enumerate() {
        set_wt_text(paragraph, &node.path, if index == 0 { value } else { "" });
    }
}

pub(crate) fn replace_range_in_paragraph(
    paragraph: &mut Element,
    start: usize,
    end: usize,
    value: &str,
) {
    let (original, nodes) = paragraph_text_and_nodes(paragraph);
    if start > end || end > original.len() {
        return;
    }
    let mut offset = 0usize;
    let mut overlaps: Vec<(usize, usize, usize)> = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        let node_start = offset;
        offset += node.text.len();
        if offset <= start || node_start >= end {
            continue;
        }
        let from = start.saturating_sub(node_start).min(node.text.len());
        let to = (end - node_start).min(node.text.len());
        overlaps.push((index, from, to));
    }
    let Some(&(first_index, first_from, first_to)) = overlaps.first() else {
        return;
    };
    let lines: Vec<String> = value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(str::to_string)
        .collect();
    for &(index, from, to) in overlaps.iter().skip(1) {
        let node = &nodes[index];
        let mut new_text = String::new();
        new_text.push_str(&node.text[..from]);
        new_text.push_str(&node.text[to..]);
        set_wt_text(paragraph, &node.path, &new_text);
    }
    let first = &nodes[first_index];
    let prefix = &first.text[..first_from];
    let suffix = &first.text[first_to..];
    let mut first_text = String::new();
    first_text.push_str(prefix);
    first_text.push_str(&lines[0]);
    if lines.len() == 1 {
        first_text.push_str(suffix);
    }
    set_wt_text(paragraph, &first.path, &first_text);
    if lines.len() > 1 {
        let parent_path = &first.path[..first.path.len() - 1];
        let child_index = *first.path.last().unwrap_or(&0);
        let parent = if parent_path.is_empty() {
            paragraph as &mut Element
        } else {
            match element_at_path_mut(paragraph, parent_path) {
                Some(parent) => parent,
                None => return,
            }
        };
        let mut inserted: Vec<Node> = Vec::new();
        for (index, line) in lines.iter().enumerate().skip(1) {
            inserted.push(Node::Element(Element::new("w:br")));
            let mut text_element = Element::new("w:t").with_attr("xml:space", "preserve");
            let mut line_text = line.clone();
            if index == lines.len() - 1 {
                line_text.push_str(suffix);
            }
            if !line_text.is_empty() {
                text_element.children.push(Node::Text(line_text));
            }
            inserted.push(Node::Element(text_element));
        }
        let insert_at = (child_index + 1).min(parent.children.len());
        parent.children.splice(insert_at..insert_at, inserted);
    }
}

fn replace_tokens_in_paragraph(
    paragraph: &mut Element,
    tokens: &Tokens,
    unresolved: &mut Vec<String>,
) -> bool {
    let (original, _) = paragraph_text_and_nodes(paragraph);
    let matches: Vec<(usize, usize, String, String)> = find_tokens(&original)
        .into_iter()
        .map(|(start, end, name)| (start, end, original[start..end].to_string(), name.to_string()))
        .collect();
    let mut changed = false;
    for (start, end, raw, key) in matches.into_iter().rev() {
        match tokens::get(tokens, &key) {
            Some(value) => {
                replace_range_in_paragraph(paragraph, start, end, value);
                changed = true;
            }
            None => unresolved.push(raw),
        }
    }
    changed
}

pub(crate) fn for_each_outer_paragraph_mut(
    element: &mut Element,
    callback: &mut dyn FnMut(&mut Element),
) {
    if element.local() == "p" {
        callback(element);
        return;
    }
    for child in &mut element.children {
        if let Node::Element(child_element) = child {
            for_each_outer_paragraph_mut(child_element, callback);
        }
    }
}

pub(crate) fn all_paragraphs_text(root: &Element) -> Vec<String> {
    let mut result = Vec::new();
    fn walk(element: &Element, out: &mut Vec<String>) {
        if element.local() == "p" {
            out.push(element.inner_text());
            return;
        }
        for child in element.element_children() {
            walk(child, out);
        }
    }
    walk(root, &mut result);
    result
}

fn replace_all_tokens(root: &mut Element, tokens: &Tokens, unresolved: &mut Vec<String>) -> bool {
    let mut changed = false;
    for_each_outer_paragraph_mut(root, &mut |paragraph| {
        if replace_tokens_in_paragraph(paragraph, tokens, unresolved) {
            changed = true;
        }
    });
    changed
}

pub(crate) fn rewrite_paragraphs_with(
    root: &mut Element,
    mut finder: impl FnMut(&str) -> Vec<(usize, usize, String)>,
) -> usize {
    let mut count = 0usize;
    for_each_outer_paragraph_mut(root, &mut |paragraph| {
        let (text, _) = paragraph_text_and_nodes(paragraph);
        let spans = finder(&text);
        for (start, end, replacement) in spans.into_iter().rev() {
            replace_range_in_paragraph(paragraph, start, end, &replacement);
            count += 1;
        }
    });
    count
}

pub(crate) fn present_tokens(root: &Element) -> HashSet<String> {
    let mut found = HashSet::new();
    for text in all_paragraphs_text(root) {
        for (_, _, name) in find_tokens(&text) {
            found.insert(name.to_ascii_uppercase());
        }
    }
    found
}

// ---------------------------------------------------------------------------
// Package helpers
// ---------------------------------------------------------------------------

pub(crate) fn read_package(template: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let file = File::open(template).map_err(|e| e.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut parts = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
        parts.push((name, data));
    }
    Ok(parts)
}

pub(crate) fn write_package(parts: &[(String, Vec<u8>)], target: &Path) -> Result<(), String> {
    let file = File::create(target).map_err(|e| e.to_string())?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    for (name, data) in parts {
        zip.start_file(name.as_str(), options)
            .map_err(|e| e.to_string())?;
        zip.write_all(data).map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn same_path(left: &Path, right: &Path) -> bool {
    let l = left.to_string_lossy().replace('/', "\\");
    let r = right.to_string_lossy().replace('/', "\\");
    if cfg!(windows) {
        l.eq_ignore_ascii_case(&r)
    } else {
        l == r
    }
}

fn conflict_output(requested: &Path) -> PathBuf {
    if !requested.exists() {
        return requested.to_path_buf();
    }
    let directory = requested.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = requested
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("belge");
    let extension = requested
        .extension()
        .and_then(|s| s.to_str())
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    for suffix in 2..=10_000 {
        let candidate = directory.join(format!("{stem}-{suffix}{extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    requested.to_path_buf()
}

// ---------------------------------------------------------------------------
// Public service
// ---------------------------------------------------------------------------

pub struct DocxTemplateService;

impl DocxTemplateService {
    pub fn generate_offer(
        file: &CaseFile,
        recipient: &Party,
        mediator: &MediatorProfile,
        template_path: &Path,
        output_path: &Path,
        represented_party: Option<&Party>,
        attorney_client: Option<&Party>,
    ) -> DocumentResult {
        let attorney_offer = recipient.role_code == PartyRoleCode::Vekil;
        let mut attorney_client = attorney_client;
        if attorney_offer {
            if recipient.case_id != file.id {
                return DocumentResult::failure(
                    "Vekil bu dosyaya ait değil.",
                    output_path.to_string_lossy(),
                );
            }
            if let Some(problem) = AttorneyRepresentation::offer_error(recipient, attorney_client) {
                return DocumentResult::failure(problem, output_path.to_string_lossy());
            }
        } else {
            attorney_client = None;
        }
        let mut represented_party = represented_party;
        if let Some(represented) = represented_party {
            let pair =
                LegalRepresentation::resolve(file.id, &[recipient.clone(), represented.clone()]);
            if !pair.iter().any(|p| {
                p.representative.id == recipient.id && p.represented_party.id == represented.id
            }) {
                represented_party = None;
            }
        }
        let mut tokens = TokenMap::build_offer(
            file,
            recipient,
            mediator,
            represented_party,
            attorney_client,
        );
        tokens::insert(&mut tokens, "adliye.buyuk", &tokens::turkish_upper(&file.agency_name));
        generate_with(
            &tokens,
            template_path,
            output_path,
            &mediator.full_name,
            move |document, _values| {
                select_offer_role(document, file, recipient);
                if attorney_offer {
                    crate::parity::prepare_attorney_identity_rows(document)?;
                }
                if represented_party.is_some() || attorney_offer {
                    rewrite_paragraphs_with(document, |text| {
                        find_token_pair_spans(text, &[("taraf.ad", "taraf.soyad")])
                            .into_iter()
                            .map(|(s, e)| (s, e, "{{taraf.ad_soyad}}".to_string()))
                            .collect()
                    });
                }
                Ok(())
            },
        )
    }

    pub fn generate_report(
        file: &CaseFile,
        report: &Report,
        parties: &[Party],
        mediator: &MediatorProfile,
        template_path: &Path,
        output_path: &Path,
        performance_items: &[PerformanceItem],
    ) -> DocumentResult {
        let ordered = AttorneyRepresentation::grouped(parties)
            .into_iter()
            .map(|(party, _)| party.clone())
            .collect::<Vec<_>>();
        let parties = ordered.as_slice();
        let effective_type = ReportType::resolve(
            &report.result,
            report.report_type,
            has_performance_items(performance_items),
        );
        let render_items: &[PerformanceItem] = if effective_type.includes_performance() {
            performance_items
        } else {
            &[]
        };
        let has_render_items = render_items.iter().any(performance_item_has_content);
        let tokens = TokenMap::build_report(file, report, parties, mediator, performance_items);
        generate_with_post(
            &tokens,
            template_path,
            output_path,
            &mediator.full_name,
            move |document, values| {
                crate::parity::prepare_report_place(document)?;
                crate::parity::align_extension_summary(document);
                if file.process_type == ProcessType::Prosecution {
                    crate::parity::apply_court_number_label(document);
                }
                crate::parity::expand_report_parties(document, file.id, parties, values);
                crate::parity::split_report_narrative(document, values);
                if has_render_items {
                    crate::parity::mark_performance_anchor(document)?;
                }
                Ok(())
            },
            move |document, _values| {
                if has_render_items {
                    crate::parity::insert_performance_items(document, render_items)
                } else {
                    Ok(())
                }
            },
        )
    }

    pub fn generate_extension_petition(
        file: &CaseFile,
        mediator: &MediatorProfile,
        second: bool,
        days: i32,
        reason: &str,
        template_path: &Path,
        output_path: &Path,
    ) -> DocumentResult {
        let deadline = match ExtensionPetition::validate(file, second, days, reason) {
            Ok(deadline) => deadline,
            Err(message) => return DocumentResult::failure(message, output_path.to_string_lossy()),
        };
        let mut tokens = Tokens::new();
        tokens::insert(&mut tokens, "adliye.buyuk", &tokens::turkish_upper(&file.agency_name));
        tokens::insert(&mut tokens, "adliye.ad", &tokens::turkish_title_case(file.agency_name.trim()));
        tokens::insert(&mut tokens, "dosya.uzlastirma_no", &file.conciliation_no);
        tokens::insert(&mut tokens, "ek_sure.gerekce", reason.trim());
        tokens::insert(&mut tokens, "ek_sure.son_tarih", &format_date(Some(deadline)));
        tokens::insert(&mut tokens, "ek_sure.gun", &days.to_string());
        tokens::insert(&mut tokens, "ek_sure.sira", if second { "ikinci " } else { "" });
        tokens::insert(&mut tokens, "uzlastirmaci.ad_soyad", &mediator.full_name);
        tokens::insert(&mut tokens, "tarih.yil", &chrono::Local::now().year().to_string());
        let required_keys = [
            "ADLIYE.BUYUK",
            "DOSYA.UZLASTIRMA_NO",
            "EK_SURE.GEREKCE",
            "EK_SURE.SON_TARIH",
            "EK_SURE.GUN",
            "EK_SURE.SIRA",
            "UZLASTIRMACI.AD_SOYAD",
        ];
        generate_with(
            &tokens,
            template_path,
            output_path,
            &mediator.full_name,
            move |document, _values| {
                const TEMPLATE_ERROR: &str =
                    "Ek süre şablonunun alanları tanınamadı. Önceki dilekçe korundu.";
                let found = present_tokens(document);
                if !required_keys.iter().all(|key| found.contains(*key)) {
                    return Err(TEMPLATE_ERROR.to_string());
                }
                crate::parity::left_align_justified_body_paragraphs(document);
                Ok(())
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn generate_supplementary(
        doc_type: SupplementaryDocumentType,
        file: &CaseFile,
        parties: &[Party],
        mediator: &MediatorProfile,
        details: &SupplementaryDetails,
        template_path: &Path,
        output_path: &Path,
    ) -> DocumentResult {
        if let Err(problem) = SupplementaryDocuments::validate(doc_type, file, parties) {
            return DocumentResult::failure(problem, output_path.to_string_lossy());
        }
        let first = &parties[0];
        let mut tokens = TokenMap::build_offer(file, first, mediator, None, None);
        tokens::insert(&mut tokens, "adliye.buyuk", &tokens::turkish_upper(&file.agency_name));
        tokens::insert(
            &mut tokens,
            "adliye.ad",
            &tokens::turkish_title_case(file.agency_name.trim()),
        );
        let tr_lower_result = tokens::turkish_lower(file.result.trim());
        let result_text = tr_lower_result.trim_end_matches('.').trim_end().to_string();
        let mut set = |key: &str, value: &str| tokens::insert(&mut tokens, key, value);
        set("uzlastirmaci.telefon", &optional_blank(&mediator.phone));
        set("dosya.sonuc", &optional_blank(&result_text));
        set("tebligat.taraf_sayisi", &parties.len().to_string());
        set("tebligat.teklif_sayfa_sayisi", &(2 * parties.len()).to_string());
        set("ek_belge.ceza_infaz_kurumu", &optional_blank(&details.prison));
        set("ek_belge.talimat_yeri", &optional_blank(&details.authority));
        for key in [
            "taraf.adres",
            "taraf.tckn",
            "taraf.anne_adi",
            "taraf.baba_adi",
            "taraf.dogum_yeri",
            "taraf.dogum_tarihi",
            "taraf.telefon",
        ] {
            let current = tokens::get(&tokens, key).unwrap_or("").to_string();
            tokens::insert(&mut tokens, key, &optional_blank(&current));
        }
        generate_with(
            &tokens,
            template_path,
            output_path,
            &mediator.full_name,
            move |document, values| {
                crate::parity::prepare_supplementary(document, doc_type, file, parties, values)
            },
        )
    }
}

pub(crate) fn optional_blank(value: &str) -> String {
    if value.trim().is_empty() {
        "\u{2026}\u{2026}\u{2026}\u{2026}".to_string()
    } else {
        value.trim().to_string()
    }
}

fn select_offer_role(document: &mut Element, file: &CaseFile, recipient: &Party) {
    let rows: Vec<String> = all_paragraphs_text(document)
        .into_iter()
        .filter(|text| match_role_row(text).is_some())
        .collect();
    if rows.len() != 6 || !rows[0].to_ascii_lowercase().contains("teklif.secim") {
        return;
    }
    let selected: u8 = match recipient.role_code {
        PartyRoleCode::MustekiKanuniTemsilcisi
        | PartyRoleCode::MagdurunKanuniTemsilcisi
        | PartyRoleCode::KatilaninKanuniTemsilcisi
        | PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi => 2,
        PartyRoleCode::SuctanZararGoren => 3,
        PartyRoleCode::SuctanZararGoreninKanuniTemsilcisi => 4,
        PartyRoleCode::Sanik | PartyRoleCode::Supheli => 5,
        PartyRoleCode::SaniginKanuniTemsilcisi | PartyRoleCode::SuphelininKanuniTemsilcisi => 6,
        _ => 1,
    };
    // Soruşturmada "Şüpheli", kovuşturmada "Sanık" kullanılır; asla "Şüpheli / Sanık" ikilisi basılmaz.
    // Kişinin kendi rolü doğrudan Şüpheli veya Sanık (ya da temsilcisi) ise öncelik kişinin sıfatındadır.
    let use_suspect = match recipient.role_code {
        PartyRoleCode::Supheli | PartyRoleCode::SuphelininKanuniTemsilcisi => true,
        PartyRoleCode::Sanik | PartyRoleCode::SaniginKanuniTemsilcisi => false,
        _ => file.process_type == ProcessType::Investigation,
    };
    for_each_outer_paragraph_mut(document, &mut |paragraph| {
        let text = paragraph.inner_text();
        let Some((index, matched_end)) = match_role_row(&text) else {
            return;
        };
        let mut role = text[matched_end..].to_string();
        if index == 1 && selected != 1 {
            role = " Mağdur/Müşteki/Katılan".to_string();
        } else if index == 5 {
            role = if use_suspect {
                " Şüpheli".to_string()
            } else {
                " Sanık".to_string()
            };
        } else if index == 6 {
            role = if use_suspect {
                " Şüphelinin Kanunî Temsilcisi".to_string()
            } else {
                " Sanığın Kanunî Temsilcisi".to_string()
            };
        }
        let mark = if index == selected { "X" } else { " " };
        set_paragraph_text(paragraph, &format!("{index}. ({mark}){role}"));
    });
}

fn normalize_fonts(root: &mut Element) -> bool {
    let mut changed = false;
    root.for_each_element_mut(&mut |element| {
        if matches!(element.local(), "rFonts" | "font") {
            for (_, value) in &mut element.attrs {
                if matches!(
                    value.as_str(),
                    "TimesNewRomanPSMT"
                        | "TimesNewRomanPS-BoldMT"
                        | "TimesNewRomanPS-ItalicMT"
                        | "TimesNewRomanPS-BoldItalicMT"
                ) {
                    *value = "Times New Roman".to_string();
                    changed = true;
                }
            }
        }
    });
    changed
}

fn set_core_properties(data: &[u8], title: &str, author: &str) -> Result<Vec<u8>, String> {
    let xml = std::str::from_utf8(data).map_err(|e| e.to_string())?;
    let mut core = dom::parse(xml)?;
    let effective_author = author.trim();
    // Şablondan kalabilecek eski yazar / yazdırma izlerini temizle.
    core.children.retain(|node| {
        !matches!(
            node,
            Node::Element(element)
                if matches!(element.local(), "lastModifiedBy" | "lastPrinted")
        )
    });
    for (field, value) in [("title", title), ("creator", effective_author)] {
        if let Some(element) = dom::direct_child_index(&core, field) {
            if let Node::Element(element) = &mut core.children[element] {
                element.children = vec![Node::Text(value.to_string())];
            }
        } else {
            core.set_attr("xmlns:dc", "http://purl.org/dc/elements/1.1/");
            let mut element = Element::new(&format!("dc:{field}"));
            element.children.push(Node::Text(value.to_string()));
            core.children.push(Node::Element(element));
        }
    }
    let now_iso = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    for field in ["created", "modified"] {
        if let Some(idx) = dom::direct_child_index(&core, field) {
            if let Node::Element(element) = &mut core.children[idx] {
                element.children = vec![Node::Text(now_iso.clone())];
            }
        } else {
            core.set_attr("xmlns:dcterms", "http://purl.org/dc/terms/");
            core.set_attr("xmlns:xsi", "http://www.w3.org/2001/XMLSchema-instance");
            let mut element =
                Element::new(&format!("dcterms:{field}")).with_attr("xsi:type", "dcterms:W3CDTF");
            element.children.push(Node::Text(now_iso.clone()));
            core.children.push(Node::Element(element));
        }
    }
    Ok(dom::serialize(&core).into_bytes())
}

fn generate_with<F>(
    tokens: &Tokens,
    template_path: &Path,
    output_path: &Path,
    author: &str,
    prepare: F,
) -> DocumentResult
where
    F: FnOnce(&mut Element, &mut Tokens) -> Result<(), String>,
{
    generate_with_post(tokens, template_path, output_path, author, prepare, |_, _| Ok(()))
}

fn generate_with_post<F, G>(
    tokens: &Tokens,
    template_path: &Path,
    output_path: &Path,
    author: &str,
    prepare: F,
    post: G,
) -> DocumentResult
where
    F: FnOnce(&mut Element, &mut Tokens) -> Result<(), String>,
    G: FnOnce(&mut Element, &mut Tokens) -> Result<(), String>,
{
    if !template_path.is_file() {
        return DocumentResult::failure(
            format!("Şablon bulunamadı: {}", template_path.display()),
            output_path.to_string_lossy(),
        );
    }
    let template = absolute(template_path);
    let requested_output = absolute(output_path);
    if same_path(&template, &requested_output) {
        return DocumentResult::failure(
            "Şablon ve çıktı aynı dosya olamaz.",
            requested_output.to_string_lossy(),
        );
    }
    let directory = requested_output
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if let Err(error) = fs::create_dir_all(&directory) {
        return DocumentResult::failure(error.to_string(), requested_output.to_string_lossy());
    }
    let stage = directory.join(format!(".uzlastirma-{}.docx", Uuid::new_v4().simple()));
    let result = (|| -> Result<DocumentResult, String> {
        let mut parts = read_package(&template)?;
        let Some(document_index) = parts
            .iter()
            .position(|(name, _)| name == "word/document.xml")
        else {
            return Ok(DocumentResult::failure(
                "DOCX ana belge bölümü bulunamadı.",
                requested_output.to_string_lossy(),
            ));
        };
        let document_xml =
            std::str::from_utf8(&parts[document_index].1).map_err(|e| e.to_string())?;
        let mut document_root = dom::parse(document_xml)?;
        if dom::direct_child_index(&document_root, "body").is_none() {
            return Ok(DocumentResult::failure(
                "DOCX ana belge bölümü bulunamadı.",
                requested_output.to_string_lossy(),
            ));
        }
        let mut values = tokens.clone();
        let mut unresolved: Vec<String> = Vec::new();
        prepare(&mut document_root, &mut values)?;
        replace_all_tokens(&mut document_root, &values, &mut unresolved);
        post(&mut document_root, &mut values)?;
        normalize_fonts(&mut document_root);
        parts[document_index].1 = dom::serialize(&document_root).into_bytes();
        for (index, (name, data)) in parts.iter_mut().enumerate() {
            if index == document_index {
                continue;
            }
            if name == "docProps/core.xml" {
                let title = requested_output
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy();
                *data = set_core_properties(data, &title, author.trim())?;
                continue;
            }
            let replace_tokens = is_word_xml_part(name);
            let has_ps_fonts = name.starts_with("word/")
                && name.ends_with(".xml")
                && data
                    .windows(b"TimesNewRomanPS".len())
                    .any(|bytes| bytes == b"TimesNewRomanPS");
            if !replace_tokens && !has_ps_fonts {
                continue;
            }
            let xml = std::str::from_utf8(data).map_err(|e| e.to_string())?;
            let mut root = dom::parse(xml)?;
            let replaced = replace_tokens && replace_all_tokens(&mut root, &values, &mut unresolved);
            let fonts_normalized = has_ps_fonts && normalize_fonts(&mut root);
            if replaced || fonts_normalized {
                *data = dom::serialize(&root).into_bytes();
            }
        }
        let mut distinct: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for token in unresolved {
            let key = token.to_ascii_uppercase();
            if seen.insert(key) {
                distinct.push(token);
            }
        }
        if !distinct.is_empty() {
            return Ok(DocumentResult {
                succeeded: false,
                output_path: requested_output.to_string_lossy().to_string(),
                unresolved_tokens: distinct,
                errors: vec![
                    "Çözülememiş DOCX değişkenleri bulundu; çıktı kaydedilmedi.".to_string(),
                ],
            });
        }
        write_package(&parts, &stage)?;
        let mut output = conflict_output(&requested_output);
        for _ in 0..100 {
            if !output.exists() {
                match fs::rename(&stage, &output) {
                    Ok(()) => return Ok(DocumentResult::success(output.to_string_lossy())),
                    Err(error) => {
                        if output.exists() {
                            output = conflict_output(&requested_output);
                            continue;
                        }
                        return Err(error.to_string());
                    }
                }
            }
            output = conflict_output(&requested_output);
        }
        Err("Çıktı dosyası yayımlanamadı.".to_string())
    })();
    if stage.exists() {
        let _ = fs::remove_file(&stage);
    }
    match result {
        Ok(document_result) => document_result,
        Err(message) => DocumentResult::failure(message, output_path.to_string_lossy()),
    }
}

pub(crate) fn replace_all_tokens_public(
    root: &mut Element,
    tokens: &Tokens,
    unresolved: &mut Vec<String>,
) {
    let _ = replace_all_tokens(root, tokens, unresolved);
}

//! Türkiye adli teşkilat (adliye / Cumhuriyet Başsavcılığı) kataloğu ve arama yardımcıları.
//!
//! Veri kaynağı:
//! - HSK Adlî Yargı Rehberi (16.12.2026) — 1.004 kayıt (598 faal adliye, 406 bağlı/birleştirilmiş ilçe)
//! - HSK Cumhuriyet Başsavcılıkları Listesi (19.06.2026) — 251 başsavcı kadrolu başsavcılık

#[path = "agencies_data.rs"]
mod data;

use std::collections::{HashMap, HashSet};

pub use data::{BOUND_DISTRICTS, COURTHOUSES, HSK_CBS_SOURCE_DATE, HSK_REHBER_SOURCE_DATE};

/// HSK kaynak bilgisi özeti.
pub const HSK_CATALOG_SOURCE_LABEL: &str =
    "HSK Adlî Yargı Rehberi (16.12.2026) ve Cumhuriyet Başsavcılıkları Listesi (19.06.2026)";

/// Faal adliyenin HSK teşkilat düzeyi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CourthouseKind {
    /// Ağır Ceza Merkezi (HSK ACM · Faal).
    Acm,
    /// Başsavcı kadrosu bulunan mülhakat adliye (HSK 251 CBS listesinde yer alır).
    CbsMulhakat,
    /// Diğer faal mülhakat adliye (5235 s. Kanun m. 16 kapsamındaki faal ilçe adliyesi).
    Mulhakat,
}

/// Faal bir adliye / Cumhuriyet Başsavcılığı katalog kaydı.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CourthouseEntry {
    /// HSK resmî katalog adı (ör. `"İstanbul Anadolu"`, `"Ereğli (Zonguldak)"`, `"Kâhta"`).
    pub name: &'static str,
    /// Bağlı olduğu il (81 il).
    pub province: &'static str,
    /// Bağlı olduğu Ağır Ceza Merkezi.
    pub acm: &'static str,
    /// Örgütlenme düzeyi.
    pub kind: CourthouseKind,
}

impl CourthouseEntry {
    /// Belge antetinde/metninde varsayılan olarak kullanılacak resmî kurum adı.
    pub fn print_name(&self) -> &'static str {
        self.name
    }

    /// Kullanıcı arayüzünde gösterilecek kısa konum/statü açıklaması.
    pub fn subtitle(&self) -> String {
        match self.kind {
            CourthouseKind::Acm => {
                if self.name == self.province {
                    "Ağır Ceza Merkezi".to_string()
                } else {
                    format!("{} · Ağır Ceza Merkezi", self.province)
                }
            }
            CourthouseKind::CbsMulhakat => {
                format!("{} · Cumhuriyet Başsavcılığı", self.province)
            }
            CourthouseKind::Mulhakat => {
                if self.acm == self.province {
                    format!("{} · Mülhakat adliye", self.province)
                } else {
                    format!("{} · Mülhakat ({})", self.province, self.acm)
                }
            }
        }
    }
}

/// Kendi faal adliyesi bulunmayan ilçenin HSK faaliyet durumu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InactiveDistrictStatus {
    /// Komşu/merkez adliyeyle birleştirilmiş.
    Merged,
    /// Adliye teşkilatı kurulmamış (çoğunlukla büyükşehir merkez ilçeleri).
    Unorganized,
    /// Adliyesi faal değil.
    Inactive,
}

/// Kendi adliyesi olmayan ilçenin yargı çevresi eşlemesi (arama yönlendirmesi için).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundDistrictEntry {
    /// İlçe adı (ör. `"Kadıköy"`, `"Etimesgut"`, `"Güdül"`).
    pub district: &'static str,
    /// Bağlı olduğu il.
    pub province: &'static str,
    /// Yargı çevresine bağlı olduğu faal adliyenin `CourthouseEntry::name` değeri.
    pub parent_courthouse: &'static str,
    /// HSK faaliyet durumu.
    pub status: InactiveDistrictStatus,
}

/// Aranabilir seçim kutusunda sunulan tek bir öneri satırı.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgencySuggestion {
    /// Seçildiğinde forma yazılacak adliye adı.
    pub name: String,
    /// İl, statü veya yargı çevresi açıklaması.
    pub detail: String,
    /// Listede yer almayan serbest/özel giriş seçeneği mi?
    pub is_custom: bool,
}

/// Kesin (belirsizliği olmayan) takma ad -> resmî HSK adliye adı eşlemeleri.
/// `"Ereğli"` veya `"Gölbaşı"` gibi birden fazla ilde bulunan belirsiz kısa adlar burada yer almaz.
const CONTROLLED_ALIASES: &[(&str, &str)] = &[
    ("anadolu", "İstanbul Anadolu"),
    ("istanbul anadolu", "İstanbul Anadolu"),
    ("kdz. ereğli", "Ereğli (Zonguldak)"),
    ("kdz ereğli", "Ereğli (Zonguldak)"),
    ("karadeniz ereğli", "Ereğli (Zonguldak)"),
    ("zonguldak ereğli", "Ereğli (Zonguldak)"),
    ("konya ereğli", "Ereğli (Konya)"),
    ("ankara gölbaşı", "Gölbaşı (Ankara)"),
    ("adıyaman gölbaşı", "Gölbaşı (Adıyaman)"),
    ("aksaray ortaköy", "Ortaköy (Aksaray)"),
    ("tunceli ovacık", "Ovacık (Tunceli)"),
    ("tekirdağ saray", "Saray (Tekirdağ)"),
    ("çorlu saray", "Saray (Tekirdağ)"),
    ("van saray", "Saray (Van)"),
    ("çanakkale yenice", "Yenice (Çanakkale)"),
    ("karabük yenice", "Yenice (Karabük)"),
];

/// Yalnızca arama yönlendirmesi için kullanılan yaygın adliye yerleşke adları.
const SEARCH_ONLY_ALIASES: &[(&str, &str, &str)] = &[
    ("çağlayan", "İstanbul", "İstanbul · Çağlayan Adalet Sarayı"),
    ("sıhhiye", "Ankara", "Ankara · Sıhhiye Merkez Adliyesi"),
    ("sincan", "Ankara Batı", "Ankara · Sincan yerleşkesi (Ağır Ceza Merkezi)"),
    ("bayraklı", "İzmir", "İzmir · Bayraklı Adalet Sarayı"),
    ("kdz. ereğli", "Ereğli (Zonguldak)", "Zonguldak · Karadeniz Ereğli (Ağır Ceza Merkezi)"),
    ("karadeniz ereğli", "Ereğli (Zonguldak)", "Zonguldak · Karadeniz Ereğli (Ağır Ceza Merkezi)"),
    ("konya ereğli", "Ereğli (Konya)", "Konya · Ağır Ceza Merkezi"),
    ("anadolu", "İstanbul Anadolu", "İstanbul · Ağır Ceza Merkezi"),
];

/// Türkçe harf ve şapka duyarlı arama/eşleştirme anahtarı (`İ -> i`, `I -> ı`, `â -> a`).
/// Yalnızca arama/karşılaştırma için kullanılır; resmî baskı adı bu anahtardan geri üretilmez.
pub fn normalize_search_key(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        prev_space = false;
        match ch {
            'İ' | 'i' | 'Î' | 'î' => out.push('i'),
            'I' | 'ı' => out.push('ı'),
            'Â' | 'â' => out.push('a'),
            'Û' | 'û' => out.push('u'),
            'Ş' => out.push('ş'),
            'Ğ' => out.push('ğ'),
            'Ü' => out.push('ü'),
            'Ö' => out.push('ö'),
            'Ç' => out.push('ç'),
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Türkçe diyaktirikleri de düzleştiren esnek arama anahtarı (`ş->s`, `ğ->g`, `ı->i`, `ö->o`, `ü->u`, `ç->c`).
pub fn normalize_ascii_key(input: &str) -> String {
    normalize_search_key(input)
        .chars()
        .map(|c| match c {
            'ı' => 'i',
            'ş' => 's',
            'ğ' => 'g',
            'ü' => 'u',
            'ö' => 'o',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

/// Verilen kurum adını resmî HSK kataloğunda arar (kesin ad + kontrollü takma adlar).
/// `"Ereğli"` veya `"Gölbaşı"` gibi belirsiz kısa adlarda tahminde bulunmaz (`None` döner).
pub fn find_courthouse(name: &str) -> Option<&'static CourthouseEntry> {
    let exact_key = normalize_search_key(name);
    if exact_key.is_empty() {
        return None;
    }

    // 1. Tam Türkçe eşleşme (şapka duyarsız: Kahta -> Kâhta, Milas -> Milâs).
    if let Some(found) = COURTHOUSES
        .iter()
        .find(|entry| normalize_search_key(entry.name) == exact_key)
    {
        return Some(found);
    }

    // 2. Kontrollü takma adlar (Anadolu -> İstanbul Anadolu, Kdz. Ereğli -> Ereğli (Zonguldak)).
    let ascii_key = normalize_ascii_key(&exact_key);
    for (alias, canonical) in CONTROLLED_ALIASES {
        if normalize_search_key(alias) == exact_key || normalize_ascii_key(alias) == ascii_key {
            return COURTHOUSES.iter().find(|entry| entry.name == *canonical);
        }
    }

    // 3. Yalnızca benzersiz ise ASCII-esnek eşleşme (ör. "kucukcekmece" -> "Küçükçekmece").
    let mut ascii_matches = COURTHOUSES
        .iter()
        .filter(|entry| normalize_ascii_key(entry.name) == ascii_key);
    let first = ascii_matches.next()?;
    if ascii_matches.next().is_none() {
        Some(first)
    } else {
        None
    }
}

/// Veritabanı ve UYAP eşleştirmesinde kullanılan kanonik adliye anahtarı.
/// Eski `"Anadolu"` kayıtları ile yeni `"İstanbul Anadolu"` kayıtlarının aynı anahtarda birleşmesini sağlar.
pub fn canonical_agency_key(name: &str) -> String {
    if let Some(entry) = find_courthouse(name) {
        normalize_search_key(entry.name)
    } else {
        normalize_search_key(name)
    }
}

/// Bir UYAP `birimAdi` dizesinden (Cumhuriyet Başsavcılığı / Uzlaştırma Bürosu / Mahkeme)
/// standart adliye adını çıkarır.
pub fn resolve_agency_from_uyap_unit(birim_adi: &str) -> String {
    let trimmed = birim_adi.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Doğrudan katalogda eşleşiyorsa (ör. zaten "İstanbul Anadolu" veya "Bakırköy" geldiyse).
    if let Some(entry) = find_courthouse(trimmed) {
        return entry.name.to_string();
    }

    // 1. Standart savcılık / büro soneklerini temizle.
    let mut cleaned = strip_prosecution_suffixes(trimmed);

    // 2. Mahkeme birim adı gelirse (ör. "Ankara 25. Asliye Ceza Mahkemesi",
    // "İstanbul Anadolu 14. Asliye Ceza Mahkemesi") mahkeme ekini ayır.
    let lower_cleaned = normalize_search_key(&cleaned);
    if looks_like_court_unit(&lower_cleaned) {
        if let Some(prefix) = extract_place_before_court(&cleaned) {
            if let Some(entry) = find_courthouse(&prefix) {
                return entry.name.to_string();
            }
            cleaned = prefix;
        }
    }

    // 3. Temizlenen ad katalogda veya kontrollü takma adlarda varsa resmî yazımı döndür.
    if let Some(entry) = find_courthouse(&cleaned) {
        return entry.name.to_string();
    }

    // 4. "İl İlçe" biçiminde gelmiş eş adlı yer (ör. "Zonguldak Ereğli" -> "Ereğli (Zonguldak)")
    // veya "İlçe / İl" biçimi kontrolü.
    if let Some(entry) = match_province_qualified_name(&cleaned) {
        return entry.name.to_string();
    }

    cleaned
}

fn strip_prosecution_suffixes(raw: &str) -> String {
    let mut current = raw.trim().to_string();
    loop {
        let lower = normalize_search_key(&current);
        let mut cut_chars = None;
        for suffix in [
            " cumhuriyet başsavcılığı",
            " cumhuriyet bassavciligi",
            " c. başsavcılığı",
            " c. bassavciligi",
            " c.başsavcılığı",
            " c.bassavciligi",
            " uzlaştırma bürosu",
            " uzlastirma burosu",
            " başsavcılığı",
            " bassavciligi",
            " savcılığı",
            " savciligi",
            " adalet sarayı",
            " adalet sarayi",
            " adliyesi",
        ] {
            if let Some(byte_pos) = lower.find(suffix) {
                let char_pos = lower[..byte_pos].chars().count();
                if char_pos > 0 && cut_chars.is_none_or(|best| char_pos < best) {
                    cut_chars = Some(char_pos);
                }
            }
        }
        let Some(pos) = cut_chars else {
            break;
        };
        let next = current.chars().take(pos).collect::<String>().trim().to_string();
        if next.is_empty() || next == current {
            break;
        }
        current = next;
    }
    current.trim_matches(['-', '/', ' ']).to_string()
}

fn looks_like_court_unit(lower: &str) -> bool {
    let ascii = normalize_ascii_key(lower);
    ascii.contains("mahkeme")
        || ascii.contains("asliye ceza")
        || ascii.contains("agir ceza")
        || ascii.contains("sulh ceza")
        || ascii.contains("cocuk ceza")
        || ascii.contains("ceza dairesi")
}

fn extract_place_before_court(raw: &str) -> Option<String> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    let mut end = tokens.len();
    for (idx, tok) in tokens.iter().enumerate() {
        if idx == 0 {
            continue;
        }
        let ascii = normalize_ascii_key(tok);
        let is_ordinal = ascii.trim_end_matches('.').chars().all(|c| c.is_ascii_digit())
            && !ascii.trim_end_matches('.').is_empty();
        let is_court_word = matches!(
            ascii.as_str(),
            "asliye"
                | "agir"
                | "sulh"
                | "cocuk"
                | "ceza"
                | "hukuk"
                | "icra"
                | "fikri"
                | "aile"
                | "is"
                | "ticaret"
                | "tuketici"
                | "mahkemesi"
                | "mahkeme"
                | "mah."
                | "mah"
                | "hakimligi"
        );
        if is_ordinal || is_court_word {
            end = idx;
            break;
        }
    }
    if end == 0 || end == tokens.len() {
        return None;
    }
    let candidate = tokens[..end].join(" ").trim().to_string();
    (!candidate.is_empty()).then_some(candidate)
}

fn match_province_qualified_name(cleaned: &str) -> Option<&'static CourthouseEntry> {
    let ascii = normalize_ascii_key(cleaned);
    let tokens: Vec<&str> = ascii.split_whitespace().collect();
    if tokens.len() != 2 {
        return None;
    }
    // Hem "İl İlçe" hem "İlçe İl" sırasıyla parentezli kayıtları kontrol et (ör. "Ankara Gölbaşı").
    for entry in &COURTHOUSES {
        let Some(base) = entry.name.split('(').next() else {
            continue;
        };
        let base_key = normalize_ascii_key(base);
        let prov_key = normalize_ascii_key(entry.province);
        if (tokens[0] == prov_key && tokens[1] == base_key)
            || (tokens[0] == base_key && tokens[1] == prov_key)
        {
            return Some(entry);
        }
    }
    None
}

/// Aranabilir adli kurum seçicisi için sıralı öneri listesi ve toplam eşleşme sayısını üretir.
///
/// - `query` boşsa önce kullanıcının mevcut dosyalarındaki (`recent`) adliyeler, ardından
///   resmî HSK kataloğundan öne çıkan adliyeler gelir.
/// - `query` doluysa il, ilçe (bağlı yargı çevresi dahil), adliye adı ve kontrollü takma adlarda
///   Türkçe duyarlı + şapka/ASCII esnek arama yapılır.
/// - Tam eşleşme yoksa kullanıcının yeni/özel bir adliye girebilmesi için özel giriş satırı sunulur.
pub fn search_agencies(
    query: &str,
    recent: &[String],
    limit: usize,
) -> (Vec<AgencySuggestion>, usize) {
    let limit = limit.max(1);
    let trimmed = query.trim();

    let mut recent_order: HashMap<String, usize> = HashMap::new();
    let mut recent_clean: Vec<String> = Vec::new();
    for item in recent {
        let t = item.trim();
        if t.is_empty() {
            continue;
        }
        let key = canonical_agency_key(t);
        if recent_order.contains_key(&key) {
            continue;
        }
        recent_order.insert(key, recent_clean.len());
        recent_clean.push(t.to_string());
    }

    if trimmed.is_empty() {
        let mut results: Vec<AgencySuggestion> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        // 1. Kullanıcının mevcut/son kullandığı adliyeler en üstte.
        for rec in &recent_clean {
            let (name, detail) = if let Some(entry) = find_courthouse(rec) {
                (entry.name.to_string(), format!("Kayıtlı · {}", entry.subtitle()))
            } else {
                (rec.clone(), "Kayıtlı adliye".to_string())
            };
            let key = canonical_agency_key(&name);
            if seen.insert(key) {
                results.push(AgencySuggestion {
                    name,
                    detail,
                    is_custom: false,
                });
            }
        }

        // 2. Ardından Ağır Ceza Merkezleri ve başsavcılıklar (alfabetik, toplam limit'e kadar).
        for entry in COURTHOUSES
            .iter()
            .filter(|e| matches!(e.kind, CourthouseKind::Acm | CourthouseKind::CbsMulhakat))
            .chain(COURTHOUSES.iter().filter(|e| e.kind == CourthouseKind::Mulhakat))
        {
            if results.len() >= limit {
                break;
            }
            let key = canonical_agency_key(entry.name);
            if seen.insert(key) {
                results.push(AgencySuggestion {
                    name: entry.name.to_string(),
                    detail: entry.subtitle(),
                    is_custom: false,
                });
            }
        }

        return (results, COURTHOUSES.len());
    }

    let q_exact = normalize_search_key(trimmed);
    let q_ascii = normalize_ascii_key(trimmed);

    // Her faal adliye için en iyi eşleşme derecesi + özel açıklama (ör. bağlı ilçe yargı çevresi).
    // Derece: düşük değer daha yüksek öncelik.
    let mut scored: HashMap<&'static str, (u8, usize, &'static CourthouseEntry, Option<String>)> =
        HashMap::new();

    let mut consider = |entry: &'static CourthouseEntry, tier: u8, custom_detail: Option<String>| {
        let recent_rank = recent_order
            .get(&normalize_search_key(entry.name))
            .copied()
            .unwrap_or(usize::MAX);
        match scored.get_mut(entry.name) {
            Some(existing) => {
                if tier < existing.0 {
                    *existing = (tier, recent_rank, entry, custom_detail);
                }
            }
            None => {
                scored.insert(entry.name, (tier, recent_rank, entry, custom_detail));
            }
        }
    };

    // 1. Faal adliyelerde ad ve il eşleşmesi.
    for entry in &COURTHOUSES {
        let name_ex = normalize_search_key(entry.name);
        let name_as = normalize_ascii_key(entry.name);
        let prov_ex = normalize_search_key(entry.province);
        let prov_as = normalize_ascii_key(entry.province);

        if name_ex == q_exact || name_as == q_ascii {
            consider(entry, 0, None);
        } else if name_ex.starts_with(&q_exact) || name_as.starts_with(&q_ascii) {
            consider(entry, 1, None);
        } else if prov_ex == q_exact || prov_as == q_ascii {
            consider(entry, 3, None);
        } else if prov_ex.starts_with(&q_exact) || prov_as.starts_with(&q_ascii) {
            consider(entry, 4, None);
        } else if name_ex.contains(&q_exact) || name_as.contains(&q_ascii) {
            consider(entry, 5, None);
        } else if prov_ex.contains(&q_exact) || prov_as.contains(&q_ascii) {
            consider(entry, 6, None);
        }
    }

    // 2. Yaygın yerleşke / takma ad eşleşmesi (Anadolu, Çağlayan, Kdz. Ereğli vb.).
    for (alias, canonical, detail) in SEARCH_ONLY_ALIASES {
        let al_ex = normalize_search_key(alias);
        let al_as = normalize_ascii_key(alias);
        let tier = if al_ex == q_exact || al_as == q_ascii {
            Some(0)
        } else if al_ex.starts_with(&q_exact) || al_as.starts_with(&q_ascii) {
            Some(2)
        } else if al_ex.contains(&q_exact) || al_as.contains(&q_ascii) {
            Some(5)
        } else {
            None
        };
        if let Some(t) = tier {
            if let Some(entry) = COURTHOUSES.iter().find(|e| e.name == *canonical) {
                consider(entry, t, Some((*detail).to_string()));
            }
        }
    }

    // 3. Kendi adliyesi olmayan bağlı ilçelerden (Kadıköy, Çankaya, Etimesgut, Güdül...) yargı çevresi yönlendirmesi.
    for bound in &BOUND_DISTRICTS {
        let d_ex = normalize_search_key(bound.district);
        let d_as = normalize_ascii_key(bound.district);
        let tier = if d_ex == q_exact || d_as == q_ascii {
            Some(2)
        } else if d_ex.starts_with(&q_exact) || d_as.starts_with(&q_ascii) {
            Some(3)
        } else if d_ex.contains(&q_exact) || d_as.contains(&q_ascii) {
            Some(6)
        } else {
            None
        };
        if let Some(t) = tier {
            if let Some(parent) = COURTHOUSES.iter().find(|e| e.name == bound.parent_courthouse) {
                let detail = format!("{} · {} yargı çevresi", bound.province, bound.district);
                consider(parent, t, Some(detail));
            }
        }
    }

    let mut ranked: Vec<_> = scored.into_values().collect();
    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.kind.cmp(&b.2.kind))
            .then_with(|| a.2.name.cmp(b.2.name))
    });

    let total_matches = ranked.len();
    let has_exact_match = ranked.iter().any(|(_, _, entry, _)| {
        normalize_search_key(entry.name) == q_exact
    });

    let mut results: Vec<AgencySuggestion> = ranked
        .into_iter()
        .take(limit)
        .map(|(_, recent_rank, entry, custom_detail)| {
            let base_detail = custom_detail.unwrap_or_else(|| entry.subtitle());
            let detail = if recent_rank != usize::MAX {
                format!("Kayıtlı · {base_detail}")
            } else {
                base_detail
            };
            AgencySuggestion {
                name: entry.name.to_string(),
                detail,
                is_custom: false,
            }
        })
        .collect();

    // Kullanıcının kayıtlı özel (katalog dışı) bir adliyesi aramayla eşleşiyorsa onu da ekle.
    for rec in &recent_clean {
        if find_courthouse(rec).is_some() {
            continue;
        }
        let rec_ex = normalize_search_key(rec);
        let rec_as = normalize_ascii_key(rec);
        if (rec_ex.contains(&q_exact) || rec_as.contains(&q_ascii))
            && !results.iter().any(|r| normalize_search_key(&r.name) == rec_ex)
        {
            results.insert(
                0,
                AgencySuggestion {
                    name: rec.clone(),
                    detail: "Kayıtlı özel adliye".to_string(),
                    is_custom: false,
                },
            );
        }
    }

    // Tam eşleşme yoksa kullanıcının yeni/özel bir adliyeyi serbestçe girebilmesini sağla.
    if !has_exact_match
        && !results
            .iter()
            .any(|r| normalize_search_key(&r.name) == q_exact)
    {
        results.push(AgencySuggestion {
            name: trimmed.to_string(),
            detail: "Özel giriş olarak kullan".to_string(),
            is_custom: true,
        });
    }

    (results, total_matches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsk_catalog_counts_and_integrity_match_official_sources() {
        assert_eq!(COURTHOUSES.len(), 598);
        assert_eq!(BOUND_DISTRICTS.len(), 406);
        assert_eq!(
            COURTHOUSES.iter().filter(|c| c.kind == CourthouseKind::Acm).count(),
            174
        );
        assert_eq!(
            COURTHOUSES
                .iter()
                .filter(|c| matches!(c.kind, CourthouseKind::Acm | CourthouseKind::CbsMulhakat))
                .count(),
            251
        );
        let provinces: HashSet<&str> = COURTHOUSES.iter().map(|c| c.province).collect();
        assert_eq!(provinces.len(), 81);
        for b in &BOUND_DISTRICTS {
            assert!(
                COURTHOUSES.iter().any(|c| c.name == b.parent_courthouse),
                "Eksik bağlı adliye: {} -> {}",
                b.district,
                b.parent_courthouse
            );
        }
    }

    #[test]
    fn finds_official_names_diacritics_and_controlled_aliases_without_guessing_ambiguous() {
        assert_eq!(find_courthouse("İstanbul Anadolu").unwrap().name, "İstanbul Anadolu");
        assert_eq!(find_courthouse("Anadolu").unwrap().name, "İstanbul Anadolu");
        assert_eq!(find_courthouse("Bakırköy").unwrap().name, "Bakırköy");
        assert_eq!(find_courthouse("bakirkoy").unwrap().name, "Bakırköy");
        assert_eq!(find_courthouse("Kahta").unwrap().name, "Kâhta");
        assert_eq!(find_courthouse("Milas").unwrap().name, "Milâs");
        assert_eq!(find_courthouse("Hakkari").unwrap().name, "Hakkâri");
        assert_eq!(find_courthouse("Kdz. Ereğli").unwrap().name, "Ereğli (Zonguldak)");
        assert_eq!(find_courthouse("Konya Ereğli").unwrap().name, "Ereğli (Konya)");
        assert_eq!(find_courthouse("Ankara Gölbaşı").unwrap().name, "Gölbaşı (Ankara)");
        assert_eq!(find_courthouse("Adıyaman Gölbaşı").unwrap().name, "Gölbaşı (Adıyaman)");

        // Belirsiz kısa adlarda tahminde bulunmaz.
        assert!(find_courthouse("Ereğli").is_none());
        assert!(find_courthouse("Gölbaşı").is_none());
        assert!(find_courthouse("Saray").is_none());
        assert!(find_courthouse("Yenice").is_none());
    }

    #[test]
    fn resolves_uyap_prosecution_bureau_and_court_units_cleanly() {
        assert_eq!(
            resolve_agency_from_uyap_unit("İstanbul Anadolu Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "İstanbul Anadolu"
        );
        assert_eq!(
            resolve_agency_from_uyap_unit("Anadolu Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "İstanbul Anadolu"
        );
        assert_eq!(
            resolve_agency_from_uyap_unit("Bakırköy Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "Bakırköy"
        );
        assert_eq!(
            resolve_agency_from_uyap_unit("Ankara Batı Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "Ankara Batı"
        );
        assert_eq!(
            resolve_agency_from_uyap_unit("Gebze Cumhuriyet Başsavcılığı"),
            "Gebze"
        );
        assert_eq!(
            resolve_agency_from_uyap_unit("Kdz. Ereğli Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "Ereğli (Zonguldak)"
        );
        assert_eq!(
            resolve_agency_from_uyap_unit("Kahta Cumhuriyet Başsavcılığı"),
            "Kâhta"
        );
        // Kovuşturma mahkeme birim adları bozuk "MAHKEMESİ CUMHURİYET BAŞSAVCILIĞI" üretmez.
        assert_eq!(
            resolve_agency_from_uyap_unit("Ankara 25. Asliye Ceza Mahkemesi"),
            "Ankara"
        );
        assert_eq!(
            resolve_agency_from_uyap_unit("İstanbul Anadolu 14. Asliye Ceza Mahkemesi"),
            "İstanbul Anadolu"
        );
        assert_eq!(
            resolve_agency_from_uyap_unit("Ankara Batı 2. Ağır Ceza Mahkemesi"),
            "Ankara Batı"
        );
        assert_eq!(
            resolve_agency_from_uyap_unit("Bakırköy 3. Çocuk Mahkemesi"),
            "Bakırköy"
        );
    }

    #[test]
    fn search_supports_provinces_bound_districts_ambiguous_names_and_custom_entry() {
        // İstanbul yazınca 11 faal İstanbul adliyesinin tamamı gelir.
        let (ist, _) = search_agencies("İstanbul", &[], 40);
        let ist_names: Vec<&str> = ist.iter().filter(|s| !s.is_custom).map(|s| s.name.as_str()).collect();
        for expected in [
            "İstanbul",
            "İstanbul Anadolu",
            "Bakırköy",
            "Küçükçekmece",
            "Büyükçekmece",
            "Gaziosmanpaşa",
            "Silivri",
            "Çatalca",
            "Beykoz",
            "Şile",
            "Adalar",
        ] {
            assert!(ist_names.contains(&expected), "İstanbul aramasında eksik: {expected}");
        }

        // Bağlı ilçe yönlendirmesi: Kadıköy -> İstanbul Anadolu, Etimesgut -> Ankara Batı
        let (kadikoy, _) = search_agencies("Kadıköy", &[], 20);
        assert_eq!(kadikoy[0].name, "İstanbul Anadolu");
        assert!(kadikoy[0].detail.contains("Kadıköy"));

        let (etimesgut, _) = search_agencies("Etimesgut", &[], 20);
        assert_eq!(etimesgut[0].name, "Ankara Batı");
        assert!(etimesgut[0].detail.contains("Etimesgut"));

        // Eş adlı ilçeler: Ereğli -> her ikisi de çıkar.
        let (eregli, _) = search_agencies("Ereğli", &[], 20);
        let eregli_names: Vec<&str> = eregli.iter().map(|s| s.name.as_str()).collect();
        assert!(eregli_names.contains(&"Ereğli (Konya)"));
        assert!(eregli_names.contains(&"Ereğli (Zonguldak)"));

        // Özel / yeni adliye serbest girişi.
        let (custom, total) = search_agencies("Yeni İlçe 2027", &[], 20);
        assert_eq!(total, 0);
        assert_eq!(custom.len(), 1);
        assert!(custom[0].is_custom);
        assert_eq!(custom[0].name, "Yeni İlçe 2027");
    }

    #[test]
    fn canonical_key_unifies_legacy_anadolu_with_istanbul_anadolu() {
        assert_eq!(
            canonical_agency_key("Anadolu"),
            canonical_agency_key("İstanbul Anadolu")
        );
        assert_eq!(canonical_agency_key("Kahta"), canonical_agency_key("Kâhta"));
        assert_eq!(
            canonical_agency_key("Kdz. Ereğli"),
            canonical_agency_key("Ereğli (Zonguldak)")
        );
    }
}

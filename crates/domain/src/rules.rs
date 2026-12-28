use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Duration, NaiveDate, Timelike};
use uuid::Uuid;

use crate::entities::{CaseFile, Party, PerformanceItem};
use crate::enums::{PartyRoleCode, ProcessType};

// ---------------------------------------------------------------------------
// DeadlineCalculator
// ---------------------------------------------------------------------------

pub struct DeadlineCalculator;

impl DeadlineCalculator {
    pub fn calculate_base_deadline(process_start_date: NaiveDate) -> NaiveDate {
        process_start_date + Duration::days(30)
    }

    pub fn calculate_deadline(file: &CaseFile) -> Result<NaiveDate, String> {
        let Some(start) = file.process_start_date else {
            return Err("Sürecin başlangıcını girin.".to_string());
        };
        let mut deadline = Self::calculate_base_deadline(start);
        if file.extension2_enabled && !file.extension1_enabled {
            return Err("İkinci ek süre için birinci ek süre etkin olmalıdır.".to_string());
        }
        if file.extension1_enabled {
            Self::validate_extension_days(file.extension1_days)?;
            deadline += Duration::days(file.extension1_days as i64);
        }
        if file.extension2_enabled {
            Self::validate_extension_days(file.extension2_days)?;
            deadline += Duration::days(file.extension2_days as i64);
        }
        Ok(deadline)
    }

    pub fn validate_extension_days(days: i32) -> Result<(), String> {
        if !(1..=20).contains(&days) {
            return Err("Ek süre 1 ile 20 gün arasında olmalıdır.".to_string());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// ExtensionPetition
// ---------------------------------------------------------------------------

pub struct ExtensionPetition;

impl ExtensionPetition {
    pub const FIRST_KIND: &'static str = "EkSureTalep1";
    pub const SECOND_KIND: &'static str = "EkSureTalep2";
    pub const FOLDER: &'static str = "Ek Süre Dilekçeleri";
    pub const TEMPLATE: &'static str = "Ek_Süre_Talep_Dilekce_Sablon.docx";
    pub const DEFAULT_DAYS: i32 = 20;
    pub const FIRST_REQUIRED: &'static str =
        "İkinci ek süre için önce verilmiş birinci ek süreyi kaydedin.";

    pub fn is_document_kind(kind: &str) -> bool {
        kind == Self::FIRST_KIND || kind == Self::SECOND_KIND
    }

    pub fn has_recorded_first(file: Option<&CaseFile>) -> bool {
        file.is_some_and(|file| {
            file.extension1_enabled && (1..=20).contains(&file.extension1_days)
        })
    }

    pub fn reference_date(start: NaiveDate, second: bool, first_days: i32) -> Result<NaiveDate, String> {
        let initial = DeadlineCalculator::calculate_base_deadline(start);
        if !second {
            return Ok(initial);
        }
        DeadlineCalculator::validate_extension_days(first_days)?;
        Ok(initial + Duration::days(first_days as i64))
    }

    pub fn validate(file: &CaseFile, second: bool, days: i32, reason: &str) -> Result<NaiveDate, String> {
        let Some(start) = file.process_start_date else {
            return Err("Önce sürecin başlangıcını girin.".to_string());
        };
        if second && !Self::has_recorded_first(Some(file)) {
            return Err(Self::FIRST_REQUIRED.to_string());
        }
        if !(1..=20).contains(&days) {
            return Err("Ek süre 1-20 gün arasında olmalıdır.".to_string());
        }
        if reason.trim().is_empty() {
            return Err("Ek süre talebinin gerekçesini yazın.".to_string());
        }
        Self::reference_date(start, second, file.extension1_days)
            .map_err(|_| "Son gün hesaplanamadı.".to_string())
    }
}

// ---------------------------------------------------------------------------
// AttorneyRepresentation
// ---------------------------------------------------------------------------

pub struct AttorneyRepresentation;

impl AttorneyRepresentation {
    /// Bağlantı tek anlamlıysa müvekkilin hemen ardından vekillerini getir.
    /// Diğer kişilerin ve aynı müvekkilin vekillerinin kendi sırası korunur.
    pub fn grouped(parties: &[Party]) -> Vec<(&Party, Option<&Party>)> {
        let mut clients = HashMap::new();
        for p in parties.iter().filter(|p| p.role_code != PartyRoleCode::Vekil) {
            clients.entry((p.case_id, p.id)).and_modify(|v| *v = None).or_insert(Some(p));
        }
        let client_of = |p: &Party| {
            let client = clients.get(&(p.case_id, p.attorney_client_id?)).copied().flatten()?;
            Self::is_client(p, client).then_some(client)
        };
        let mut lawyers = HashMap::new();
        for p in parties {
            if let Some(client) = client_of(p) {
                lawyers.entry((client.case_id, client.id)).or_insert_with(Vec::new).push(p);
            }
        }
        let mut result = Vec::with_capacity(parties.len());
        for p in parties {
            if client_of(p).is_some() { continue; }
            result.push((p, None));
            if p.role_code != PartyRoleCode::Vekil {
                if let Some(group) = lawyers.remove(&(p.case_id, p.id)) {
                    result.extend(group.into_iter().map(|lawyer| (lawyer, Some(p))));
                }
            }
        }
        result
    }


    pub fn is_client(attorney: &Party, client: &Party) -> bool {
        attorney.role_code == PartyRoleCode::Vekil
            && client.role_code != PartyRoleCode::Vekil
            && attorney.case_id == client.case_id
            && client.id != Uuid::nil()
            && attorney.id != client.id
    }

    pub fn resolve(attorney: &Party, parties: &[Party]) -> Option<Party> {
        let matches: Vec<&Party> = parties
            .iter()
            .filter(|p| {
                Some(p.id) == attorney.attorney_client_id && Self::is_client(attorney, p)
            })
            .take(2)
            .collect();
        if matches.len() == 1 {
            Some(matches[0].clone())
        } else {
            None
        }
    }

    pub fn offer_error(attorney: &Party, client: Option<&Party>) -> Option<String> {
        let name = format!("Vekil {} {}", attorney.first_name, attorney.last_name);
        match client {
            Some(client)
                if Some(client.id) == attorney.attorney_client_id
                    && Self::is_client(attorney, client) => {}
            _ => return Some(format!("{name}: dosyadan temsil edilen kişiyi seçin.")),
        }
        if attorney.bar_association.trim().is_empty() || attorney.bar_registration_no.trim().is_empty() {
            return Some(format!("{name}: baro ve sicil numarasını doldurun."));
        }
        None
    }
}

// ---------------------------------------------------------------------------
// LegalRepresentation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct LegalRepresentationPair {
    pub represented_party: Party,
    pub representative: Party,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OfferRecipientTarget {
    pub recipient: Party,
    pub represented_party: Option<Party>,
    pub attorney_client: Option<Party>,
}

pub struct LegalRepresentation;

impl LegalRepresentation {
    fn is_representative(party: &Party) -> bool {
        party.role_code != PartyRoleCode::Vekil
            && (party.is_legal_representative || crate::enums::PartyRoles::is_legal_representative(party.role_code))
    }

    pub fn resolve(case_id: Uuid, parties: &[Party]) -> Vec<LegalRepresentationPair> {
        // Follow stored links, never names, age, or a role label alone. A one-way
        // link from an older record is usable only when it is unambiguous.
        let mut counts: HashMap<Uuid, usize> = HashMap::new();
        for p in parties.iter().filter(|p| p.case_id == case_id && p.id != Uuid::nil()) {
            *counts.entry(p.id).or_default() += 1;
        }
        let local: HashMap<Uuid, &Party> = parties
            .iter()
            .filter(|p| p.case_id == case_id && p.id != Uuid::nil() && counts.get(&p.id) == Some(&1))
            .map(|p| (p.id, p))
            .collect();

        let mut candidates: HashMap<(Uuid, Uuid), LegalRepresentationPair> = HashMap::new();
        let mut consider = |person: &Party, representative: &Party| {
            if person.id == representative.id
                || Self::is_representative(person)
                || !Self::is_representative(representative)
                || person.represented_party_id.is_some()
                || representative.legal_representative_id.is_some()
            {
                return;
            }
            if let Some(stated) = person.legal_representative_id {
                if stated != representative.id {
                    return;
                }
            }
            if let Some(stated) = representative.represented_party_id {
                if stated != person.id {
                    return;
                }
            }
            candidates.insert(
                (person.id, representative.id),
                LegalRepresentationPair {
                    represented_party: person.clone(),
                    representative: representative.clone(),
                },
            );
        };

        for party in local.values() {
            if let Some(representative_id) = party.legal_representative_id {
                if let Some(representative) = local.get(&representative_id) {
                    consider(party, representative);
                }
            }
            if let Some(person_id) = party.represented_party_id {
                if let Some(represented) = local.get(&person_id) {
                    consider(represented, party);
                }
            }
        }

        let unique_represented: HashSet<Uuid> = candidates
            .values()
            .filter_map(|pair| {
                let count = candidates
                    .values()
                    .filter(|p| p.represented_party.id == pair.represented_party.id)
                    .count();
                (count == 1).then_some(pair.represented_party.id)
            })
            .collect();

        let mut by_representative: HashMap<Uuid, Vec<LegalRepresentationPair>> = HashMap::new();
        for pair in candidates.into_values() {
            by_representative
                .entry(pair.representative.id)
                .or_default()
                .push(pair);
        }
        let mut result: Vec<LegalRepresentationPair> = by_representative
            .into_values()
            .filter(|group| group.len() == 1)
            .map(|mut group| group.remove(0))
            .filter(|pair| unique_represented.contains(&pair.represented_party.id))
            .collect();
        result.sort_by_key(|pair| {
            parties
                .iter()
                .position(|p| p.id == pair.representative.id)
                .unwrap_or(usize::MAX)
        });
        result
    }

    pub fn select_offer_recipients(
        case_id: Uuid,
        parties: &[Party],
        respect_offer_flag: bool,
    ) -> Vec<OfferRecipientTarget> {
        let pairs = Self::resolve(case_id, parties);
        let represented: HashSet<Uuid> = pairs.iter().map(|p| p.represented_party.id).collect();
        let by_representative: HashMap<Uuid, Party> = pairs
            .into_iter()
            .map(|p| (p.representative.id, p.represented_party))
            .collect();
        parties
            .iter()
            .filter(|party| !represented.contains(&party.id))
            .map(|party| OfferRecipientTarget {
                recipient: party.clone(),
                represented_party: by_representative.get(&party.id).cloned(),
                attorney_client: if party.role_code == PartyRoleCode::Vekil {
                    AttorneyRepresentation::resolve(party, parties)
                } else {
                    None
                },
            })
            .filter(|target| {
                !respect_offer_flag
                    || target.recipient.offer_required
                    || target
                        .represented_party
                        .as_ref()
                        .map(|p| p.offer_required)
                        .unwrap_or(false)
            })
            .collect()
    }
}

// ---------------------------------------------------------------------------
// SupplementaryDocuments
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SupplementaryDocumentType {
    Notice,
    Segbis,
    Rogatory,
    Service,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupplementaryDocumentDefinition {
    pub doc_type: SupplementaryDocumentType,
    pub title: &'static str,
    pub label: &'static str,
    pub kind: &'static str,
    pub template_name: &'static str,
    pub file_stem: &'static str,
}

impl SupplementaryDocumentDefinition {
    pub fn needs_party(&self) -> bool {
        self.doc_type != SupplementaryDocumentType::Service
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SupplementaryDetails {
    pub prison: String,
    pub authority: String,
}

pub struct SupplementaryDocuments;

impl SupplementaryDocuments {
    pub const FOLDER: &'static str = "Ek Belgeler";

    pub const CATALOG: [SupplementaryDocumentDefinition; 4] = [
        SupplementaryDocumentDefinition {
            doc_type: SupplementaryDocumentType::Notice,
            label: "Muhtıra mektubu",
            title: "Muhtıra Mektubu",
            kind: "MuhtiraMektup",
            template_name: "Muhtira_Mektup_Sablon.docx",
            file_stem: "Muhtira-Mektubu",
        },
        SupplementaryDocumentDefinition {
            doc_type: SupplementaryDocumentType::Segbis,
            label: "SEGBİS dilekçesi",
            title: "SEGBİS Dilekçesi",
            kind: "SegbisDilekce",
            template_name: "Segbis_Dilekce_Sablon.docx",
            file_stem: "SEGBIS-Dilekcesi",
        },
        SupplementaryDocumentDefinition {
            doc_type: SupplementaryDocumentType::Rogatory,
            label: "İstinabe dilekçesi",
            title: "İstinabe Dilekçesi",
            kind: "IstinabeDilekcesi",
            template_name: "Istinabe_Dilekcesi_Sablon.docx",
            file_stem: "Istinabe-Dilekcesi",
        },
        SupplementaryDocumentDefinition {
            doc_type: SupplementaryDocumentType::Service,
            label: "Tebligat talebi",
            title: "Tebligat Talebi",
            kind: "TebligatTalebi",
            template_name: "Tebligat_Talebi_Dilekce_Sablon.docx",
            file_stem: "Tebligat-Talebi",
        },
    ];

    pub fn catalog() -> &'static [SupplementaryDocumentDefinition; 4] {
        &Self::CATALOG
    }

    pub fn definition(doc_type: SupplementaryDocumentType) -> SupplementaryDocumentDefinition {
        Self::CATALOG
            .iter()
            .copied()
            .find(|d| d.doc_type == doc_type)
            .expect("catalog covers every type")
    }

    pub fn is_kind(kind: &str) -> bool {
        Self::CATALOG.iter().any(|x| x.kind == kind)
    }

    pub fn full_name(party: &Party) -> String {
        party.full_name()
    }

    pub fn validate(
        doc_type: SupplementaryDocumentType,
        file: &CaseFile,
        parties: &[Party],
    ) -> Result<(), String> {
        if !Self::CATALOG.iter().any(|x| x.doc_type == doc_type) {
            return Err("Geçerli bir belge türü seçin.".to_string());
        }
        if file.agency_name.trim().is_empty() || file.conciliation_no.trim().is_empty() {
            return Err("Adli kurum ve uzlaştırma numarasını Dosya bilgileri bölümünde tamamlayın.".to_string());
        }
        if doc_type != SupplementaryDocumentType::Rogatory {
            let number = if file.process_type == ProcessType::Prosecution {
                &file.prosecution_no
            } else {
                &file.investigation_no
            };
            if number.trim().is_empty() {
                return Err("Soruşturma numarasını veya mahkeme adı ve esasını Dosya bilgileri bölümünde tamamlayın.".to_string());
            }
        }
        if parties.is_empty() || (doc_type != SupplementaryDocumentType::Service && parties.len() != 1) {
            return Err(if doc_type == SupplementaryDocumentType::Service {
                "Dosyaya en az bir taraf ekleyin.".to_string()
            } else {
                "Bu dosyadan bir taraf seçin.".to_string()
            });
        }
        let unique: HashSet<Uuid> = parties.iter().map(|p| p.id).collect();
        if parties.iter().any(|p| p.case_id != file.id || p.id == Uuid::nil()) || unique.len() != parties.len() {
            return Err("Belgedeki taraflar bu dosyaya ait olmalıdır.".to_string());
        }
        Ok(())
    }
}

pub const REPORT_NARRATIVE_PRESET_COUNT: usize = 4;

pub fn report_narrative_preset(index: usize) -> &'static str {
    match index {
        1 => "Taraflar edimli olarak uzlaşmış olup edimin şekli ve zamanı aşağıda belirtilmiştir.",
        2 => "Uzlaştırma süreci sonuçlandırılmış; taraflar arasında uzlaşma sağlanamamıştır.",
        3 => "Uzlaştırma süreci teklif aşamasında sonlandırılmıştır.",
        _ => "Uzlaştırma süreci taraflarla yürütülmüş ve sonuçlandırılmıştır.",
    }
}

pub fn is_report_narrative_preset(text: &str) -> bool {
    (0..REPORT_NARRATIVE_PRESET_COUNT).any(|index| text == report_narrative_preset(index))
}

/// Bir edim satırının gerçekten dolu sayılıp sayılmayacağı. Ekran/Word/PDF
/// gösterimi ve "edimli mi" kararı aynı ölçütü kullanır.
pub fn performance_item_has_content(item: &PerformanceItem) -> bool {
    !item.description.trim().is_empty()
        || !item.performance_type.trim().is_empty()
        || !item.recipient.trim().is_empty()
        || !item.amount_or_value.trim().is_empty()
        || item.due_date.is_some()
        || item.due_time.is_some()
        || !item.installment_info.trim().is_empty()
        || item.completed
}

pub fn has_performance_items(items: &[PerformanceItem]) -> bool {
    items.iter().any(performance_item_has_content)
}

/// Tek bir edimin Word/PDF ve ekran özetindeki numaralı satırı. Tamamen boş
/// kayıtlar için `None` döner; dolu alanlar Türkçe etiketleriyle bir kez yazılır.
pub fn performance_item_display_line(number: usize, item: &PerformanceItem) -> Option<String> {
    fn push(parts: &mut Vec<String>, label: &str, value: &str) {
        let value = value.trim();
        if !value.is_empty() {
            parts.push(format!("{label}: {value}"));
        }
    }
    if !performance_item_has_content(item) {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    push(&mut parts, "Açıklama", &item.description);
    push(&mut parts, "Edim türü", &item.performance_type);
    push(&mut parts, "Alıcı", &item.recipient);
    push(&mut parts, "Tutar/Değer", &item.amount_or_value);
    let mut date_time: Vec<String> = Vec::new();
    if let Some(date) = item.due_date {
        date_time.push(format!("{:02}.{:02}.{:04}", date.day(), date.month(), date.year()));
    }
    if let Some(time) = item.due_time {
        if time.second() == 0 {
            date_time.push(format!("{:02}:{:02}", time.hour(), time.minute()));
        } else {
            date_time.push(format!("{:02}:{:02}:{:02}", time.hour(), time.minute(), time.second()));
        }
    }
    if !date_time.is_empty() {
        parts.push(format!("Tarih/Saat: {}", date_time.join(" ")));
    }
    push(&mut parts, "Taksit", &item.installment_info);
    if item.completed {
        parts.push("Durum: Tamamlandı".to_string());
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("{number}. {}", parts.join("; ")))
    }
}

/// Dolu edimleri kayıtlı sırasına göre (SortOrder, eşitse verilen sıra)
/// numaralandırılmış satırlara çevirir.
pub fn performance_item_lines(items: &[PerformanceItem]) -> Vec<String> {
    let mut ordered: Vec<&PerformanceItem> = items.iter().collect();
    ordered.sort_by_key(|item| item.sort_order);
    let mut lines = Vec::new();
    for item in ordered {
        if let Some(line) = performance_item_display_line(lines.len() + 1, item) {
            lines.push(line);
        }
    }
    lines
}

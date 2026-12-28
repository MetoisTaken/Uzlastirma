use std::ops::Range;

use chrono::{Datelike, DateTime, Local, NaiveDate, Utc};
use uuid::Uuid;
use uzlastirma_domain::{AttorneyRepresentation, LegalRepresentation, PartyRoleCode, CaseFile, CaseStatus, DeadlineCalculator, Party, ProcessType, format_date};

use super::{Controller, fold_tr, push_fold_tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaseListSort {
    #[default]
    Deadline,
    AddedAt,
    CaseNumber,
}

impl CaseListSort {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::AddedAt,
            2 => Self::CaseNumber,
            _ => Self::Deadline,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Deadline => 0,
            Self::AddedAt => 1,
            Self::CaseNumber => 2,
        }
    }

    pub fn as_preference(self) -> &'static str {
        match self {
            Self::Deadline => "deadline",
            Self::AddedAt => "added",
            Self::CaseNumber => "number",
        }
    }

    pub fn from_preference(text: &str) -> Self {
        match text.trim() {
            "added" => Self::AddedAt,
            "number" => Self::CaseNumber,
            _ => Self::Deadline,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadlineInfo {
    pub deadline: NaiveDate,
    pub remaining_days: i64,
    pub remaining_days_text: String,
}

impl DeadlineInfo {
    pub fn for_case(file: &CaseFile, today: NaiveDate) -> Option<Self> {
        if file.status != CaseStatus::Open {
            return None;
        }
        let deadline = DeadlineCalculator::calculate_deadline(file).ok()?;
        let remaining_days = (deadline - today).num_days();
        let remaining_days_text = match remaining_days {
            ..0 => format!("{} gün gecikti", -remaining_days),
            0 => "Bugün son gün".into(),
            _ => format!("{remaining_days} gün kaldı"),
        };
        Some(Self { deadline, remaining_days, remaining_days_text })
    }
}

#[derive(Debug, Clone)]
pub struct PartyPreview {
    pub full_name: String,
    pub role_text: String,
    pub id: Uuid,
    pub linked: bool,
}

#[derive(Debug, Clone)]
pub struct CaseListRow {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub agency_name: String,
    pub conciliation_no: String,
    pub offense_summary: String,
    pub status_text: String,
    pub remaining_days: Option<i64>,
    pub remaining_days_text: String,
    pub deadline: Option<NaiveDate>,
    pub process_number_text: String,
    pub extension_badge_text: String,
    pub is_open: bool,
    pub is_trashed: bool,
    pub is_overdue: bool,
    pub is_due_soon: bool,
    pub has_extensions: bool,
    pub party_count_text: String,
    pub has_parties: bool,
    pub party_entries: Vec<PartyPreview>,
    pub deadline_hint: String,
}

#[derive(Debug, Clone, Default)]
pub struct DashboardData {
    pub rows: Vec<CaseListRow>,
    pub cases_count: usize,
    pub open_count: usize,
    pub total_count: usize,
    pub filter_options: Vec<String>,
    pub has_no_filtered_cases: bool,
    pub empty_message: String,
    pub search_result_summary: String,
}

impl Controller {
    pub fn reload_cases(&mut self) {
        match self.store.list_cases_with_parties() {
            Ok((cases, parties)) => {
                self.cases = cases;
                self.parties_by_case = parties;
                self.refresh_filter_options();
            }
            Err(error) => {
                self.log_failure("Dosya listesi", &error);
                let message = crate::errors::failure_message("Dosya listesi yenilenemedi", &error);
                self.message_error(message);
            }
        }
    }

    pub(super) fn upsert_cached_case(&mut self, file: CaseFile) {
        if let Some(existing) = self.cases.iter_mut().find(|c| c.id == file.id) {
            *existing = file;
        } else {
            self.cases.insert(0, file);
        }
        self.refresh_filter_options();
    }

    pub(super) fn remove_cached_case(&mut self, id: Uuid) {
        self.cases.retain(|c| c.id != id);
        self.parties_by_case.remove(&id);
        self.refresh_filter_options();
    }

    pub(super) fn update_cached_parties(&mut self, case_id: Uuid, parties: Vec<Party>) {
        if parties.is_empty() {
            self.parties_by_case.remove(&case_id);
        } else {
            self.parties_by_case.insert(case_id, parties);
        }
    }

    fn refresh_filter_options(&mut self) {
        self.case_filter_options = vec!["Açık".into(), "Kapalı".into(), "Tümü".into()];
        if self.cases.iter().any(|case| case.status.is_trashed()) {
            self.case_filter_options.push("Silinenler".into());
        }
        if self.case_filter_index >= self.case_filter_options.len() {
            self.case_filter_index = 0;
        }
    }

    pub fn set_search_text(&mut self, text: &str) {
        self.search_text = text.to_string();
    }

    pub fn search_text(&self) -> &str {
        &self.search_text
    }

    pub fn set_case_filter_index(&mut self, index: usize) {
        if index < self.case_filter_options.len() {
            self.case_filter_index = index;
        }
    }

    pub fn case_filter_index(&self) -> usize {
        self.case_filter_index
    }

    pub fn set_case_sort(&mut self, sort: CaseListSort) {
        self.case_sort = sort;
    }

    pub fn case_sort(&self) -> CaseListSort {
        self.case_sort
    }

    pub fn cases_count(&self) -> usize {
        self.cases.len()
    }

    pub fn current_case_deadline(&self) -> Option<DeadlineInfo> {
        DeadlineInfo::for_case(self.current_case.as_ref()?, Local::now().date_naive())
    }

    pub fn dashboard(&self) -> DashboardData {
        let today = Local::now().date_naive();
        let words: Vec<_> = self.search_text.split_whitespace().map(fold_tr).collect();
        let phones = searched_phones(&words);
        let mut rows = Vec::new();
        let mut search_buf = if words.is_empty() { String::new() } else { String::with_capacity(512) };
        let mut open_count = 0;
        let mut total_count = 0;
        for file in &self.cases {
            let open = file.status == CaseStatus::Open;
            let trashed = file.status.is_trashed();
            open_count += usize::from(open);
            total_count += usize::from(!trashed);
            let matches_state = match self.case_filter_index {
                3 => trashed,
                2 => !trashed,
                1 => !trashed && !open,
                _ => open,
            };
            if !matches_state {
                continue;
            }
            let parties = self.parties_by_case.get(&file.id).map(Vec::as_slice).unwrap_or_default();
            if words.is_empty() || matches_search(file, parties, &words, &phones, &mut search_buf) {
                rows.push(build_row(file, parties, today));
            }
        }
        match self.case_sort {
            CaseListSort::Deadline => rows.sort_by(|a, b| {
                let key = |row: &CaseListRow| match (row.is_open, row.deadline) {
                    (true, Some(date)) => (0u8, Some(date)),
                    (true, None) => (1, None),
                    _ => (2, None),
                };
                key(a)
                    .cmp(&key(b))
                    .then_with(|| b.created_at.cmp(&a.created_at))
                    .then_with(|| a.id.cmp(&b.id))
            }),
            CaseListSort::AddedAt => rows.sort_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then_with(|| a.id.cmp(&b.id))
            }),
            CaseListSort::CaseNumber => rows.sort_by(|a, b| {
                compare_case_numbers(&a.conciliation_no, &b.conciliation_no)
                    .then_with(|| b.created_at.cmp(&a.created_at))
                    .then_with(|| a.id.cmp(&b.id))
            }),
        }
        let has_no_filtered_cases = !self.cases.is_empty() && rows.is_empty();
        let empty_message = if !words.is_empty() {
            "Bu anahtar kelimelerle eşleşen dosya yok. Aramayı veya durum filtresini değiştirin."
        } else if self.case_filter_index == 3 {
            "Silinen dosya yok."
        } else if self.case_filter_index == 0 {
            "Açık dosyanız yok. Yeni dosya oluşturabilir veya Kapalı / Tümü filtresine geçebilirsiniz."
        } else {
            "Bu durumda dosya yok. Diğer durum filtrelerine bakabilirsiniz."
        };
        let search_result_summary = if words.is_empty() && self.case_filter_index != 3 {
            format!("Açık dosyalar: {open_count} (toplam {total_count})")
        } else {
            // Silinenler yalnız kendi görünümünde sayılır.
            let shown_total = if self.case_filter_index == 3 { self.cases.len() - total_count } else { total_count };
            format!("{} / {shown_total} dosya", rows.len())
        };
        DashboardData {
            rows,
            cases_count: self.cases.len(),
            open_count,
            total_count,
            filter_options: self.case_filter_options.clone(),
            has_no_filtered_cases,
            empty_message: empty_message.into(),
            search_result_summary,
        }
    }
}

fn parse_case_number(text: &str) -> Option<(u64, u64)> {
    let (year, number) = text.trim().split_once('/')?;
    let year = year.trim();
    let number = number.trim();
    if year.is_empty()
        || number.is_empty()
        || !year.bytes().all(|b| b.is_ascii_digit())
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((year.parse().ok()?, number.parse().ok()?))
}

fn compare_case_numbers(a: &str, b: &str) -> std::cmp::Ordering {
    match (parse_case_number(a), parse_case_number(b)) {
        (Some(left), Some(right)) => right.cmp(&left),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => fold_tr(a.trim())
            .cmp(&fold_tr(b.trim()))
            .then_with(|| a.trim().cmp(b.trim())),
    }
}

/// Telefon sayılacak kadar uzun olmayan sayı yalnız yazıldığı gibi aranır.
const MIN_PHONE_SEARCH_DIGITS: usize = 7;

/// Boşluk, tire, parantez ve ülke kodu farkını kaldırır: "+90 (532) 123-45-67" → "5321234567".
fn phone_key(value: &str) -> String {
    let digits: String = value.chars().filter(char::is_ascii_digit).collect();
    let national = match digits.strip_prefix("0090") {
        Some(rest) => rest,
        None if digits.len() >= 12 => digits.strip_prefix("90").unwrap_or(&digits),
        None => &digits,
    };
    national.strip_prefix('0').unwrap_or(national).to_string()
}

/// Aramadaki telefonlar: kapsadığı kelimeler ve karşılaştırılacak rakamlar. Numara boşlukla
/// yazılabildiği için art arda gelen sayı kelimeleri birlikte de denenir.
fn searched_phones(words: &[String]) -> Vec<(Range<usize>, String)> {
    let numeric = |word: &String| word.chars().all(|c| c.is_ascii_digit() || "+-().".contains(c));
    let mut phones = Vec::new();
    for start in 0..words.len() {
        let length = words[start..].iter().take_while(|word| numeric(word)).count();
        for end in start + 1..=start + length {
            let key = phone_key(&words[start..end].concat());
            if key.len() >= MIN_PHONE_SEARCH_DIGITS {
                phones.push((start..end, key));
            }
        }
    }
    phones
}

fn matches_search(
    file: &CaseFile,
    parties: &[Party],
    words: &[String],
    phones: &[(Range<usize>, String)],
    buf: &mut String,
) -> bool {
    use std::fmt::Write;
    buf.clear();
    let mut push = |text: &str| {
        if !buf.is_empty() {
            buf.push(' ');
        }
        push_fold_tr(buf, text);
    };
    push(&file.conciliation_no);
    push(&file.investigation_no);
    push(&file.prosecution_no);
    push(&file.offense_summary);
    push(&file.agency_name);
    if parties.is_empty() {
        buf.push_str(" henuz taraf eklenmedi");
    } else {
        buf.push(' ');
        for (i, party) in parties.iter().enumerate() {
            if i > 0 {
                buf.push_str("; ");
            }
            push_fold_tr(buf, &party.role_display_name);
            buf.push_str(": ");
            push_fold_tr(buf, &party.first_name);
            buf.push(' ');
            push_fold_tr(buf, &party.last_name);
        }
        for party in parties {
            buf.push(' ');
            push_fold_tr(buf, &party.father_name);
            buf.push(' ');
            push_fold_tr(buf, &party.mother_name);
            buf.push(' ');
            push_fold_tr(buf, &party.birth_place);
            buf.push(' ');
            push_fold_tr(buf, &party.turkey_address);
            buf.push(' ');
            push_fold_tr(buf, &party.phone);
            buf.push(' ');
            push_fold_tr(buf, &party.tc_kimlik_no);
            if let Some(d) = party.birth_date {
                let _ = write!(buf, " {:02}.{:02}.{:04}", d.day(), d.month(), d.year());
            }
        }
    }
    let party_phones: Vec<_> = if phones.is_empty() {
        Vec::new()
    } else {
        parties.iter().map(|party| phone_key(&party.phone)).collect()
    };
    words.iter().enumerate().all(|(index, word)| {
        buf.contains(word.as_str())
            || phones.iter().any(|(range, key)| {
                range.contains(&index) && party_phones.iter().any(|phone| phone.contains(key))
            })
    })
}

pub fn party_previews(parties: &[Party]) -> Vec<PartyPreview> {
    AttorneyRepresentation::grouped(parties).into_iter().map(|(party, client)| PartyPreview {
        id: party.id,
        full_name: party.full_name(),
        linked: client.is_some(),
        role_text: if let Some(client) = client {
            format!("Vekil · Müvekkil: {}", client.full_name())
        } else if party.is_legal_representative {
            "Kanuni temsilci".into()
        } else {
            party.role_display_name.clone()
        },
    }).collect()
}

impl Controller {
    fn info_source(&self, case: Option<Uuid>, id: Uuid) -> Option<(&Party, &[Party])> {
        let people = match case {
            Some(key) => self.parties_by_case.get(&key)?.as_slice(),
            None => self.parties.as_slice(),
        };
        let mut matches = people.iter().filter(|p| p.id == id);
        let person = matches.next()?;
        matches.next().is_none().then_some((person, people))
    }

    // Yalnız imlecin üzerinde durduğu kayıt için, mevcut önbellekten.
    pub fn party_info(&self, case: Option<Uuid>, id: Uuid) -> Vec<(&'static str, String)> {
        self.info_source(case, id).map(|(p, people)| party_details(p, people)).unwrap_or_default()
    }

    pub fn identity_for_copy(&self, case: Option<Uuid>, id: Uuid) -> Option<&str> {
        identity_digits(self.info_source(case, id)?.0)
    }
}

fn identity_digits(party: &Party) -> Option<&str> {
    let tc = party.tc_kimlik_no.trim();
    (tc.len() == 11 && tc.bytes().all(|b| b.is_ascii_digit())).then_some(tc)
}

fn party_details(party: &Party, people: &[Party]) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    let mut add = |key: &'static str, value: &str| {
        if !value.trim().is_empty() { rows.push((key, value.trim().to_string())); }
    };
    add("Ad soyad", &party.full_name());
    add("Rol", if party.is_legal_representative { "Kanuni temsilci" } else { &party.role_display_name });
    if party.role_code == PartyRoleCode::Vekil {
        if let Some(client) = AttorneyRepresentation::resolve(party, people) {
            add("Müvekkil", &client.full_name());
        }
    } else {
        for lawyer in people.iter().filter(|p| p.attorney_client_id == Some(party.id) && AttorneyRepresentation::is_client(p, party)) {
            add("Vekil", &lawyer.full_name());
        }
    }
    for pair in LegalRepresentation::resolve(party.case_id, people) {
        if party.id == pair.represented_party.id {
            add("Kanuni temsilci", &pair.representative.full_name());
        } else if party.id == pair.representative.id {
            add("Temsil edilen", &pair.represented_party.full_name());
        }
    }
    add("Telefon", &super::loaded_phone(&party.phone));
    add("Adres", &party.turkey_address);
    if let Some(tc) = identity_digits(party) {
        add("T.C. kimlik no", &format!("•••••••{}", &tc[7..]));
    }
    add("Baro", &party.bar_association);
    add("Sicil no", &party.bar_registration_no);
    add("Doğum tarihi", &format_date(party.birth_date));
    add("Doğum yeri", &party.birth_place);
    add("Anne adı", &party.mother_name);
    add("Baba adı", &party.father_name);
    add("Teklif seçimi", if party.offer_required { "Evet" } else { "Hayır" });
    rows
}

#[test]
fn kisi_bilgileri_ve_vekil_sirasi() {
    let person = Party { phone: "05321234567".into(), tc_kimlik_no: "12345678901".into(),
        first_name: "Deniz".into(), last_name: "Kaya".into(), turkey_address: "Örnek Mahallesi".into(), ..Default::default() };
    let lawyer = Party { role_code: PartyRoleCode::Vekil, first_name: "Ali".into(), last_name: "Can".into(),
        attorney_client_id: Some(person.id), case_id: person.case_id, ..Default::default() };
    let second = Party { id: Uuid::new_v4(), ..lawyer.clone() };
    let other = Party::default();
    let all = [lawyer.clone(), person.clone(), other.clone(), second.clone()];
    assert_eq!(party_previews(&all).iter().map(|p| p.id).collect::<Vec<_>>(), [person.id, lawyer.id, second.id, other.id]);
    assert!(party_details(&lawyer, &all).contains(&("Müvekkil", "Deniz Kaya".into())));
    let info = party_details(&person, &all);
    assert_eq!(info.iter().filter(|(key, _)| *key == "Vekil").count(), 2);
    assert!(info.contains(&("Telefon", "0532 123 45 67".into())));
    assert!(info.contains(&("Adres", "Örnek Mahallesi".into())));
    assert!(info.contains(&("T.C. kimlik no", "•••••••8901".into())));
    assert!(!info.iter().any(|(_, value)| value.contains("12345678901")));
    assert!(!info.iter().any(|(_, value)| value.is_empty()));
}

fn build_row(file: &CaseFile, parties: &[Party], today: NaiveDate) -> CaseListRow {
    let is_open = file.status == CaseStatus::Open;
    let is_trashed = file.status.is_trashed();
    let status_text = if is_trashed {
        "Silinenler"
    } else {
        match file.status {
            CaseStatus::Closed => "Kapalı",
            CaseStatus::Archived => "Arşivde",
            _ => "Açık",
        }
    };
    let deadline_info = DeadlineInfo::for_case(file, today);
    let remaining_days = deadline_info.as_ref().map(|info| info.remaining_days);
    let deadline = deadline_info.as_ref().map(|info| info.deadline);
    let (remaining_days_text, deadline_hint) = if let Some(info) = deadline_info {
        (info.remaining_days_text, format!("Son gün: {}", format_date(Some(info.deadline))))
    } else {
        let (text, hint) = if is_trashed {
            ("Geri yüklenebilir", "Dosyanın belgeleri ve tarafları yerinde korunur.")
        } else if !is_open {
            ("Tamamlandı", "Dosya tamamlandı.")
        } else if file.process_start_date.is_none() {
            ("Tarih eksik", "Başlangıç tarihi girilmedi.")
        } else {
            ("Süreyi kontrol edin", "Başlangıç tarihi ve ek süre bilgilerini kontrol edin.")
        };
        (text.into(), hint.into())
    };
    let has_extensions = file.extension1_enabled || file.extension2_enabled;
    let extension_days = i64::from(if file.extension1_enabled { file.extension1_days } else { 0 })
        + i64::from(if file.extension2_enabled { file.extension2_days } else { 0 });
    let extension_badge_text = if has_extensions { format!("+{extension_days} gün ek süre") } else { String::new() };
    let process_number_text = if file.process_type == ProcessType::Prosecution {
        if file.prosecution_no.trim().is_empty() {
            "Kovuşturma".to_string()
        } else {
            format!("Kovuşturma: {}", file.prosecution_no.trim())
        }
    } else if file.investigation_no.trim().is_empty() {
        "Soruşturma".to_string()
    } else {
        format!("Soruşturma: {}", file.investigation_no.trim())
    };
    let offense_summary = if !file.offense_summary.trim().is_empty() {
        file.offense_summary.clone()
    } else if !is_open && !file.result.trim().is_empty() {
        file.result.clone()
    } else {
        String::new()
    };
    let party_entries = party_previews(parties);
    CaseListRow {
        id: file.id,
        created_at: file.created_at,
        agency_name: file.agency_name.clone(),
        conciliation_no: file.conciliation_no.clone(),
        offense_summary,
        status_text: status_text.into(),
        remaining_days,
        remaining_days_text,
        deadline,
        process_number_text,
        extension_badge_text,
        is_open,
        is_trashed,
        is_overdue: remaining_days.is_some_and(|days| days < 0),
        is_due_soon: remaining_days.is_some_and(|days| (0..=7).contains(&days)),
        has_extensions,
        party_count_text: parties.len().to_string(),
        has_parties: !parties.is_empty(),
        party_entries,
        deadline_hint,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use uzlastirma_persistence::{CaseDeletionMode, Store};

    use super::*;
    use crate::GenerationKind;

    /// Belge üretimi "dosya bu arada değişti mi" sorusunu bellekteki listeye bakarak yanıtlar.
    fn same_as_stored(c: &Controller, step: &str) {
        let (cases, parties) = c.store.list_cases_with_parties().unwrap();
        assert_eq!(c.cases, cases, "{step}");
        assert_eq!(c.parties_by_case, parties, "{step}");
    }

    fn new_case(c: &mut Controller, number: &str) {
        c.new_case();
        c.case_form.agency_name = "Küçükçekmece".into();
        c.case_form.conciliation_no = number.into();
        c.case_form.investigation_no = format!("S-{number}");
        c.case_form.offense_summary = " Örnek suç ".into();
        c.case_form.process_start_date_text = "11.11.2026".into();
        c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
        c.case_form.report_date_text = "19.11.2026".into();
        c.case_form.report_place = " Küçükçekmece ".into();
        c.report_form.narrative = "Anlatım".into();
        assert!(c.save_case(), "{}", c.message);
    }

    fn add_party(c: &mut Controller, first: &str, tc: &str) {
        c.reset_party_form();
        c.party_form.first_name = format!(" {first} ");
        c.party_form.last_name = "Kaya".into();
        c.party_form.tc_kimlik_no = tc.into();
        assert!(c.add_party(), "{}", c.message);
    }

    fn generate(c: &mut Controller, kind: GenerationKind) {
        c.confirm_overwrite = true;
        let plan = c.prepare_generation(kind).unwrap_or_else(|| panic!("{}", c.message));
        let cancelled = AtomicBool::new(false);
        let result = plan.run(&cancelled, |_| {});
        assert!(c.finish_generation(result, &cancelled), "{}", c.message);
    }

    #[test]
    fn cached_list_equals_the_database_after_every_operation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(dir.path().join("Veriler"), dir.path().join("Dosyalar")).unwrap());
        let templates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
        let mut c = Controller::new(store, templates);
        c.profile_form.full_name = "Ayşe Uzlaştırmacı".into();
        c.profile_form.tc_kimlik_no = "01234567890".into();
        c.profile_form.registry_no = "12345".into();
        assert!(c.save_profile(), "{}", c.message);

        for number in ["2026/1", "2026/2", "2026/3"] {
            new_case(&mut c, number);
            same_as_stored(&c, "yeni dosya");
        }
        let id = c.cases[1].id;
        assert!(c.open_case(id));
        c.case_form.offense_summary = "Değişen suç".into();
        assert!(c.save_case(), "{}", c.message);
        same_as_stored(&c, "dosya düzenleme");
        c.report_form.narrative = "Yeni anlatım".into();
        assert!(c.save_report_draft(), "{}", c.message);
        same_as_stored(&c, "rapor taslağı");

        add_party(&mut c, "Ali", "10000000008");
        add_party(&mut c, "Ece", "10000000016");
        same_as_stored(&c, "taraf ekleme");
        let party = c.parties[0].id;
        c.edit_party(party);
        c.party_form.first_name = "Veli".into();
        assert!(c.add_party(), "{}", c.message);
        same_as_stored(&c, "taraf düzenleme");

        // Belgesi olan dosyada taraf silinmez; silme belgelerden önce sınanır.
        add_party(&mut c, "Can", "10000000024");
        let last = c.parties[2].id;
        c.request_delete_party(last);
        assert!(c.confirm_delete_party(), "{}", c.message);
        same_as_stored(&c, "taraf silme");

        // Kayıttan sonra düzeltilen alan belgeyle birlikte dosyaya da kaydedilir.
        c.case_form.offense_summary = "Belgeyle düzeltilen suç".into();
        generate(&mut c, GenerationKind::Report);
        same_as_stored(&c, "rapor üretimi");
        assert_eq!(c.cases[1].offense_summary, "Belgeyle düzeltilen suç");
        c.case_form.offense_summary = "Teklifle düzeltilen suç".into();
        generate(&mut c, GenerationKind::Offers);
        same_as_stored(&c, "teklif üretimi");
        assert_eq!(c.cases[1].offense_summary, "Teklifle düzeltilen suç");
        c.set_petition_reason("Ortak görüşme tarihi belirlenemedi");
        generate(&mut c, GenerationKind::Extension);
        same_as_stored(&c, "ek süre");
        assert!(c.remove_recorded_extension(), "{}", c.message);
        same_as_stored(&c, "ek süreyi kaldırma");

        assert!(c.close_case(), "{}", c.message);
        same_as_stored(&c, "dosya kapatma");
        assert!(c.reopen_case(), "{}", c.message);
        same_as_stored(&c, "yeniden açma");
        assert!(c.delete_current_case(CaseDeletionMode::ApplicationOnly), "{}", c.message);
        same_as_stored(&c, "dosya silme");

        let mut trashed = c.cases[0].clone();
        trashed.status = CaseStatus::TrashedClosed;
        c.store.save_case(&trashed).unwrap();
        c.reload_cases();
        assert!(c.restore_deleted_case(trashed.id), "{}", c.message);
        same_as_stored(&c, "geri yükleme");
    }
}

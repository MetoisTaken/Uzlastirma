use std::collections::HashSet;

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone, Utc};
use uuid::Uuid;

use uzlastirma_domain::{
    CaseFile, CaseStatus, ExtensionPetition, MediatorProfile, Party, PartyRoleCode, PartyRoles,
    ProcessType, REPORT_RESULT_NO_AGREEMENT, REPORT_RESULT_OFFER_STAGE_ENDED, REPORT_RESULT_PARTIAL,
    REPORT_RESULT_WITHOUT_PERFORMANCE, REPORT_RESULT_WITH_PERFORMANCE,
};

use crate::models::{
    UyapCaseSummary, UyapPartyAddress, UyapPartyRaw, UyapProfilePayload, UyapRequestRaw,
    UyapSnapshot,
};

/// UYAP'tan eşlenen profil verisi.
#[derive(Debug, Clone, Default)]
pub struct MappedProfile {
    pub profile: MediatorProfile,
    pub has_identity: bool,
}

/// UYAP'tan eşlenen taraf kaydı ve dış anahtarı.
#[derive(Debug, Clone)]
pub struct MappedParty {
    pub uyap_kisi_kurum_no: Option<String>,
    pub party: Party,
    pub guardian_names: Vec<String>,
}

/// UYAP'tan eşlenen dosya kaydı ve dış anahtarları.
#[derive(Debug, Clone)]
pub struct MappedCase {
    pub uyap_dosya_id: Option<String>,
    pub uyap_birim_id: Option<String>,
    pub case_file: CaseFile,
    pub parties: Vec<MappedParty>,
    pub is_active_on_uyap: bool,
    pub is_closed_on_uyap: bool,
}

/// Birleştirilmiş ve mükerrerden arındırılmış tam eşitleme paketi.
#[derive(Debug, Clone, Default)]
pub struct MappedSnapshot {
    pub profile: MappedProfile,
    pub cases: Vec<MappedCase>,
    pub skipped_rejected: usize,
    pub incoming_count: usize,
    pub warnings: Vec<String>,
}

/// Türkçe harf duyarlı küçük harf dönüşümü (`İ -> i`, `I -> ı`).
pub fn turkish_lower(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            'İ' => out.push('i'),
            'I' => out.push('ı'),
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
    out
}

/// UYAP tarih değerlerini (epoch ms, ISO 8601, `dd.MM.yyyy`, `dd/MM/yyyy`) `NaiveDate` olarak çözer.
pub fn parse_uyap_date(raw: &str) -> Option<NaiveDate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" || trimmed == "-" {
        return None;
    }

    // Epoch milisaniye veya saniye (UYAP Java Date JSON serileştirmesi, Türkiye UTC+3).
    if trimmed.chars().all(|c| c.is_ascii_digit()) && trimmed.len() >= 9 {
        if let Ok(num) = trimmed.parse::<i64>() {
            let utc = if trimmed.len() >= 12 {
                DateTime::<Utc>::from_timestamp_millis(num)
            } else {
                DateTime::<Utc>::from_timestamp(num, 0)
            }?;
            let istanbul = FixedOffset::east_opt(3 * 3600)?;
            return Some(istanbul.from_utc_datetime(&utc.naive_utc()).date_naive());
        }
    }

    // İlk tarih parçasını al (saat/bölge bilgisini ayır).
    let date_part = trimmed.split(['T', ' ']).next().unwrap_or(trimmed);

    if let Ok(d) = NaiveDate::parse_from_str(date_part, "%Y-%m-%d") {
        return Some(d);
    }
    if let Ok(d) = NaiveDate::parse_from_str(date_part, "%d.%m.%Y") {
        return Some(d);
    }
    if let Ok(d) = NaiveDate::parse_from_str(date_part, "%d/%m/%Y") {
        return Some(d);
    }
    if let Ok(d) = NaiveDate::parse_from_str(date_part, "%Y/%m/%d") {
        return Some(d);
    }
    None
}

/// T.C. kimlik numarasını yalnızca 11 rakam kalacak biçimde temizler.
pub fn normalize_tckn(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 11 {
        digits
    } else {
        String::new()
    }
}

/// Türkiye telefon numarasını `05XX XXX XX XX` biçimine normalize eder.
pub fn normalize_phone(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let local = if digits.len() == 10 && !digits.starts_with('0') {
        format!("0{digits}")
    } else if digits.len() == 11 && digits.starts_with('0') {
        digits
    } else if digits.len() == 12 && digits.starts_with("90") {
        format!("0{}", &digits[2..])
    } else if digits.len() == 14 && digits.starts_with("0090") {
        format!("0{}", &digits[4..])
    } else {
        return String::new();
    };
    if local.len() != 11 {
        return String::new();
    }
    format!(
        "{} {} {} {}",
        &local[0..4],
        &local[4..7],
        &local[7..9],
        &local[9..11]
    )
}

/// Türkiye IBAN numarasını `TRXX XXXX ...` 4'lü gruplara ayırır.
pub fn normalize_iban(raw: &str) -> String {
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if compact.is_empty() {
        return String::new();
    }
    let with_prefix = if compact.len() == 24 && compact.chars().all(|c| c.is_ascii_digit()) {
        format!("TR{compact}")
    } else {
        compact
    };
    if !with_prefix.starts_with("TR") || with_prefix.len() != 26 {
        return raw.trim().to_string();
    }
    with_prefix
        .as_bytes()
        .chunks(4)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Tam adı `first_name` ve `last_name` olarak ayırır (son kelime soyad kabul edilir).
pub fn split_full_name(full: &str) -> (String, String) {
    let tokens: Vec<&str> = full.split_whitespace().collect();
    match tokens.as_slice() {
        [] => (String::new(), String::new()),
        [single] => ((*single).to_string(), String::new()),
        [head @ .., last] => (head.join(" "), (*last).to_string()),
    }
}

/// UYAP `birimAdi` değerini resmî HSK adliye kataloğunu kullanarak standart savcılık/adliye adına çözer.
pub fn normalize_agency_name(birim_adi: &str) -> String {
    uzlastirma_domain::resolve_agency_from_uyap_unit(birim_adi)
}

/// `birimAdi` ve `dosyaTurKodAciklama` alanlarından Soruşturma / Kovuşturma ayrımını yapar.
pub fn detect_process_type(summary: &UyapCaseSummary) -> ProcessType {
    let combined = turkish_lower(&format!(
        "{} {}",
        summary.birim_adi, summary.dosya_tur_kod_aciklama
    ));
    if combined.contains("mahkeme") || combined.contains("kovuşturma") || combined.contains("kovusturma") {
        ProcessType::Prosecution
    } else {
        ProcessType::Investigation
    }
}

/// UYAP dosya durum kodunu ve metnini değerlendirir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UyapCaseDisposition {
    Active,
    Closed,
    RejectedOrWithdrawn,
}

pub fn classify_case_disposition(summary: &UyapCaseSummary, from_active_list: bool) -> UyapCaseDisposition {
    let code = summary.uzlastirmaci_dosya_durum_kod;
    let status_text = turkish_lower(&format!(
        "{} {}",
        summary.uzl_cbs_dosya_durumu, summary.uzlastirmaci_dosya_durumu
    ));

    // Görevlendirme reddedildi / geri alındı kodları (portal: p(e) = 6, 9, 11, 12).
    if matches!(code, Some(6 | 9 | 11 | 12))
        || status_text.contains("reddedildi")
        || status_text.contains("geri alındı")
        || status_text.contains("geri alindi")
        || status_text.contains("çekildi")
        || status_text.contains("cekildi")
    {
        return UyapCaseDisposition::RejectedOrWithdrawn;
    }

    // Rapor kabul edildi (kod 10) veya sonuç açıklaması doluysa kapalıdır.
    if code == Some(10)
        || status_text.contains("rapor kabul")
        || status_text.contains("tamamland")
        || status_text.contains("kapatıld")
        || status_text.contains("kapatild")
        || (!from_active_list && !summary.uzlasma_sonuc_turu_acklm.trim().is_empty())
    {
        return UyapCaseDisposition::Closed;
    }

    if from_active_list || matches!(code, Some(1..=4)) {
        return UyapCaseDisposition::Active;
    }

    // Geçmiş rapor listesinden gelip aktif kodu taşımayan kayıtları kapalı olarak al.
    UyapCaseDisposition::Closed
}

/// UYAP uzlaştırma sonuç metnini uygulamanın standart sonuç sabitlerine çevirir.
pub fn map_report_result(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = turkish_lower(trimmed);
    if lower.contains("kısmi") || lower.contains("kismi") {
        REPORT_RESULT_PARTIAL.to_string()
    } else if lower.contains("edimsiz") {
        REPORT_RESULT_WITHOUT_PERFORMANCE.to_string()
    } else if lower.contains("edimli") {
        REPORT_RESULT_WITH_PERFORMANCE.to_string()
    } else if lower.contains("teklif") || lower.contains("red") || lower.contains("ret") {
        REPORT_RESULT_OFFER_STAGE_ENDED.to_string()
    } else if lower.contains("sağlanamad")
        || lower.contains("saglanamad")
        || lower.contains("uzlaşamad")
        || lower.contains("uzlasamad")
        || lower.contains("ulaşılamad")
        || lower.contains("ulasilamad")
        || lower.contains("olumsuz")
    {
        REPORT_RESULT_NO_AGREEMENT.to_string()
    } else if lower.contains("uzlaşma sağland") || lower.contains("uzlasma sagland") || lower.contains("olumlu") {
        REPORT_RESULT_WITHOUT_PERFORMANCE.to_string()
    } else {
        trimmed.to_string()
    }
}

/// UYAP taraf rol metnini `PartyRoleCode` değerine eşler.
pub fn map_party_role(raw: &str) -> PartyRoleCode {
    let lower = turkish_lower(raw.trim());
    if lower.contains("suça sürüklenen çocuk")
        || lower.contains("suca suruklenen cocuk")
        || lower.contains("mağdur çocuk")
        || lower.contains("magdur cocuk")
        || lower.contains("adli süreçteki çocuk")
        || lower.contains("adli surecteki cocuk")
        || lower.contains("ssç")
    {
        if lower.contains("temsilci") || lower.contains("veli") || lower.contains("vasi") {
            return PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi;
        }
        return PartyRoleCode::AdliSurectekiCocuk;
    }

    let is_rep = lower.contains("temsilci") || lower.contains("veli") || lower.contains("vasi");

    if lower.contains("müşteki") && lower.contains("şüpheli") {
        if lower.find("müşteki") < lower.find("şüpheli") {
            return PartyRoleCode::MustekiSupheli;
        }
        return PartyRoleCode::SupheliMusteki;
    }
    if lower.contains("musteki") && lower.contains("supheli") {
        if lower.find("musteki") < lower.find("supheli") {
            return PartyRoleCode::MustekiSupheli;
        }
        return PartyRoleCode::SupheliMusteki;
    }

    if lower.contains("müdafi") || lower.contains("mudafi") {
        return PartyRoleCode::Mudafi;
    }
    if lower.contains("vekil") || lower.contains("avukat") {
        return PartyRoleCode::Vekil;
    }
    if lower.contains("tercüman") || lower.contains("tercuman") {
        return PartyRoleCode::Tercuman;
    }
    if lower.contains("zarar gören") || lower.contains("zarar goren") {
        return if is_rep {
            PartyRoleCode::SuctanZararGoreninKanuniTemsilcisi
        } else {
            PartyRoleCode::SuctanZararGoren
        };
    }
    if lower.contains("katılan") || lower.contains("katilan") {
        return if is_rep {
            PartyRoleCode::KatilaninKanuniTemsilcisi
        } else {
            PartyRoleCode::Katilan
        };
    }
    if lower.contains("mağdur") || lower.contains("magdur") {
        return if is_rep {
            PartyRoleCode::MagdurunKanuniTemsilcisi
        } else {
            PartyRoleCode::Magdur
        };
    }
    if lower.contains("müşteki") || lower.contains("musteki") {
        return if is_rep {
            PartyRoleCode::MustekiKanuniTemsilcisi
        } else {
            PartyRoleCode::Musteki
        };
    }
    if lower.contains("şüpheli") || lower.contains("supheli") {
        return if is_rep {
            PartyRoleCode::SuphelininKanuniTemsilcisi
        } else {
            PartyRoleCode::Supheli
        };
    }
    if lower.contains("sanık") || lower.contains("sanik") {
        return if is_rep {
            PartyRoleCode::SaniginKanuniTemsilcisi
        } else {
            PartyRoleCode::Sanik
        };
    }
    if lower.contains("alacaklı") || lower.contains("alacakli") {
        return PartyRoleCode::Alacakli;
    }
    if lower.contains("borçlu") || lower.contains("borclu") {
        return if is_rep {
            PartyRoleCode::BorclununKanuniTemsilcisi
        } else {
            PartyRoleCode::Borclu
        };
    }
    if is_rep {
        return PartyRoleCode::MagdurunKanuniTemsilcisi;
    }
    PartyRoleCode::Supheli
}

fn guardian_role_for(principal_role: PartyRoleCode) -> PartyRoleCode {
    match principal_role {
        PartyRoleCode::AdliSurectekiCocuk => PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
        PartyRoleCode::Sanik => PartyRoleCode::SaniginKanuniTemsilcisi,
        PartyRoleCode::Supheli | PartyRoleCode::SupheliMusteki => {
            PartyRoleCode::SuphelininKanuniTemsilcisi
        }
        PartyRoleCode::Musteki | PartyRoleCode::MustekiSupheli => {
            PartyRoleCode::MustekiKanuniTemsilcisi
        }
        PartyRoleCode::Magdur => PartyRoleCode::MagdurunKanuniTemsilcisi,
        PartyRoleCode::SuctanZararGoren => PartyRoleCode::SuctanZararGoreninKanuniTemsilcisi,
        PartyRoleCode::Katilan => PartyRoleCode::KatilaninKanuniTemsilcisi,
        PartyRoleCode::Borclu => PartyRoleCode::BorclununKanuniTemsilcisi,
        _ => PartyRoleCode::MagdurunKanuniTemsilcisi,
    }
}

fn offer_required_for_role(role: PartyRoleCode) -> bool {
    !matches!(
        role,
        PartyRoleCode::Vekil | PartyRoleCode::Mudafi | PartyRoleCode::Tercuman
    ) && !PartyRoles::is_legal_representative(role)
}

fn pick_best_phone(raw: &UyapPartyRaw) -> String {
    let candidates = std::iter::once(raw.cep_telefon.as_str())
        .chain(raw.btk_phones.iter().map(String::as_str))
        .chain(std::iter::once(raw.telefon.as_str()));

    let mut fallback = String::new();
    for candidate in candidates {
        let formatted = normalize_phone(candidate);
        if formatted.is_empty() {
            continue;
        }
        // Mobil numaraları (05XX) sabit hatlara tercih et.
        if formatted.starts_with("05") {
            return formatted;
        }
        if fallback.is_empty() {
            fallback = formatted;
        }
    }
    fallback
}

fn format_address_row(row: &UyapPartyAddress) -> String {
    let base = row.adres.trim();
    if base.is_empty() {
        return String::new();
    }
    let mut parts = vec![base.to_string()];
    let lower_base = turkish_lower(base);
    let ilce = row.ilce_adi.trim();
    let il = row.il_adi.trim();
    if !ilce.is_empty() && !lower_base.contains(&turkish_lower(ilce)) {
        parts.push(ilce.to_string());
    }
    if !il.is_empty() && !lower_base.contains(&turkish_lower(il)) {
        parts.push(il.to_string());
    }
    parts.join(" / ")
}

fn pick_best_address(addresses: &[UyapPartyAddress]) -> String {
    // Önce MERNİS / Yerleşim Yeri adresini seç, yoksa ilk dolu adresi al.
    let mut best_priority = 99_u8;
    let mut best_text = String::new();
    for row in addresses {
        let formatted = format_address_row(row);
        if formatted.is_empty() {
            continue;
        }
        let kind = turkish_lower(&row.adres_turu);
        let priority = if kind.contains("mernis") || kind.contains("yerleşim") || kind.contains("yerlesim") {
            0
        } else if kind.contains("tebligat") || kind.contains("ev") || kind.contains("ikamet") {
            1
        } else {
            2
        };
        if priority < best_priority {
            best_priority = priority;
            best_text = formatted;
        }
    }
    best_text
}

/// Profil bilgisini UYAP yanıtlarından `MediatorProfile` yapısına çevirir.
pub fn map_profile(payload: &UyapProfilePayload) -> MappedProfile {
    let mut profile = MediatorProfile::default();
    let full_name = format!("{} {}", payload.user.adi.trim(), payload.user.soyadi.trim())
        .trim()
        .to_string();
    profile.full_name = full_name;
    profile.tc_kimlik_no = normalize_tckn(&payload.user.tc_kimlik_no);
    profile.registry_no = payload.user.sicil_no.trim().to_string();

    if let Some(addr) = &payload.address {
        profile.email = addr.email.trim().to_string();
        let phone = normalize_phone(&addr.cep);
        profile.phone = if phone.is_empty() {
            normalize_phone(&addr.tel)
        } else {
            phone
        };
        let mut address_parts = Vec::new();
        if !addr.adres.trim().is_empty() {
            address_parts.push(addr.adres.trim().to_string());
        }
        let lower_addr = turkish_lower(&addr.adres);
        if !addr.ilce_adi.trim().is_empty() && !lower_addr.contains(&turkish_lower(&addr.ilce_adi)) {
            address_parts.push(addr.ilce_adi.trim().to_string());
        }
        if !addr.il_adi.trim().is_empty() && !lower_addr.contains(&turkish_lower(&addr.il_adi)) {
            address_parts.push(addr.il_adi.trim().to_string());
        }
        profile.address = address_parts.join(" / ");
    }

    // Aktif IBAN (`hesapAktifmi == "E"`), yoksa listedeki ilk geçerli IBAN.
    let active_iban = payload
        .ibans
        .iter()
        .find(|i| i.hesap_aktifmi.trim().eq_ignore_ascii_case("E"))
        .or_else(|| payload.ibans.first());
    if let Some(iban) = active_iban {
        profile.bank_name = iban.banka_adi.trim().to_string();
        profile.iban = normalize_iban(&iban.iban_numarasi);
    }

    let has_identity = !profile.tc_kimlik_no.is_empty() || !profile.full_name.is_empty();
    MappedProfile {
        profile,
        has_identity,
    }
}

fn apply_extensions(case_file: &mut CaseFile, summary: &UyapCaseSummary, requests: &[UyapRequestRaw]) {
    let total_ext = summary.ek_sure.unwrap_or(0);
    if total_ext <= 0 {
        return;
    }

    // Onaylanmış (veya reddedilmemiş) ek süre taleplerinin tarihlerini topla.
    // UYAP talepTuru=1 verebilir ya da türü evrakTuru / isinAdi metninde taşıyabilir.
    let mut approved_dates: Vec<NaiveDate> = requests
        .iter()
        .filter(|r| {
            let is_ext_kind = r.talep_turu == Some(1)
                || turkish_lower(&r.evrak_turu).contains("ek süre")
                || turkish_lower(&r.evrak_turu).contains("ek sure")
                || turkish_lower(&r.isin_adi).contains("ek süre")
                || turkish_lower(&r.isin_adi).contains("ek sure");
            let not_rejected = r.talep_sonuc != Some(1);
            is_ext_kind && not_rejected
        })
        .filter_map(|r| parse_uyap_date(&r.is_dusurme_tarihi))
        .collect();
    approved_dates.sort();

    let max_each = ExtensionPetition::DEFAULT_DAYS;
    if total_ext <= max_each {
        case_file.extension1_enabled = true;
        case_file.extension1_days = total_ext;
        case_file.extension1_date = approved_dates.first().copied();
    } else {
        let first = max_each;
        let second = (total_ext - max_each).clamp(1, max_each);
        case_file.extension1_enabled = true;
        case_file.extension1_days = first;
        case_file.extension1_date = approved_dates.first().copied();
        case_file.extension2_enabled = true;
        case_file.extension2_days = second;
        case_file.extension2_date = approved_dates.get(1).copied();
    }
}

fn map_case_from_summary(
    summary: &UyapCaseSummary,
    parties_raw: &[UyapPartyRaw],
    requests: &[UyapRequestRaw],
    from_active_list: bool,
) -> Option<MappedCase> {
    let disposition = classify_case_disposition(summary, from_active_list);
    if disposition == UyapCaseDisposition::RejectedOrWithdrawn {
        return None;
    }

    let process_type = detect_process_type(summary);
    let agency_name = normalize_agency_name(&summary.birim_adi);
    let dosya_no = summary.dosya_no.trim().to_string();
    let assignment_date = parse_uyap_date(&summary.gorevlendirme_tarihi);
    let accepted_date = parse_uyap_date(&summary.gorev_onay_red_tarihi);

    let is_closed = disposition == UyapCaseDisposition::Closed;
    let chronological_at = assignment_date
        .or(accepted_date)
        .and_then(|d| d.and_hms_opt(12, 0, 0))
        .map(|dt| DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc))
        .unwrap_or_else(Utc::now);
    let mut case_file = CaseFile {
        agency_name,
        conciliation_no: dosya_no.clone(),
        process_type,
        investigation_no: String::new(),
        prosecution_no: if process_type == ProcessType::Prosecution && !dosya_no.is_empty() {
            format!("{} {}", summary.birim_adi.trim(), dosya_no).trim().to_string()
        } else {
            String::new()
        },
        assignment_date,
        documents_received_date: accepted_date.or(assignment_date),
        process_start_date: accepted_date.or(assignment_date),
        result: map_report_result(&summary.uzlasma_sonuc_turu_acklm),
        status: if is_closed {
            CaseStatus::Closed
        } else {
            CaseStatus::Open
        },
        created_at: chronological_at,
        closed_at: is_closed.then_some(chronological_at),
        ..CaseFile::default()
    };

    apply_extensions(&mut case_file, summary, requests);

    let mut mapped_parties = Vec::new();
    for raw_party in parties_raw {
        let name = raw_party.adi.trim();
        if name.is_empty() {
            continue;
        }
        let (first_name, last_name) = split_full_name(name);
        let role_code = map_party_role(&raw_party.rol);
        let role_display_name = role_code.label().to_string();
        let is_legal_rep = PartyRoles::is_legal_representative(role_code);
        let party = Party {
            id: Uuid::new_v4(),
            case_id: case_file.id,
            first_name,
            last_name,
            tc_kimlik_no: normalize_tckn(&raw_party.tc_no),
            phone: pick_best_phone(raw_party),
            turkey_address: pick_best_address(&raw_party.addresses),
            role_code,
            role_display_name,
            offer_required: offer_required_for_role(role_code),
            is_legal_representative: is_legal_rep,
            ..Party::default()
        };

        let guardian_names: Vec<String> = raw_party
            .guardians
            .iter()
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect();

        let uyap_kisi_kurum_no = {
            let k = raw_party.guncel_kisi_kurum_no.trim();
            (!k.is_empty()).then(|| k.to_string())
        };

        mapped_parties.push(MappedParty {
            uyap_kisi_kurum_no,
            party,
            guardian_names,
        });
    }

    // Çocuk / temsil gerektiren tarafların Veli-Vasi bilgilerini ayrı bağlı kanuni temsilciye ekle
    // (aynı isim zaten taraf listesinde yoksa).
    let existing_names: HashSet<String> = mapped_parties
        .iter()
        .map(|p| turkish_lower(&p.party.full_name()))
        .collect();
    let mut added_guardians: Vec<MappedParty> = Vec::new();
    let mut seen_guardians: HashSet<String> = existing_names;

    for mp in &mut mapped_parties {
        let parent_kisi = mp.uyap_kisi_kurum_no.clone();
        for (g_idx, guardian_name) in mp.guardian_names.iter().enumerate() {
            let key = turkish_lower(guardian_name);
            if key.is_empty() || !seen_guardians.insert(key) {
                continue;
            }
            let (first_name, last_name) = split_full_name(guardian_name);
            let rep_role = guardian_role_for(mp.party.role_code);
            let guardian_id = Uuid::new_v4();
            let guardian = Party {
                id: guardian_id,
                case_id: case_file.id,
                first_name,
                last_name,
                role_code: rep_role,
                role_display_name: rep_role.label().to_string(),
                offer_required: false,
                is_legal_representative: true,
                represented_party_id: Some(mp.party.id),
                ..Party::default()
            };
            if mp.party.legal_representative_id.is_none() {
                mp.party.legal_representative_id = Some(guardian_id);
            }
            let guardian_kisi_no = parent_kisi
                .as_deref()
                .map(|pk| format!("guardian:{pk}:{g_idx}"));
            added_guardians.push(MappedParty {
                uyap_kisi_kurum_no: guardian_kisi_no,
                party: guardian,
                guardian_names: Vec::new(),
            });
        }
    }
    mapped_parties.extend(added_guardians);

    let uyap_dosya_id = {
        let id = summary.dosya_id.trim();
        (!id.is_empty()).then(|| id.to_string())
    };
    let uyap_birim_id = {
        let id = summary.birim_id.trim();
        (!id.is_empty()).then(|| id.to_string())
    };

    Some(MappedCase {
        uyap_dosya_id,
        uyap_birim_id,
        case_file,
        parties: mapped_parties,
        is_active_on_uyap: disposition == UyapCaseDisposition::Active,
        is_closed_on_uyap: is_closed,
    })
}

fn case_dedup_key(summary: &UyapCaseSummary) -> String {
    let id = summary.dosya_id.trim();
    if !id.is_empty() {
        return format!("id:{id}");
    }
    format!(
        "no:{}|{}",
        turkish_lower(summary.dosya_no.trim()),
        turkish_lower(&normalize_agency_name(&summary.birim_adi))
    )
}

/// Ham UYAP fotoğrafını mükerrerleri ayıklayarak uygulama varlıklarına dönüştürür.
pub fn map_snapshot(snapshot: &UyapSnapshot) -> MappedSnapshot {
    let profile = map_profile(&snapshot.profile);
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut seen_nos: HashSet<String> = HashSet::new();
    let mut cases = Vec::new();
    let mut skipped_rejected = 0usize;

    // 1) Önce tam taraf/detay bilgisine sahip aktif dosyalar işlenir.
    for detail in &snapshot.active_cases {
        let key = case_dedup_key(&detail.summary);
        let no_key = format!(
            "{}|{}",
            turkish_lower(detail.summary.dosya_no.trim()),
            turkish_lower(&normalize_agency_name(&detail.summary.birim_adi))
        );
        if !seen_keys.insert(key) {
            continue;
        }
        if !detail.summary.dosya_no.trim().is_empty() {
            seen_nos.insert(no_key);
        }
        match map_case_from_summary(&detail.summary, &detail.parties, &detail.requests, true) {
            Some(mapped) => cases.push(mapped),
            None => skipped_rejected += 1,
        }
    }

    // 2) Ardından geçmiş (çoğunlukla kapanmış) tüm görevlendirmeler eklenir.
    for hist in &snapshot.historical_cases {
        let key = case_dedup_key(hist);
        let no_key = format!(
            "{}|{}",
            turkish_lower(hist.dosya_no.trim()),
            turkish_lower(&normalize_agency_name(&hist.birim_adi))
        );
        if seen_keys.contains(&key) || (!hist.dosya_no.trim().is_empty() && seen_nos.contains(&no_key)) {
            continue;
        }
        seen_keys.insert(key);
        if !hist.dosya_no.trim().is_empty() {
            seen_nos.insert(no_key);
        }
        match map_case_from_summary(hist, &[], &[], false) {
            Some(mapped) => cases.push(mapped),
            None => skipped_rejected += 1,
        }
    }

    MappedSnapshot {
        profile,
        cases,
        skipped_rejected,
        incoming_count: snapshot.incoming_count,
        warnings: snapshot.warnings.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{UyapAddressInfo, UyapCaseDetail, UyapIbanInfo, UyapUserInfo};

    #[test]
    fn parses_all_uyap_date_formats() {
        assert_eq!(
            parse_uyap_date("15.03.2025 14:30"),
            NaiveDate::from_ymd_opt(2025, 3, 15)
        );
        assert_eq!(
            parse_uyap_date("05/11/2024"),
            NaiveDate::from_ymd_opt(2024, 11, 5)
        );
        assert_eq!(
            parse_uyap_date("2026-01-20T09:00:00Z"),
            NaiveDate::from_ymd_opt(2026, 1, 20)
        );
        // 2025-05-10 00:00:00 UTC -> 2025-05-10 03:00:00 UTC+3
        assert_eq!(
            parse_uyap_date("1746835200000"),
            NaiveDate::from_ymd_opt(2025, 5, 10)
        );
        assert_eq!(parse_uyap_date(""), None);
    }

    #[test]
    fn normalizes_phones_ibans_and_agencies() {
        assert_eq!(normalize_phone("5321234567"), "0532 123 45 67");
        assert_eq!(normalize_phone("+90 (532) 123-45-67"), "0532 123 45 67");
        assert_eq!(normalize_phone("00905321234567"), "0532 123 45 67");
        assert_eq!(
            normalize_iban("123456789012345678901234"),
            "TR12 3456 7890 1234 5678 9012 34"
        );
        assert_eq!(
            normalize_agency_name("İstanbul Anadolu Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "İstanbul Anadolu"
        );
        assert_eq!(
            normalize_agency_name("Anadolu Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "İstanbul Anadolu"
        );
        assert_eq!(
            normalize_agency_name("Bakırköy Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "Bakırköy"
        );
        assert_eq!(
            normalize_agency_name("İstanbul Cumhuriyet Başsavcılığı"),
            "İstanbul"
        );
        assert_eq!(
            normalize_agency_name("Küçükçekmece Cumhuriyet Başsavcılığı"),
            "Küçükçekmece"
        );
        assert_eq!(
            normalize_agency_name("Ankara Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "Ankara"
        );
        assert_eq!(
            normalize_agency_name("Ankara Batı Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "Ankara Batı"
        );
        assert_eq!(
            normalize_agency_name("Kdz. Ereğli Cumhuriyet Başsavcılığı Uzlaştırma Bürosu"),
            "Ereğli (Zonguldak)"
        );
        assert_eq!(
            normalize_agency_name("Ankara 25. Asliye Ceza Mahkemesi"),
            "Ankara"
        );
        assert_eq!(
            normalize_agency_name("İstanbul Anadolu 14. Asliye Ceza Mahkemesi"),
            "İstanbul Anadolu"
        );
    }

    #[test]
    fn maps_turkish_party_roles_and_guardians() {
        assert_eq!(map_party_role("ŞÜPHELİ"), PartyRoleCode::Supheli);
        assert_eq!(map_party_role("Suça Sürüklenen Çocuk"), PartyRoleCode::AdliSurectekiCocuk);
        assert_eq!(map_party_role("Müşteki - Şüpheli"), PartyRoleCode::MustekiSupheli);
        assert_eq!(map_party_role("Şüpheli - Müşteki"), PartyRoleCode::SupheliMusteki);
        assert_eq!(map_party_role("Müdafi"), PartyRoleCode::Mudafi);
        assert_eq!(map_party_role("Vekil"), PartyRoleCode::Vekil);
        assert_eq!(map_party_role("Suçtan Zarar Gören"), PartyRoleCode::SuctanZararGoren);
    }

    #[test]
    fn maps_full_synthetic_snapshot_with_active_closed_and_rejected() {
        let snapshot = UyapSnapshot {
            profile: UyapProfilePayload {
                user: UyapUserInfo {
                    tc_kimlik_no: "10000000146".into(),
                    adi: "ÖRNEK".into(),
                    soyadi: "UZLAŞTIRMACI".into(),
                    sicil_no: "99887".into(),
                    uzlastirmaci_mi: true,
                },
                address: Some(UyapAddressInfo {
                    email: "ornek@example.test".into(),
                    cep: "5551112233".into(),
                    tel: String::new(),
                    adres: "Örnek Mah. Test Sok. No:1".into(),
                    il_adi: "İstanbul".into(),
                    ilce_adi: "Kadıköy".into(),
                    ..Default::default()
                }),
                ibans: vec![
                    UyapIbanInfo {
                        banka_adi: "ESKİ BANKA".into(),
                        iban_numarasi: "TR000000000000000000000001".into(),
                        hesap_aktifmi: "H".into(),
                    },
                    UyapIbanInfo {
                        banka_adi: "ÖRNEK BANKA".into(),
                        iban_numarasi: "TR330006100519786457841326".into(),
                        hesap_aktifmi: "E".into(),
                    },
                ],
            },
            active_cases: vec![UyapCaseDetail {
                summary: UyapCaseSummary {
                    dosya_id: "5001".into(),
                    birim_id: "901".into(),
                    birim_adi: "İstanbul Cumhuriyet Başsavcılığı".into(),
                    dosya_no: "2026/1001".into(),
                    dosya_tur_kod_aciklama: "Uzlaştırma Dosyası".into(),
                    gorevlendirme_tarihi: "01.04.2026 10:00".into(),
                    gorev_onay_red_tarihi: "02.04.2026 11:00".into(),
                    gorevlendirme_suresi: Some(30),
                    ek_sure: Some(20),
                    uzl_cbs_dosya_durumu: "Aktif".into(),
                    uzlastirmaci_dosya_durum_kod: Some(1),
                    ..Default::default()
                },
                parties: vec![UyapPartyRaw {
                    guncel_kisi_kurum_no: "7001".into(),
                    adi: "ALİ CAN ÖRNEK".into(),
                    rol: "Suça Sürüklenen Çocuk".into(),
                    tc_no: "11111111110".into(),
                    btk_phones: vec!["5334445566".into()],
                    addresses: vec![UyapPartyAddress {
                        adres_turu: "Mernis Adresi".into(),
                        adres: "Deneme Cad. No:5".into(),
                        ilce_adi: "Beşiktaş".into(),
                        il_adi: "İstanbul".into(),
                    }],
                    guardians: vec!["VELİ ÖRNEK".into()],
                    ..Default::default()
                }],
                requests: vec![UyapRequestRaw {
                    talep_turu: Some(1),
                    is_dusurme_tarihi: "25.04.2026".into(),
                    talep_sonuc: Some(0),
                    ..Default::default()
                }],
            }],
            historical_cases: vec![
                // Aktif listede olan dosyanın tekrarı ayıklanmalı.
                UyapCaseSummary {
                    dosya_id: "5001".into(),
                    birim_adi: "İstanbul Cumhuriyet Başsavcılığı".into(),
                    dosya_no: "2026/1001".into(),
                    uzlastirmaci_dosya_durum_kod: Some(1),
                    ..Default::default()
                },
                // Kapanmış dosya.
                UyapCaseSummary {
                    dosya_id: "4002".into(),
                    birim_adi: "Küçükçekmece Cumhuriyet Başsavcılığı".into(),
                    dosya_no: "2024/555".into(),
                    gorevlendirme_tarihi: "10.02.2024".into(),
                    gorev_onay_red_tarihi: "12.02.2024".into(),
                    uzlastirmaci_dosya_durum_kod: Some(10),
                    uzlasma_sonuc_turu_acklm: "Edimli Uzlaşma".into(),
                    ..Default::default()
                },
                // Reddedilen görevlendirme atlanmalı.
                UyapCaseSummary {
                    dosya_id: "4003".into(),
                    birim_adi: "İstanbul Cumhuriyet Başsavcılığı".into(),
                    dosya_no: "2024/556".into(),
                    uzlastirmaci_dosya_durum_kod: Some(9),
                    uzlastirmaci_dosya_durumu: "Reddedildi".into(),
                    ..Default::default()
                },
            ],
            incoming_count: 2,
            include_history: true,
            ..Default::default()
        };

        let mapped = map_snapshot(&snapshot);
        assert_eq!(mapped.profile.profile.full_name, "ÖRNEK UZLAŞTIRMACI");
        assert_eq!(mapped.profile.profile.bank_name, "ÖRNEK BANKA");
        assert_eq!(
            mapped.profile.profile.iban,
            "TR33 0006 1005 1978 6457 8413 26"
        );
        assert_eq!(mapped.profile.profile.phone, "0555 111 22 33");
        assert_eq!(mapped.skipped_rejected, 1);
        assert_eq!(mapped.cases.len(), 2);

        let active = &mapped.cases[0];
        assert_eq!(active.case_file.status, CaseStatus::Open);
        assert!(active.case_file.extension1_enabled);
        assert_eq!(active.case_file.extension1_days, 20);
        assert_eq!(
            active.case_file.extension1_date,
            NaiveDate::from_ymd_opt(2026, 4, 25)
        );
        // Çocuk + bağlı veli = 2 taraf.
        assert_eq!(active.parties.len(), 2);
        assert_eq!(active.parties[0].party.first_name, "ALİ CAN");
        assert_eq!(active.parties[0].party.last_name, "ÖRNEK");
        assert_eq!(active.parties[0].party.phone, "0533 444 55 66");
        assert_eq!(
            active.parties[0].party.legal_representative_id,
            Some(active.parties[1].party.id)
        );
        assert_eq!(
            active.parties[1].party.role_code,
            PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi
        );

        let closed = &mapped.cases[1];
        assert_eq!(closed.case_file.status, CaseStatus::Closed);
        assert_eq!(closed.case_file.agency_name, "Küçükçekmece");
        assert_eq!(closed.case_file.result, REPORT_RESULT_WITH_PERFORMANCE);
        assert_eq!(
            closed.case_file.created_at.date_naive(),
            NaiveDate::from_ymd_opt(2024, 2, 10).unwrap()
        );
        assert_eq!(
            map_report_result("Taraflara Ulaşılamadı"),
            REPORT_RESULT_NO_AGREEMENT
        );
    }

    #[test]
    fn extension_date_resolves_from_evrak_turu_when_talep_turu_is_missing() {
        let mut cf = CaseFile::default();
        let summary = UyapCaseSummary {
            ek_sure: Some(20),
            ..Default::default()
        };
        let requests = vec![UyapRequestRaw {
            talep_turu: None,
            evrak_turu: "Ek Süre Talep Dilekçesi".into(),
            isin_adi: String::new(),
            is_dusurme_tarihi: "18.06.2026".into(),
            talep_sonuc: None,
            aciklama: String::new(),
        }];
        apply_extensions(&mut cf, &summary, &requests);
        assert!(cf.extension1_enabled);
        assert_eq!(cf.extension1_days, 20);
        assert_eq!(cf.extension1_date, NaiveDate::from_ymd_opt(2026, 6, 18));
    }
}

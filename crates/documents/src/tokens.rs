//! Şablon değişken sözlüğü (`{{grup.alan}}`).
//! Anahtarlar büyük harfle saklanır; şablon eşleştirmesi büyük/küçük harf duyarsızdır.

use std::collections::HashMap;

use chrono::Datelike;
use uzlastirma_domain::*;

pub type Tokens = HashMap<String, String>;

pub struct TokenMap;

impl TokenMap {
    pub fn build_offer(
        file: &CaseFile,
        recipient: &Party,
        mediator: &MediatorProfile,
        represented_party: Option<&Party>,
        attorney_client: Option<&Party>,
    ) -> Tokens {
        let (process_name, process_number) = process_label(file);
        let mut values = Tokens::new();
        insert(&mut values, "adliye.buyuk", &turkish_upper(file.agency_name.trim()));
        insert(&mut values, "adliye.ad", &turkish_title_case(file.agency_name.trim()));
        insert(&mut values, "dosya.turu", process_name);
        insert(
            &mut values,
            "dosya.turu_kucuk",
            if file.process_type == ProcessType::Prosecution {
                "kovuşturma"
            } else {
                "soruşturma"
            },
        );
        insert(&mut values, "dosya.uzlastirma_no", &file.conciliation_no);
        insert(&mut values, "dosya.esas_no", process_number);
        insert(&mut values, "dosya.suc", &file.offense_summary);
        insert(&mut values, "teklif.secim", "X");
        insert(&mut values, "taraf.sifat", &party_role_name(recipient));
        insert(&mut values, "taraf.ad", &recipient.first_name);
        insert(&mut values, "taraf.soyad", &recipient.last_name);
        let capacity = if attorney_client.is_none() {
            "Kanuni Temsilcisi"
        } else {
            "Vekili"
        };
        let represented = attorney_client.or(represented_party);
        insert(
            &mut values,
            "taraf.ad_soyad",
            &name_with_representation(recipient, represented, capacity),
        );
        let bar = match attorney_client {
            None => String::new(),
            Some(_) => format!(
                "{} / {}",
                recipient.bar_association, recipient.bar_registration_no
            ),
        };
        insert(&mut values, "taraf.baro_sicil", &bar);
        insert(&mut values, "taraf.tckn", &recipient.tc_kimlik_no);
        insert(&mut values, "taraf.baba_adi", &recipient.father_name);
        insert(&mut values, "taraf.anne_adi", &recipient.mother_name);
        insert(&mut values, "taraf.dogum_yeri", &recipient.birth_place);
        insert(
            &mut values,
            "taraf.dogum_tarihi",
            &format_date(recipient.birth_date),
        );
        insert(&mut values, "taraf.adres", &recipient.turkey_address);
        insert(&mut values, "taraf.telefon", &recipient.phone);
        insert(&mut values, "uzlastirmaci.ad_soyad", &mediator.full_name);
        insert(&mut values, "uzlastirmaci.sicil_no", &mediator.registry_no);
        insert(&mut values, "tarih.yil", &chrono::Local::now().year().to_string());
        values
    }

    pub fn build_report(
        file: &CaseFile,
        report: &Report,
        parties: &[Party],
        mediator: &MediatorProfile,
        _performance_items: &[PerformanceItem],
    ) -> Tokens {
        let (process_name, process_number) = process_label(file);
        let mut values = Tokens::new();
        insert(&mut values, "adliye.ad", &file.agency_name);
        insert(&mut values, "adliye.buyuk", &turkish_upper(file.agency_name.trim()));
        insert(&mut values, "dosya.turu", process_name);
        insert(&mut values, "dosya.uzlastirma_no", &file.conciliation_no);
        insert(&mut values, "dosya.esas_no", process_number);
        insert(&mut values, "dosya.suc", &file.offense_summary);
        insert(&mut values, "uzlastirmaci.ad_soyad", &mediator.full_name);
        insert(&mut values, "uzlastirmaci.sicil_no", &mediator.registry_no);
        insert(&mut values, "uzlastirmaci.tckn", &mediator.tc_kimlik_no);
        insert(&mut values, "uzlastirmaci.iban", &mediator.iban);
        insert(&mut values, "uzlastirmaci.banka", &mediator.bank_name);
        insert(
            &mut values,
            "dosya.gorevlendirme_tarihi",
            &format_date(file.assignment_date),
        );
        insert(
            &mut values,
            "dosya.baslama_tarihi",
            &format_date(file.process_start_date),
        );
        insert(&mut values, "dosya.ek_sure", &format_extensions(file));
        insert(
            &mut values,
            "rapor.tarihi",
            &format_date(report.report_date.or(file.report_date)),
        );
        insert(&mut values, "rapor.yeri", report.report_place.trim());
        insert(&mut values, "dosya.sure_gun", &format_duration(file));
        insert(&mut values, "dosya.sonuc", &report.result);
        insert(&mut values, "rapor.anlatim", &report.narrative);
        insert(
            &mut values,
            "dosya.onay_makami",
            if file.process_type == ProcessType::Prosecution {
                "Hakim"
            } else {
                "Cumhuriyet Savcısı"
            },
        );
        insert(&mut values, "tarih.yil", &chrono::Local::now().year().to_string());
        Self::add_party(&mut values, "taraf", parties.first());
        Self::add_party(&mut values, "taraf2", parties.get(1));
        values
    }

    pub fn add_party(values: &mut Tokens, prefix: &str, party: Option<&Party>) {
        insert(
            values,
            &format!("{prefix}.sifat"),
            &party.map(party_role_name).unwrap_or_default(),
        );
        insert(
            values,
            &format!("{prefix}.ad"),
            party.map(|p| p.first_name.as_str()).unwrap_or(""),
        );
        insert(
            values,
            &format!("{prefix}.soyad"),
            party.map(|p| p.last_name.as_str()).unwrap_or(""),
        );
        insert(
            values,
            &format!("{prefix}.tckn"),
            party.map(|p| p.tc_kimlik_no.as_str()).unwrap_or(""),
        );
        insert(
            values,
            &format!("{prefix}.adres"),
            party.map(|p| p.turkey_address.as_str()).unwrap_or(""),
        );
    }

    /// `"Ahmet Yılmaz\n(Ayşe Kaya’nın Kanuni Temsilcisi)"` — Türkçe ünlü uyumu.
    pub fn name_with_representation(
        recipient: &Party,
        represented: Option<&Party>,
        capacity: &str,
    ) -> String {
        name_with_representation(recipient, represented, capacity)
    }

    pub fn party_role_name(party: &Party) -> String {
        party_role_name(party)
    }
}

pub fn insert(map: &mut Tokens, key: &str, value: &str) {
    map.insert(key.to_ascii_uppercase(), value.to_string());
}

pub fn get<'a>(map: &'a Tokens, key: &str) -> Option<&'a str> {
    map.get(&key.to_ascii_uppercase()).map(String::as_str)
}

pub fn turkish_upper(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            'i' => result.push('İ'),
            'ı' => result.push('I'),
            _ => result.push(c),
        }
    }
    result.to_uppercase()
}

pub fn turkish_lower(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            'I' => result.push('ı'),
            'İ' => result.push('i'),
            _ => result.push(c),
        }
    }
    result.to_lowercase()
}

pub fn turkish_title_case(value: &str) -> String {
    let lower = turkish_lower(value);
    let mut result = String::with_capacity(value.len());
    let mut start_of_word = true;
    for c in lower.chars() {
        if c.is_alphabetic() {
            if start_of_word {
                let upper = if c == 'i' {
                    'İ'
                } else {
                    c.to_uppercase().next().unwrap_or(c)
                };
                result.push(upper);
                start_of_word = false;
            } else {
                result.push(c);
            }
        } else {
            result.push(c);
            start_of_word = true;
        }
    }
    result
}

pub fn process_label(file: &CaseFile) -> (&'static str, &str) {
    match file.process_type {
        ProcessType::Prosecution => ("Kovuşturma", &file.prosecution_no),
        ProcessType::Investigation => ("Soruşturma", &file.investigation_no),
    }
}

fn format_extensions(file: &CaseFile) -> String {
    let mut days = Vec::new();
    if file.extension1_enabled {
        days.push(file.extension1_days.to_string());
    }
    if file.extension2_enabled {
        days.push(file.extension2_days.to_string());
    }
    if days.is_empty() {
        String::new()
    } else {
        format!("{} gün", days.join("+"))
    }
}

fn format_duration(file: &CaseFile) -> String {
    let Some(start) = file.process_start_date else {
        return String::new();
    };
    match DeadlineCalculator::calculate_deadline(file) {
        Ok(deadline) => (deadline - start).num_days().to_string(),
        Err(_) => String::new(),
    }
}

/// `"Ahmet Yılmaz\n(Ayşe Kaya’nın Kanuni Temsilcisi)"` — Türkçe ünlü uyumu ve U+2019 kesme işareti.
pub fn name_with_representation(
    recipient: &Party,
    represented: Option<&Party>,
    capacity: &str,
) -> String {
    let recipient_name = recipient.full_name();
    let Some(represented_name) = represented.map(Party::full_name).filter(|n| !n.is_empty()) else {
        return recipient_name;
    };
    let lower = turkish_lower(&represented_name);
    const VOWELS: &str = "aıeiouöüâîû";
    let last_vowel = lower.chars().rev().find(|c| VOWELS.contains(*c));
    let suffix_vowel = match last_vowel {
        Some('a') | Some('ı') => 'ı',
        Some('o') | Some('u') => 'u',
        Some('ö') | Some('ü') | Some('û') => 'ü',
        _ => 'i',
    };
    let last_letter = lower.chars().rev().find(|c| c.is_alphabetic());
    let buffer = match last_letter {
        Some(c) if VOWELS.contains(c) => "n",
        _ => "",
    };
    format!("{recipient_name}\n({represented_name}’{buffer}{suffix_vowel}n {capacity})")
}

pub fn party_role_name(party: &Party) -> String {
    if !party.role_display_name.trim().is_empty() {
        let collapsed = party
            .role_display_name
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        return collapsed;
    }
    match party.role_code {
        PartyRoleCode::Sanik => "Sanık",
        PartyRoleCode::Supheli => "Şüpheli",
        PartyRoleCode::Magdur => "Mağdur",
        PartyRoleCode::Musteki => "Müşteki",
        PartyRoleCode::Katilan => "Katılan",
        PartyRoleCode::SaniginKanuniTemsilcisi => "Sanığın Kanunî Temsilcisi",
        PartyRoleCode::SuphelininKanuniTemsilcisi => "Şüphelinin Kanunî Temsilcisi",
        PartyRoleCode::MagdurunKanuniTemsilcisi => "Mağdurun Kanunî Temsilcisi",
        PartyRoleCode::MustekiKanuniTemsilcisi => "Müştekinin Kanunî Temsilcisi",
        PartyRoleCode::SuctanZararGoren => "Suçtan Zarar Gören",
        PartyRoleCode::SuctanZararGoreninKanuniTemsilcisi => "Suçtan Zarar Görenin Kanunî Temsilcisi",
        PartyRoleCode::AdliSurectekiCocuk => "Adli Süreçteki Çocuk",
        PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi => {
            "Adli Süreçteki Çocuğun Kanunî Temsilcisi"
        }
        PartyRoleCode::MustekiSupheli => "Müşteki Şüpheli",
        PartyRoleCode::SupheliMusteki => "Şüpheli Müşteki",
        PartyRoleCode::Mudafi => "Müdafi",
        PartyRoleCode::Vekil
        | PartyRoleCode::Tercuman
        | PartyRoleCode::Alacakli
        | PartyRoleCode::KatilaninKanuniTemsilcisi
        | PartyRoleCode::Borclu
        | PartyRoleCode::BorclununKanuniTemsilcisi => party.role_code.label(),
    }
    .to_string()
}

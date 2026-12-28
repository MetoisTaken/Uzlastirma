//! Giriş biçimleri ve kaydı engellemeyen kontrol basamağı denetimleri.

use chrono::{Datelike, Local, NaiveDate, NaiveTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormInputKind {
    #[default]
    None,
    Identity,
    Phone,
    Date,
    Digits,
    Time,
}

pub struct FormInputRules;

impl FormInputRules {
    pub const CHECK_DIGIT_WARNING: &'static str = "Kontrol basamağı uyuşmuyor, yine de kaydedilebilir.";

    pub fn identity_error(value: &str, required: bool) -> Option<String> {
        if value.trim().is_empty() {
            return required.then(|| "11 rakam girin.".to_string());
        }
        if value.chars().count() == 11 && value.chars().all(|c| c.is_ascii_digit()) {
            None
        } else {
            Some("11 rakam girin.".to_string())
        }
    }

    pub fn identity_check_digit_warning(value: &str) -> Option<&'static str> {
        let value = value.trim();
        if value.is_empty() || Self::identity_error(value, false).is_some() {
            return None;
        }
        let digits: Vec<_> = value.bytes().map(|digit| i32::from(digit - b'0')).collect();
        let odd = digits[0] + digits[2] + digits[4] + digits[6] + digits[8];
        let even = digits[1] + digits[3] + digits[5] + digits[7];
        let tenth = (7 * odd - even).rem_euclid(10);
        let eleventh = (odd + even + digits[9]) % 10;
        (digits[0] == 0 || digits[9] != tenth || digits[10] != eleventh).then_some(Self::CHECK_DIGIT_WARNING)
    }

    pub fn iban_check_digit_warning(value: &str) -> Option<&'static str> {
        let value: String = value.chars().filter(|ch| !ch.is_whitespace()).collect();
        let prefix = value.get(..2)?;
        let digits = value.get(2..)?;
        if !prefix.eq_ignore_ascii_case("TR") || digits.len() != 24 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let ordered = digits[2..].bytes().chain(b"2927".iter().copied()).chain(digits[..2].bytes());
        let remainder = ordered.fold(0_u32, |remainder, digit| (remainder * 10 + u32::from(digit - b'0')) % 97);
        (remainder != 1).then_some(Self::CHECK_DIGIT_WARNING)
    }

    pub fn phone_error(value: &str, required: bool) -> Option<String> {
        if value.trim().is_empty() {
            return required.then(|| "Telefonu girin.".to_string());
        }
        if !Self::allows_edit(FormInputKind::Phone, value) {
            return Some("Telefon 0 (5XX) XXX XX XX olmalı.".to_string());
        }
        let compact: String = value.chars().filter(|c| !phone_formatting(*c)).collect();
        let valid = (compact.len() == 11 && compact.starts_with('0') && compact.chars().all(|c| c.is_ascii_digit()))
            || (compact.len() == 13 && compact.starts_with("+90") && compact[3..].chars().all(|c| c.is_ascii_digit()))
            || (compact.len() == 14 && compact.starts_with("0090") && compact.chars().all(|c| c.is_ascii_digit()));
        valid.then_some(()).map_or_else(
            || Some("Telefon 0 (5XX) XXX XX XX olmalı.".to_string()),
            |_| None,
        )
    }

    pub fn try_date(value: &str) -> Option<NaiveDate> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
            return Some(date);
        }
        let parts: Vec<&str> = value.split('.').collect();
        if parts.len() != 3 || parts[0].is_empty() || parts[1].is_empty() || parts[2].len() != 4 {
            return None;
        }
        if !parts[0].chars().all(|c| c.is_ascii_digit())
            || !parts[1].chars().all(|c| c.is_ascii_digit())
            || !parts[2].chars().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        let day: u32 = parts[0].parse().ok()?;
        let month: u32 = parts[1].parse().ok()?;
        let year: i32 = parts[2].parse().ok()?;
        NaiveDate::from_ymd_opt(year, month, day)
    }

    pub fn date_error(value: &str, required: bool, no_future: bool) -> Option<String> {
        if value.trim().is_empty() {
            return required.then(|| "Tarih girin (GG.AA.YYYY).".to_string());
        }
        let Some(date) = Self::try_date(value) else {
            return Some("Geçerli bir tarih girin (GG.AA.YYYY).".to_string());
        };
        if no_future && date > Local::now().date_naive() {
            return Some("Doğum tarihi gelecekte olamaz.".to_string());
        }
        None
    }

    pub fn try_time(value: &str) -> Option<NaiveTime> {
        let value = value.trim();
        for format in ["%H:%M", "%H:%M:%S"] {
            if let Ok(time) = NaiveTime::parse_from_str(value, format) {
                return Some(time);
            }
        }
        None
    }

    pub fn time_error(value: &str, required: bool) -> Option<String> {
        if value.trim().is_empty() {
            return required.then(|| "Saat girin (SS:dd).".to_string());
        }
        if Self::try_time(value).is_some() {
            None
        } else {
            Some("Geçerli bir saat girin (00:00-23:59).".to_string())
        }
    }

    /// Permits partial edits; completion and calendar validity are checked separately on save.
    pub fn allows_edit(kind: FormInputKind, value: &str) -> bool {
        match kind {
            FormInputKind::Identity => value.chars().count() <= 11 && value.chars().all(|c| c.is_ascii_digit()),
            FormInputKind::Phone => {
                value.chars().count() <= 32
                    && value.chars().filter(|c| c.is_ascii_digit()).count() <= 14
                    && value
                        .chars()
                        .all(|c| c.is_ascii_digit() || phone_formatting(c) || c == '+')
                    && (!value.contains('+')
                        || (value.find('+') == Some(0) && value.rfind('+') == Some(0)))
            }
            FormInputKind::Date => {
                value.chars().count() <= 10
                    && value.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-')
            }
            FormInputKind::Time => {
                value.chars().count() <= 5
                    && value.chars().all(|c| c.is_ascii_digit() || c == ':')
                    && value.chars().filter(|c| *c == ':').count() <= 1
            }
            FormInputKind::Digits => {
                value.chars().count() <= 10 && value.chars().all(|c| c.is_ascii_digit())
            }
            FormInputKind::None => true,
        }
    }

    pub fn extension_days_error(value: &str) -> Option<String> {
        let ok = !value.is_empty()
            && value.chars().all(|c| c.is_ascii_digit())
            && value.parse::<i32>().map(|n| (1..=20).contains(&n)).unwrap_or(false);
        if ok {
            None
        } else {
            Some("Ek süre 1-20 gün arasında olmalıdır.".to_string())
        }
    }

    pub fn parse_extension_days(value: &str) -> Option<i32> {
        let trimmed = value.trim();
        if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        trimmed.parse::<i32>().ok().filter(|n| (1..=20).contains(n))
    }
}

fn phone_formatting(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{a0}' | '(' | ')' | '-')
}

/// Format a date exactly like the original UI: gg.AA.yyyy (empty when absent).
pub fn format_date(value: Option<NaiveDate>) -> String {
    value
        .map(|d| format!("{:02}.{:02}.{:04}", d.day(), d.month(), d.year()))
        .unwrap_or_default()
}

/// Format a date in ISO (persistence): yyyy-MM-dd.
pub fn format_iso_date(value: Option<NaiveDate>) -> Option<String> {
    value.map(|d| format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day()))
}

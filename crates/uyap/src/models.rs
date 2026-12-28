use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// UYAP JSON uç noktaları aynı alanı bazen sayı bazen metin olarak döndürebilir.
fn de_string_flexible<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s,
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => if b { "true".to_string() } else { "false".to_string() },
        Some(other) => other.to_string(),
    })
}

fn de_opt_i32_flexible<'de, D>(deserializer: D) -> Result<Option<i32>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => n.as_i64().and_then(|v| i32::try_from(v).ok()),
        Some(Value::String(s)) => s.trim().parse::<i32>().ok(),
        _ => None,
    })
}

fn de_kurus_flexible<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(Value::Null) => 0,
        Some(Value::Number(n)) => n
            .as_f64()
            .filter(|v| v.is_finite())
            .map(|v| (v * 100.0).round() as i64)
            .unwrap_or(0),
        Some(Value::String(s)) => parse_try_kurus(&s),
        _ => 0,
    })
}

/// Türkçe veya noktalı para metnini tam kuruş (`i64`) değerine çevirir.
/// Örn: `"2.500,75 TL"` -> `250075`, `"1500.5"` -> `150050`, `"1.500"` -> `150000`.
pub fn parse_try_kurus(raw: &str) -> i64 {
    let cleaned: String = raw
        .replace("TL", "")
        .replace("tl", "")
        .replace('₺', "")
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-'))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return 0;
    }
    let negative = trimmed.starts_with('-');
    let body = trimmed.trim_start_matches('-');

    let normalized = match (body.rfind('.'), body.rfind(',')) {
        (Some(dot), Some(comma)) => {
            if comma > dot {
                // Türkçe: 1.234,56
                body.replace('.', "").replace(',', ".")
            } else {
                // İngilizce: 1,234.56
                body.replace(',', "")
            }
        }
        (None, Some(_)) => {
            // Yalnız virgül: 2500,50
            body.replace(',', ".")
        }
        (Some(dot), None) => {
            let dot_count = body.bytes().filter(|b| *b == b'.').count();
            let after_len = body.len().saturating_sub(dot + 1);
            if dot_count > 1 || after_len == 3 {
                // Türkçe binlik ayırıcı: 1.500 veya 1.250.000
                body.replace('.', "")
            } else {
                // Ondalık nokta: 1500.5 veya 1500.50
                body.to_string()
            }
        }
        (None, None) => body.to_string(),
    };

    let mut parts = normalized.splitn(2, '.');
    let whole: i64 = parts
        .next()
        .unwrap_or("0")
        .parse::<i64>()
        .unwrap_or(0);
    let frac_str = parts.next().unwrap_or("");
    let frac: i64 = match frac_str.len() {
        0 => 0,
        1 => frac_str.parse::<i64>().unwrap_or(0) * 10,
        _ => frac_str[..2].parse::<i64>().unwrap_or(0),
    };
    let total = whole.saturating_mul(100).saturating_add(frac);
    if negative { -total } else { total }
}

/// Kuruş değerini Türkçe para biçiminde yazar: `250075` -> `"2.500,75 ₺"`.
pub fn format_try_kurus(kurus: i64) -> String {
    let neg = kurus < 0;
    let abs = kurus.unsigned_abs();
    let whole = abs / 100;
    let frac = abs % 100;
    let digits = whole.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(ch);
    }
    let whole_tr: String = grouped.chars().rev().collect();
    if neg {
        format!("-{whole_tr},{frac:02} ₺")
    } else {
        format!("{whole_tr},{frac:02} ₺")
    }
}

/// Kuruş değerini kısa grafik etiketi biçiminde yazar (`125.400 ₺` veya `1,2 Mn ₺`).
pub fn format_try_compact(kurus: i64) -> String {
    let lira = kurus as f64 / 100.0;
    let abs = lira.abs();
    if abs >= 1_000_000.0 {
        format!("{:.1} Mn ₺", lira / 1_000_000.0).replace('.', ",")
    } else if abs >= 10_000.0 {
        format!("{:.0} B ₺", lira / 1_000.0)
    } else if abs >= 1_000.0 {
        format!("{:.1} B ₺", lira / 1_000.0).replace('.', ",")
    } else {
        format!("{:.0} ₺", lira)
    }
}

fn de_bool_flexible<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(Value::Bool(b)) => b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            trimmed.eq_ignore_ascii_case("true")
                || trimmed.eq_ignore_ascii_case("e")
                || trimmed == "1"
        }
        _ => false,
    })
}

/// WebView2 içinden Rust uygulamasına IPC ile gönderilen olaylar.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UyapEvent {
    SessionReady {
        user: UyapUserInfo,
    },
    CaseAccepted {
        #[serde(default, deserialize_with = "de_string_flexible")]
        dosya_id: String,
        #[serde(default, deserialize_with = "de_string_flexible")]
        birim_id: String,
    },
    Error {
        #[serde(default)]
        message: String,
    },
}

/// Rust'tan WebView2 içindeki eşitleme işlevine iletilen seçenekler.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapSyncOptions {
    pub include_history: bool,
    pub history_years: u32,
    pub only_dosya_id: Option<u64>,
}

impl Default for UyapSyncOptions {
    fn default() -> Self {
        Self {
            include_history: true,
            history_years: 20,
            only_dosya_id: None,
        }
    }
}

/// `GET kullanici_bilgileri.uyap` yanıtı.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapUserInfo {
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub tc_kimlik_no: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub adi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub soyadi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub sicil_no: String,
    #[serde(default, deserialize_with = "de_bool_flexible")]
    pub uzlastirmaci_mi: bool,
}

/// `POST uzl_adres_bilgileri.ajx` yanıtı (+ çözülmüş il/ilçe adları).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapAddressInfo {
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub email: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub cep: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub tel: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub adres: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub il_adi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub ilce_adi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub adres_il_kodu: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub adres_ilce_kodu: String,
}

/// `POST uzlastirmaci_tanimli_iban_listesi.ajx` satırı.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapIbanInfo {
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub banka_adi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub iban_numarasi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub hesap_aktifmi: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapProfilePayload {
    #[serde(default)]
    pub user: UyapUserInfo,
    #[serde(default)]
    pub address: Option<UyapAddressInfo>,
    #[serde(default)]
    pub ibans: Vec<UyapIbanInfo>,
}

/// `getUzlTumDosyalar.ajx` ve `uzl_rapor_getir.ajx` ortak dosya özeti satırı.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapCaseSummary {
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub dosya_id: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub birim_id: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub birim_adi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub dosya_no: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub dosya_tur_kod_aciklama: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub gorevlendirme_tarihi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub gorev_onay_red_tarihi: String,
    #[serde(default, deserialize_with = "de_opt_i32_flexible")]
    pub gorevlendirme_suresi: Option<i32>,
    #[serde(default, deserialize_with = "de_opt_i32_flexible")]
    pub ek_sure: Option<i32>,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub uzl_cbs_dosya_durumu: String,
    #[serde(default, deserialize_with = "de_opt_i32_flexible")]
    pub uzlastirmaci_dosya_durum_kod: Option<i32>,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub uzlastirmaci_dosya_durumu: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub uzlasma_sonuc_turu_acklm: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub taraf_listesi: String,
    #[serde(default, deserialize_with = "de_bool_flexible")]
    pub is_sarf_karari_yazildi: bool,
}

/// `uzl_taraf_adresleri_bilgileri.ajx` satırı.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapPartyAddress {
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub adres_turu: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub adres: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub il_adi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub ilce_adi: String,
}

/// `uzl_cezaevi_bilgileri.ajx` satırı.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapPrisonInfo {
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub cezaevi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub kisi_durum: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub giris_tarihi_str: String,
}

/// Aktif dosya için taraf + tüm ek uç noktaların birleştirilmiş ham verisi.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapPartyRaw {
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub guncel_kisi_kurum_no: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub adi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub rol: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub tc_no: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub cep_telefon: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub telefon: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub eposta_adres: String,
    #[serde(default)]
    pub btk_phones: Vec<String>,
    #[serde(default)]
    pub addresses: Vec<UyapPartyAddress>,
    #[serde(default)]
    pub guardians: Vec<String>,
    #[serde(default)]
    pub prisons: Vec<UyapPrisonInfo>,
}

/// `uzl_dosya_talep_sonuc_brd.ajx` satırı.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapRequestRaw {
    #[serde(default, deserialize_with = "de_opt_i32_flexible")]
    pub talep_turu: Option<i32>,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub evrak_turu: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub isin_adi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub is_dusurme_tarihi: String,
    #[serde(default, deserialize_with = "de_opt_i32_flexible")]
    pub talep_sonuc: Option<i32>,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub aciklama: String,
}

/// Aktif görevlendirmelerin tam detayı (dosya özeti + taraflar + talepler).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapCaseDetail {
    #[serde(default)]
    pub summary: UyapCaseSummary,
    #[serde(default)]
    pub parties: Vec<UyapPartyRaw>,
    #[serde(default)]
    pub requests: Vec<UyapRequestRaw>,
}

/// `POST getUzlDosyaReddiyatlariGetir.ajx` satırı.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapDisbursementRaw {
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub birim_adi: String,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub dosya_no: String,
    #[serde(default, deserialize_with = "de_kurus_flexible")]
    pub ucret: i64,
    #[serde(default, deserialize_with = "de_kurus_flexible")]
    pub masraf: i64,
    #[serde(default, deserialize_with = "de_kurus_flexible")]
    pub toplam_miktar: i64,
    #[serde(default, deserialize_with = "de_kurus_flexible")]
    pub gelir_vergisi: i64,
    #[serde(default, deserialize_with = "de_kurus_flexible")]
    pub damga_vergisi: i64,
    #[serde(default, deserialize_with = "de_kurus_flexible")]
    pub yatirilan_miktar: i64,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub aciklama: String,
    #[serde(default, deserialize_with = "de_opt_i32_flexible")]
    pub period_year: Option<i32>,
}

/// Veritabanında saklanan kalıcı reddiyat kaydı.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisbursementRecord {
    pub dedup_key: String,
    pub agency_name: String,
    pub unit_name: String,
    pub dosya_no: String,
    pub period_year: i32,
    pub fee_kurus: i64,
    pub expense_kurus: i64,
    pub gross_kurus: i64,
    pub income_tax_kurus: i64,
    pub stamp_tax_kurus: i64,
    pub net_kurus: i64,
    pub status_text: String,
    pub synced_at: String,
}

/// Tek bir eşitleme turunda UYAP'tan çekilen tam fotoğraf.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UyapSnapshot {
    #[serde(default)]
    pub profile: UyapProfilePayload,
    #[serde(default)]
    pub active_cases: Vec<UyapCaseDetail>,
    #[serde(default)]
    pub historical_cases: Vec<UyapCaseSummary>,
    #[serde(default)]
    pub disbursements: Vec<UyapDisbursementRaw>,
    #[serde(default)]
    pub incoming_count: usize,
    #[serde(default)]
    pub include_history: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default, deserialize_with = "de_string_flexible")]
    pub fetched_at: String,
}

/// Veritabanı birleştirmesi sonunda kullanıcıya gösterilen özet sayılar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UyapSyncSummary {
    pub profile_created: bool,
    pub profile_updated: bool,
    pub cases_added: usize,
    pub closed_cases_added: usize,
    pub cases_updated: usize,
    pub cases_skipped: usize,
    pub parties_added: usize,
    pub parties_updated: usize,
    pub disbursements_added: usize,
    pub disbursements_updated: usize,
    pub incoming_count: usize,
    pub warnings: Vec<String>,
}

impl UyapSyncSummary {
    /// Kullanıcıya gösterilecek kısa Türkçe özet cümlesi.
    pub fn user_message(&self) -> String {
        let mut parts = Vec::new();
        if self.profile_created {
            parts.push("Profil oluşturuldu".to_string());
        } else if self.profile_updated {
            parts.push("Profil güncellendi".to_string());
        }
        let open_added = self.cases_added.saturating_sub(self.closed_cases_added);
        if open_added > 0 {
            parts.push(format!("{open_added} yeni aktif dosya eklendi"));
        }
        if self.closed_cases_added > 0 {
            parts.push(format!("{} kapalı dosya eklendi", self.closed_cases_added));
        }
        if self.cases_updated > 0 {
            parts.push(format!("{} dosya güncellendi", self.cases_updated));
        }
        if self.parties_added > 0 {
            parts.push(format!("{} taraf eklendi", self.parties_added));
        } else if self.parties_updated > 0 {
            parts.push(format!("{} taraf bilgisi tamamlandı", self.parties_updated));
        }
        if self.disbursements_added > 0 {
            parts.push(format!("{} reddiyat eklendi", self.disbursements_added));
        } else if self.disbursements_updated > 0 {
            parts.push(format!("{} reddiyat güncellendi", self.disbursements_updated));
        }
        if self.incoming_count > 0 {
            parts.push(format!("{} onay bekleyen gelen iş var", self.incoming_count));
        }
        if parts.is_empty() {
            "UYAP ile tüm kayıtlar zaten güncel.".to_string()
        } else {
            format!("UYAP eşitleme tamamlandı: {}.", parts.join(", "))
        }
    }
}

use std::collections::{BTreeMap, HashMap};

use chrono::Datelike;
use uuid::Uuid;

use uzlastirma_domain::{
    CaseFile, CaseStatus, REPORT_RESULT_NO_AGREEMENT, REPORT_RESULT_OFFER_STAGE_ENDED,
    REPORT_RESULT_PARTIAL, REPORT_RESULT_WITHOUT_PERFORMANCE, REPORT_RESULT_WITH_PERFORMANCE,
};

use crate::mapper::{normalize_agency_name, turkish_lower};
use crate::models::{format_try_compact, format_try_kurus, DisbursementRecord, UyapDisbursementRaw};

#[derive(Debug, Clone, Default)]
pub struct ChartBar {
    pub label: String,
    pub value_text: String,
    pub secondary_text: String,
    pub count: usize,
    pub net_kurus: i64,
    pub gross_kurus: i64,
    /// 0.0..=1.0 normalize oran (Slint çubuk yüksekliği / genişliği için).
    pub ratio: f32,
}

#[derive(Debug, Clone, Default)]
pub struct OutcomeSlice {
    pub label: String,
    pub count: usize,
    pub percent_text: String,
    pub ratio: f32,
    pub tone: &'static str, // "success" | "accent" | "warning" | "danger" | "muted"
}

#[derive(Debug, Clone, Default)]
pub struct DisbursementViewRow {
    pub dedup_key: String,
    pub case_id: Option<Uuid>,
    pub year: i32,
    pub month: Option<u32>,
    pub date_text: String,
    pub agency_name: String,
    pub dosya_no: String,
    pub fee_text: String,
    pub expense_text: String,
    pub gross_text: String,
    pub tax_text: String,
    pub net_text: String,
    pub status_text: String,
    pub is_payment_ready: bool,
    pub fee_kurus: i64,
    pub expense_kurus: i64,
    pub gross_kurus: i64,
    pub income_tax_kurus: i64,
    pub stamp_tax_kurus: i64,
    pub net_kurus: i64,
}

#[derive(Debug, Clone, Default)]
pub struct AnalyticsFilter {
    pub year: Option<i32>,
    pub agency: Option<String>,
    pub query: String,
    pub payment_only_ready: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct AnalyticsReport {
    pub available_years: Vec<i32>,
    pub available_agencies: Vec<String>,

    // KPI özeti (seçili filtreye göre)
    pub total_gross_kurus: i64,
    pub total_net_kurus: i64,
    pub total_tax_kurus: i64,
    pub total_income_tax_kurus: i64,
    pub total_stamp_tax_kurus: i64,
    pub total_expense_kurus: i64,
    pub effective_tax_rate_text: String,
    pub disbursement_count: usize,
    pub payment_ready_count: usize,
    pub payment_pending_count: usize,

    // Dosya / başarı özeti
    pub total_cases: usize,
    pub open_cases: usize,
    pub closed_cases: usize,
    pub agreed_cases: usize,
    pub agreement_rate_text: String,

    // Grafikler
    pub period_chart_title: String,
    pub period_bars: Vec<ChartBar>,
    pub outcome_slices: Vec<OutcomeSlice>,
    pub agency_bars: Vec<ChartBar>,

    // Tablo
    pub rows: Vec<DisbursementViewRow>,
}

/// Ham UYAP reddiyat satırını deterministik anahtarlı kalıcı kayda çevirir.
pub fn map_disbursement(raw: &UyapDisbursementRaw, synced_at: &str) -> Option<DisbursementRecord> {
    let dosya_no = raw.dosya_no.trim().to_string();
    let unit_name = raw.birim_adi.trim().to_string();
    if dosya_no.is_empty() && unit_name.is_empty() && raw.toplam_miktar == 0 && raw.yatirilan_miktar == 0 {
        return None;
    }
    let agency_name = normalize_agency_name(&unit_name);
    let gross_kurus = if raw.toplam_miktar != 0 {
        raw.toplam_miktar
    } else {
        raw.ucret.saturating_add(raw.masraf)
    };
    let period_year = raw
        .period_year
        .filter(|y| (2000..=2100).contains(y))
        .or_else(|| parse_year_from_dosya_no(&dosya_no))
        .unwrap_or(0);

    let dedup_key = format!(
        "{}|{}|{}",
        uzlastirma_domain::canonical_agency_key(&agency_name),
        normalize_no(&dosya_no),
        period_year
    );

    Some(DisbursementRecord {
        dedup_key,
        agency_name,
        unit_name,
        dosya_no,
        period_year,
        fee_kurus: raw.ucret,
        expense_kurus: raw.masraf,
        gross_kurus,
        income_tax_kurus: raw.gelir_vergisi,
        stamp_tax_kurus: raw.damga_vergisi,
        net_kurus: raw.yatirilan_miktar,
        status_text: raw.aciklama.trim().to_string(),
        synced_at: synced_at.to_string(),
    })
}

fn normalize_no(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn parse_year_from_dosya_no(dosya_no: &str) -> Option<i32> {
    let prefix = dosya_no.trim().split('/').next()?;
    if prefix.len() == 4 && prefix.chars().all(|c| c.is_ascii_digit()) {
        prefix.parse::<i32>().ok().filter(|y| (2000..=2100).contains(y))
    } else {
        None
    }
}

fn is_payment_ready_status(status: &str) -> bool {
    let lower = turkish_lower(status);
    lower.contains("ödeme emri")
        || lower.contains("odeme emri")
        || lower.contains("ödendi")
        || lower.contains("odendi")
        || lower.contains("yatırıldı")
        || lower.contains("yatirildi")
        || lower.contains("tamamland")
}

const MONTH_SHORT_TR: [&str; 12] = [
    "Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara",
];

/// Dosyalar ve reddiyatlar üzerinden filtrelenmiş KPI, grafik ve tablo raporunu hesaplar.
pub fn build_analytics_report(
    cases: &[CaseFile],
    disbursements: &[DisbursementRecord],
    filter: &AnalyticsFilter,
) -> AnalyticsReport {
    let active_cases: Vec<&CaseFile> = cases
        .iter()
        .filter(|c| !c.status.is_trashed())
        .collect();

    // Dosya no + adliye -> CaseFile eşleme tablosu (reddiyatı dosyaya bağlamak için).
    let mut case_by_key: HashMap<(String, String), &CaseFile> = HashMap::new();
    let mut case_by_no: HashMap<String, &CaseFile> = HashMap::new();
    for c in &active_cases {
        let no = normalize_no(&c.conciliation_no);
        if no.is_empty() {
            continue;
        }
        let ag = uzlastirma_domain::canonical_agency_key(&c.agency_name);
        case_by_key.insert((ag, no.clone()), *c);
        case_by_no.entry(no).or_insert(*c);
    }

    let canonical_display = |raw: &str| -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        uzlastirma_domain::find_courthouse(trimmed)
            .map(|e| e.name.to_string())
            .unwrap_or_else(|| trimmed.to_string())
    };

    // Tüm mevcut yıllar ve adliyeler (filtre açılır kutuları için).
    let mut years_set: BTreeMap<i32, ()> = BTreeMap::new();
    let mut agencies_set: BTreeMap<String, ()> = BTreeMap::new();
    for c in &active_cases {
        if let Some(d) = c.assignment_date.or(c.process_start_date) {
            years_set.insert(d.year(), ());
        } else if let Some(y) = parse_year_from_dosya_no(&c.conciliation_no) {
            years_set.insert(y, ());
        }
        let ag = canonical_display(&c.agency_name);
        if !ag.is_empty() {
            agencies_set.insert(ag, ());
        }
    }
    for d in disbursements {
        let matched = case_by_key
            .get(&(
                uzlastirma_domain::canonical_agency_key(&d.agency_name),
                normalize_no(&d.dosya_no),
            ))
            .or_else(|| case_by_no.get(&normalize_no(&d.dosya_no)))
            .copied();
        let y = matched
            .and_then(|c| c.assignment_date.or(c.process_start_date).map(|dt| dt.year()))
            .or_else(|| (d.period_year > 0).then_some(d.period_year))
            .or_else(|| parse_year_from_dosya_no(&d.dosya_no))
            .unwrap_or(0);
        if y > 0 {
            years_set.insert(y, ());
        }
        let ag = canonical_display(&d.agency_name);
        if !ag.is_empty() {
            agencies_set.insert(ag, ());
        }
    }

    let mut available_years: Vec<i32> = years_set.keys().copied().collect();
    available_years.reverse(); // En yeni yıl en üstte.
    let available_agencies: Vec<String> = agencies_set.keys().cloned().collect();

    let agency_filter_lower = filter
        .agency
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(uzlastirma_domain::canonical_agency_key);
    let query_lower = turkish_lower(filter.query.trim());

    // 1) Filtrelenmiş dosyalar (başarı oranı + sonuç dağılımı).
    let filtered_cases: Vec<&CaseFile> = active_cases
        .iter()
        .copied()
        .filter(|c| {
            if let Some(target_year) = filter.year {
                let y = c
                    .assignment_date
                    .or(c.process_start_date)
                    .map(|d| d.year())
                    .or_else(|| parse_year_from_dosya_no(&c.conciliation_no))
                    .unwrap_or(0);
                if y != target_year {
                    return false;
                }
            }
            if let Some(ref ag) = agency_filter_lower {
                if uzlastirma_domain::canonical_agency_key(&c.agency_name) != *ag {
                    return false;
                }
            }
            true
        })
        .collect();

    let total_cases = filtered_cases.len();
    let open_cases = filtered_cases
        .iter()
        .filter(|c| c.status == CaseStatus::Open)
        .count();
    let closed_cases = total_cases.saturating_sub(open_cases);

    let mut count_without_perf = 0usize;
    let mut count_with_perf = 0usize;
    let mut count_partial = 0usize;
    let mut count_offer_ended = 0usize;
    let mut count_no_agreement = 0usize;
    let mut count_other_closed = 0usize;

    for c in &filtered_cases {
        if c.status == CaseStatus::Open {
            continue;
        }
        let r = c.result.trim();
        if r == REPORT_RESULT_WITHOUT_PERFORMANCE {
            count_without_perf += 1;
        } else if r == REPORT_RESULT_WITH_PERFORMANCE {
            count_with_perf += 1;
        } else if r == REPORT_RESULT_PARTIAL {
            count_partial += 1;
        } else if r == REPORT_RESULT_OFFER_STAGE_ENDED {
            count_offer_ended += 1;
        } else if r == REPORT_RESULT_NO_AGREEMENT {
            count_no_agreement += 1;
        } else {
            let low = turkish_lower(r);
            if low.contains("kısmi") || low.contains("kismi") {
                count_partial += 1;
            } else if low.contains("edimli") {
                count_with_perf += 1;
            } else if low.contains("edimsiz") || low.contains("uzlaşma sağland") {
                count_without_perf += 1;
            } else if low.contains("teklif") {
                count_offer_ended += 1;
            } else if low.contains("sağlanamad") || low.contains("ulaşılamad") {
                count_no_agreement += 1;
            } else {
                count_other_closed += 1;
            }
        }
    }

    let agreed_cases = count_without_perf + count_with_perf + count_partial;
    let decided_cases = agreed_cases + count_offer_ended + count_no_agreement;
    let agreement_rate_text = if decided_cases == 0 {
        "—".to_string()
    } else {
        format!(
            "%{:.1}",
            (agreed_cases as f64 / decided_cases as f64) * 100.0
        )
        .replace('.', ",")
    };

    let outcome_raw: [(&str, usize, &'static str); 6] = [
        ("Edimsiz uzlaşma", count_without_perf, "success"),
        ("Edimli uzlaşma", count_with_perf, "success"),
        ("Kısmi uzlaşma", count_partial, "accent"),
        ("Teklif aşamasında sonlandı", count_offer_ended, "warning"),
        ("Uzlaşma sağlanamadı", count_no_agreement, "danger"),
        ("Diğer / sonuçsuz", count_other_closed, "muted"),
    ];
    let outcome_denom = closed_cases.max(1) as f32;
    let outcome_slices: Vec<OutcomeSlice> = outcome_raw
        .into_iter()
        .filter(|(_, cnt, _)| *cnt > 0)
        .map(|(label, count, tone)| {
            let ratio = count as f32 / outcome_denom;
            OutcomeSlice {
                label: label.to_string(),
                count,
                percent_text: format!("%{:.1}", ratio * 100.0).replace('.', ","),
                ratio,
                tone,
            }
        })
        .collect();

    // 2) Reddiyat satırlarını dosyalarla zenginleştir ve filtrele.
    let mut rows: Vec<DisbursementViewRow> = Vec::new();
    let mut total_gross_kurus = 0i64;
    let mut total_net_kurus = 0i64;
    let mut total_income_tax_kurus = 0i64;
    let mut total_stamp_tax_kurus = 0i64;
    let mut total_expense_kurus = 0i64;
    let mut payment_ready_count = 0usize;
    let mut payment_pending_count = 0usize;

    let mut by_year: BTreeMap<i32, (i64, i64, usize)> = BTreeMap::new();
    let mut by_month: [Option<(i64, i64, usize)>; 12] = [None; 12];
    let mut by_agency: BTreeMap<String, (i64, i64, usize)> = BTreeMap::new();

    for d in disbursements {
        let matched = case_by_key
            .get(&(
                uzlastirma_domain::canonical_agency_key(&d.agency_name),
                normalize_no(&d.dosya_no),
            ))
            .or_else(|| case_by_no.get(&normalize_no(&d.dosya_no)))
            .copied();

        let matched_date = matched.and_then(|c| c.assignment_date.or(c.process_start_date));
        let year = matched_date
            .map(|dt| dt.year())
            .or_else(|| (d.period_year > 0).then_some(d.period_year))
            .or_else(|| parse_year_from_dosya_no(&d.dosya_no))
            .unwrap_or(0);
        let month = matched_date.map(|dt| dt.month());

        if let Some(target_year) = filter.year {
            if year != target_year {
                continue;
            }
        }
        if let Some(ref ag) = agency_filter_lower {
            if uzlastirma_domain::canonical_agency_key(&d.agency_name) != *ag {
                continue;
            }
        }
        let is_ready = is_payment_ready_status(&d.status_text);
        if let Some(want_ready) = filter.payment_only_ready {
            if is_ready != want_ready {
                continue;
            }
        }
        if !query_lower.is_empty() {
            let haystack = turkish_lower(&format!(
                "{} {} {} {}",
                d.dosya_no, d.agency_name, d.unit_name, d.status_text
            ));
            if !haystack.contains(&query_lower) {
                continue;
            }
        }

        total_gross_kurus += d.gross_kurus;
        total_net_kurus += d.net_kurus;
        total_income_tax_kurus += d.income_tax_kurus;
        total_stamp_tax_kurus += d.stamp_tax_kurus;
        total_expense_kurus += d.expense_kurus;
        if is_ready {
            payment_ready_count += 1;
        } else {
            payment_pending_count += 1;
        }

        if year > 0 {
            let entry = by_year.entry(year).or_insert((0, 0, 0));
            entry.0 += d.net_kurus;
            entry.1 += d.gross_kurus;
            entry.2 += 1;
        }
        if let Some(m) = month.filter(|m| (1..=12).contains(m)) {
            let slot = &mut by_month[(m - 1) as usize];
            let (n, g, c) = slot.unwrap_or((0, 0, 0));
            *slot = Some((n + d.net_kurus, g + d.gross_kurus, c + 1));
        }
        let ag_key = {
            let norm = canonical_display(&d.agency_name);
            if norm.is_empty() {
                "Diğer".to_string()
            } else {
                norm
            }
        };
        let ag_entry = by_agency.entry(ag_key).or_insert((0, 0, 0));
        ag_entry.0 += d.net_kurus;
        ag_entry.1 += d.gross_kurus;
        ag_entry.2 += 1;

        let tax_sum = d.income_tax_kurus + d.stamp_tax_kurus;
        let date_text = matched_date
            .map(|dt| format!("{:02}.{:02}.{:04}", dt.day(), dt.month(), dt.year()))
            .unwrap_or_else(|| if year > 0 { year.to_string() } else { "—".to_string() });

        rows.push(DisbursementViewRow {
            dedup_key: d.dedup_key.clone(),
            case_id: matched.map(|c| c.id),
            year,
            month,
            date_text,
            agency_name: d.agency_name.clone(),
            dosya_no: d.dosya_no.clone(),
            fee_text: format_try_kurus(d.fee_kurus),
            expense_text: format_try_kurus(d.expense_kurus),
            gross_text: format_try_kurus(d.gross_kurus),
            tax_text: format_try_kurus(tax_sum),
            net_text: format_try_kurus(d.net_kurus),
            status_text: if d.status_text.is_empty() {
                "Belirtilmemiş".to_string()
            } else {
                d.status_text.clone()
            },
            is_payment_ready: is_ready,
            fee_kurus: d.fee_kurus,
            expense_kurus: d.expense_kurus,
            gross_kurus: d.gross_kurus,
            income_tax_kurus: d.income_tax_kurus,
            stamp_tax_kurus: d.stamp_tax_kurus,
            net_kurus: d.net_kurus,
        });
    }

    // En yeni yıl ve en büyük dosya no üstte.
    rows.sort_by(|a, b| {
        b.year
            .cmp(&a.year)
            .then_with(|| b.month.cmp(&a.month))
            .then_with(|| b.dosya_no.cmp(&a.dosya_no))
    });

    // Dönem grafiği: belirli bir yıl seçiliyse 12 aylık; "Tüm yıllar" seçiliyse yıllık grafik!
    let (period_chart_title, period_bars) = if let Some(selected_year) = filter.year {
        let max_val = by_month
            .iter()
            .flatten()
            .map(|(net, gross, _)| (*net).max(*gross))
            .max()
            .unwrap_or(0)
            .max(1) as f32;
        let bars = by_month
            .iter()
            .enumerate()
            .map(|(i, slot)| {
                let (net, gross, count) = slot.unwrap_or((0, 0, 0));
                let primary = if net > 0 { net } else { gross };
                ChartBar {
                    label: MONTH_SHORT_TR[i].to_string(),
                    value_text: if primary > 0 {
                        format_try_compact(primary)
                    } else {
                        String::new()
                    },
                    secondary_text: if count > 0 {
                        format!("{count} dosya")
                    } else {
                        String::new()
                    },
                    count,
                    net_kurus: net,
                    gross_kurus: gross,
                    ratio: (primary as f32 / max_val).clamp(0.0, 1.0),
                }
            })
            .collect();
        (format!("{selected_year} Aylık Net Kazanç"), bars)
    } else {
        // Yıllık çubuklar (en fazla son 10 yıl, kronolojik soldan sağa).
        let mut entries: Vec<(i32, (i64, i64, usize))> = by_year.into_iter().collect();
        if entries.len() > 10 {
            entries = entries.split_off(entries.len() - 10);
        }
        let max_val = entries
            .iter()
            .map(|(_, (net, gross, _))| (*net).max(*gross))
            .max()
            .unwrap_or(0)
            .max(1) as f32;
        let bars = entries
            .into_iter()
            .map(|(year, (net, gross, count))| {
                let primary = if net > 0 { net } else { gross };
                ChartBar {
                    label: year.to_string(),
                    value_text: format_try_compact(primary),
                    secondary_text: format!("{count} dosya"),
                    count,
                    net_kurus: net,
                    gross_kurus: gross,
                    ratio: (primary as f32 / max_val).clamp(0.0, 1.0),
                }
            })
            .collect();
        ("Yıllara Göre Net Kazanç".to_string(), bars)
    };

    // Adliye dağılımı (en yüksek gelirden en düşüğe).
    let mut agency_vec: Vec<(String, (i64, i64, usize))> = by_agency.into_iter().collect();
    agency_vec.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then_with(|| b.1 .2.cmp(&a.1 .2)));
    let max_ag = agency_vec
        .first()
        .map(|(_, (net, gross, _))| (*net).max(*gross))
        .unwrap_or(0)
        .max(1) as f32;
    let agency_bars: Vec<ChartBar> = agency_vec
        .into_iter()
        .take(8)
        .map(|(name, (net, gross, count))| {
            let primary = if net > 0 { net } else { gross };
            ChartBar {
                label: name,
                value_text: format_try_kurus(primary),
                secondary_text: format!("{count} reddiyat"),
                count,
                net_kurus: net,
                gross_kurus: gross,
                ratio: (primary as f32 / max_ag).clamp(0.0, 1.0),
            }
        })
        .collect();

    let total_tax_kurus = total_income_tax_kurus + total_stamp_tax_kurus;
    let effective_tax_rate_text = if total_gross_kurus > 0 {
        format!(
            "%{:.1}",
            (total_tax_kurus as f64 / total_gross_kurus as f64) * 100.0
        )
        .replace('.', ",")
    } else {
        "—".to_string()
    };

    let disbursement_count = rows.len();

    AnalyticsReport {
        available_years,
        available_agencies,
        total_gross_kurus,
        total_net_kurus,
        total_tax_kurus,
        total_income_tax_kurus,
        total_stamp_tax_kurus,
        total_expense_kurus,
        effective_tax_rate_text,
        disbursement_count,
        payment_ready_count,
        payment_pending_count,
        total_cases,
        open_cases,
        closed_cases,
        agreed_cases,
        agreement_rate_text,
        period_chart_title,
        period_bars,
        outcome_slices,
        agency_bars,
        rows,
    }
}

/// Reddiyat satırlarını Excel uyumlu (UTF-8 BOM, `;` ayraçlı) CSV metnine dönüştürür.
pub fn export_disbursements_csv(rows: &[DisbursementViewRow]) -> String {
    let mut out = String::from("\u{FEFF}Tarih;Adliye;Dosya No;Ücret (TL);Masraf (TL);Toplam (TL);Gelir Vergisi (TL);Damga Vergisi (TL);Net Yatırılan (TL);Durum\r\n");
    fn csv_cell(s: &str) -> String {
        // Excel CSV formül enjeksiyonuna karşı `=`, `+`, `-`, `@`, `\t`, `\r` öneklerini etkisizleştir.
        let trimmed_start = s.trim_start_matches([' ', '\t']);
        let safe = if trimmed_start.starts_with(['=', '+', '-', '@'])
            || s.starts_with(['\t', '\r'])
        {
            format!("'{s}")
        } else {
            s.to_string()
        };
        if safe.contains([';', '"', '\n', '\r']) {
            format!("\"{}\"", safe.replace('"', "\"\""))
        } else {
            safe
        }
    }
    fn fmt_num(kurus: i64) -> String {
        let neg = kurus < 0;
        let abs = kurus.unsigned_abs();
        let prefix = if neg { "-" } else { "" };
        format!("{prefix}{},{:02}", abs / 100, abs % 100)
    }
    for r in rows {
        out.push_str(&format!(
            "{};{};{};{};{};{};{};{};{};{}\r\n",
            csv_cell(&r.date_text),
            csv_cell(&r.agency_name),
            csv_cell(&r.dosya_no),
            fmt_num(r.fee_kurus),
            fmt_num(r.expense_kurus),
            fmt_num(r.gross_kurus),
            fmt_num(r.income_tax_kurus),
            fmt_num(r.stamp_tax_kurus),
            fmt_num(r.net_kurus),
            csv_cell(&r.status_text),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::parse_try_kurus;
    use chrono::NaiveDate;

    #[test]
    fn parses_turkish_and_decimal_currency_accurately() {
        assert_eq!(parse_try_kurus("2.500,75 TL"), 250_075);
        assert_eq!(parse_try_kurus("1.250.000,00"), 125_000_000);
        assert_eq!(parse_try_kurus("1.500"), 150_000);
        assert_eq!(parse_try_kurus("1500.5"), 150_050);
        assert_eq!(parse_try_kurus("0,00"), 0);
        assert_eq!(format_try_kurus(250_075), "2.500,75 ₺");
        assert_eq!(format_try_kurus(125_000_000), "1.250.000,00 ₺");
    }

    #[test]
    fn computes_analytics_report_and_csv_export() {
        let mut c1 = CaseFile {
            agency_name: "İstanbul".into(),
            conciliation_no: "2025/101".into(),
            assignment_date: NaiveDate::from_ymd_opt(2025, 3, 15),
            status: CaseStatus::Closed,
            result: REPORT_RESULT_WITHOUT_PERFORMANCE.into(),
            ..CaseFile::default()
        };
        let mut c2 = CaseFile {
            agency_name: "Gaziosmanpaşa".into(),
            conciliation_no: "2025/102".into(),
            assignment_date: NaiveDate::from_ymd_opt(2025, 5, 10),
            status: CaseStatus::Closed,
            result: REPORT_RESULT_NO_AGREEMENT.into(),
            ..CaseFile::default()
        };
        c1.id = Uuid::new_v4();
        c2.id = Uuid::new_v4();

        let d1 = map_disbursement(
            &UyapDisbursementRaw {
                birim_adi: "İstanbul Cumhuriyet Başsavcılığı".into(),
                dosya_no: "2025/101".into(),
                ucret: 500_000,
                masraf: 0,
                toplam_miktar: 500_000,
                gelir_vergisi: 75_000,
                damga_vergisi: 3_795,
                yatirilan_miktar: 421_205,
                aciklama: "Ödeme Emri Hazırlandı".into(),
                period_year: Some(2025),
            },
            "2026-12-25T00:00:00Z",
        )
        .unwrap();

        let report = build_analytics_report(&[c1.clone(), c2], &[d1], &AnalyticsFilter::default());
        assert_eq!(report.total_gross_kurus, 500_000);
        assert_eq!(report.total_net_kurus, 421_205);
        assert_eq!(report.total_tax_kurus, 78_795);
        assert_eq!(report.payment_ready_count, 1);
        assert_eq!(report.agreement_rate_text, "%50,0");
        assert_eq!(report.rows[0].case_id, Some(c1.id));

        let csv = export_disbursements_csv(&report.rows);
        assert!(csv.starts_with('\u{FEFF}'));
        assert!(csv.contains("2025/101"));
        assert!(csv.contains("4212,05"));
    }

    #[test]
    fn neutralizes_csv_formula_injection_prefixes() {
        let row = DisbursementViewRow {
            year: 2026,
            date_text: "2026".into(),
            agency_name: "=CMD|' /C calc'!A0".into(),
            dosya_no: "+2026/1".into(),
            status_text: "@SUM(A1:A2)".into(),
            ..DisbursementViewRow::default()
        };
        let csv = export_disbursements_csv(&[row]);
        assert!(csv.contains("'=CMD|' /C calc'!A0"));
        assert!(csv.contains("'+2026/1"));
        assert!(csv.contains("'@SUM(A1:A2)"));
    }
}

use slint::{ModelRc, SharedString, VecModel};
use uzlastirma_app_core::{Controller, MessageKind};
use uzlastirma_uyap::format_try_kurus;

use crate::notification::sync_message;
use crate::sync::sync_view;
use crate::{view, AppState, ChartBarRow, DisbursementRow, MainWindow, OutcomeRow};

const MAX_VISIBLE_TABLE_ROWS: usize = 300;

pub(crate) fn sync_analytics(ui: &MainWindow, c: &Controller) {
    let report = c.analytics_report();
    let v = view(ui);

    // Yıl seçenekleri: 0 = "Tüm yıllar"
    let mut year_opts: Vec<SharedString> = vec!["Tüm yıllar".into()];
    let mut selected_year_idx = 0i32;
    for (i, y) in report.available_years.iter().enumerate() {
        year_opts.push(y.to_string().into());
        if c.analytics_filter.year == Some(*y) {
            selected_year_idx = (i + 1) as i32;
        }
    }
    v.set_an_year_options(ModelRc::new(VecModel::from(year_opts)));
    v.set_an_year_index(selected_year_idx);

    // Adliye seçenekleri: 0 = "Tüm adliyeler"
    let mut ag_opts: Vec<SharedString> = vec!["Tüm adliyeler".into()];
    let mut selected_ag_idx = 0i32;
    for (i, ag) in report.available_agencies.iter().enumerate() {
        ag_opts.push(ag.as_str().into());
        if c.analytics_filter.agency.as_deref() == Some(ag.as_str()) {
            selected_ag_idx = (i + 1) as i32;
        }
    }
    v.set_an_agency_options(ModelRc::new(VecModel::from(ag_opts)));
    v.set_an_agency_index(selected_ag_idx);

    let status_idx = match c.analytics_filter.payment_only_ready {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    v.set_an_status_index(status_idx);

    // KPI kartları
    v.set_an_net_total(format_try_kurus(report.total_net_kurus).into());
    v.set_an_gross_sub(
        format!(
            "Brüt: {} · {} reddiyat",
            format_try_kurus(report.total_gross_kurus),
            report.disbursement_count
        )
        .into(),
    );

    v.set_an_tax_total(format_try_kurus(report.total_tax_kurus).into());
    v.set_an_tax_sub(
        format!(
            "Gelir V.: {} · Damga V.: {} ({})",
            format_try_kurus(report.total_income_tax_kurus),
            format_try_kurus(report.total_stamp_tax_kurus),
            report.effective_tax_rate_text
        )
        .into(),
    );

    v.set_an_agreement_rate(report.agreement_rate_text.into());
    v.set_an_agreement_sub(
        format!(
            "{} uzlaşma / {} kapalı · {} açık dosya",
            report.agreed_cases, report.closed_cases, report.open_cases
        )
        .into(),
    );

    v.set_an_payment_ready(format!("{} dosya", report.payment_ready_count).into());
    v.set_an_payment_sub(
        format!(
            "{} bekleyen/diğer · Masraf: {}",
            report.payment_pending_count,
            format_try_kurus(report.total_expense_kurus)
        )
        .into(),
    );

    // Dönem grafiği
    v.set_an_period_title(report.period_chart_title.into());
    let period_bars: Vec<ChartBarRow> = report
        .period_bars
        .into_iter()
        .map(|b| ChartBarRow {
            label: b.label.into(),
            value_text: b.value_text.into(),
            secondary_text: b.secondary_text.into(),
            ratio: b.ratio,
        })
        .collect();
    v.set_an_period_bars(ModelRc::new(VecModel::from(period_bars)));

    // Sonuç dağılımı
    let outcomes: Vec<OutcomeRow> = report
        .outcome_slices
        .into_iter()
        .map(|o| OutcomeRow {
            label: o.label.into(),
            count_text: format!("{} dosya", o.count).into(),
            percent_text: o.percent_text.into(),
            ratio: o.ratio,
            tone: o.tone.into(),
        })
        .collect();
    v.set_an_outcome_rows(ModelRc::new(VecModel::from(outcomes)));

    // Adliye dağılımı
    let agency_bars: Vec<ChartBarRow> = report
        .agency_bars
        .into_iter()
        .map(|b| ChartBarRow {
            label: b.label.into(),
            value_text: b.value_text.into(),
            secondary_text: b.secondary_text.into(),
            ratio: b.ratio,
        })
        .collect();
    v.set_an_agency_bars(ModelRc::new(VecModel::from(agency_bars)));

    // Tablo
    let total_rows = report.rows.len();
    let shown = total_rows.min(MAX_VISIBLE_TABLE_ROWS);
    let summary = if total_rows == 0 {
        "Kayıtlı reddiyat bulunmuyor.".to_string()
    } else if total_rows > MAX_VISIBLE_TABLE_ROWS {
        format!(
            "İlk {shown} / {total_rows} reddiyat gösteriliyor — tümü için CSV dışa aktarın veya filtreleyin. Satıra tıklayınca ilgili dosya açılır."
        )
    } else {
        format!("{total_rows} reddiyat kaydı listeleniyor. Dosyaya gitmek için satıra tıklayın.")
    };
    v.set_an_table_summary(summary.into());

    let table_rows: Vec<DisbursementRow> = report
        .rows
        .into_iter()
        .take(MAX_VISIBLE_TABLE_ROWS)
        .map(|r| DisbursementRow {
            case_id: r.case_id.map(|id| id.to_string()).unwrap_or_default().into(),
            date_text: r.date_text.into(),
            agency: r.agency_name.into(),
            dosya_no: r.dosya_no.into(),
            fee_text: r.fee_text.into(),
            tax_text: r.tax_text.into(),
            net_text: r.net_text.into(),
            status_text: r.status_text.into(),
            is_ready: r.is_payment_ready,
        })
        .collect();
    v.set_an_rows(ModelRc::new(VecModel::from(table_rows)));
}

pub(crate) fn action_analytics_year_changed(ui: &MainWindow, st: &mut AppState, index: i32) {
    let report = st.controller.analytics_report();
    let idx = index.max(0) as usize;
    st.controller.analytics_filter.year = if idx == 0 {
        None
    } else {
        report.available_years.get(idx - 1).copied()
    };
    sync_analytics(ui, &st.controller);
}

pub(crate) fn action_analytics_agency_changed(ui: &MainWindow, st: &mut AppState, index: i32) {
    let report = st.controller.analytics_report();
    let idx = index.max(0) as usize;
    st.controller.analytics_filter.agency = if idx == 0 {
        None
    } else {
        report.available_agencies.get(idx - 1).cloned()
    };
    sync_analytics(ui, &st.controller);
}

pub(crate) fn action_analytics_status_changed(ui: &MainWindow, st: &mut AppState, index: i32) {
    st.controller.analytics_filter.payment_only_ready = match index {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    };
    sync_analytics(ui, &st.controller);
}

pub(crate) fn action_analytics_search_edited(ui: &MainWindow, st: &mut AppState, text: String) {
    st.controller.analytics_filter.query = text;
    sync_analytics(ui, &st.controller);
}

pub(crate) fn action_export_analytics_csv(ui: &MainWindow, st: &mut AppState) {
    let year_tag = st
        .controller
        .analytics_filter
        .year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "tumu".to_string());
    let default_name = format!("uzlastirma-reddiyatlar-{year_tag}.csv");
    let Some(path) = rfd::FileDialog::new()
        .set_title("Reddiyatları CSV olarak kaydet")
        .set_file_name(&default_name)
        .add_filter("CSV (Excel)", &["csv"])
        .save_file()
    else {
        return;
    };

    match st.controller.export_analytics_csv(&path) {
        Ok(count) => {
            st.controller.notify_kind(
                MessageKind::Success,
                format!("{count} reddiyat kaydı CSV olarak kaydedildi."),
            );
            sync_view(ui, st);
        }
        Err(error) => {
            st.controller.notify_kind(
                MessageKind::Error,
                format!("CSV kaydedilemedi: {error}"),
            );
            sync_message(ui, st);
        }
    }
}

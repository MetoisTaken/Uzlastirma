use chrono::{Datelike, Local, NaiveDate};
use slint::{Model, ModelRc, SharedString, VecModel};
use uzlastirma_app_core::{BackupItem, CaseListRow, Controller, DocumentOutputRow};
use uzlastirma_domain::{
    format_date, FormInputRules, PartyRoleCode, PartyRoles, SupplementaryDocuments,
};

use crate::actions::refresh_party_phone_transfer;
use crate::choices::{choice_row, result_options_for};
use crate::collect::{write_case_text, write_party_text, write_profile_text, write_report_text};
use crate::notification::sync_message;
use crate::{
    view, AgencyOptionRow, AppState, BackupRow, CaseRow, Date, DocRow, MainWindow, OptionRow,
    PartyRow,
};

// Bir müvekkil ve bütün vekilleri aynı sütunda kalır. Bağımsız kişiler ikişer yerleşir.
pub(crate) fn person_columns(rows: &[uzlastirma_app_core::PartyPreview]) -> (ModelRc<crate::PeopleColumn>, i32) {
    let mut groups = Vec::new();
    let mut start = 0;
    let mut lines = 2;
    while start < rows.len() {
        let mut end = start + 1;
        while end < rows.len() && rows[end].linked { end += 1; }
        if end == start + 1 && end < rows.len() && !rows.get(end + 1).is_some_and(|p| p.linked) {
            end += 1;
        }
        let people = rows[start..end].iter().map(|p| crate::PartyPreview {
            id: p.id.to_string().into(),
            name: p.full_name.as_str().into(),
            role: p.role_text.as_str().into(),
        }).collect::<Vec<_>>();
        lines = lines.max(people.len() as i32);
        groups.push(crate::PeopleColumn { offset: start as i32, people: ModelRc::new(VecModel::from(people)) });
        start = end;
    }
    (ModelRc::new(VecModel::from(groups)), lines)
}

fn case_rows(rows: Vec<CaseListRow>) -> Vec<CaseRow> {
    rows.into_iter()
        .map(|r| {
            let parties_text = if r.party_entries.is_empty() {
                "Henüz taraf eklenmedi".to_string()
            } else {
                r.party_entries
                    .iter()
                    .map(|p| format!("{} · {}", p.full_name, p.role_text))
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            let (groups, lines) = person_columns(&r.party_entries);
            CaseRow {
                id: r.id.to_string().into(),
                agency: r.agency_name.into(),
                conciliation_no: r.conciliation_no.into(),
                offense: r.offense_summary.into(),
                status_text: r.status_text.into(),
                days_text: r.remaining_days_text.into(),
                process_no_text: r.process_number_text.into(),
                extension_badge: r.extension_badge_text.into(),
                is_open: r.is_open,
                is_trashed: r.is_trashed,
                is_overdue: r.is_overdue,
                is_due_soon: r.is_due_soon,
                has_extensions: r.has_extensions,
                parties_text: parties_text.into(),
                groups,
                lines,
                person_count: r.party_entries.len() as i32,
                deadline_hint: r.deadline_hint.into(),
            }
        })
        .collect()
}

fn doc_rows(rows: &[DocumentOutputRow]) -> Vec<DocRow> {
    rows.iter()
        .map(|r| DocRow {
            id: r.record.id.to_string().into(),
            display_name: r.display_name.clone().into(),
            file_name: r.file_name.clone().into(),
            created_text: r.created_text().into(),
            has_word: r.has_word,
            has_pdf: r.has_pdf,
        })
        .collect()
}

fn backup_rows(rows: &[BackupItem]) -> Vec<BackupRow> {
    rows.iter()
        .map(|r| BackupRow {
            path: r.full_path.clone().into(),
            file_name: r.file_name.clone().into(),
            title: r.title.clone().into(),
            created_text: r.created_text.clone().into(),
            size_text: r.size_text.clone().into(),
            is_unreadable: !r.readable,
        })
        .collect()
}

fn date_to_picker(date: NaiveDate) -> Date {
    Date {
        year: date.year(),
        month: date.month() as i32,
        day: date.day() as i32,
    }
}

/// Mirror of a date field's text as a calendar date: the parsed value, or today when empty/invalid.
pub(crate) fn picker_date_for(text: &str) -> Date {
    FormInputRules::try_date(text)
        .map(date_to_picker)
        .unwrap_or_else(|| date_to_picker(Local::now().date_naive()))
}

fn sync_model<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    rows: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    if !current.iter().eq(rows.iter().cloned()) {
        set(ModelRc::new(VecModel::from(rows)));
    }
}

fn choice_model(placeholder: &str, options: Vec<String>) -> Vec<SharedString> {
    std::iter::once(placeholder.into())
        .chain(options.into_iter().map(SharedString::from))
        .collect()
}

pub(crate) fn sync_view(ui: &MainWindow, st: &mut AppState) {
    sync_message(ui, st);
    if st.controller.profile.is_some() {
        st.welcome_mode = false;
    }
    let about_visible = st.about_visible;
    let welcome_visible = !about_visible
        && st.welcome_mode
        && st.controller.is_profile_visible()
        && st.controller.profile.is_none();
    let c = &st.controller;
    sync_nav(ui, c, about_visible, welcome_visible);
    if about_visible || welcome_visible {
        sync_storage_warning(ui, c);
        return;
    }
    if c.is_profile_visible() {
        sync_profile_status(ui, c);
    } else if c.is_case_editor_visible {
        sync_editor_status(ui, c);
        sync_editor_lists(ui, c);
    } else if c.is_backup_visible {
        sync_backups(ui, c);
    } else if c.is_analytics_visible() {
        crate::actions::sync_analytics(ui, c);
    } else if c.is_dashboard_visible() {
        sync_dashboard(ui, c);
    }
    sync_storage_warning(ui, c);
}

pub(crate) fn sync_storage_warning(ui: &MainWindow, c: &Controller) {
    let warning = c.storage_warning.as_deref().unwrap_or_default();
    if view(ui).get_storage_warning().as_str() != warning {
        view(ui).set_storage_warning(warning.into());
    }
}

pub(crate) fn sync_nav(ui: &MainWindow, c: &Controller, about_visible: bool, welcome_visible: bool) {
    let v = view(ui);
    v.set_is_about(about_visible);
    v.set_is_data_error(!about_visible && c.is_data_error_visible());
    v.set_data_error_detail(c.data_error.clone().unwrap_or_default().into());
    v.set_is_welcome(welcome_visible);
    v.set_is_profile(!about_visible && !welcome_visible && c.is_profile_visible());
    v.set_is_dashboard(!about_visible && c.is_dashboard_visible());
    v.set_is_analytics(!about_visible && c.is_analytics_visible());
    v.set_is_backup(!about_visible && c.is_backup_visible);
    v.set_is_editor(!about_visible && c.is_case_editor_visible);
    v.set_selected_tab(c.selected_tab as i32);
}

pub(crate) fn sync_profile_form(ui: &MainWindow, c: &Controller) {
    write_profile_text(ui, &c.profile_form);
}

fn sync_profile_status(ui: &MainWindow, c: &Controller) {
    view(ui).set_err_full_name(c.error("FullName").into());
    view(ui).set_err_tc_kimlik_no(c.error("TcKimlikNo").into());
    view(ui).set_err_registry_no(c.error("RegistryNo").into());
    view(ui).set_err_phone(c.error("Phone").into());
    view(ui).set_err_iban(c.error("Iban").into());
    view(ui).set_can_profile_back(c.profile.is_some());
    view(ui).set_can_return_welcome(c.profile.is_none());
}

fn build_agency_suggestion_model(c: &Controller, query: &str) -> (Vec<AgencyOptionRow>, String) {
    let (suggestions, total_matches) = c.agency_suggestions(query);
    let shown_catalog = suggestions.iter().filter(|s| !s.is_custom).count();
    let trimmed = query.trim();
    let footer = if trimmed.is_empty() {
        format!(
            "{} faal adliye · İl, ilçe veya adliye yazarak arayın",
            uzlastirma_domain::COURTHOUSES.len()
        )
    } else if total_matches == 0 {
        "Katalogda bulunamadı · Enter ile özel giriş olarak ekleyin".to_string()
    } else if total_matches > shown_catalog {
        format!(
            "İlk {shown_catalog} / {total_matches} sonuç · Aramayı daraltabilirsiniz"
        )
    } else if total_matches == 1 {
        "1 adliye bulundu".to_string()
    } else {
        format!("{total_matches} adliye bulundu")
    };
    let rows: Vec<AgencyOptionRow> = suggestions
        .into_iter()
        .map(|s| AgencyOptionRow {
            name: s.name.into(),
            detail: s.detail.into(),
            is_custom: s.is_custom,
        })
        .collect();
    (rows, footer)
}

pub(crate) fn sync_agency_suggestions(ui: &MainWindow, c: &Controller, query: &str) {
    let (rows, footer) = build_agency_suggestion_model(c, query);
    view(ui).set_agency_suggestions(ModelRc::new(VecModel::from(rows)));
    view(ui).set_agency_suggestion_footer(footer.into());
}

pub(crate) fn sync_supp_authority_suggestions(ui: &MainWindow, c: &Controller, query: &str) {
    let (rows, footer) = build_agency_suggestion_model(c, query);
    view(ui).set_supp_authority_suggestions(ModelRc::new(VecModel::from(rows)));
    view(ui).set_supp_authority_footer(footer.into());
}

pub(crate) fn sync_case_form(ui: &MainWindow, c: &Controller) {
    write_case_text(ui, &c.case_form);
    write_report_text(ui, &c.report_form);
    sync_agency_suggestions(ui, c, "");
    sync_supp_authority_suggestions(ui, c, "");
    view(ui).set_cf_process_type_index(c.case_form.process_type_index as i32);
    view(ui).set_cf_process_no(c.case_form.active_process_no().to_string().into());
    let result_options = result_options_for(c);
    let result_index = choice_row(
        result_options
            .iter()
            .position(|r| r == c.case_form.report_result.trim()),
    );
    sync_model(
        view(ui).get_result_options(),
        choice_model("Sonuç seçilmedi", result_options),
        |rows| view(ui).set_result_options(rows),
    );
    view(ui).set_cf_result_index(result_index);
    view(ui).set_cal_cf_assignment(picker_date_for(&c.case_form.assignment_date_text));
    view(ui).set_cal_cf_received(picker_date_for(&c.case_form.documents_received_date_text));
    view(ui).set_cal_cf_start(picker_date_for(&c.case_form.process_start_date_text));
    view(ui).set_cal_cf_report(picker_date_for(&c.case_form.report_date_text));
    view(ui).set_today_date(date_to_picker(Local::now().date_naive()));
    view(ui).set_supp_prison(c.supplementary_prison.clone().into());
    view(ui).set_supp_authority(c.supplementary_authority.clone().into());
    sync_petition_form(ui, c);
    sync_party_form(ui, c);
}

pub(crate) fn sync_party_form(ui: &MainWindow, c: &Controller) {
    write_party_text(ui, &c.party_form);
    view(ui).set_pf_role_index(c.party_form.role_index as i32);
    view(ui).set_pf_offer_required(c.party_form.offer_required);
    view(ui).set_cal_party_birth(picker_date_for(&c.party_form.birth_date_text));
    view(ui).set_cal_guardian_birth(picker_date_for(&c.party_form.guardian_birth_date_text));
}

pub(crate) fn sync_petition_form(ui: &MainWindow, c: &Controller) {
    view(ui).set_petition_type_index(c.petition_type_index as i32);
    view(ui).set_petition_days_text(c.petition_days_text().into());
    view(ui).set_petition_reason(c.petition_reason().into());
    view(ui).set_cal_petition_date(picker_date_for(&c.petition_date_text()));
    sync_petition_date(ui, c);
}

pub(crate) fn sync_petition_date(ui: &MainWindow, c: &Controller) {
    let date = c.petition_date_text();
    if view(ui).get_petition_date_text() != date {
        view(ui).set_petition_date_text(date.as_str().into());
        view(ui).set_cal_petition_date(picker_date_for(&date));
    }
    view(ui).set_petition_deadline_label(c.petition_deadline_label().into());
}

pub(crate) fn sync_report_form(ui: &MainWindow, c: &Controller) {
    write_report_text(ui, &c.report_form);
    view(ui).set_report_items_notice(c.report_items_notice().into());
    sync_model(
        view(ui).get_report_item_lines(),
        c.report_item_lines().into_iter().map(SharedString::from).collect(),
        |rows| view(ui).set_report_item_lines(rows),
    );
}

pub(crate) fn sync_editor_status(ui: &MainWindow, c: &Controller) {
    let has_saved_case = c.current_case.is_some();
    view(ui).set_has_saved_case(has_saved_case);
    view(ui).set_is_case_dirty(c.has_unsaved_changes());
    view(ui).set_case_title(
        if has_saved_case && !c.case_form.conciliation_no.trim().is_empty() {
            c.case_form.conciliation_no.clone()
        } else {
            "Yeni dosya".to_string()
        }
        .into(),
    );
    view(ui).set_is_case_closed(c.is_case_closed());
    view(ui).set_can_delete_case(c.can_delete_current_case());
    view(ui).set_err_agency(c.error("AgencyName").into());
    view(ui).set_err_conciliation(c.error("ConciliationNo").into());
    view(ui).set_err_process_no(c.error("ActiveProcessNo").into());
    view(ui).set_err_offense(c.error("OffenseSummary").into());
    view(ui).set_err_assignment_date(c.error("AssignmentDateText").into());
    view(ui).set_err_received_date(c.error("DocumentsReceivedDateText").into());
    view(ui).set_err_start_date(c.error("ProcessStartDateText").into());
    view(ui).set_err_result(c.error("ReportResult").into());
    view(ui).set_err_report_date(c.error("ReportDateText").into());
    view(ui).set_err_report_place(c.error("ReportPlace").into());
    view(ui).set_err_petition_days(c.error("PetitionDaysText").into());
    view(ui).set_err_petition_date(c.error("PetitionDateText").into());
    view(ui).set_err_narrative(c.error("Narrative").into());
    view(ui).set_case_closed_reason(c.closed_case_reason().unwrap_or("").into());
    view(ui).set_editing_party_id(
        c.editing_party
            .as_ref()
            .map(|p| p.id.to_string())
            .unwrap_or_default()
            .into(),
    );
    sync_deadline(ui, c);
    view(ui).set_party_editing_title(
        match &c.editing_party {
            Some(p) => format!("Düzenleniyor: {} {}", p.first_name, p.last_name),
            None => "Yeni taraf".to_string(),
        }
        .into(),
    );
    view(ui).set_is_editing_party(c.editing_party.is_some());
    view(ui).set_has_edited_party_changes(c.party_form_dirty());
    view(ui).set_err_party_first(c.error("PartyFirstName").into());
    view(ui).set_err_party_last(c.error("PartyLastName").into());
    view(ui).set_err_party_tckn(c.error("PartyTcKimlikNo").into());
    view(ui).set_err_party_phone(c.error("PartyPhone").into());
    view(ui).set_err_party_birth_date(c.error("PartyBirthDateText").into());
    view(ui).set_err_guardian_first(c.error("GuardianFirstName").into());
    view(ui).set_err_guardian_last(c.error("GuardianLastName").into());
    view(ui).set_err_guardian_tckn(c.error("GuardianTcKimlikNo").into());
    view(ui).set_err_guardian_phone(c.error("GuardianPhone").into());
    view(ui).set_err_guardian_birth_date(c.error("GuardianBirthDateText").into());
    view(ui).set_err_attorney_client(c.error("SelectedAttorneyClientId").into());
    view(ui).set_err_attorney_bar(c.error("AttorneyBarAssociation").into());
    view(ui).set_err_attorney_reg(c.error("AttorneyBarRegistrationNo").into());
    refresh_party_phone_transfer(ui, c);
    if view(ui).get_additional_type_index() != c.additional_type_index as i32 {
        view(ui).set_additional_type_index(c.additional_type_index as i32);
    }
    if view(ui).get_petition_type_index() != c.petition_type_index as i32 {
        sync_petition_form(ui, c);
    }
    view(ui).set_is_second_petition_blocked(c.petition_type_index == 1 && !c.can_work_with_petition());
    let recorded = c.is_petition_recorded(c.petition_type_index == 1);
    view(ui).set_petition_save_hint(
        if recorded {
            "Dilekçeyi yeniden oluşturduğunuzda süre kaydı da güncellenir."
        } else {
            "Dilekçe kaydedildiğinde ek süre dosyanın süre hesabına eklenir."
        }
        .into(),
    );
    view(ui).set_petition_context_notice(c.petition_context_notice().into());
    view(ui).set_show_remove_extension(c.show_remove_extension_action());
    view(ui).set_show_remove_first_hint(c.show_remove_first_extension_hint());
    view(ui).set_service_summary(c.supplementary_service_summary().into());
    view(ui).set_can_generate_additional(c.can_generate_additional_document());
    view(ui).set_additional_disabled_reason(
        if c.is_case_closed() {
            ""
        } else {
            c.additional_document_disabled_reason().unwrap_or("")
        }
        .into(),
    );
}

fn sync_editor_lists(ui: &MainWindow, c: &Controller) {
    let party_rows: Vec<PartyRow> = uzlastirma_app_core::party_previews(&c.parties).into_iter()
        .map(|p| PartyRow {
            id: p.id.to_string().into(),
            full_name: p.full_name.into(),
            role_text: p.role_text.into(),
            linked: p.linked,
        })
        .collect();
    sync_model(view(ui).get_party_rows(), party_rows, |rows| {
        view(ui).set_party_rows(rows)
    });

    let editing_id = c.editing_party.as_ref().map(|p| p.id);
    let clients = c.attorney_clients(editing_id);
    let client_labels: Vec<String> = clients.iter().map(|(_, label)| label.clone()).collect();
    sync_model(
        view(ui).get_attorney_client_options(),
        choice_model("Dosyadan bir taraf seçin", client_labels),
        |rows| view(ui).set_attorney_client_options(rows),
    );
    let client_index = c
        .party_form
        .attorney_client_id
        .and_then(|id| clients.iter().position(|(cid, _)| *cid == id));
    let index = choice_row(client_index);
    if view(ui).get_attorney_client_index() != index {
        view(ui).set_attorney_client_index(index);
    }
    let prior_attorney = c
        .parties
        .iter()
        .rev()
        .find(|p| {
            p.role_code == PartyRoleCode::Vekil
                && Some(p.id) != editing_id
                && !(p.bar_association.trim().is_empty() && p.bar_registration_no.trim().is_empty())
        })
        .map(|p| {
            (
                p.bar_association.trim().to_string(),
                p.bar_registration_no.trim().to_string(),
            )
        });
    view(ui).set_can_fill_attorney(prior_attorney.is_some());
    let fill_label = match prior_attorney {
        Some((bar, reg)) => [bar.as_str(), reg.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" / "),
        None => String::new(),
    };
    view(ui).set_attorney_fill_label(fill_label.into());
    sync_model(view(ui).get_offer_docs(), doc_rows(&c.offer_documents), |rows| {
        view(ui).set_offer_docs(rows)
    });
    sync_model(
        view(ui).get_report_docs(),
        doc_rows(&c.report_documents),
        |rows| view(ui).set_report_docs(rows),
    );
    view(ui).set_report_items_notice(c.report_items_notice().into());
    sync_model(
        view(ui).get_report_item_lines(),
        c.report_item_lines().into_iter().map(SharedString::from).collect(),
        |rows| view(ui).set_report_item_lines(rows),
    );
    sync_model(
        view(ui).get_additional_docs(),
        doc_rows(&c.additional_documents),
        |rows| view(ui).set_additional_docs(rows),
    );
    let supp_labels: Vec<String> = c
        .parties
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let label = if p.role_display_name.trim().is_empty() {
                p.role_code.label().to_string()
            } else {
                p.role_display_name.clone()
            };
            format!(
                "{}. {} · {label}",
                i + 1,
                SupplementaryDocuments::full_name(p)
            )
        })
        .collect();
    sync_model(
        view(ui).get_supplementary_parties(),
        choice_model("Dosyadan taraf seçin", supp_labels),
        |rows| view(ui).set_supplementary_parties(rows),
    );
    let supp_index = c
        .supplementary_party_id
        .and_then(|id| c.parties.iter().position(|p| p.id == id));
    let index = choice_row(supp_index);
    if view(ui).get_supplementary_party_index() != index {
        view(ui).set_supplementary_party_index(index);
    }
    let service_rows: Vec<OptionRow> = c
        .parties
        .iter()
        .enumerate()
        .map(|(i, p)| OptionRow {
            id: p.id.to_string().into(),
            label: format!("{}. {} · {}", i + 1, p.full_name(), p.role_display_name).into(),
            selected: c.service_selected.contains(&p.id),
        })
        .collect();
    sync_model(view(ui).get_service_parties(), service_rows, |rows| {
        view(ui).set_service_parties(rows)
    });
}

pub(crate) fn init_editor_options(ui: &MainWindow) {
    let roles: Vec<SharedString> = PartyRoles::labels()
        .iter()
        .copied()
        .map(SharedString::from)
        .collect();
    view(ui).set_party_role_options(ModelRc::new(VecModel::from(roles)));
}

fn sync_deadline(ui: &MainWindow, c: &Controller) {
    view(ui).set_deadline_summary(
        c.current_case_deadline()
            .map(|info| {
                format!(
                    "Son gün: {}, {}",
                    format_date(Some(info.deadline)),
                    info.remaining_days_text
                )
            })
            .unwrap_or_default()
            .into(),
    );
}

/// Program gece yarısını açık geçerse kalan süreleri yeniler. Yalnız hesaplanan yazılar değişir;
/// yazılmakta olan alanlara ve arama kutusuna dokunulmaz.
pub(crate) fn refresh_day(ui: &MainWindow, st: &mut AppState) {
    let today = Local::now().date_naive();
    if st.day == today {
        return;
    }
    st.day = today;
    view(ui).set_today_date(date_to_picker(today));
    let c = &st.controller;
    if c.is_case_editor_visible {
        sync_deadline(ui, c);
    } else if c.is_dashboard_visible() {
        sync_model(view(ui).get_case_rows(), case_rows(c.dashboard().rows), |rows| {
            view(ui).set_case_rows(rows)
        });
    }
}

pub(crate) fn sync_dashboard(ui: &MainWindow, c: &Controller) {
    let dash = c.dashboard();
    sync_model(view(ui).get_case_rows(), case_rows(dash.rows), |rows| {
        view(ui).set_case_rows(rows)
    });
    sync_model(
        view(ui).get_filter_options(),
        dash.filter_options
            .into_iter()
            .map(SharedString::from)
            .collect(),
        |rows| view(ui).set_filter_options(rows),
    );
    view(ui).set_filter_index(c.case_filter_index() as i32);
    view(ui).set_sort_index(c.case_sort().index() as i32);
    if view(ui).get_search_text().as_str() != c.search_text() {
        view(ui).set_search_text(c.search_text().into());
    }
    view(ui).set_has_cases(dash.cases_count > 0);
    view(ui).set_has_no_filtered_cases(dash.has_no_filtered_cases);
    view(ui).set_empty_message(dash.empty_message.into());
    view(ui).set_result_summary(dash.search_result_summary.into());
}

pub(crate) fn sync_backups(ui: &MainWindow, c: &Controller) {
    sync_model(view(ui).get_backup_rows(), backup_rows(&c.backup_items), |rows| {
        view(ui).set_backup_rows(rows)
    });
    view(ui).set_backup_folder_path(c.store.backup_directory().display().to_string().into());
    view(ui).set_last_auto_backup_text(c.last_automatic_backup_text().into());
    let next_text = c.next_automatic_backup_text();
    let has_next_check = next_text.starts_with("Sonraki kontrol:");
    let auto_enabled = c.is_auto_backup_enabled();
    view(ui).set_backup_has_next_check(has_next_check);
    view(ui).set_next_auto_backup_text(next_text.into());
    view(ui).set_auto_backup_enabled(auto_enabled);
    view(ui).set_backup_retention_text(
        if !auto_enabled {
            "Otomatik yedekleme kapalı. İstediğiniz zaman tek tıkla yeniden açabilirsiniz."
        } else {
            "Son 12 otomatik yedek saklanır; elle alınanlar silinmez, uygulama açıkken haftada bir alınır."
        }
        .into(),
    );
}

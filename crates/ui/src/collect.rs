use std::collections::HashMap;

use uzlastirma_app_core::{CaseForm, Controller, PartyForm, ProfileForm, ReportForm};

use crate::choices::{chosen, chosen_text};
use crate::sync::sync_petition_date;
use crate::{view, MainWindow};

// Metin alanlarının okuma ve yazma eşlemesi aynı listeden çıkar. Değer değiştiyse eski doğrulama
// işareti kalkar; kullanıcı alanı düzeltince hata yazısı beklemeden silinir.
macro_rules! text_fields {
    ($read:ident, $write:ident, $form:ty { $($field:ident => ($get:ident, $set:ident, $err:expr)),+ $(,)? }) => {
        fn $read(ui: &MainWindow, form: &mut $form, errors: &mut HashMap<String, String>) {
            $(let value = view(ui).$get();
              if value.as_str() != form.$field {
                  form.$field = value.to_string();
                  let key: &str = $err;
                  if !key.is_empty() {
                      errors.remove(key);
                  }
              })+
        }

        pub(crate) fn $write(ui: &MainWindow, form: &$form) {
            $(view(ui).$set(form.$field.as_str().into());)+
        }
    };
}

text_fields!(read_profile_text, write_profile_text, ProfileForm {
    full_name => (get_pf_full_name, set_pf_full_name, "FullName"),
    tc_kimlik_no => (get_pf_tc_kimlik_no, set_pf_tc_kimlik_no, "TcKimlikNo"),
    registry_no => (get_pf_registry_no, set_pf_registry_no, "RegistryNo"),
    phone => (get_pf_phone, set_pf_phone, "Phone"),
    email => (get_pf_email, set_pf_email, ""),
    bank_name => (get_pf_bank_name, set_pf_bank_name, ""),
    iban => (get_pf_iban, set_pf_iban, "Iban"),
    address => (get_pf_address, set_pf_address, ""),
});

text_fields!(read_case_text, write_case_text, CaseForm {
    agency_name => (get_cf_agency_name, set_cf_agency_name, "AgencyName"),
    conciliation_no => (get_cf_conciliation_no, set_cf_conciliation_no, "ConciliationNo"),
    offense_summary => (get_cf_offense_summary, set_cf_offense_summary, "OffenseSummary"),
    assignment_date_text => (get_cf_assignment_date, set_cf_assignment_date, "AssignmentDateText"),
    documents_received_date_text => (get_cf_received_date, set_cf_received_date, "DocumentsReceivedDateText"),
    process_start_date_text => (get_cf_start_date, set_cf_start_date, "ProcessStartDateText"),
    report_date_text => (get_cf_report_date, set_cf_report_date, "ReportDateText"),
    report_place => (get_cf_report_place, set_cf_report_place, "ReportPlace"),
});

text_fields!(read_party_text, write_party_text, PartyForm {
    first_name => (get_pf_first_name, set_pf_first_name, "PartyFirstName"),
    last_name => (get_pf_last_name, set_pf_last_name, "PartyLastName"),
    tc_kimlik_no => (get_pf_party_tc_kimlik_no, set_pf_party_tc_kimlik_no, "PartyTcKimlikNo"),
    address => (get_pf_party_address, set_pf_party_address, ""),
    phone => (get_pf_party_phone, set_pf_party_phone, "PartyPhone"),
    father_name => (get_pf_father_name, set_pf_father_name, ""),
    mother_name => (get_pf_mother_name, set_pf_mother_name, ""),
    birth_place => (get_pf_birth_place, set_pf_birth_place, ""),
    birth_date_text => (get_pf_birth_date, set_pf_birth_date, "PartyBirthDateText"),
    guardian_first_name => (get_pf_guardian_first_name, set_pf_guardian_first_name, "GuardianFirstName"),
    guardian_last_name => (get_pf_guardian_last_name, set_pf_guardian_last_name, "GuardianLastName"),
    guardian_tc_kimlik_no => (get_pf_guardian_tc_kimlik_no, set_pf_guardian_tc_kimlik_no, "GuardianTcKimlikNo"),
    guardian_address => (get_pf_guardian_address, set_pf_guardian_address, ""),
    guardian_phone => (get_pf_guardian_phone, set_pf_guardian_phone, "GuardianPhone"),
    guardian_father_name => (get_pf_guardian_father_name, set_pf_guardian_father_name, ""),
    guardian_mother_name => (get_pf_guardian_mother_name, set_pf_guardian_mother_name, ""),
    guardian_birth_place => (get_pf_guardian_birth_place, set_pf_guardian_birth_place, ""),
    guardian_birth_date_text => (get_pf_guardian_birth_date, set_pf_guardian_birth_date, "GuardianBirthDateText"),
    attorney_bar_association => (get_pf_attorney_bar, set_pf_attorney_bar, "AttorneyBarAssociation"),
    attorney_bar_registration_no => (get_pf_attorney_reg_no, set_pf_attorney_reg_no, "AttorneyBarRegistrationNo"),
});

text_fields!(read_report_text, write_report_text, ReportForm {
    narrative => (get_report_narrative, set_report_narrative, "Narrative"),
});

pub(crate) fn collect_visible(ui: &MainWindow, c: &mut Controller) {
    if c.is_profile_visible() && !view(ui).get_is_welcome() {
        read_profile_text(ui, &mut c.profile_form, &mut c.errors);
    }
    if c.is_case_editor_visible && !c.is_case_closed() {
        collect_case(ui, c);
        collect_party(ui, c);
    }
    if c.is_backup_visible && !view(ui).get_dialog_visible() {
        c.set_backup_archive_path(&view(ui).get_backup_archive_path());
    }
}

fn collect_case(ui: &MainWindow, c: &mut Controller) {
    let shown_date = view(ui).get_petition_date_text();
    // Önerilen tarihi kullanıcı girmiş gibi kaydetme. Erişilebilirlik yoluyla doğrudan yazılan tarihi de al.
    if shown_date.as_str() != c.petition_date_text() {
        c.set_petition_date_text(&shown_date);
    }
    let start_changed = view(ui).get_cf_start_date().as_str() != c.case_form.process_start_date_text;
    let old_result = c.case_form.report_result.clone();
    let old_process_no = c.case_form.active_process_no().to_string();
    read_case_text(ui, &mut c.case_form, &mut c.errors);
    read_report_text(ui, &mut c.report_form, &mut c.errors);

    // Dosya türü burada kopyalanmaz: ekrandaki numara, tür değişene kadar eski türe aittir.
    // Tür yalnız action_process_type_changed ile değişir.
    let process_no = view(ui).get_cf_process_no().to_string();
    if process_no != old_process_no {
        c.errors.remove("ActiveProcessNo");
    }
    c.case_form.set_active_process_no(process_no);

    let result = chosen_text(view(ui).get_result_options(), view(ui).get_cf_result_index());
    if result != old_result {
        c.errors.remove("ReportResult");
    }
    c.set_report_result_from_form(result);

    // Türün geri çağrısı, alanlar eski türe toplandıktan sonra türü değiştirir.
    c.set_petition_days_text(&view(ui).get_petition_days_text());
    c.set_petition_reason(&view(ui).get_petition_reason());
    c.additional_type_index = view(ui).get_additional_type_index().clamp(0, 4) as usize;
    c.supplementary_prison = view(ui).get_supp_prison().to_string();
    c.supplementary_authority = view(ui).get_supp_authority().to_string();
    let supplementary_party_id = chosen(view(ui).get_supplementary_party_index())
        .and_then(|index| c.parties.get(index))
        .map(|p| p.id);
    if supplementary_party_id != c.supplementary_party_id {
        c.errors.remove("SupplementaryParty");
    }
    c.supplementary_party_id = supplementary_party_id;
    if start_changed {
        sync_petition_date(ui, c);
    }
}

fn collect_party(ui: &MainWindow, c: &mut Controller) {
    let old_role = c.party_form.role_index;
    let old_client = c.party_form.attorney_client_id;
    read_party_text(ui, &mut c.party_form, &mut c.errors);
    c.party_form.role_index = view(ui).get_pf_role_index().clamp(0, 21) as usize;
    if c.party_form.role_index != old_role {
        c.errors.remove("PartyRole");
    }

    c.party_form.offer_required = view(ui).get_pf_offer_required();

    let editing_id = c.editing_party.as_ref().map(|p| p.id);
    let client_id = chosen(view(ui).get_attorney_client_index())
        .and_then(|index| c.attorney_clients(editing_id).get(index).map(|(id, _)| *id));
    if client_id != old_client {
        c.errors.remove("SelectedAttorneyClientId");
    }
    c.party_form.attorney_client_id = client_id;
}

/// Kirli-form denetimi için düzenleyici alanlarını yan etkisiz olarak okur (dilekçe tarihi veya
/// canlı maske durumunu değiştirmez).
pub(crate) fn read_editor_forms(ui: &MainWindow, c: &mut Controller) {
    read_case_text(ui, &mut c.case_form, &mut c.errors);
    read_report_text(ui, &mut c.report_form, &mut c.errors);
    c.case_form.set_active_process_no(view(ui).get_cf_process_no().to_string());
    let result = chosen_text(view(ui).get_result_options(), view(ui).get_cf_result_index());
    c.set_report_result_from_form(result);
    c.set_petition_days_text(&view(ui).get_petition_days_text());
    c.set_petition_reason(&view(ui).get_petition_reason());
    collect_party(ui, c);
}

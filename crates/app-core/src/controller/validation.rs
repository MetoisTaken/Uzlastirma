use uzlastirma_domain::FormInputRules;

use super::{Controller, MessageKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationForm {
    Profile,
    Case,
    Party,
    AdditionalDocument,
    Report,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequiredField {
    pub field: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidField<'a> {
    pub field: &'a str,
    pub tab: usize,
}

pub(super) struct RequiredInput<'a> {
    field: RequiredField,
    value: &'a str,
    rule: RequiredRule,
}

enum RequiredRule {
    Text(&'static str),
    Identity,
    Date,
}

impl RequiredInput<'_> {
    pub(super) fn check(&self) -> (&'static str, Option<String>) {
        let error = match self.rule {
            RequiredRule::Text(message) => self.value.trim().is_empty().then(|| message.into()),
            RequiredRule::Identity => FormInputRules::identity_error(self.value, true),
            RequiredRule::Date => FormInputRules::date_error(self.value, true, false),
        };
        (self.field.field, error)
    }
}

fn input<'a>(field: &'static str, label: &'static str, value: &'a str, rule: RequiredRule) -> RequiredInput<'a> {
    RequiredInput { field: RequiredField { field, label }, value, rule }
}

impl Controller {
    pub fn first_invalid_target(&self) -> Option<InvalidField<'_>> {
        if !self.errors.contains_key(&self.first_invalid_field) {
            return None;
        }
        Some(InvalidField { field: &self.first_invalid_field, tab: self.first_invalid_tab? })
    }

    pub fn warning(&self, field: &str) -> Option<&'static str> {
        match field {
            "TcKimlikNo" => FormInputRules::identity_check_digit_warning(&self.profile_form.tc_kimlik_no),
            "Iban" => FormInputRules::iban_check_digit_warning(&self.profile_form.iban),
            "PartyTcKimlikNo" => FormInputRules::identity_check_digit_warning(&self.party_form.tc_kimlik_no),
            "GuardianTcKimlikNo" if self.party_form.is_guardian_visible() => {
                FormInputRules::identity_check_digit_warning(&self.party_form.guardian_tc_kimlik_no)
            }
            _ => None,
        }
    }

    pub fn required_fields(&self, form: ValidationForm) -> Vec<RequiredField> {
        match form {
            ValidationForm::Profile => self.required_profile_inputs().iter().map(|entry| entry.field).collect(),
            ValidationForm::Case => self.required_case_inputs().iter().map(|entry| entry.field).collect(),
            ValidationForm::Party => self.required_party_inputs().iter().map(|entry| entry.field).collect(),
            ValidationForm::AdditionalDocument => self.required_additional_fields(),
            ValidationForm::Report => self.required_report_inputs().iter().map(|entry| entry.field).collect(),
        }
    }

    pub(super) fn required_profile_inputs(&self) -> [RequiredInput<'_>; 3] {
        let form = &self.profile_form;
        [
            input("FullName", "Ad ve soyad", &form.full_name, RequiredRule::Text("Ad ve soyad girin.")),
            input("RegistryNo", "Uzlaştırmacı sicil numarası", &form.registry_no, RequiredRule::Text("Uzlaştırmacı sicil numarasını girin.")),
            input("TcKimlikNo", "T.C. kimlik numarası", &form.tc_kimlik_no, RequiredRule::Identity),
        ]
    }

    pub(super) fn required_case_inputs(&self) -> [RequiredInput<'_>; 5] {
        let form = &self.case_form;
        let label = form.case_number_label();
        let active_prompt = if form.process_type_index == 1 { "Mahkeme adını ve esasını girin." } else { "Soruşturma numarasını girin." };
        [
            input("AgencyName", "Adli kurum", &form.agency_name, RequiredRule::Text("Adli kurum seçin.")),
            input("ConciliationNo", "Uzlaştırma numarası", &form.conciliation_no, RequiredRule::Text("Uzlaştırma numarasını girin.")),
            input("ActiveProcessNo", label, form.active_process_no(), RequiredRule::Text(active_prompt)),
            input("OffenseSummary", "Suç / suçlar", &form.offense_summary, RequiredRule::Text("Suç / suçlar alanını doldurun.")),
            input("ProcessStartDateText", "Sürecin başlangıcı", &form.process_start_date_text, RequiredRule::Date),
        ]
    }

    pub(super) fn required_party_inputs(&self) -> Vec<RequiredInput<'_>> {
        let form = &self.party_form;
        let mut fields = vec![
            input("PartyFirstName", "Ad", &form.first_name, RequiredRule::Text("Ad girin.")),
            input("PartyLastName", "Soyad", &form.last_name, RequiredRule::Text("Soyad girin.")),
            input("PartyTcKimlikNo", "T.C. kimlik numarası", &form.tc_kimlik_no, RequiredRule::Identity),
        ];
        if form.is_guardian_visible() {
            fields.extend([
                input("GuardianFirstName", "Temsilcinin adı", &form.guardian_first_name, RequiredRule::Text("Temsilcinin adını girin.")),
                input("GuardianLastName", "Temsilcinin soyadı", &form.guardian_last_name, RequiredRule::Text("Temsilcinin soyadını girin.")),
                input("GuardianTcKimlikNo", "Temsilcinin T.C. kimlik no", &form.guardian_tc_kimlik_no, RequiredRule::Identity),
            ]);
        }
        if form.is_attorney_visible() {
            let selected = if form.attorney_client_id.is_some() { "seçildi" } else { "" };
            fields.extend([
                input("SelectedAttorneyClientId", "Temsil ettiği taraf", selected, RequiredRule::Text("Temsil ettiği tarafı seçin.")),
                input("AttorneyBarAssociation", "Baro", &form.attorney_bar_association, RequiredRule::Text("Baroyu girin.")),
                input("AttorneyBarRegistrationNo", "Sicil numarası", &form.attorney_bar_registration_no, RequiredRule::Text("Sicil numarasını girin.")),
            ]);
        }
        fields
    }

    fn required_additional_fields(&self) -> Vec<RequiredField> {
        if self.additional_type_index == 0 {
            vec![RequiredField { field: "PetitionDaysText", label: "Ek süre (gün)" },
                RequiredField { field: "PetitionReason", label: "Talep gerekçesi" }]
        } else {
            vec![RequiredField { field: "SupplementaryParty", label: "Taraf" }]
        }
    }

    pub(super) fn required_report_inputs(&self) -> [RequiredInput<'_>; 3] {
        let form = &self.case_form;
        [
            input("ReportResult", "Uzlaştırma sonucu", &form.report_result, RequiredRule::Text("Uzlaştırma sonucu seçin.")),
            input("ReportDateText", "Rapor tarihi", &form.report_date_text, RequiredRule::Date),
            input("ReportPlace", "Rapor yeri", &form.report_place, RequiredRule::Text("Rapor yerini girin.")),
        ]
    }

    pub(super) fn validation_failure(&mut self, tab: usize, field: &str, message: String) {
        self.validate(tab, &[(field, Some(message))]);
    }

    pub(super) fn notify_saved(&mut self, message: &str, checksum_warning: bool) {
        if checksum_warning {
            self.notify_kind(
                MessageKind::Warning,
                format!("{message} {}", FormInputRules::CHECK_DIGIT_WARNING),
            );
        } else {
            self.notify_kind(MessageKind::Success, message);
        }
    }
}

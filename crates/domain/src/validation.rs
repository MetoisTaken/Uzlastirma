use crate::entities::CaseFile;
use crate::enums::ProcessType;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    pub field: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidationResult {
    pub errors: Vec<ValidationError>,
}

impl ValidationResult {
    pub fn success() -> Self {
        Self::default()
    }

    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    fn error(&mut self, field: &str, message: &str) {
        self.errors.push(ValidationError {
            field: field.to_string(),
            message: message.to_string(),
        });
    }
}

pub struct CaseValidator;

impl CaseValidator {
    pub fn validate(file: &CaseFile) -> ValidationResult {
        let mut errors = ValidationResult::success();
        if file.agency_name.trim().is_empty() {
            errors.error("AgencyName", "Adli kurum seçin.");
        }
        if file.conciliation_no.trim().is_empty() {
            errors.error("ConciliationNo", "Uzlaştırma numarasını girin.");
        }
        if file.offense_summary.trim().is_empty() {
            errors.error("OffenseSummary", "Suç / suçlar alanını doldurun.");
        }
        if file.process_start_date.is_none() {
            errors.error("ProcessStartDate", "Sürecin başlangıcını girin.");
        }
        match file.process_type {
            ProcessType::Investigation => {
                if file.investigation_no.trim().is_empty() {
                    errors.error("InvestigationNo", "Soruşturma numarasını girin.");
                }
            }
            ProcessType::Prosecution => {
                if file.prosecution_no.trim().is_empty() {
                    errors.error("ProsecutionNo", "Mahkeme adını ve esasını girin.");
                }
            }
        }
        errors
    }
}

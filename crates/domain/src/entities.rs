use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use uuid::Uuid;

use crate::enums::{CaseStatus, OfferStatus, PartyRoleCode, ProcessType, ReportType};

fn now() -> DateTime<Utc> {
    Utc::now()
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediatorProfile {
    pub id: Uuid,
    pub tc_kimlik_no: String,
    pub full_name: String,
    pub registry_no: String,
    pub phone: String,
    pub email: String,
    pub bank_name: String,
    pub iban: String,
    pub address: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Default for MediatorProfile {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            tc_kimlik_no: String::new(),
            full_name: String::new(),
            registry_no: String::new(),
            phone: String::new(),
            email: String::new(),
            bank_name: String::new(),
            iban: String::new(),
            address: String::new(),
            created_at: now(),
            updated_at: now(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CaseFile {
    pub id: Uuid,
    pub agency_name: String,
    pub conciliation_no: String,
    pub process_type: ProcessType,
    pub investigation_no: String,
    pub prosecution_no: String,
    pub offense_summary: String,
    pub assignment_date: Option<NaiveDate>,
    pub documents_received_date: Option<NaiveDate>,
    pub process_start_date: Option<NaiveDate>,
    pub extension1_enabled: bool,
    pub extension1_date: Option<NaiveDate>,
    pub extension1_days: i32,
    pub extension1_reason: String,
    pub extension2_enabled: bool,
    pub extension2_date: Option<NaiveDate>,
    pub extension2_days: i32,
    pub extension2_reason: String,
    pub expenses: String,
    pub turkey_service_address: String,
    pub result: String,
    pub report_date: Option<NaiveDate>,
    pub report_place: String,
    pub status: CaseStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
}

impl Default for CaseFile {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            agency_name: String::new(),
            conciliation_no: String::new(),
            process_type: ProcessType::Investigation,
            investigation_no: String::new(),
            prosecution_no: String::new(),
            offense_summary: String::new(),
            assignment_date: None,
            documents_received_date: None,
            process_start_date: None,
            extension1_enabled: false,
            extension1_date: None,
            extension1_days: 0,
            extension1_reason: String::new(),
            extension2_enabled: false,
            extension2_date: None,
            extension2_days: 0,
            extension2_reason: String::new(),
            expenses: String::new(),
            turkey_service_address: String::new(),
            result: String::new(),
            report_date: None,
            report_place: String::new(),
            status: CaseStatus::Open,
            created_at: now(),
            updated_at: now(),
            closed_at: None,
        }
    }
}

impl CaseFile {
    /// The active process number for the selected process type.
    pub fn active_process_no(&self) -> &str {
        match self.process_type {
            ProcessType::Investigation => &self.investigation_no,
            ProcessType::Prosecution => &self.prosecution_no,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Party {
    pub id: Uuid,
    pub case_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub tc_kimlik_no: String,
    pub father_name: String,
    pub mother_name: String,
    pub birth_place: String,
    pub birth_date: Option<NaiveDate>,
    pub phone: String,
    pub turkey_address: String,
    pub role_code: PartyRoleCode,
    pub role_display_name: String,
    pub offer_required: bool,
    pub is_legal_representative: bool,
    pub legal_representative_id: Option<Uuid>,
    pub represented_party_id: Option<Uuid>,
    pub attorney_client_id: Option<Uuid>,
    pub bar_association: String,
    pub bar_registration_no: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Default for Party {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            case_id: Uuid::nil(),
            first_name: String::new(),
            last_name: String::new(),
            tc_kimlik_no: String::new(),
            father_name: String::new(),
            mother_name: String::new(),
            birth_place: String::new(),
            birth_date: None,
            phone: String::new(),
            turkey_address: String::new(),
            role_code: PartyRoleCode::Sanik,
            role_display_name: String::new(),
            offer_required: true,
            is_legal_representative: false,
            legal_representative_id: None,
            represented_party_id: None,
            attorney_client_id: None,
            bar_association: String::new(),
            bar_registration_no: String::new(),
            created_at: now(),
            updated_at: now(),
        }
    }
}

impl Party {
    pub fn full_name(&self) -> String {
        format!("{} {}", self.first_name.trim(), self.last_name.trim())
            .trim()
            .to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub id: Uuid,
    pub case_id: Uuid,
    pub recipient_party_id: Uuid,
    pub offer_date: Option<NaiveDate>,
    pub response_date: Option<NaiveDate>,
    pub status: OfferStatus,
    pub selected_role_code: PartyRoleCode,
    pub docx_path: Option<String>,
    pub pdf_path: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Default for Offer {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            case_id: Uuid::nil(),
            recipient_party_id: Uuid::nil(),
            offer_date: None,
            response_date: None,
            status: OfferStatus::Draft,
            selected_role_code: PartyRoleCode::Sanik,
            docx_path: None,
            pdf_path: None,
            created_at: now(),
            updated_at: now(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PerformanceItem {
    pub id: Uuid,
    pub report_id: Uuid,
    pub description: String,
    pub performance_type: String,
    pub amount_or_value: String,
    pub recipient: String,
    pub due_date: Option<NaiveDate>,
    pub due_time: Option<NaiveTime>,
    pub installment_info: String,
    pub completed: bool,
    pub sort_order: i32,
}

impl Default for PerformanceItem {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            report_id: Uuid::nil(),
            description: String::new(),
            performance_type: String::new(),
            amount_or_value: String::new(),
            recipient: String::new(),
            due_date: None,
            due_time: None,
            installment_info: String::new(),
            completed: false,
            sort_order: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub id: Uuid,
    pub case_id: Uuid,
    pub report_type: ReportType,
    pub narrative: String,
    pub result: String,
    pub report_date: Option<NaiveDate>,
    pub report_place: String,
    pub docx_path: Option<String>,
    pub pdf_path: Option<String>,
}

impl Default for Report {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            case_id: Uuid::nil(),
            report_type: ReportType::WithoutPerformance,
            narrative: String::new(),
            result: String::new(),
            report_date: None,
            report_place: String::new(),
            docx_path: None,
            pdf_path: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReportDraft {
    pub report: Report,
    pub items: Vec<PerformanceItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedDocumentRecord {
    pub id: Uuid,
    pub case_id: Uuid,
    pub recipient_party_id: Option<Uuid>,
    pub kind: String,
    pub docx_path: String,
    pub pdf_path: Option<String>,
    pub docx_sha256: String,
    pub pdf_sha256: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl Default for GeneratedDocumentRecord {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            case_id: Uuid::nil(),
            recipient_party_id: None,
            kind: String::new(),
            docx_path: String::new(),
            pdf_path: None,
            docx_sha256: String::new(),
            pdf_sha256: None,
            created_at: now(),
        }
    }
}

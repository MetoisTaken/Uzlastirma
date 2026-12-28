use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Local, NaiveDate, Utc};
use uuid::Uuid;

#[path = "generation.rs"]
mod generation;
pub use generation::{CompletedGeneration, GenerationCancelled, GenerationKind, GenerationProgress, PreparedGeneration};
use crate::publish::{content_stamp, display_name, failure_text, kept_note, ContentStamp, PendingDocument};
use uzlastirma_documents::DocxTemplateService;
use uzlastirma_domain::*;
use uzlastirma_persistence::backup::sha256_file;
use uzlastirma_persistence::{reject_links, CaseDeletionMode, Store};

mod backups;
mod dashboard;
mod validation;
pub use backups::{BackupItem, RestoreSummary};
pub use dashboard::*;
pub use validation::{InvalidField, RequiredField, ValidationForm};

pub const EXTRA_DOC_TYPES: [&str; 5] = [
    "Ek süre dilekçesi",
    "Muhtıra mektubu",
    "SEGBİS dilekçesi",
    "İstinabe dilekçesi",
    "Tebligat talebi",
];

/// Kapalı dosyada ekleme, silme, düzenleme ve belge üretme nedeninin tek satırlık açıklaması.
pub const CASE_CLOSED_REASON: &str = "Dosya kapalı. Düzenlemek için yeniden açın.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MessageKind {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl MessageKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Info => "İşlem bilgisi",
            Self::Success => "İşlem tamamlandı",
            Self::Warning => "Kontrol gerekli",
            Self::Error => "İşlem tamamlanamadı",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProfileForm {
    pub full_name: String,
    pub tc_kimlik_no: String,
    pub registry_no: String,
    pub phone: String,
    pub email: String,
    pub bank_name: String,
    pub iban: String,
    pub address: String,
}

#[derive(Debug, Clone)]
pub struct CaseForm {
    pub agency_name: String,
    pub conciliation_no: String,
    pub process_type_index: usize,
    pub investigation_no: String,
    pub prosecution_no: String,
    pub offense_summary: String,
    pub assignment_date_text: String,
    pub documents_received_date_text: String,
    pub process_start_date_text: String,
    pub extension1_enabled: bool,
    pub extension1_date_text: String,
    pub extension1_days_text: String,
    pub extension1_reason: String,
    pub extension2_enabled: bool,
    pub extension2_date_text: String,
    pub extension2_days_text: String,
    pub extension2_reason: String,
    pub report_result: String,
    pub report_date_text: String,
    pub report_place: String,
}

impl Default for CaseForm {
    fn default() -> Self {
        Self {
            agency_name: String::new(),
            conciliation_no: String::new(),
            process_type_index: 0,
            investigation_no: String::new(),
            prosecution_no: String::new(),
            offense_summary: String::new(),
            assignment_date_text: String::new(),
            documents_received_date_text: String::new(),
            process_start_date_text: String::new(),
            extension1_enabled: false,
            extension1_date_text: String::new(),
            extension1_days_text: ExtensionPetition::DEFAULT_DAYS.to_string(),
            extension1_reason: String::new(),
            extension2_enabled: false,
            extension2_date_text: String::new(),
            extension2_days_text: ExtensionPetition::DEFAULT_DAYS.to_string(),
            extension2_reason: String::new(),
            report_result: String::new(),
            report_date_text: String::new(),
            report_place: String::new(),
        }
    }
}

impl CaseForm {
    pub fn active_process_no(&self) -> &str {
        if self.process_type_index == 1 {
            &self.prosecution_no
        } else {
            &self.investigation_no
        }
    }

    pub fn set_active_process_no(&mut self, value: impl Into<String>) {
        let value = value.into();
        if self.process_type_index == 1 {
            self.prosecution_no = value;
        } else {
            self.investigation_no = value;
        }
    }

    pub fn case_number_label(&self) -> &'static str {
        if self.process_type_index == 1 {
            "Mahkeme Adı ve Esası"
        } else {
            "C. Başsavcılığı Soruşturma No"
        }
    }

    pub fn case_number_placeholder(&self) -> &'static str {
        if self.process_type_index == 1 {
            "Örn. İstanbul 10. Ağır Ceza Mah. 2026/584"
        } else {
            "Yıl / numara"
        }
    }

    pub fn approval_authority(&self) -> &'static str {
        if self.process_type_index == 1 {
            "Hakim"
        } else {
            "Cumhuriyet Savcısı"
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReportForm {
    pub type_index: usize,
    pub narrative: String,
}

impl Default for ReportForm {
    fn default() -> Self {
        Self {
            type_index: 0,
            narrative: report_narrative_preset(0).to_string(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PartyForm {
    pub role_index: usize,
    pub first_name: String,
    pub last_name: String,
    pub tc_kimlik_no: String,
    pub address: String,
    pub phone: String,
    pub father_name: String,
    pub mother_name: String,
    pub birth_place: String,
    pub birth_date_text: String,
    pub offer_required: bool,
    pub guardian_first_name: String,
    pub guardian_last_name: String,
    pub guardian_tc_kimlik_no: String,
    pub guardian_address: String,
    pub guardian_phone: String,
    pub guardian_father_name: String,
    pub guardian_mother_name: String,
    pub guardian_birth_place: String,
    pub guardian_birth_date_text: String,
    pub attorney_bar_association: String,
    pub attorney_bar_registration_no: String,
    pub attorney_client_id: Option<Uuid>,
}

impl PartyForm {
    pub fn new_default() -> Self {
        Self {
            offer_required: true,
            attorney_client_id: None,
            ..Default::default()
        }
    }

    pub fn is_guardian_visible(&self) -> bool {
        self.role_index == PartyRoleCode::AdliSurectekiCocuk as usize
    }

    pub fn is_attorney_visible(&self) -> bool {
        self.role_index == PartyRoleCode::Vekil as usize
    }

    pub fn is_personal_identity_visible(&self) -> bool {
        !self.is_attorney_visible()
    }

    /// Formda kullanıcının yazdığı herhangi bir bilgi var mı?
    pub fn has_typed_text(&self) -> bool {
        self.attorney_client_id.is_some()
            || [
                &self.first_name,
                &self.last_name,
                &self.tc_kimlik_no,
                &self.address,
                &self.phone,
                &self.father_name,
                &self.mother_name,
                &self.birth_place,
                &self.birth_date_text,
                &self.guardian_first_name,
                &self.guardian_last_name,
                &self.guardian_tc_kimlik_no,
                &self.guardian_address,
                &self.guardian_phone,
                &self.guardian_father_name,
                &self.guardian_mother_name,
                &self.guardian_birth_place,
                &self.guardian_birth_date_text,
                &self.attorney_bar_association,
                &self.attorney_bar_registration_no,
            ]
            .iter()
            .any(|text| !text.trim().is_empty())
    }

    /// Snapshot of visible party form fields used to detect unsaved edits.
    pub fn capture(&self) -> Vec<String> {
        let guardian = self.is_guardian_visible();
        let personal = self.is_personal_identity_visible();
        let attorney = self.is_attorney_visible();
        let mut out = vec![
            self.role_index.to_string(),
            self.first_name.trim().to_string(),
            self.last_name.trim().to_string(),
            self.tc_kimlik_no.trim().to_string(),
            self.address.trim().to_string(),
            self.phone.trim().to_string(),
            (!guardian && self.offer_required).to_string(),
            if personal { self.father_name.trim() } else { "" }.to_string(),
            if personal { self.mother_name.trim() } else { "" }.to_string(),
            if personal { self.birth_place.trim() } else { "" }.to_string(),
            if personal { self.birth_date_text.trim() } else { "" }.to_string(),
            if guardian { self.guardian_first_name.trim() } else { "" }.to_string(),
            if guardian { self.guardian_last_name.trim() } else { "" }.to_string(),
            if guardian { self.guardian_tc_kimlik_no.trim() } else { "" }.to_string(),
            if guardian { self.guardian_address.trim() } else { "" }.to_string(),
            if guardian { self.guardian_phone.trim() } else { "" }.to_string(),
            if guardian { self.guardian_father_name.trim() } else { "" }.to_string(),
            if guardian { self.guardian_mother_name.trim() } else { "" }.to_string(),
            if guardian { self.guardian_birth_place.trim() } else { "" }.to_string(),
            if guardian { self.guardian_birth_date_text.trim() } else { "" }.to_string(),
            if attorney { self.attorney_bar_association.trim() } else { "" }.to_string(),
            if attorney { self.attorney_bar_registration_no.trim() } else { "" }.to_string(),
            if attorney {
                self.attorney_client_id.map(|id| id.simple().to_string()).unwrap_or_default()
            } else {
                String::new()
            },
        ];
        out.truncate(23);
        out
    }
}

#[derive(Debug, Clone)]
pub struct DocumentOutputRow {
    pub record: GeneratedDocumentRecord,
    pub display_name: String,
    pub file_name: String,
    pub has_word: bool,
    pub has_pdf: bool,
}

impl DocumentOutputRow {
    pub fn created_text(&self) -> String {
        self.record.created_at.with_timezone(&Local).format("%d.%m.%Y %H:%M").to_string()
    }
}

/// Düzenleyicinin son kaydedilen (veya açılan) hâli. Kaydedilmemiş değişiklik, formun o anki
/// hâli bununla karşılaştırılarak bulunur. Üç bölüm ayrı kaydedilebildiği için ayrı tutulur.
#[derive(Debug, Default)]
struct EditorBaseline {
    case: Vec<String>,
    extensions: Vec<String>,
    report: Vec<String>,
}

/// Belge üretiminde kullanıcıya ayrı ayrı anlatılması gereken sorunlar.
#[derive(Debug, Default)]
struct DocumentIssues {
    /// Yeni belge yerine konamadı; önceki belge değişmedi.
    unpublished: Vec<String>,
    /// Word belgesi hazır, PDF üretilemedi.
    pdf: Vec<String>,
    /// `-Önceki` adıyla saklanan eski PDF'ler.
    kept_pdfs: Vec<String>,
    warnings: Vec<String>,
}

impl DocumentIssues {
    fn note(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for problem in self.unpublished.iter().filter(|line| !line.trim().is_empty()) {
            if !lines.contains(problem) {
                lines.push(problem.clone());
            }
        }
        if self.pdf.iter().any(|line| !line.trim().is_empty()) {
            lines.push("PDF oluşturulamadı. Word belgesini PDF olarak kaydedebilirsiniz.".to_string());
        }
        if !self.kept_pdfs.is_empty() {
            lines.push(format!("Önceki PDF şu adla saklandı: {}.", self.kept_pdfs.join(", ")));
        }
        for warning in &self.warnings {
            if !lines.contains(warning) {
                lines.push(warning.clone());
            }
        }
        lines.iter().map(|line| format!("\n{line}")).collect()
    }
}

pub struct Controller {
    pub store: Arc<Store>,
    pub templates_dir: PathBuf,

    pub profile: Option<MediatorProfile>,
    pub is_first_run: bool,
    /// Kayıtlar okunamadığında nedeni. Doluyken ilk kurulum ve boş liste ekranları gösterilmez.
    pub data_error: Option<String>,
    pub is_case_editor_visible: bool,
    pub is_backup_visible: bool,
    pub is_analytics_visible: bool,
    pub selected_tab: usize,

    pub message: String,
    pub message_kind: MessageKind,
    pub notification_title: String,
    pub message_revision: u64,

    pub profile_form: ProfileForm,
    pub errors: HashMap<String, String>,
    pub first_invalid_field: String,
    first_invalid_tab: Option<usize>,

    pub case_form: CaseForm,
    pub current_case: Option<CaseFile>,
    pub case_folder_path: String,
    pub report_form: ReportForm,
    pub report: Option<Report>,
    pub report_items: Vec<PerformanceItem>,

    pub parties: Vec<Party>,
    pub party_form: PartyForm,
    pub editing_party: Option<Party>,
    party_baseline: Option<Vec<String>>,
    editor_baseline: EditorBaseline,
    pub pending_delete_party: Option<Party>,

    pub offers: Vec<Offer>,
    pub documents: Vec<GeneratedDocumentRecord>,
    pub offer_documents: Vec<DocumentOutputRow>,
    pub report_documents: Vec<DocumentOutputRow>,
    pub additional_documents: Vec<DocumentOutputRow>,

    // Ek belgeler / ek süre formu
    pub additional_type_index: usize,
    pub petition_type_index: usize,
    pub supplementary_party_id: Option<Uuid>,
    pub supplementary_prison: String,
    pub supplementary_authority: String,
    pub service_selected: HashSet<Uuid>,

    // Yedekleme
    pub backup_items: Vec<BackupItem>,
    pub last_automatic_backup: Option<DateTime<Utc>>,
    pub backup_archive_path: String,
    restore_confirmation: Option<backups::PendingRestore>,

    // Arka planda kalan eski veriler
    cases: Vec<CaseFile>,
    parties_by_case: HashMap<Uuid, Vec<Party>>,
    pub disbursements: Vec<uzlastirma_uyap::DisbursementRecord>,
    pub analytics_filter: uzlastirma_uyap::AnalyticsFilter,
    search_text: String,
    case_filter_index: usize,
    case_filter_options: Vec<String>,
    case_sort: CaseListSort,

    pub storage_warning: Option<String>,
    storage_monitor: Option<uzlastirma_persistence::StorageAccessMonitor>,
    pending_record_extension: u8,

    /// Set by the UI right before retrying a document generation the user confirmed.
    /// Consumed (and reset) at the start of every generation call.
    pub confirm_overwrite: bool,
    /// Set when generation stopped because existing documents would be overwritten.
    pub overwrite_prompt: Option<String>,
    /// Onay istendiği andaki belge içerikleri; onaydan sonra değişen belgenin üzerine yazılmaz.
    overwrite_stamps: Option<HashMap<PathBuf, ContentStamp>>,
    /// Detailed text of the most recent document generation result (success or failure).
    pub last_document_result: Option<String>,
    /// Case/output folder that was used for the most recent document generation, if any.
    pub document_result_folder: Option<String>,
}

impl Controller {
    pub fn new(store: Arc<Store>, templates_dir: PathBuf) -> Self {
        let mut controller = Self {
            store,
            templates_dir,
            profile: None,
            is_first_run: true,
            data_error: None,
            is_case_editor_visible: false,
            is_backup_visible: false,
            is_analytics_visible: false,
            selected_tab: 0,
            message: String::new(),
            message_kind: MessageKind::default(),
            notification_title: "İşlem bilgisi".into(),
            message_revision: 0,
            profile_form: ProfileForm::default(),
            errors: HashMap::new(),
            first_invalid_field: String::new(),
            first_invalid_tab: None,
            case_form: CaseForm::default(),
            current_case: None,
            case_folder_path: String::new(),
            report_form: ReportForm::default(),
            report: None,
            report_items: Vec::new(),
            parties: Vec::new(),
            party_form: PartyForm::new_default(),
            editing_party: None,
            party_baseline: None,
            editor_baseline: EditorBaseline::default(),
            pending_delete_party: None,
            offers: Vec::new(),
            documents: Vec::new(),
            offer_documents: Vec::new(),
            report_documents: Vec::new(),
            additional_documents: Vec::new(),
            additional_type_index: 0,
            petition_type_index: 0,
            supplementary_party_id: None,
            supplementary_prison: String::new(),
            supplementary_authority: String::new(),
            service_selected: HashSet::new(),
            backup_items: Vec::new(),
            last_automatic_backup: None,
            backup_archive_path: String::new(),
            restore_confirmation: None,
            cases: Vec::new(),
            parties_by_case: HashMap::new(),
            disbursements: Vec::new(),
            analytics_filter: uzlastirma_uyap::AnalyticsFilter::default(),
            search_text: String::new(),
            case_filter_index: 0,
            case_filter_options: vec!["Açık".into(), "Kapalı".into(), "Tümü".into()],
            case_sort: CaseListSort::default(),
            storage_warning: None,
            storage_monitor: None,
            pending_record_extension: 0,
            confirm_overwrite: false,
            overwrite_prompt: None,
            overwrite_stamps: None,
            last_document_result: None,
            document_result_folder: None,
        };
        controller.initialize();
        controller
    }

    pub fn initialize(&mut self) {
        self.profile = match self.store.prepare().and_then(|_| self.store.load_profile()) {
            Ok(profile) => {
                self.data_error = None;
                profile
            }
            Err(error) => {
                // Okunamayan veri "kayıt yok" değildir. İlk kurulum ekranı açılsaydı kullanıcı
                // yeni profil kaydedip eski kayıtlarını silinmiş sanabilirdi.
                self.data_error = Some(error);
                self.is_first_run = false;
                self.is_case_editor_visible = false;
                self.refresh_storage_access();
                return;
            }
        };
        // Konum kimliği kayıtlardan sonra oluşur. Önce oluşsaydı boş klasördeki ilk açılış
        // "veritabanı kayıp" sayılır ve kurulum hiç tamamlanamazdı.
        if self.storage_monitor.is_none() {
            self.storage_monitor = Some(self.store.create_storage_monitor());
        }
        self.is_first_run = self.profile.is_none();
        if let Some(profile) = self.profile.clone() {
            self.load_profile_form(&profile);
            self.reload_cases();
            self.reload_disbursements();
        }
        self.check_automatic_backup();
        self.refresh_storage_access();
    }

    /// Okunamayan kayıtları yeniden açmayı dener.
    pub fn retry_data(&mut self) -> bool {
        self.is_backup_visible = false;
        self.is_analytics_visible = false;
        self.clear_message();
        self.initialize();
        if self.data_error.is_some() {
            self.message_error("Kayıtlar yine okunamadı. Dosyalarınız korundu.");
            return false;
        }
        true
    }

    /// UYAP Uzlaştırmacı Portalı'ndan çekilen verileri veritabanına işler ve açık
    /// ekranları kullanıcının kaydedilmemiş çalışmasını bozmadan günceller.
    pub fn apply_uyap_sync(
        &mut self,
        snapshot: &uzlastirma_uyap::UyapSnapshot,
    ) -> Result<uzlastirma_uyap::UyapSyncSummary, String> {
        if self.data_error.is_some() {
            return Err("Kayıt klasörü okunamadığı için UYAP eşitlemesi yapılamadı.".to_string());
        }
        let summary = self.store.apply_uyap_sync(snapshot)?;
        let fresh_profile = self.store.load_profile()?;
        let was_first_run = self.is_first_run;
        let profile_dirty = self.profile_form_dirty();
        self.profile = fresh_profile.clone();

        if let Some(profile) = &fresh_profile {
            if !profile_dirty {
                self.load_profile_form(profile);
                if was_first_run
                    && !profile.full_name.trim().is_empty()
                    && !profile.tc_kimlik_no.trim().is_empty()
                    && !profile.registry_no.trim().is_empty()
                {
                    self.is_first_run = false;
                }
            } else {
                // Kullanıcı profil formuna elle değer yazdıysa yalnızca boş kalan alanları tamamla.
                let fill = |target: &mut String, incoming: &str| {
                    if target.trim().is_empty() && !incoming.trim().is_empty() {
                        *target = incoming.to_string();
                    }
                };
                fill(&mut self.profile_form.full_name, &profile.full_name);
                fill(&mut self.profile_form.tc_kimlik_no, &profile.tc_kimlik_no);
                fill(&mut self.profile_form.registry_no, &profile.registry_no);
                fill(&mut self.profile_form.phone, &loaded_phone(&profile.phone));
                fill(&mut self.profile_form.email, &profile.email);
                fill(&mut self.profile_form.bank_name, &profile.bank_name);
                fill(&mut self.profile_form.iban, &format_iban_display(&profile.iban));
                fill(&mut self.profile_form.address, &profile.address);
            }
        }

        let open_case_id = self
            .is_case_editor_visible
            .then(|| self.current_case.as_ref().map(|c| c.id))
            .flatten();
        let editor_dirty = self.is_case_editor_visible && self.has_unsaved_work();

        self.reload_cases();
        self.reload_disbursements();

        if let Some(case_id) = open_case_id {
            if !editor_dirty {
                let active_tab = self.selected_tab;
                if self.open_case(case_id) {
                    self.selected_tab = active_tab;
                }
            }
        }

        let message = summary.user_message();
        if summary.warnings.is_empty() {
            self.notify_kind(MessageKind::Success, message);
        } else {
            self.notify_kind(
                MessageKind::Warning,
                format!("{message} ({})", summary.warnings.join(" ")),
            );
        }
        Ok(summary)
    }

    /// Polls the portable storage probe; the UI banner reads storage_warning.
    pub fn refresh_storage_access(&mut self) {
        if let Some(monitor) = &self.storage_monitor {
            monitor.poll();
            self.storage_warning = monitor.warning();
        }
    }

    fn load_profile_form(&mut self, profile: &MediatorProfile) {
        self.profile_form = ProfileForm {
            full_name: profile.full_name.clone(),
            tc_kimlik_no: profile.tc_kimlik_no.clone(),
            registry_no: profile.registry_no.clone(),
            phone: loaded_phone(&profile.phone),
            email: profile.email.clone(),
            bank_name: profile.bank_name.clone(),
            iban: format_iban_display(&profile.iban),
            address: profile.address.clone(),
        };
    }

    pub fn notify(&mut self, title: &str, message: impl Into<String>) {
        self.message_kind = MessageKind::Info;
        self.notification_title = title.to_string();
        self.message = message.into();
        self.message_revision = self.message_revision.wrapping_add(1);
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.notify_kind(MessageKind::Info, message);
    }

    pub fn notify_kind(&mut self, kind: MessageKind, message: impl Into<String>) {
        self.notify(kind.title(), message);
        self.message_kind = kind;
    }

    fn message_error(&mut self, message: impl Into<String>) {
        self.notify_kind(MessageKind::Error, message);
    }

    fn log_failure(&self, operation: &str, detail: &str) {
        let root = self.store.root();
        let base = root.parent().unwrap_or(root);
        crate::errors::log_failure(base, operation, detail);
    }

    fn fail(&mut self, operation: &str, label: &str, detail: &str) {
        self.log_failure(operation, detail);
        let message = crate::errors::failure_message(label, detail);
        self.message_error(message);
    }

    fn failure_text(&self, operation: &str, label: &str, detail: &str) -> String {
        self.log_failure(operation, detail);
        crate::errors::failure_message(label, detail)
    }

    fn storage<T>(
        &mut self,
        operation: &str,
        label: &str,
        result: Result<T, String>,
    ) -> Result<T, String> {
        match result {
            Ok(value) => Ok(value),
            Err(error) => Err(self.failure_text(operation, label, &error)),
        }
    }


    /// Returns and clears the pending overwrite confirmation prompt, if any.
    pub fn take_overwrite_prompt(&mut self) -> Option<String> {
        self.overwrite_prompt.take()
    }

    /// Existing case folder of the open case, if the folder is already on disk.
    pub fn current_case_folder(&self) -> Option<String> {
        if !self.case_folder_path.is_empty() && Path::new(&self.case_folder_path).is_dir() {
            Some(self.case_folder_path.clone())
        } else {
            None
        }
    }

    pub fn clear_message(&mut self) {
        if !self.message.is_empty() {
            self.message.clear();
            self.message_revision = self.message_revision.wrapping_add(1);
        }
    }

    pub fn error(&self, field: &str) -> String {
        self.errors.get(field).cloned().unwrap_or_default()
    }

    fn reset_errors(&mut self) {
        self.errors.clear();
        self.first_invalid_field.clear();
        self.first_invalid_tab = None;
    }

    fn validate(&mut self, tab: usize, checks: &[(&str, Option<String>)]) -> bool {
        let mut invalid: Vec<(String, String)> = Vec::new();
        for (field, error) in checks {
            match error {
                Some(message) => {
                    self.errors.insert((*field).to_string(), message.clone());
                    invalid.push(((*field).to_string(), message.clone()));
                }
                None => {
                    self.errors.remove(*field);
                }
            }
        }
        if invalid.is_empty() {
            return true;
        }
        let (field, message) = invalid[0].clone();
        self.first_invalid_field = field;
        self.first_invalid_tab = Some(tab);
        let suffix = if invalid.len() > 1 {
            format!(" Düzeltilmesi gereken {} alan var; işaretli alanları kontrol edin.", invalid.len())
        } else {
            " İşaretli alanı kontrol edin.".to_string()
        };
        self.selected_tab = tab;
        let punctuation = if message.ends_with(['.', '?', '!']) { "" } else { "." };
        self.notify_kind(MessageKind::Warning, format!("{message}{punctuation}{suffix}"));
        false
    }

    // ------------------------------------------------------------------
    // Profile
    // ------------------------------------------------------------------

    /// Profil ekranında kaydedilmemiş değişiklik var mı?
    pub fn profile_form_dirty(&self) -> bool {
        let form = &self.profile_form;
        let typed = [&form.full_name, &form.tc_kimlik_no, &form.registry_no, &form.email, &form.bank_name, &form.address];
        let Some(saved) = &self.profile else {
            return typed.iter().any(|value| !value.trim().is_empty())
                || !form.phone.trim().is_empty() || !form.iban.trim().is_empty();
        };
        let recorded = [&saved.full_name, &saved.tc_kimlik_no, &saved.registry_no, &saved.email, &saved.bank_name, &saved.address];
        typed.iter().zip(recorded).any(|(typed, saved)| typed.trim() != saved.trim())
            || loaded_phone(&form.phone).trim() != loaded_phone(&saved.phone).trim()
            || format_iban_display(&form.iban) != format_iban_display(&saved.iban)
    }

    /// Ekrandaki formda kaydedilmemiş iş var mı? Program kapanırken sorulur.
    pub fn has_unsaved_work(&self) -> bool {
        (self.is_case_editor_visible && self.has_unsaved_changes())
            || (self.is_first_run && self.profile_form_dirty())
    }

    /// Ekrandaki kaydedilmemiş işin tamamını kaydeder. Eksik bilgi varsa `false` döner, ilgili
    /// bölümü açar ve ne eksik olduğunu bildirir; yazılanlar yerinde kalır.
    pub fn save_unsaved_work(&mut self) -> bool {
        if self.is_first_run {
            self.is_backup_visible = false;
            return !self.profile_form_dirty() || self.save_profile();
        }
        if !self.is_case_editor_visible {
            return true;
        }
        if self.party_form_dirty() && !self.add_party() {
            return false;
        }
        !self.has_unsaved_changes() || (self.save_case() && self.validate_extension_drafts())
    }

    pub fn save_profile(&mut self) -> bool {
        let mut checks: Vec<_> = self.required_profile_inputs().iter().map(|input| input.check()).collect();
        checks.extend([
            ("Phone", FormInputRules::phone_error(&self.profile_form.phone, false)),
            ("Iban", iban_error(&self.profile_form.iban, false)),
        ]);
        if !self.validate(0, &checks) {
            return false;
        }
        let now = Utc::now();
        let profile = MediatorProfile {
            id: self.profile.as_ref().map(|p| p.id).unwrap_or_else(Uuid::new_v4),
            created_at: self.profile.as_ref().map(|p| p.created_at).unwrap_or(now),
            updated_at: now,
            full_name: self.profile_form.full_name.trim().to_string(),
            tc_kimlik_no: self.profile_form.tc_kimlik_no.trim().to_string(),
            registry_no: self.profile_form.registry_no.trim().to_string(),
            phone: self.profile_form.phone.trim().to_string(),
            email: self.profile_form.email.trim().to_string(),
            bank_name: self.profile_form.bank_name.trim().to_string(),
            iban: self.profile_form.iban.trim().to_string(),
            address: self.profile_form.address.trim().to_string(),
        };
        if let Err(error) = self.store.save_profile(&profile) {
            self.fail("Profil kaydetme", "Uzlaştırmacı bilgileri kaydedilemedi", &error);
            return false;
        }
        self.profile = Some(profile);
        self.is_first_run = false;
        self.reset_errors();
        let checksum_warning = self.warning("TcKimlikNo").is_some() || self.warning("Iban").is_some();
        self.notify_saved("Uzlaştırmacı bilgileri kaydedildi.", checksum_warning);
        self.reload_cases();
        true
    }

    pub fn edit_profile(&mut self) {
        if self.data_error.is_some() {
            self.is_backup_visible = false;
            self.is_analytics_visible = false;
            return;
        }
        self.is_backup_visible = false;
        self.is_analytics_visible = false;
        self.is_case_editor_visible = false;
        if !self.is_first_run {
            // Ekran her açılışta kayıtlı bilgiyle başlar; vazgeçilmiş eski yazılanlar kalmaz.
            if let Some(profile) = self.profile.clone() {
                self.load_profile_form(&profile);
            }
            self.reset_errors();
        }
        self.is_first_run = true;
        self.clear_message();
    }

    pub fn profile_back(&mut self) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        self.load_profile_form(&profile);
        self.is_first_run = false;
    }

    /// True when `value` is a complete, valid phone number. An empty value is *not* usable as a
    /// transfer source (nothing sensible to copy).
    pub fn is_usable_phone(value: &str) -> bool {
        !value.trim().is_empty() && FormInputRules::phone_error(value, false).is_none()
    }

    fn current_party_form_is_child(&self) -> bool {
        self.party_form.role_index == PartyRoleCode::AdliSurectekiCocuk as usize
    }

    /// Inline child form (Adli Süreçteki Çocuk): may the child's phone be taken from the
    /// representative's phone (guardian field)?
    pub fn child_can_take_guardian_phone(&self) -> bool {
        self.current_party_form_is_child() && Self::is_usable_phone(&self.party_form.guardian_phone)
    }

    /// Inline child form: may the representative's phone be taken from the child's phone?
    pub fn guardian_can_take_child_phone(&self) -> bool {
        self.current_party_form_is_child() && Self::is_usable_phone(&self.party_form.phone)
    }

    /// Copies the legal representative's phone to the child's phone field (inline child form only).
    pub fn fill_child_phone_from_guardian(&mut self) -> Option<LiveEditOutcome> {
        if !self.child_can_take_guardian_phone() {
            return None;
        }
        let source = self.party_form.guardian_phone.trim().to_string();
        Some(self.live_edit(LiveField::PartyPhone, &source))
    }

    /// Copies the child's phone to the legal representative's phone field (inline child form only).
    pub fn fill_guardian_phone_from_child(&mut self) -> Option<LiveEditOutcome> {
        if !self.guardian_can_take_child_phone() {
            return None;
        }
        let source = self.party_form.phone.trim().to_string();
        Some(self.live_edit(LiveField::GuardianPhone, &source))
    }

    /// Resolves the only phone source allowed for the party being added/edited, besides the
    /// inline child <-> legal representative pair:
    /// - Vekil (attorney) <- the müvekkil selected as "Temsil ettiği taraf",
    /// - linked legal representative <-> represented party,
    /// - represented party <- its Vekil.
    /// A related party only; returns `None` for unrelated roles, for the child form, when no
    /// link exists or when the source phone is empty/invalid.
    pub fn linked_phone_transfer(&self) -> Option<LinkedPhoneTransfer> {
        if self.current_party_form_is_child() {
            return None;
        }
        let find = |id: Uuid| self.parties.iter().find(|p| p.id == id);
        let make = |prefix: &str, source: Option<&Party>| -> Option<LinkedPhoneTransfer> {
            let source = source?;
            if !Self::is_usable_phone(&source.phone) {
                return None;
            }
            let phone = format_phone_display(&source.phone);
            if phone.is_empty() {
                return None;
            }
            Some(LinkedPhoneTransfer {
                label: format!("{prefix} ({} {})", source.first_name, source.last_name),
                phone,
            })
        };
        if PartyRoleCode::from_i32(self.party_form.role_index as i32) == PartyRoleCode::Vekil {
            let client = self.party_form.attorney_client_id.and_then(find);
            return make("Telefonu müvekkilden al", client);
        }
        let current = self.editing_party.as_ref()?;
        if let Some(source) = current.represented_party_id.and_then(find) {
            if let Some(transfer) = make("Telefonu temsil edilen taraftan al", Some(source)) {
                return Some(transfer);
            }
        }
        if let Some(source) = current.legal_representative_id.and_then(find) {
            if let Some(transfer) = make("Telefonu kanuni temsilciden al", Some(source)) {
                return Some(transfer);
            }
        }
        let attorney = self.parties.iter().rev().find(|p| {
            p.role_code == PartyRoleCode::Vekil && p.attorney_client_id == Some(current.id)
        });
        make("Telefonu vekilden al", attorney)
    }

    /// Copies the linked party's phone into the edited party's phone field through the same
    /// live mask/validation path as typing.
    pub fn fill_linked_phone(&mut self) -> Option<LiveEditOutcome> {
        let transfer = self.linked_phone_transfer()?;
        Some(self.live_edit(LiveField::PartyPhone, &transfer.phone))
    }

    // ------------------------------------------------------------------
    // Dashboard
    // ------------------------------------------------------------------

    pub fn is_dashboard_visible(&self) -> bool {
        self.data_error.is_none()
            && !self.is_first_run
            && !self.is_case_editor_visible
            && !self.is_backup_visible
            && !self.is_analytics_visible
    }

    pub fn is_profile_visible(&self) -> bool {
        self.is_first_run
            && !self.is_backup_visible
            && !self.is_analytics_visible
            && self.data_error.is_none()
    }

    pub fn is_analytics_visible(&self) -> bool {
        self.is_analytics_visible && self.data_error.is_none()
    }

    /// Kayıtlar okunamadığında gösterilen kurtarma ekranı.
    pub fn is_data_error_visible(&self) -> bool {
        self.data_error.is_some() && !self.is_backup_visible
    }

    pub fn open_analytics(&mut self) {
        if self.data_error.is_some() {
            return;
        }
        self.is_case_editor_visible = false;
        self.is_backup_visible = false;
        if self.profile.is_some() {
            self.is_first_run = false;
        }
        self.is_analytics_visible = true;
        self.reload_disbursements();
        self.clear_message();
    }

    pub fn reload_disbursements(&mut self) {
        if let Ok(rows) = self.store.list_disbursements() {
            self.disbursements = rows;
        }
    }

    pub fn analytics_report(&self) -> uzlastirma_uyap::AnalyticsReport {
        uzlastirma_uyap::build_analytics_report(&self.cases, &self.disbursements, &self.analytics_filter)
    }

    pub fn export_analytics_csv(&self, path: &Path) -> Result<usize, String> {
        let report = self.analytics_report();
        let csv = uzlastirma_uyap::export_disbursements_csv(&report.rows);
        fs::write(path, csv.as_bytes()).map_err(|e| e.to_string())?;
        Ok(report.rows.len())
    }

    pub fn current_location(&self) -> String {
        if self.is_data_error_visible() {
            "Kayıtlar okunamadı".to_string()
        } else if self.is_first_run && !self.is_analytics_visible {
            "Uzlaştırmacı profili".to_string()
        } else if self.is_backup_visible {
            "Yedekleme".to_string()
        } else if self.is_analytics_visible {
            "Analiz ve Reddiyatlar".to_string()
        } else if !self.is_case_editor_visible {
            "Anasayfa".to_string()
        } else {
            let case_name = if self.case_form.conciliation_no.trim().is_empty() {
                "Yeni dosya".to_string()
            } else {
                format!("Uzl. No. {}", self.case_form.conciliation_no.trim())
            };
            let tab_names = ["Dosya bilgileri", "Taraflar", "Teklif formu", "Ek belgeler", "Uzlaştırma Raporu"];
            let closed = if self
                .current_case
                .as_ref()
                .map(|c| c.status != CaseStatus::Open)
                .unwrap_or(false)
            {
                " · Kapalı"
            } else {
                ""
            };
            format!("Anasayfa  /  {case_name}  /  {}{closed}", tab_names[self.selected_tab.min(4)])
        }
    }

    // ------------------------------------------------------------------
    // Case editor
    // ------------------------------------------------------------------

    /// Kullanıcının mevcut dosyalarında geçen adliyeleri (en güncel dosyalar üstte, mükerrersiz) döndürür.
    pub fn recent_agencies(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut push_one = |raw: &str| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return;
            }
            let key = canonical_agency_key(trimmed);
            if seen.insert(key) {
                out.push(trimmed.to_string());
            }
        };
        push_one(&self.case_form.agency_name);
        let mut ordered: Vec<&CaseFile> = self.cases.iter().filter(|c| !c.status.is_trashed()).collect();
        ordered.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        for case in ordered {
            push_one(&case.agency_name);
        }
        out
    }

    /// Adli kurum aranabilir seçicisi için HSK kataloğu + son kullanılanlar üzerinden öneri listesi üretir.
    pub fn agency_suggestions(&self, query: &str) -> (Vec<AgencySuggestion>, usize) {
        search_agencies(query, &self.recent_agencies(), 40)
    }

    pub fn new_case(&mut self) {
        if self.data_error.is_some() {
            self.is_backup_visible = false;
            return;
        }
        if self.profile.is_none() {
            self.is_backup_visible = false;
            self.is_first_run = true;
            self.notify_kind(MessageKind::Warning, "Önce uzlaştırmacı profilini kaydedin.");
            return;
        }
        self.is_backup_visible = false;
        self.is_analytics_visible = false;
        self.selected_tab = 0;
        self.current_case = None;
        self.report = None;
        self.report_items.clear();
        self.case_folder_path.clear();
        // Sürecin başlangıcı boş gelir: yasal süre bu tarihten sayılır, kullanıcı bilerek girmelidir.
        self.case_form = CaseForm::default();
        self.report_form = ReportForm::default();
        self.parties.clear();
        self.reset_party_form();
        self.offers.clear();
        self.documents.clear();
        self.refresh_outputs();
        self.reset_additional_forms();
        self.reset_errors();
        self.mark_case_saved();
        self.mark_report_saved();
        self.is_case_editor_visible = true;
        self.clear_message();
    }

    pub fn open_case(&mut self, id: Uuid) -> bool {
        let Some(file) = self.cases.iter().find(|c| c.id == id).cloned() else {
            self.message_error("Dosya bulunamadı.");
            return false;
        };
        if file.status.is_trashed() {
            self.notify_kind(MessageKind::Warning, "Dosyayı açmak için önce Silinenler'den geri yükleyin.");
            return false;
        }
        // Load the report draft before building the case form so its result,
        // date and place act as fallbacks and a previous case's report never
        // leaks into the freshly opened form.
        // Bir parçası okunamayan dosya açılmaz: eksik gösterilip kaydedilirse kayıtlar silinmiş gibi olur.
        let (draft, parties, offers, documents) = match self.store.load_case_details(file.id) {
            Ok(loaded) => loaded,
            Err(error) => {
                self.fail("Dosya açma", "Dosya açılamadı. Kayıtlarınız korundu", &error);
                return false;
            }
        };
        self.is_backup_visible = false;
        self.is_analytics_visible = false;
        self.selected_tab = 0;
        self.reset_errors();
        self.report = draft.as_ref().map(|d| d.report.clone());
        self.report_items = draft.map(|d| d.items).unwrap_or_default();
        self.current_case = Some(file.clone());
        self.case_form = self.case_form_from_file(&file);
        let loaded_report_type = self
            .report
            .as_ref()
            .map(|r| {
                ReportType::resolve(
                    &r.result,
                    r.report_type,
                    has_performance_items(&self.report_items),
                )
            })
            .unwrap_or(ReportType::WithoutPerformance);
        self.report_form = ReportForm {
            type_index: loaded_report_type as usize,
            narrative: self
                .report
                .as_ref()
                .map(|r| r.narrative.clone())
                .unwrap_or_else(|| report_narrative_preset(loaded_report_type as usize).to_string()),
        };
        self.parties = parties;
        self.offers = offers;
        self.documents = documents;
        self.refresh_outputs();
        self.reset_party_form();
        self.reset_additional_forms();
        self.case_folder_path = match self.store.case_folder(file.id, Some(&file.conciliation_no)) {
            Ok(folder) => folder.to_string_lossy().to_string(),
            Err(error) => {
                self.log_failure("Dosya klasörü", &error);
                String::new()
            }
        };
        self.is_case_editor_visible = true;
        self.mark_case_saved();
        self.mark_report_saved();
        self.clear_message();
        true
    }

    fn case_form_from_file(&self, file: &CaseFile) -> CaseForm {
        let report = self.report.as_ref();
        CaseForm {
            agency_name: file.agency_name.clone(),
            conciliation_no: file.conciliation_no.clone(),
            process_type_index: file.process_type as usize,
            investigation_no: file.investigation_no.clone(),
            prosecution_no: file.prosecution_no.clone(),
            offense_summary: file.offense_summary.clone(),
            assignment_date_text: format_date(file.assignment_date),
            documents_received_date_text: format_date(file.documents_received_date),
            process_start_date_text: format_date(file.process_start_date),
            extension1_enabled: file.extension1_enabled,
            extension1_date_text: format_date(file.extension1_date),
            extension1_days_text: if file.extension1_days > 0 {
                file.extension1_days.to_string()
            } else {
                ExtensionPetition::DEFAULT_DAYS.to_string()
            },
            extension1_reason: file.extension1_reason.clone(),
            extension2_enabled: file.extension2_enabled,
            extension2_date_text: format_date(file.extension2_date),
            extension2_days_text: if file.extension2_days > 0 {
                file.extension2_days.to_string()
            } else {
                ExtensionPetition::DEFAULT_DAYS.to_string()
            },
            extension2_reason: file.extension2_reason.clone(),
            report_result: if !file.result.is_empty() {
                file.result.clone()
            } else {
                report.map(|r| r.result.clone()).unwrap_or_default()
            },
            report_date_text: format_date(report.and_then(|r| r.report_date).or(file.report_date)),
            report_place: report
                .map(|r| r.report_place.clone())
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| file.report_place.clone()),
        }
    }

    pub fn cancel_case(&mut self) {
        if self.is_first_run && self.profile.is_some() {
            let profile = self.profile.clone().unwrap();
            self.load_profile_form(&profile);
            self.is_first_run = false;
        }
        self.is_case_editor_visible = false;
        self.is_backup_visible = false;
        self.is_analytics_visible = false;
        self.clear_message();
    }

    pub fn is_case_closed(&self) -> bool {
        self.current_case
            .as_ref()
            .map(|c| c.status != CaseStatus::Open)
            .unwrap_or(false)
    }

    /// Kapalı dosya ekranında düzenleme yapılamadığının tek satırlık nedeni.
    pub fn closed_case_reason(&self) -> Option<&'static str> {
        (self.is_case_editor_visible && self.is_case_closed()).then_some(CASE_CLOSED_REASON)
    }

    /// Kapalı dosyada veri değiştiren işlemi reddeder ve nedenini bildirir.
    fn reject_closed_case(&mut self) -> bool {
        if let Some(reason) = self.closed_case_reason() {
            self.notify_kind(MessageKind::Warning, reason);
            true
        } else {
            false
        }
    }

    pub fn can_delete_current_case(&self) -> bool {
        self.current_case
            .as_ref()
            .map(|c| !c.status.is_trashed())
            .unwrap_or(false)
    }

    fn parse_optional_date(&self, text: &str) -> Result<Option<NaiveDate>, String> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        FormInputRules::try_date(text)
            .map(Some)
            .ok_or_else(|| "Geçerli bir tarih girin (GG.AA.YYYY).".to_string())
    }

    fn effective_petition_date_text(&self, second: bool) -> String {
        let entered = if second {
            &self.case_form.extension2_date_text
        } else {
            &self.case_form.extension1_date_text
        };
        if !entered.trim().is_empty() {
            return entered.clone();
        }
        let Some(start) = FormInputRules::try_date(&self.case_form.process_start_date_text) else {
            return String::new();
        };
        let first_days = if second {
            FormInputRules::parse_extension_days(&self.case_form.extension1_days_text)
                .unwrap_or(ExtensionPetition::DEFAULT_DAYS)
        } else {
            ExtensionPetition::DEFAULT_DAYS
        };
        ExtensionPetition::reference_date(start, second, first_days)
            .map(|d| format_date(Some(d)))
            .unwrap_or_default()
    }

    pub fn petition_date_text(&self) -> String {
        self.effective_petition_date_text(self.petition_type_index == 1)
    }

    fn validate_extension_fields(&mut self) -> bool {
        let first = self.case_form.extension1_enabled || self.pending_record_extension == 1;
        let second = self.case_form.extension2_enabled || self.pending_record_extension == 2;
        let checks = [
            ("Extension1DateText", first.then(|| FormInputRules::date_error(&self.effective_petition_date_text(false), true, false)).flatten()),
            ("Extension1DaysText", first.then(|| FormInputRules::extension_days_error(&self.case_form.extension1_days_text)).flatten()),
            ("Extension2DateText", second.then(|| FormInputRules::date_error(&self.effective_petition_date_text(true), true, false)).flatten()),
            ("Extension2DaysText", second.then(|| FormInputRules::extension_days_error(&self.case_form.extension2_days_text)).flatten()),
        ];
        if !self.validate(3, &checks) {
            self.additional_type_index = 0;
            self.petition_type_index = usize::from(self.first_invalid_field.starts_with("Extension2"));
            // Ekrandaki form seçili ek süre türünün alanlarını gösterir; işaretleri ona taşı.
            let (date_key, days_key) = if self.petition_type_index == 1 {
                ("Extension2DateText", "Extension2DaysText")
            } else {
                ("Extension1DateText", "Extension1DaysText")
            };
            let date_error = self.errors.get(date_key).cloned();
            let days_error = self.errors.get(days_key).cloned();
            match date_error {
                Some(message) => {
                    self.errors.insert("PetitionDateText".into(), message);
                }
                None => {
                    self.errors.remove("PetitionDateText");
                }
            }
            match days_error {
                Some(message) => {
                    self.errors.insert("PetitionDaysText".into(), message);
                }
                None => {
                    self.errors.remove("PetitionDaysText");
                }
            }
            return false;
        }
        self.errors.remove("PetitionDateText");
        self.errors.remove("PetitionDaysText");
        true
    }

    /// Verilmemiş ek sürenin kayda geçemeyen yazısı: seçim sırası, alan ve hata.
    fn invalid_extension_draft(&self) -> Option<(usize, &'static str, String)> {
        let form = &self.case_form;
        [
            (0, form.extension1_enabled, &form.extension1_days_text, &form.extension1_date_text),
            (1, form.extension2_enabled, &form.extension2_days_text, &form.extension2_date_text),
        ]
        .into_iter()
        .filter(|(_, enabled, ..)| !enabled)
        .find_map(|(index, _, days, date)| {
            FormInputRules::extension_days_error(days.trim())
                .map(|error| (index, "PetitionDaysText", error))
                .or_else(|| FormInputRules::date_error(date, false, false).map(|error| (index, "PetitionDateText", error)))
        })
    }

    /// Yazı bırakılıp gidilecekse kullanıcıyı kaydedilemeyen ek süre alanına götürür.
    fn validate_extension_drafts(&mut self) -> bool {
        let Some((index, field, error)) = self.invalid_extension_draft() else { return true };
        self.additional_type_index = 0;
        self.petition_type_index = index;
        self.validate(3, &[(field, Some(error))])
    }

    fn notify_with_extension_draft(&mut self, mut message: String) {
        let left = self.invalid_extension_draft().is_some();
        if left {
            message.push_str(" Ek belgeler bölümündeki ek süre bilgisi geçersiz olduğu için kaydedilmedi.");
        }
        let kind = if left || self.party_form_dirty() { MessageKind::Warning } else { MessageKind::Success };
        self.notify_kind(kind, message);
    }

    fn validate_case_fields(&mut self) -> bool {
        let mut checks: Vec<_> = self.required_case_inputs().iter().map(|input| input.check()).collect();
        checks.extend([
            ("AssignmentDateText", FormInputRules::date_error(&self.case_form.assignment_date_text, false, false)),
            ("DocumentsReceivedDateText", FormInputRules::date_error(&self.case_form.documents_received_date_text, false, false)),
        ]);
        self.validate(0, &checks)
            && self.validate(4, &[("ReportDateText", FormInputRules::date_error(&self.case_form.report_date_text, false, false))])
            && self.validate_extension_fields()
    }

    fn build_case(&mut self, record_extension: u8) -> Option<CaseFile> {
        if !self.validate_case_fields() {
            return None;
        }
        let process_type = if self.case_form.process_type_index == 1 {
            ProcessType::Prosecution
        } else {
            ProcessType::Investigation
        };
        let assignment = match self.parse_optional_date(&self.case_form.assignment_date_text) {
            Ok(v) => v,
            Err(m) => {
                self.notify_kind(MessageKind::Warning, m);
                self.selected_tab = 0;
                return None;
            }
        };
        let received = match self.parse_optional_date(&self.case_form.documents_received_date_text) {
            Ok(v) => v,
            Err(m) => {
                self.notify_kind(MessageKind::Warning, m);
                self.selected_tab = 0;
                return None;
            }
        };
        let Some(start) = FormInputRules::try_date(&self.case_form.process_start_date_text) else {
            self.notify_kind(MessageKind::Warning, "Tarih girin (GG.AA.YYYY).");
            self.selected_tab = 0;
            return None;
        };
        let first_enabled = self.case_form.extension1_enabled || record_extension == 1;
        let second_enabled = self.case_form.extension2_enabled || record_extension == 2;
        if second_enabled && !first_enabled {
            self.selected_tab = 3;
            self.additional_type_index = 0;
            self.petition_type_index = 0;
            let message = "İkinci ek süre için önce verilmiş birinci ek süreyi kaydedin.";
            self.errors.insert("Extension2DateText".into(), message.into());
            self.first_invalid_field = "Extension2DateText".into();
            self.first_invalid_tab = Some(3);
            self.notify_kind(MessageKind::Warning, message);
            return None;
        }
        let parse_days = |text: &str| FormInputRules::parse_extension_days(text).unwrap_or(0);
        let first_days = parse_days(&self.case_form.extension1_days_text);
        let second_days = parse_days(&self.case_form.extension2_days_text);
        let mut extension1_date: Option<NaiveDate> = None;
        let mut extension2_date: Option<NaiveDate> = None;
        if first_enabled {
            match FormInputRules::try_date(&self.effective_petition_date_text(false)) {
                Some(date) => extension1_date = Some(date),
                None => {
                    self.errors.insert("Extension1DateText".into(), "Tarih girin (GG.AA.YYYY).".into());
                    self.first_invalid_field = "Extension1DateText".into();
                    self.first_invalid_tab = Some(3);
                    self.selected_tab = 3;
                    self.notify_kind(MessageKind::Warning, "Tarih girin (GG.AA.YYYY). İşaretli alanı kontrol edin.");
                    return None;
                }
            }
            if !(1..=20).contains(&first_days) {
                self.errors.insert("Extension1DaysText".into(), "Ek süre 1-20 gün arasında olmalıdır.".into());
                self.first_invalid_field = "Extension1DaysText".into();
                self.first_invalid_tab = Some(3);
                self.selected_tab = 3;
                self.notify_kind(MessageKind::Warning, "Ek süre 1-20 gün arasında olmalıdır. İşaretli alanı kontrol edin.");
                return None;
            }
        }
        if second_enabled {
            match FormInputRules::try_date(&self.effective_petition_date_text(true)) {
                Some(date) => extension2_date = Some(date),
                None => {
                    self.errors.insert("Extension2DateText".into(), "Tarih girin (GG.AA.YYYY).".into());
                    self.first_invalid_field = "Extension2DateText".into();
                    self.first_invalid_tab = Some(3);
                    self.selected_tab = 3;
                    self.notify_kind(MessageKind::Warning, "Tarih girin (GG.AA.YYYY). İşaretli alanı kontrol edin.");
                    return None;
                }
            }
            if !(1..=20).contains(&second_days) {
                self.errors.insert("Extension2DaysText".into(), "Ek süre 1-20 gün arasında olmalıdır.".into());
                self.first_invalid_field = "Extension2DaysText".into();
                self.first_invalid_tab = Some(3);
                self.selected_tab = 3;
                self.notify_kind(MessageKind::Warning, "Ek süre 1-20 gün arasında olmalıdır. İşaretli alanı kontrol edin.");
                return None;
            }
        }
        if extension1_date.is_some_and(|ext1| ext1 < start)
            || extension2_date.is_some_and(|ext2| ext2 < extension1_date.unwrap_or(start))
        {
            self.selected_tab = 3;
            self.additional_type_index = 0;
            let first_invalid = extension1_date.is_some_and(|ext1| ext1 < start);
            self.petition_type_index = usize::from(!first_invalid);
            let field = if first_invalid { "Extension1DateText" } else { "Extension2DateText" };
            let message = "Ek süre tarihleri başlangıçtan ve önceki ek süreden önce olamaz.";
            self.errors.insert(field.into(), message.into());
            self.first_invalid_field = field.into();
            self.first_invalid_tab = Some(3);
            self.notify_kind(MessageKind::Warning, message);
            return None;
        }
        let report_date = match self.parse_optional_date(&self.case_form.report_date_text) {
            Ok(v) => v,
            Err(m) => {
                self.errors.insert("ReportDateText".into(), m.clone());
                self.first_invalid_field = "ReportDateText".into();
                self.first_invalid_tab = Some(4);
                self.selected_tab = 4;
                self.notify_kind(MessageKind::Warning, format!("{m} İşaretli alanı kontrol edin."));
                return None;
            }
        };
        // Verilmemiş ek süre taslaktır: geçerli yazısı saklanır, süre hesabına girmez.
        // Geçersiz yazı kaydı engellemez; kayıttaki değer kalır.
        let prior = self.current_case.as_ref();
        let draft_date = |text: &str, stored: Option<NaiveDate>| {
            if text.trim().is_empty() { None } else { FormInputRules::try_date(text).or(stored) }
        };
        let draft_days = |text: &str, stored: Option<i32>| {
            FormInputRules::parse_extension_days(text).or(stored).unwrap_or(0)
        };
        let (first_days, second_days) = (
            if first_enabled { first_days } else { draft_days(&self.case_form.extension1_days_text, prior.map(|c| c.extension1_days)) },
            if second_enabled { second_days } else { draft_days(&self.case_form.extension2_days_text, prior.map(|c| c.extension2_days)) },
        );
        if !first_enabled {
            extension1_date = draft_date(&self.case_form.extension1_date_text, prior.and_then(|c| c.extension1_date));
        }
        if !second_enabled {
            extension2_date = draft_date(&self.case_form.extension2_date_text, prior.and_then(|c| c.extension2_date));
        }
        let now = Utc::now();
        let file = CaseFile {
            id: self.current_case.as_ref().map(|c| c.id).unwrap_or_else(Uuid::new_v4),
            created_at: self.current_case.as_ref().map(|c| c.created_at).unwrap_or(now),
            updated_at: now,
            agency_name: self.case_form.agency_name.trim().to_string(),
            conciliation_no: self.case_form.conciliation_no.trim().to_string(),
            process_type,
            investigation_no: self.case_form.investigation_no.trim().to_string(),
            prosecution_no: self.case_form.prosecution_no.trim().to_string(),
            offense_summary: self.case_form.offense_summary.trim().to_string(),
            assignment_date: assignment,
            documents_received_date: received,
            process_start_date: Some(start),
            extension1_enabled: first_enabled,
            extension1_date,
            extension1_days: first_days,
            extension1_reason: self.case_form.extension1_reason.trim().to_string(),
            extension2_enabled: second_enabled,
            extension2_date,
            extension2_days: second_days,
            extension2_reason: self.case_form.extension2_reason.trim().to_string(),
            expenses: self.current_case.as_ref().map(|c| c.expenses.clone()).unwrap_or_default(),
            turkey_service_address: self.current_case.as_ref().map(|c| c.turkey_service_address.clone()).unwrap_or_default(),
            result: self.case_form.report_result.trim().to_string(),
            report_date,
            report_place: self.case_form.report_place.trim().to_string(),
            status: self.current_case.as_ref().map(|c| c.status).unwrap_or(CaseStatus::Open),
            closed_at: self.current_case.as_ref().and_then(|c| c.closed_at),
        };
        let validation = CaseValidator::validate(&file);
        if !validation.is_valid() {
            let first = &validation.errors[0];
            self.errors.insert(first.field.clone(), first.message.clone());
            self.first_invalid_field = first.field.clone();
            self.first_invalid_tab = Some(0);
            self.selected_tab = 0;
            self.notify_kind(MessageKind::Warning, format!("{} İşaretli alanı kontrol edin.", first.message));
            return None;
        }
        Some(file)
    }

    fn resolved_report_type(&self) -> ReportType {
        let stored = ReportType::from_i32(self.report_form.type_index as i32);
        let result = self.case_form.report_result.trim();
        ReportType::resolve(result, stored, has_performance_items(&self.report_items))
    }

    fn should_persist_report(&self, force: bool) -> bool {
        let narrative = self.report_form.narrative.trim();
        let preset = report_narrative_preset(self.report_form.type_index);
        force
            || self.report.is_some()
            || !self.case_form.report_result.trim().is_empty()
            || !self.case_form.report_place.trim().is_empty()
            || !self.case_form.report_date_text.trim().is_empty()
            || (!narrative.is_empty() && narrative != preset)
    }

    /// Üretim planına eklenecek rapor taslağı gerekli mi? Formdaki rapor alanları
    /// veya anlatım gerçekten doluysa/özel rapor varsa ortak alanlarla birlikte
    /// aynı transaction'da kaydedilir.
    fn report_draft_should_persist(&self, report: &Report) -> bool {
        let narrative = self.report_form.narrative.trim();
        let preset = report_narrative_preset(self.report_form.type_index);
        self.report.is_some()
            || !report.result.is_empty()
            || report.report_date.is_some()
            || !report.report_place.is_empty()
            || (!narrative.is_empty() && narrative != preset)
    }

    fn build_report_draft(&mut self, case_id: Uuid, date_required: bool, force: bool) -> Result<Option<Report>, ()> {
        if !self.should_persist_report(force) {
            return Ok(None);
        }
        let report_date = match self.parse_optional_date(&self.case_form.report_date_text) {
            Ok(v) => v,
            Err(m) => {
                self.errors.insert("ReportDateText".into(), m.clone());
                self.first_invalid_field = "ReportDateText".into();
                self.first_invalid_tab = Some(4);
                self.selected_tab = 4;
                self.notify_kind(MessageKind::Warning, format!("{m} İşaretli alanı kontrol edin."));
                return Err(());
            }
        };
        if date_required && report_date.is_none() {
            self.errors.insert("ReportDateText".into(), "Tarih girin (GG.AA.YYYY).".into());
            self.first_invalid_field = "ReportDateText".into();
            self.first_invalid_tab = Some(4);
            self.selected_tab = 4;
            self.notify_kind(MessageKind::Warning, "Tarih girin (GG.AA.YYYY). İşaretli alanı kontrol edin.");
            return Err(());
        }
        let report = Report {
            id: self.report.as_ref().map(|r| r.id).unwrap_or_else(Uuid::new_v4),
            case_id,
            report_type: self.resolved_report_type(),
            narrative: self.report_form.narrative.trim().to_string(),
            result: self.case_form.report_result.trim().to_string(),
            report_date,
            report_place: self.case_form.report_place.trim().to_string(),
            docx_path: self.report.as_ref().and_then(|r| r.docx_path.clone()),
            pdf_path: self.report.as_ref().and_then(|r| r.pdf_path.clone()),
        };
        Ok(Some(report))
    }

    fn apply_saved_case(&mut self, file: &CaseFile, folder: &Path, report: Option<Report>) {
        self.current_case = Some(file.clone());
        self.case_folder_path = folder.to_string_lossy().to_string();
        self.case_form.extension1_enabled = file.extension1_enabled;
        self.case_form.extension2_enabled = file.extension2_enabled;
        if let Some(report) = report {
            self.report_form.type_index = report.report_type as usize;
            self.report = Some(report);
        }
        self.mark_case_saved();
        self.mark_report_saved();
        self.upsert_cached_case(file.clone());
    }

    pub fn save_case(&mut self) -> bool {
        if self.reject_closed_case() {
            return false;
        }
        let Some(file) = self.build_case(0) else {
            return false;
        };
        let Ok(report) = self.build_report_draft(file.id, false, false) else {
            return false;
        };
        let folder = match self.store.case_folder(file.id, Some(&file.conciliation_no)) {
            Ok(folder) => folder,
            Err(error) => {
                self.fail("Dosya klasörü", "Dosya klasörü hazırlanamadı", &error);
                return false;
            }
        };
        let report_ref = report.as_ref().map(|report| (report, self.report_items.as_slice()));
        if let Err(error) = self.store.save_case_with_report(&file, report_ref) {
            self.fail("Dosya kaydetme", "Dosya kaydedilemedi", &error);
            return false;
        }
        self.apply_saved_case(&file, &folder, report);
        self.reset_errors();
        let mut message = "Dosya kaydedildi.".to_string();
        if self.party_form_dirty() {
            message.push_str(" Taraflar bölümündeki form henüz eklenmedi.");
        }
        self.notify_with_extension_draft(message);
        true
    }

    pub fn save_report_draft(&mut self) -> bool {
        if self.reject_closed_case() {
            return false;
        }
        let Some(file) = self.build_case(0) else {
            return false;
        };
        let Ok(report) = self.build_report_draft(file.id, false, true) else {
            return false;
        };
        let folder = match self.store.case_folder(file.id, Some(&file.conciliation_no)) {
            Ok(folder) => folder,
            Err(error) => {
                self.fail("Dosya klasörü", "Dosya klasörü hazırlanamadı", &error);
                return false;
            }
        };
        let report_ref = report.as_ref().map(|report| (report, self.report_items.as_slice()));
        if let Err(error) = self.store.save_case_with_report(&file, report_ref) {
            self.fail("Rapor taslağı kaydetme", "Rapor taslağı kaydedilemedi", &error);
            return false;
        }
        self.apply_saved_case(&file, &folder, report);
        self.notify_with_extension_draft("Rapor taslağı kaydedildi.".to_string());
        true
    }

    pub fn close_case(&mut self) -> bool {
        if self.is_case_closed() {
            self.notify_kind(MessageKind::Warning, CASE_CLOSED_REASON);
            return false;
        }
        if self.party_form_dirty() {
            self.selected_tab = 1;
            self.notify_kind(MessageKind::Warning, "Önce taraf formunu kaydedin veya düzenlemeden vazgeçin.");
            return false;
        }
        let checks: Vec<_> = self.required_report_inputs().iter().map(|input| input.check()).collect();
        if !self.validate(4, &checks) {
            return false;
        }
        if !self.validate_case_fields() || !self.validate_extension_drafts() {
            return false;
        }
        let Some(mut closed) = self.build_case(0) else {
            return false;
        };
        let Ok(Some(report)) = self.build_report_draft(closed.id, true, true) else {
            return false;
        };
        closed.status = CaseStatus::Closed;
        closed.closed_at.get_or_insert_with(Utc::now);
        let folder = match self.store.case_folder(closed.id, Some(&closed.conciliation_no)) {
            Ok(folder) => folder,
            Err(error) => {
                self.fail("Dosya klasörü", "Dosya klasörü hazırlanamadı", &error);
                return false;
            }
        };
        if let Err(error) = self.store.save_case_with_report(
            &closed,
            Some((&report, self.report_items.as_slice())),
        ) {
            self.fail("Dosya kapatma", "Dosya kapatılamadı", &error);
            return false;
        }
        self.apply_saved_case(&closed, &folder, Some(report));
        self.reset_errors();
        self.notify_kind(MessageKind::Success, "Dosya kapatıldı. Düzenlemek için yeniden açın.");
        true
    }

    pub fn reopen_case(&mut self) -> bool {
        let Some(current) = self.current_case.clone() else {
            return false;
        };
        if current.status == CaseStatus::Open {
            return false;
        }
        let mut file = current;
        file.status = CaseStatus::Open;
        file.closed_at = None;
        file.updated_at = Utc::now();
        if let Err(error) = self.store.save_case(&file) {
            self.fail("Dosya açma", "Dosya yeniden açılamadı", &error);
            return false;
        }
        self.current_case = Some(file.clone());
        self.upsert_cached_case(file);
        self.notify_kind(MessageKind::Success, "Dosya yeniden açıldı.");
        true
    }

    pub fn delete_current_case(&mut self, mode: CaseDeletionMode) -> bool {
        let Some(target) = self.current_case.clone() else {
            return false;
        };
        if mode == CaseDeletionMode::Cancel {
            return false;
        }
        let output_folder = self.case_folder_path.clone();
        match self.store.delete_case(target.id, mode) {
            Ok(result) => {
                self.current_case = None;
                self.report = None;
                self.parties.clear();
                self.offers.clear();
                self.documents.clear();
                self.refresh_outputs();
                self.cancel_case();
                self.remove_cached_case(target.id);
                let (kind, message) = match result.unremoved_outputs {
                    Some(recovery) => (MessageKind::Error, format!("Kayıt silindi. Bazı belgeler silinemedi. Kalan klasör: {recovery}")),
                    None if mode == CaseDeletionMode::ApplicationOnly => {
                        (MessageKind::Success, format!("Kayıt uygulamadan silindi. Belge klasörü korundu: {output_folder}"))
                    }
                    None => (MessageKind::Success, "Kayıt ve belge klasörü silindi.".to_string()),
                };
                self.notify_kind(kind, message);
                true
            }
            Err(error) => {
                self.fail("Dosya silme", "Dosya silinemedi", &error);
                false
            }
        }
    }

    pub fn restore_deleted_case(&mut self, id: Uuid) -> bool {
        let Some(mut file) = self.cases.iter().find(|c| c.id == id).cloned() else {
            return false;
        };
        if !file.status.is_trashed() {
            return false;
        }
        file.status = file.status.from_trash();
        file.updated_at = Utc::now();
        if let Err(error) = self.store.save_case(&file) {
            self.fail("Dosya geri yükleme", "Dosya geri yüklenemedi", &error);
            return false;
        }
        let conciliation_no = file.conciliation_no.clone();
        self.upsert_cached_case(file);
        self.notify_kind(MessageKind::Success, format!("{conciliation_no} numaralı dosya geri yüklendi."));
        true
    }

    // ------------------------------------------------------------------
    // Parties
    // ------------------------------------------------------------------

    pub fn reset_party_form(&mut self) {
        self.party_form = PartyForm::new_default();
        self.editing_party = None;
        self.party_baseline = None;
        self.pending_delete_party = None;
    }

    pub fn party_form_dirty(&self) -> bool {
        match &self.party_baseline {
            Some(baseline) => *baseline != self.party_form.capture(),
            // Yeni taraf: yalnız rol seçmek kayıp sayılmaz, yazılmış her bilgi sayılır.
            None => self.party_form.has_typed_text(),
        }
    }

    pub fn can_work_with_petition(&self) -> bool {
        if self.petition_type_index != 1 {
            return true;
        }
        ExtensionPetition::has_recorded_first(self.current_case.as_ref())
    }

    pub fn is_petition_recorded(&self, second: bool) -> bool {
        self.current_case
            .as_ref()
            .map(|c| if second { c.extension2_enabled } else { c.extension1_enabled })
            .unwrap_or(false)
    }

    pub fn petition_days_text(&self) -> String {
        if self.petition_type_index == 1 {
            self.case_form.extension2_days_text.clone()
        } else {
            self.case_form.extension1_days_text.clone()
        }
    }

    pub fn set_petition_days_text(&mut self, value: &str) {
        if self.petition_type_index == 1 {
            self.case_form.extension2_days_text = value.to_string();
        } else {
            self.case_form.extension1_days_text = value.to_string();
        }
    }

    pub fn set_petition_date_text(&mut self, value: &str) {
        if self.petition_type_index == 1 {
            self.case_form.extension2_date_text = value.to_string();
        } else {
            self.case_form.extension1_date_text = value.to_string();
        }
    }

    pub fn petition_reason(&self) -> String {
        if self.petition_type_index == 1 {
            self.case_form.extension2_reason.clone()
        } else {
            self.case_form.extension1_reason.clone()
        }
    }

    pub fn set_petition_reason(&mut self, value: &str) {
        if self.petition_type_index == 1 {
            self.case_form.extension2_reason = value.to_string();
        } else {
            self.case_form.extension1_reason = value.to_string();
        }
    }

    pub fn petition_context_notice(&self) -> String {
        let Some(case) = self.current_case.as_ref() else {
            return String::new();
        };
        if ExtensionPetition::has_recorded_first(Some(case)) && !case.extension2_enabled {
            let days = case.extension1_days;
            if let Some(date) = case.extension1_date {
                return format!(
                    "1. ek süre ({days} gün, {}) kayıtlı — 2. ek süre dilekçesi hazırlandı.",
                    format_date(Some(date))
                );
            }
            return format!(
                "1. ek süre ({days} gün) kayıtlı — 2. ek süre dilekçesi hazırlandı. Onay tarihi biliniyorsa Birinci ek süre seçeneğinden girebilirsiniz."
            );
        }
        if case.extension1_enabled && case.extension2_enabled {
            return format!(
                "1. ek süre ({} gün) ve 2. ek süre ({} gün) bu dosyada kayıtlı.",
                case.extension1_days, case.extension2_days
            );
        }
        String::new()
    }

    fn default_petition_type_index(&self) -> usize {
        let first_recorded = ExtensionPetition::has_recorded_first(self.current_case.as_ref());
        let second_recorded = self
            .current_case
            .as_ref()
            .is_some_and(|c| c.extension2_enabled);
        usize::from(first_recorded && !second_recorded)
    }

    pub fn petition_deadline_label(&self) -> String {
        let text = self.effective_petition_date_text(self.petition_type_index == 1);
        if text.is_empty() {
            "Esas alınan son gün: -".to_string()
        } else {
            format!("Esas alınan son gün: {text}")
        }
    }

    /// Ekrandaki sonuç seçimiyle tür ve hazır anlatımı tek yerden eşler. Kullanıcının
    /// özel anlatımı asla ezilmez; yalnız boş veya bilinen hazır anlatım değişir.
    pub fn set_report_result_from_form(&mut self, result: String) {
        if self.case_form.report_result == result {
            return;
        }
        let narrative_is_preset = self.report_form.narrative.trim().is_empty()
            || is_report_narrative_preset(&self.report_form.narrative);
        self.case_form.report_result = result;
        if let Some(report_type) = ReportType::from_result_text(
            &self.case_form.report_result,
            has_performance_items(&self.report_items),
        ) {
            self.report_form.type_index = report_type as usize;
            if narrative_is_preset {
                self.report_form.narrative =
                    report_narrative_preset(report_type as usize).to_string();
            }
        }
    }

    pub fn report_item_lines(&self) -> Vec<String> {
        performance_item_lines(&self.report_items)
    }

    /// Seçilen sonuç edim dışlıyorsa kayıtlı edimlerin silinmediğini, yalnız bu
    /// çıktıya eklenmediğini bildirir.
    pub fn report_items_notice(&self) -> String {
        if self.resolved_report_type().includes_performance() {
            return String::new();
        }
        let count = performance_item_lines(&self.report_items).len();
        if count == 0 {
            String::new()
        } else {
            format!(
                "Seçilen sonuç edim içermediği için kayıtlı {count} edim rapora eklenmez; kayıtlar silinmez."
            )
        }
    }

    pub fn set_party_role_index(&mut self, index: usize) {
        let index = index.min(PartyRoles::LABELS.len() - 1);
        self.party_form.role_index = index;
        // Original: role setter resets the offer checkbox for non-Müdafi roles.
        self.party_form.offer_required = index != PartyRoleCode::Mudafi as usize;
    }

    pub fn attorney_clients(&self, editing_id: Option<Uuid>) -> Vec<(Uuid, String)> {
        self.parties
            .iter()
            .filter(|p| Some(p.id) != editing_id && p.role_code != PartyRoleCode::Vekil)
            .map(|p| {
                let label = format!("{} {} · {}", p.first_name, p.last_name, p.role_display_name)
                    .trim_end_matches([' ', '·'])
                    .to_string();
                (p.id, label)
            })
            .collect()
    }

    pub fn edit_party(&mut self, party_id: Uuid) {
        let Some(party) = self.parties.iter().find(|p| p.id == party_id).cloned() else {
            return;
        };
        let person = match party.represented_party_id {
            Some(child_id) => self
                .parties
                .iter()
                .find(|p| p.id == child_id && p.role_code == PartyRoleCode::AdliSurectekiCocuk)
                .cloned()
                .unwrap_or(party.clone()),
            None => party.clone(),
        };
        let guardian = person
            .legal_representative_id
            .and_then(|id| self.parties.iter().find(|p| p.id == id).cloned());
        self.pending_delete_party = None;
        self.party_form = PartyForm {
            role_index: person.role_code as usize,
            first_name: person.first_name.clone(),
            last_name: person.last_name.clone(),
            tc_kimlik_no: person.tc_kimlik_no.clone(),
            address: person.turkey_address.clone(),
            phone: loaded_phone(&person.phone),
            father_name: person.father_name.clone(),
            mother_name: person.mother_name.clone(),
            birth_place: person.birth_place.clone(),
            birth_date_text: format_date(person.birth_date),
            offer_required: person.offer_required,
            guardian_first_name: guardian.as_ref().map(|g| g.first_name.clone()).unwrap_or_default(),
            guardian_last_name: guardian.as_ref().map(|g| g.last_name.clone()).unwrap_or_default(),
            guardian_tc_kimlik_no: guardian.as_ref().map(|g| g.tc_kimlik_no.clone()).unwrap_or_default(),
            guardian_address: guardian.as_ref().map(|g| g.turkey_address.clone()).unwrap_or_default(),
            guardian_phone: guardian.as_ref().map(|g| loaded_phone(&g.phone)).unwrap_or_default(),
            guardian_father_name: guardian.as_ref().map(|g| g.father_name.clone()).unwrap_or_default(),
            guardian_mother_name: guardian.as_ref().map(|g| g.mother_name.clone()).unwrap_or_default(),
            guardian_birth_place: guardian.as_ref().map(|g| g.birth_place.clone()).unwrap_or_default(),
            guardian_birth_date_text: guardian
                .as_ref()
                .map(|g| format_date(g.birth_date))
                .unwrap_or_default(),
            attorney_bar_association: person.bar_association.clone(),
            attorney_bar_registration_no: person.bar_registration_no.clone(),
            attorney_client_id: person.attorney_client_id,
        };
        self.party_baseline = Some(self.party_form.capture());
        self.editing_party = Some(person);
        self.reset_errors();
        self.clear_message();
    }

    pub fn add_party(&mut self) -> bool {
        if self.reject_closed_case() {
            return false;
        }
        // Ensure case saved first (same as EnsureCaseSavedAsync).
        if self.current_case.is_none() || self.case_form_dirty_hint() {
            if !self.save_case() {
                return false;
            }
        }
        let form = self.party_form.clone();
        let guardian_visible = form.is_guardian_visible();
        let personal_visible = form.is_personal_identity_visible();
        let attorney_visible = form.is_attorney_visible();
        let mut checks: Vec<_> = self.required_party_inputs().iter().map(|input| input.check()).collect();
        checks.extend([
            ("PartyPhone", FormInputRules::phone_error(&form.phone, false)),
            ("PartyBirthDateText", if personal_visible { FormInputRules::date_error(&form.birth_date_text, false, true) } else { None }),
            ("GuardianPhone", if guardian_visible { FormInputRules::phone_error(&form.guardian_phone, false) } else { None }),
            ("GuardianBirthDateText", if guardian_visible { FormInputRules::date_error(&form.guardian_birth_date_text, false, true) } else { None }),
        ]);
        if !self.validate(1, &checks) {
            return false;
        }
        let Some(case) = self.current_case.clone() else {
            return false;
        };
        if form.role_index >= PartyRoleCode::ALL.len() {
            self.validation_failure(1, "PartyRole", "Dosyadaki rolü seçin.".into());
            return false;
        }
        let birth = if personal_visible {
            FormInputRules::try_date(&form.birth_date_text)
        } else {
            self.editing_party.as_ref().and_then(|party| party.birth_date)
        };
        let role = PartyRoleCode::from_i32(form.role_index as i32);
        if let Some(existing) = &self.editing_party {
            if existing.role_code != role
                && (existing.legal_representative_id.is_some()
                    || existing.represented_party_id.is_some()
                    || self.parties.iter().any(|p| {
                        p.legal_representative_id == Some(existing.id)
                            || p.represented_party_id == Some(existing.id)
                    }))
            {
                self.notify_kind(MessageKind::Warning, "Kanuni temsilci bağlantısı varken rol değiştirilemez.");
                return false;
            }
            if attorney_visible
                && existing.role_code != PartyRoleCode::Vekil
                && self.parties.iter().any(|p| p.attorney_client_id == Some(existing.id))
            {
                self.notify_kind(MessageKind::Warning, "Rolü değiştirmek için önce vekil bağlantısını düzenleyin.");
                return false;
            }
        }
        let now = Utc::now();
        let mut party = Party {
            id: self.editing_party.as_ref().map(|p| p.id).unwrap_or_else(Uuid::new_v4),
            created_at: self.editing_party.as_ref().map(|p| p.created_at).unwrap_or(now),
            updated_at: now,
            case_id: case.id,
            first_name: form.first_name.trim().to_string(),
            last_name: form.last_name.trim().to_string(),
            tc_kimlik_no: form.tc_kimlik_no.trim().to_string(),
            turkey_address: form.address.trim().to_string(),
            phone: form.phone.trim().to_string(),
            father_name: if personal_visible { form.father_name.trim().to_string() } else { self.editing_party.as_ref().map(|p| p.father_name.clone()).unwrap_or_default() },
            mother_name: if personal_visible { form.mother_name.trim().to_string() } else { self.editing_party.as_ref().map(|p| p.mother_name.clone()).unwrap_or_default() },
            birth_place: if personal_visible { form.birth_place.trim().to_string() } else { self.editing_party.as_ref().map(|p| p.birth_place.clone()).unwrap_or_default() },
            birth_date: birth,
            role_code: role,
            role_display_name: PartyRoles::LABELS[form.role_index].to_string(),
            offer_required: form.offer_required,
            is_legal_representative: PartyRoles::is_legal_representative(role)
                || self
                    .editing_party
                    .as_ref()
                    .map(|p| p.role_code == role && p.is_legal_representative)
                    .unwrap_or(false),
            legal_representative_id: self.editing_party.as_ref().and_then(|p| p.legal_representative_id),
            represented_party_id: self.editing_party.as_ref().and_then(|p| p.represented_party_id),
            attorney_client_id: if attorney_visible { form.attorney_client_id } else { None },
            bar_association: if attorney_visible { form.attorney_bar_association.trim().to_string() } else { String::new() },
            bar_registration_no: if attorney_visible { form.attorney_bar_registration_no.trim().to_string() } else { String::new() },
            ..Default::default()
        };
        let mut batch = vec![party.clone()];
        if guardian_visible {
            let guardian_birth = FormInputRules::try_date(&form.guardian_birth_date_text);
            let existing_guardian = self
                .editing_party
                .as_ref()
                .and_then(|p| p.legal_representative_id)
                .and_then(|id| self.parties.iter().find(|p| p.id == id));
            let guardian = Party {
                id: existing_guardian.map(|g| g.id).unwrap_or_else(Uuid::new_v4),
                created_at: existing_guardian.map(|g| g.created_at).unwrap_or(now),
                updated_at: now,
                case_id: case.id,
                first_name: form.guardian_first_name.trim().to_string(),
                last_name: form.guardian_last_name.trim().to_string(),
                tc_kimlik_no: form.guardian_tc_kimlik_no.trim().to_string(),
                turkey_address: form.guardian_address.trim().to_string(),
                phone: form.guardian_phone.trim().to_string(),
                father_name: form.guardian_father_name.trim().to_string(),
                mother_name: form.guardian_mother_name.trim().to_string(),
                birth_place: form.guardian_birth_place.trim().to_string(),
                birth_date: guardian_birth,
                role_code: PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi,
                role_display_name: PartyRoles::LABELS[PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi as usize].to_string(),
                offer_required: true,
                is_legal_representative: true,
                represented_party_id: Some(party.id),
                ..Default::default()
            };
            party.legal_representative_id = Some(guardian.id);
            party.offer_required = false;
            batch = vec![party, guardian];
        }
        if let Err(error) = self.store.save_parties(&batch) {
            self.fail("Taraf kaydetme", "Taraf kaydedilemedi", &error);
            return false;
        }
        let checksum_warning = self.warning("PartyTcKimlikNo").is_some() || self.warning("GuardianTcKimlikNo").is_some();
        match self.store.list_parties(case.id) {
            Ok(parties) => self.parties = parties,
            Err(error) => {
                self.log_failure("Taraf listesi", &error);
                self.reset_party_form();
                let message = crate::errors::failure_message("Taraf kaydedildi. Liste yenilenemedi", &error);
                self.notify_kind(MessageKind::Warning, message);
                return true;
            }
        }
        self.update_cached_parties(case.id, self.parties.clone());
        self.reset_party_form();
        self.reset_errors();
        self.notify_saved("Taraf kaydedildi.", checksum_warning);
        true
    }

    pub fn request_delete_party(&mut self, party_id: Uuid) {
        if let Some(party) = self.parties.iter().find(|p| p.id == party_id) {
            self.pending_delete_party = Some(party.clone());
        }
    }

    pub fn party_delete_description(&self) -> String {
        match &self.pending_delete_party {
            Some(person) => {
                let linked = person.legal_representative_id.is_some()
                    || person.represented_party_id.is_some();
                format!(
                    "{} {} {} silinecek.{}",
                    person.role_display_name,
                    person.first_name,
                    person.last_name,
                    if linked { " Bağlı çocuk ve kanuni temsilcisi birlikte silinir." } else { "" }
                )
            }
            None => String::new(),
        }
    }

    pub fn cancel_delete_party(&mut self) {
        self.pending_delete_party = None;
    }

    pub fn confirm_delete_party(&mut self) -> bool {
        if self.reject_closed_case() {
            return false;
        }
        let Some(party) = self.pending_delete_party.take() else {
            return false;
        };
        let Some(case) = self.current_case.clone() else {
            return false;
        };
        if let Err(error) = self.store.delete_party(case.id, party.id) {
            self.fail("Taraf silme", "Taraf silinemedi", &error);
            return false;
        }
        self.parties = match self.store.list_parties(case.id) {
            Ok(parties) => parties,
            Err(error) => {
                self.log_failure("Taraf listesi", &error);
                self.parties.iter().filter(|p| p.id != party.id).cloned().collect()
            }
        };
        self.update_cached_parties(case.id, self.parties.clone());
        // Silinen kişiyle ilgisi olmayan, yazılmakta olan form silinmez.
        let form_is_for_deleted = self
            .editing_party
            .as_ref()
            .is_some_and(|editing| !self.parties.iter().any(|p| p.id == editing.id));
        if form_is_for_deleted {
            self.reset_party_form();
        } else if self
            .party_form
            .attorney_client_id
            .is_some_and(|id| !self.parties.iter().any(|p| p.id == id))
        {
            self.party_form.attorney_client_id = None;
        }
        self.notify_kind(MessageKind::Success, "Taraf ve varsa bağlı kanuni temsilcisi silindi.");
        true
    }

    // ------------------------------------------------------------------
    // Outputs
    // ------------------------------------------------------------------

    fn refresh_outputs(&mut self) {
        let mut offer_docs = Vec::new();
        let mut report_docs = Vec::new();
        let mut petition_docs = Vec::new();
        let mut supplementary_docs = Vec::new();
        let docs_root = self.store.documents_root().to_path_buf();
        for record in &self.documents {
            let has_word = managed_exists(&record.docx_path, &docs_root, ".docx");
            let has_pdf = record
                .pdf_path
                .as_deref()
                .map(|p| managed_exists(p, &docs_root, ".pdf"))
                .unwrap_or(false);
            if !has_word && !has_pdf {
                continue;
            }
            let path = if has_word {
                record.docx_path.clone()
            } else {
                record.pdf_path.clone().unwrap_or_default()
            };
            let file_name = Path::new(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&record.kind)
                .to_string();
            let display_name = match record.kind.as_str() {
                ExtensionPetition::FIRST_KIND => "1. Ek Süre Talebi".into(),
                ExtensionPetition::SECOND_KIND => "2. Ek Süre Talebi".into(),
                _ if is_offer_record(record) => record.recipient_party_id
                    .and_then(|id| self.parties.iter().find(|party| party.id == id))
                    .map(|party| format!("Teklif formu: {}", SupplementaryDocuments::full_name(party)))
                    .unwrap_or_else(|| "Teklif formu".into()),
                _ if record.kind.to_lowercase().contains("rapor") => "Uzlaştırma Raporu".into(),
                _ => SupplementaryDocuments::catalog().iter().find(|entry| entry.kind == record.kind)
                    .map(|entry| entry.title.to_string()).unwrap_or_else(|| file_name.clone()),
            };
            let row = DocumentOutputRow {
                record: record.clone(),
                display_name,
                file_name,
                has_word,
                has_pdf,
            };
            if SupplementaryDocuments::is_kind(&record.kind) {
                supplementary_docs.push(row);
            } else if ExtensionPetition::is_document_kind(&record.kind) {
                petition_docs.push(row);
            } else if is_offer_record(&record) {
                offer_docs.push(row);
            } else if record.kind.to_lowercase().contains("rapor") {
                report_docs.push(row);
            } else {
                supplementary_docs.push(row);
            }
        }
        let mut additional: Vec<DocumentOutputRow> = petition_docs
            .iter()
            .chain(supplementary_docs.iter())
            .cloned()
            .collect();
        additional.sort_by(|a, b| {
            b.record
                .created_at
                .cmp(&a.record.created_at)
                .then_with(|| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()))
        });
        self.offer_documents = offer_docs;
        self.report_documents = report_docs;
        self.additional_documents = additional;
    }

    fn reset_additional_forms(&mut self) {
        self.petition_type_index = self.default_petition_type_index();
        self.additional_type_index = 0;
        self.supplementary_party_id = None;
        self.supplementary_prison.clear();
        self.supplementary_authority.clear();
        self.service_selected.clear();
    }

    pub fn set_additional_type_index(&mut self, index: usize) {
        if index < EXTRA_DOC_TYPES.len() {
            self.additional_type_index = index;
        }
    }

    pub fn current_supplementary_type(&self) -> SupplementaryDocumentType {
        let index = self.additional_type_index.saturating_sub(1).min(3);
        match index {
            0 => SupplementaryDocumentType::Notice,
            1 => SupplementaryDocumentType::Segbis,
            2 => SupplementaryDocumentType::Rogatory,
            _ => SupplementaryDocumentType::Service,
        }
    }

    pub fn is_supplementary_service(&self) -> bool {
        self.additional_type_index > 0
            && self.current_supplementary_type() == SupplementaryDocumentType::Service
    }

    pub fn supplementary_service_summary(&self) -> String {
        if self.parties.is_empty() {
            return "Bu dosyada henüz taraf yok.".to_string();
        }
        let count = self
            .service_selected
            .iter()
            .filter(|id| self.parties.iter().any(|p| p.id == **id))
            .count();
        if count == 0 {
            "Tebligatta yer alacak tarafları seçin.".to_string()
        } else {
            format!("{count} taraf seçildi. Adresleri tek dilekçede yer alacak.")
        }
    }

    // ------------------------------------------------------------------
    // Document generation
    // ------------------------------------------------------------------

    pub fn generate_offers(&mut self) -> bool {
        self.generate_synchronously(GenerationKind::Offers)
    }

    pub fn generate_report(&mut self) -> bool {
        self.generate_synchronously(GenerationKind::Report)
    }

    pub fn generate_extension_petition(&mut self) -> bool {
        self.generate_synchronously(GenerationKind::Extension)
    }

    pub fn generate_supplementary(&mut self) -> bool {
        self.generate_synchronously(GenerationKind::Supplementary)
    }

    pub fn generate_additional_document(&mut self) -> bool {
        self.generate_synchronously(GenerationKind::Additional)
    }

    pub fn remove_recorded_extension(&mut self) -> bool {
        if self.reject_closed_case() {
            return false;
        }
        let second = self.petition_type_index == 1;
        let Some(target) = self.current_case.clone() else {
            return false;
        };
        let recorded = if second { target.extension2_enabled } else { target.extension1_enabled };
        if !recorded {
            return false;
        }
        if !second && target.extension2_enabled {
            self.notify_kind(MessageKind::Warning, "Birinci ek süreyi kaldırmadan önce ikinci ek süreyi kaldırın.");
            return false;
        }
        let mut file = target.clone();
        if second {
            file.extension2_enabled = false;
            file.extension2_date = None;
            file.extension2_days = ExtensionPetition::DEFAULT_DAYS;
            file.extension2_reason.clear();
        } else {
            file.extension1_enabled = false;
            file.extension1_date = None;
            file.extension1_days = ExtensionPetition::DEFAULT_DAYS;
            file.extension1_reason.clear();
        }
        file.updated_at = Utc::now();
        if let Err(error) = self.store.save_case(&file) {
            self.fail("Ek süre kaldırma", "Ek süre kaldırılamadı", &error);
            return false;
        }
        self.current_case = Some(file.clone());
        if second {
            self.case_form.extension2_enabled = false;
            self.case_form.extension2_date_text.clear();
            self.case_form.extension2_reason.clear();
            self.case_form.extension2_days_text = ExtensionPetition::DEFAULT_DAYS.to_string();
        } else {
            self.case_form.extension1_enabled = false;
            self.case_form.extension1_date_text.clear();
            self.case_form.extension1_reason.clear();
            self.case_form.extension1_days_text = ExtensionPetition::DEFAULT_DAYS.to_string();
        }
        // Yalnız kaldırılan ek süre kaydedildi; diğer değişiklikler kaydedilmemiş sayılır.
        self.editor_baseline.extensions = self.saved_extensions(&file);
        self.upsert_cached_case(file);
        let label = if second { "İkinci ek süre" } else { "Birinci ek süre" };
        self.notify_kind(MessageKind::Success, format!("{label} kaldırıldı. Mevcut dilekçeler korundu."));
        true
    }

    pub fn show_remove_extension_action(&self) -> bool {
        self.can_work_with_petition()
            && self.is_petition_recorded(self.petition_type_index == 1)
            && (self.petition_type_index == 1
                || self.current_case.as_ref().map(|c| !c.extension2_enabled).unwrap_or(false))
    }

    pub fn show_remove_first_extension_hint(&self) -> bool {
        self.petition_type_index == 0
            && self
                .current_case
                .as_ref()
                .map(|c| c.extension1_enabled && c.extension2_enabled)
                .unwrap_or(false)
    }

    pub fn can_generate_additional_document(&self) -> bool {
        self.additional_document_disabled_reason().is_none()
    }

    pub fn additional_document_disabled_reason(&self) -> Option<&'static str> {
        if let Some(reason) = self.closed_case_reason() {
            return Some(reason);
        }
        if !self.is_case_editor_visible {
            return Some("Önce bir dosya açın.");
        }
        if self.additional_type_index == 0 {
            return (!self.can_work_with_petition()).then_some(ExtensionPetition::FIRST_REQUIRED);
        }
        let has_party = if self.is_supplementary_service() {
            self.parties.iter().any(|party| self.service_selected.contains(&party.id))
        } else {
            self.parties.iter().any(|party| Some(party.id) == self.supplementary_party_id)
        };
        (!has_party).then_some("Önce taraf seçin.")
    }

    // ------------------------------------------------------------------
    // Backups
    // ------------------------------------------------------------------

    /// True when the visible editor holds changes that are not yet persisted.
    /// Used by the UI before leaving the editor for another screen.
    pub fn has_unsaved_changes(&self) -> bool {
        let baseline = &self.editor_baseline;
        self.party_form_dirty()
            || baseline.case != self.capture_case()
            || baseline.extensions != self.capture_extensions()
            || baseline.report != self.capture_report()
    }

    fn mark_case_saved(&mut self) {
        self.editor_baseline.case = self.capture_case();
        self.editor_baseline.extensions = match &self.current_case {
            Some(file) => self.saved_extensions(file),
            None => self.capture_extensions(),
        };
    }

    fn mark_report_saved(&mut self) {
        self.editor_baseline.report = self.capture_report();
    }

    fn capture_case(&self) -> Vec<String> {
        let form = &self.case_form;
        trimmed(&[
            &form.process_type_index.to_string(),
            &form.agency_name,
            &form.conciliation_no,
            &form.investigation_no,
            &form.prosecution_no,
            &form.offense_summary,
            &form.assignment_date_text,
            &form.documents_received_date_text,
            &form.process_start_date_text,
        ])
    }

    /// Kayıttaki ek sürelerin ekrandaki yazımı. Kayda aynı değerle geçen yazı olduğu gibi kalır;
    /// geçmeyen yazı kayıtlı değerle karşılaştırıldığı için kaydedilmemiş görünür.
    fn saved_extensions(&self, file: &CaseFile) -> Vec<String> {
        let mut saved = extension_texts(&self.case_form_from_file(file));
        let typed = self.capture_extensions();
        for (index, enabled, date, days) in [
            (1, file.extension1_enabled, file.extension1_date, file.extension1_days),
            (5, file.extension2_enabled, file.extension2_date, file.extension2_days),
        ] {
            let text = if enabled { self.effective_petition_date_text(index == 5) } else { typed[index].clone() };
            if FormInputRules::try_date(&text) == date && (date.is_some() || text.is_empty()) {
                saved[index].clone_from(&typed[index]);
            }
            if FormInputRules::parse_extension_days(&typed[index + 1]) == Some(days) {
                saved[index + 1].clone_from(&typed[index + 1]);
            }
        }
        saved
    }

    fn capture_extensions(&self) -> Vec<String> {
        extension_texts(&self.case_form)
    }

    fn capture_report(&self) -> Vec<String> {
        trimmed(&[
            &(self.resolved_report_type() as i32).to_string(),
            &self.report_form.narrative,
            &self.case_form.report_result,
            &self.case_form.report_date_text,
            &self.case_form.report_place,
        ])
    }

    // Small helper for callers: does the editor have unsaved changes relative to database?
    fn case_form_dirty_hint(&self) -> bool {
        match &self.current_case {
            None => true,
            Some(case) => {
                let form = &self.case_form;
                form.agency_name.trim() != case.agency_name
                    || form.conciliation_no.trim() != case.conciliation_no
                    || form.process_type_index != case.process_type as usize
                    || form.active_process_no().trim() != case.active_process_no()
                    || form.offense_summary.trim() != case.offense_summary
            }
        }
    }
}

fn extension_texts(form: &CaseForm) -> Vec<String> {
    trimmed(&[
        &form.extension1_enabled.to_string(),
        &form.extension1_date_text,
        &form.extension1_days_text,
        &form.extension1_reason,
        &form.extension2_enabled.to_string(),
        &form.extension2_date_text,
        &form.extension2_days_text,
        &form.extension2_reason,
    ])
}

fn trimmed(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.trim().to_string()).collect()
}

/// Turkish-aware search folding approximating CompareOptions.IgnoreCase | IgnoreNonSpace.
fn push_fold_tr(out: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            'I' | 'İ' | 'ı' | 'î' | 'Î' | 'i' => out.push('i'),
            'Ş' | 'ş' => out.push('s'),
            'Ğ' | 'ğ' => out.push('g'),
            'Ü' | 'ü' | 'Û' | 'û' => out.push('u'),
            'Ö' | 'ö' => out.push('o'),
            'Ç' | 'ç' => out.push('c'),
            'Â' | 'â' => out.push('a'),
            c if c.is_ascii() => out.push(c.to_ascii_lowercase()),
            other => {
                for lc in other.to_lowercase() {
                    match lc {
                        'ı' | 'î' | 'i' => out.push('i'),
                        'ş' => out.push('s'),
                        'ğ' => out.push('g'),
                        'ü' | 'û' => out.push('u'),
                        'ö' => out.push('o'),
                        'ç' => out.push('c'),
                        'â' => out.push('a'),
                        c => out.push(c),
                    }
                }
            }
        }
    }
}

fn fold_tr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    push_fold_tr(&mut out, value);
    out
}

fn is_offer_record(record: &GeneratedDocumentRecord) -> bool {
    !SupplementaryDocuments::is_kind(&record.kind)
        && (record.recipient_party_id.is_some()
            || record.kind.to_lowercase().contains("teklif"))
}

fn managed_exists(path: &str, documents_root: &Path, extension: &str) -> bool {
    if path.trim().is_empty() {
        return false;
    }
    let path = Path::new(path);
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    if !path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case(extension.trim_start_matches('.'))).unwrap_or(false) {
        return false;
    }
    path.starts_with(documents_root)
}

// ---------------------------------------------------------------------------
// Live input validation helpers (per-keystroke checks for the Slint UI)
// ---------------------------------------------------------------------------

/// A one-click phone transfer offered for a *related* party only (see
/// [`Controller::linked_phone_transfer`]): `label` names the source and `phone` is the already
/// formatted, valid phone number to copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedPhoneTransfer {
    pub label: String,
    pub phone: String,
}

/// Form fields that are validated on every keystroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LiveField {
    ProfileIdentity,
    ProfilePhone,
    ProfileIban,
    CaseAssignmentDate,
    CaseDocumentsReceivedDate,
    CaseProcessStartDate,
    CaseReportDate,
    PartyIdentity,
    PartyPhone,
    PartyBirthDate,
    GuardianIdentity,
    GuardianPhone,
    GuardianBirthDate,
    PetitionDays,
    PetitionDate,
}

/// Outcome of a live edit: the text that must stay in the field and the inline error (empty when valid).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveEditOutcome {
    pub value: String,
    pub error: String,
}

impl LiveField {
    pub const ALL: [LiveField; 15] = [
        LiveField::ProfileIdentity,
        LiveField::ProfilePhone,
        LiveField::ProfileIban,
        LiveField::CaseAssignmentDate,
        LiveField::CaseDocumentsReceivedDate,
        LiveField::CaseProcessStartDate,
        LiveField::CaseReportDate,
        LiveField::PartyIdentity,
        LiveField::PartyPhone,
        LiveField::PartyBirthDate,
        LiveField::GuardianIdentity,
        LiveField::GuardianPhone,
        LiveField::GuardianBirthDate,
        LiveField::PetitionDays,
        LiveField::PetitionDate,
    ];

    /// Stable key passed from the Slint view (`live_edited(key, text)`).
    pub fn ui_key(self) -> &'static str {
        match self {
            LiveField::ProfileIdentity => "profile.tckn",
            LiveField::ProfilePhone => "profile.phone",
            LiveField::ProfileIban => "profile.iban",
            LiveField::CaseAssignmentDate => "case.assignment_date",
            LiveField::CaseDocumentsReceivedDate => "case.received_date",
            LiveField::CaseProcessStartDate => "case.start_date",
            LiveField::CaseReportDate => "case.report_date",
            LiveField::PartyIdentity => "party.tckn",
            LiveField::PartyPhone => "party.phone",
            LiveField::PartyBirthDate => "party.birth_date",
            LiveField::GuardianIdentity => "guardian.tckn",
            LiveField::GuardianPhone => "guardian.phone",
            LiveField::GuardianBirthDate => "guardian.birth_date",
            LiveField::PetitionDays => "petition.days",
            LiveField::PetitionDate => "petition.date",
        }
    }

    pub fn from_ui_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.ui_key() == key)
    }

    /// Key in the controller error map (same keys the save-time validation uses where they exist).
    fn error_key(self) -> &'static str {
        match self {
            LiveField::ProfileIdentity => "TcKimlikNo",
            LiveField::ProfilePhone => "Phone",
            LiveField::ProfileIban => "Iban",
            LiveField::CaseAssignmentDate => "AssignmentDateText",
            LiveField::CaseDocumentsReceivedDate => "DocumentsReceivedDateText",
            LiveField::CaseProcessStartDate => "ProcessStartDateText",
            LiveField::CaseReportDate => "ReportDateText",
            LiveField::PartyIdentity => "PartyTcKimlikNo",
            LiveField::PartyPhone => "PartyPhone",
            LiveField::PartyBirthDate => "PartyBirthDateText",
            LiveField::GuardianIdentity => "GuardianTcKimlikNo",
            LiveField::GuardianPhone => "GuardianPhone",
            LiveField::GuardianBirthDate => "GuardianBirthDateText",
            LiveField::PetitionDays => "PetitionDaysText",
            LiveField::PetitionDate => "PetitionDateText",
        }
    }

    fn is_birth_date(self) -> bool {
        matches!(self, LiveField::PartyBirthDate | LiveField::GuardianBirthDate)
    }

    fn is_profile_field(self) -> bool {
        matches!(self, LiveField::ProfileIdentity | LiveField::ProfilePhone | LiveField::ProfileIban)
    }

    fn is_extension_days(self) -> bool {
        matches!(self, LiveField::PetitionDays)
    }

    /// Edit rule used for this field (extension days are digit-constrained and then range-checked 1-20).
    pub fn input_kind(self) -> FormInputKind {
        match self {
            LiveField::ProfileIdentity | LiveField::PartyIdentity | LiveField::GuardianIdentity => {
                FormInputKind::Identity
            }
            LiveField::ProfilePhone | LiveField::PartyPhone | LiveField::GuardianPhone => {
                FormInputKind::Phone
            }
            // IBAN uses its own mask/validation (iban_error) instead of FormInputKind.
            LiveField::ProfileIban => FormInputKind::None,
            LiveField::CaseAssignmentDate
            | LiveField::CaseDocumentsReceivedDate
            | LiveField::CaseProcessStartDate
            | LiveField::CaseReportDate
            | LiveField::PartyBirthDate
            | LiveField::GuardianBirthDate
            | LiveField::PetitionDate => FormInputKind::Date,
            LiveField::PetitionDays => FormInputKind::Digits,
        }
    }

    /// Checks a single keystroke edit: `previous` is the last accepted text, `candidate` is the text
    /// after the edit. Forbidden characters and overlong input are rejected by keeping the previous
    /// text as-is (nothing is silently stripped or truncated); incomplete or semantically invalid
    /// text is accepted and flagged through the returned inline error.
    pub fn check_edit(self, previous: &str, candidate: &str) -> LiveEditOutcome {
        if self.is_extension_days() {
            check_extension_days_edit(previous, candidate)
        } else {
            check_form_input(self.input_kind(), previous, candidate, self.is_birth_date())
        }
    }
}

/// Live check for the shared `FormInputRules` edit kinds (identity, phone, date, digits, time).
/// `no_future` applies to Date fields (birth dates).
pub fn check_form_input(
    kind: FormInputKind,
    previous: &str,
    candidate: &str,
    no_future: bool,
) -> LiveEditOutcome {
    let candidate_ok = FormInputRules::allows_edit(kind, candidate);
    let previous_ok = FormInputRules::allows_edit(kind, previous);
    // Legacy invalid text may still be shortened by deleting characters so the user can repair it.
    let allowed = candidate_ok || (!previous_ok && is_delete_only(previous, candidate));
    if !allowed {
        return LiveEditOutcome {
            value: previous.to_string(),
            error: rejection_message(kind, candidate),
        };
    }
    let error = live_semantic_error(kind, candidate, no_future).unwrap_or_default();
    LiveEditOutcome { value: candidate.to_string(), error }
}

/// Live check for the extension-days field: digits only, at most two digits; the 1-20 range is
/// flagged inline through `FormInputRules::extension_days_error`.
pub fn check_extension_days_edit(previous: &str, candidate: &str) -> LiveEditOutcome {
    let candidate_ok =
        FormInputRules::allows_edit(FormInputKind::Digits, candidate) && candidate.chars().count() <= 2;
    let previous_ok =
        FormInputRules::allows_edit(FormInputKind::Digits, previous) && previous.chars().count() <= 2;
    let allowed = candidate_ok || (!previous_ok && is_delete_only(previous, candidate));
    if !allowed {
        let error = if !candidate.is_empty() && candidate.chars().all(|c| c.is_ascii_digit()) {
            "Ek süre 1-20 gün arasında olmalıdır.".to_string()
        } else {
            "Ek süre yalnız rakam içerebilir (1-20 gün).".to_string()
        };
        return LiveEditOutcome { value: previous.to_string(), error };
    }
    LiveEditOutcome {
        value: candidate.to_string(),
        error: FormInputRules::extension_days_error(candidate).unwrap_or_default(),
    }
}

/// True when `candidate` can be obtained from `previous` by deleting characters only.
fn is_delete_only(previous: &str, candidate: &str) -> bool {
    if candidate.chars().count() >= previous.chars().count() {
        return false;
    }
    let mut remaining = previous.chars();
    candidate.chars().all(|c| remaining.any(|p| p == c))
}

fn rejection_message(kind: FormInputKind, candidate: &str) -> String {
    match kind {
        FormInputKind::Identity => "Yalnız rakam girin.".to_string(),
        FormInputKind::Phone => FormInputRules::phone_error(candidate, false)
            .unwrap_or_else(|| "Telefon 0 (5XX) XXX XX XX olmalı.".to_string()),
        FormInputKind::Date => "Tarih GG.AA.YYYY biçiminde olmalı.".to_string(),
        FormInputKind::Time => "Saat SS:dd biçiminde olmalı.".to_string(),
        FormInputKind::Digits => "Yalnız rakam girin.".to_string(),
        FormInputKind::None => String::new(),
    }
}

fn live_semantic_error(kind: FormInputKind, value: &str, no_future: bool) -> Option<String> {
    match kind {
        FormInputKind::Identity => FormInputRules::identity_error(value, false),
        FormInputKind::Phone => FormInputRules::phone_error(value, false),
        FormInputKind::Date => FormInputRules::date_error(value, false, no_future),
        FormInputKind::Time => FormInputRules::time_error(value, false),
        // Digits: only the character/length rule exists; an empty optional value is not an error.
        FormInputKind::Digits | FormInputKind::None => None,
    }
}

impl Controller {
    /// Applies one live edit to the matching form field, validates it through `FormInputRules`
    /// and stores/removes the inline error. Returns the text that must remain in the field and the
    /// inline error message (empty when valid).
    pub fn live_edit(&mut self, field: LiveField, candidate: &str) -> LiveEditOutcome {
        let previous = self.live_field_value(field);
        if self.closed_case_reason().is_some() && !field.is_profile_field() {
            return LiveEditOutcome { value: previous, error: String::new() };
        }
        let outcome = format_and_check_live_edit(field, &previous, candidate);
        self.store_live_field_value(field, &outcome.value);
        // Ek süre alanları kayıt doğrulamasında tür adıyla, yazarken görünen adla işaretlenir.
        let extension_key = match (field, self.petition_type_index == 1) {
            (LiveField::PetitionDays, false) => Some("Extension1DaysText"),
            (LiveField::PetitionDays, true) => Some("Extension2DaysText"),
            (LiveField::PetitionDate, false) => Some("Extension1DateText"),
            (LiveField::PetitionDate, true) => Some("Extension2DateText"),
            _ => None,
        };
        if let Some(key) = extension_key {
            self.errors.remove(key);
        }
        if outcome.error.is_empty() {
            self.errors.remove(field.error_key());
        } else {
            self.errors.insert(field.error_key().to_string(), outcome.error.clone());
        }
        outcome
    }

    fn live_field_value(&self, field: LiveField) -> String {
        match field {
            LiveField::ProfileIdentity => self.profile_form.tc_kimlik_no.clone(),
            LiveField::ProfilePhone => self.profile_form.phone.clone(),
            LiveField::ProfileIban => self.profile_form.iban.clone(),
            LiveField::CaseAssignmentDate => self.case_form.assignment_date_text.clone(),
            LiveField::CaseDocumentsReceivedDate => self.case_form.documents_received_date_text.clone(),
            LiveField::CaseProcessStartDate => self.case_form.process_start_date_text.clone(),
            LiveField::CaseReportDate => self.case_form.report_date_text.clone(),
            LiveField::PartyIdentity => self.party_form.tc_kimlik_no.clone(),
            LiveField::PartyPhone => self.party_form.phone.clone(),
            LiveField::PartyBirthDate => self.party_form.birth_date_text.clone(),
            LiveField::GuardianIdentity => self.party_form.guardian_tc_kimlik_no.clone(),
            LiveField::GuardianPhone => self.party_form.guardian_phone.clone(),
            LiveField::GuardianBirthDate => self.party_form.guardian_birth_date_text.clone(),
            LiveField::PetitionDays => self.petition_days_text(),
            LiveField::PetitionDate => self.petition_date_text(),
        }
    }

    fn store_live_field_value(&mut self, field: LiveField, value: &str) {
        match field {
            LiveField::ProfileIdentity => self.profile_form.tc_kimlik_no = value.to_string(),
            LiveField::ProfilePhone => self.profile_form.phone = value.to_string(),
            LiveField::ProfileIban => self.profile_form.iban = value.to_string(),
            LiveField::CaseAssignmentDate => self.case_form.assignment_date_text = value.to_string(),
            LiveField::CaseDocumentsReceivedDate => {
                self.case_form.documents_received_date_text = value.to_string()
            }
            LiveField::CaseProcessStartDate => self.case_form.process_start_date_text = value.to_string(),
            LiveField::CaseReportDate => self.case_form.report_date_text = value.to_string(),
            LiveField::PartyIdentity => self.party_form.tc_kimlik_no = value.to_string(),
            LiveField::PartyPhone => self.party_form.phone = value.to_string(),
            LiveField::PartyBirthDate => self.party_form.birth_date_text = value.to_string(),
            LiveField::GuardianIdentity => self.party_form.guardian_tc_kimlik_no = value.to_string(),
            LiveField::GuardianPhone => self.party_form.guardian_phone = value.to_string(),
            LiveField::GuardianBirthDate => self.party_form.guardian_birth_date_text = value.to_string(),
            LiveField::PetitionDays => self.set_petition_days_text(value),
            LiveField::PetitionDate => self.set_petition_date_text(value),
        }
    }
}

#[cfg(test)]
mod live_validation_tests {
    use super::*;

    #[test]
    fn live_field_keys_round_trip() {
        for field in LiveField::ALL {
            assert_eq!(LiveField::from_ui_key(field.ui_key()), Some(field));
        }
        assert_eq!(LiveField::from_ui_key("bilinmeyen"), None);
    }

    #[test]
    fn identity_rejects_letters_and_extra_digits_without_truncating() {
        let partial = LiveField::ProfileIdentity.check_edit("", "12345");
        assert_eq!(partial.value, "12345");
        assert!(partial.error.contains("11 rakam"));

        let valid = LiveField::ProfileIdentity.check_edit("1234567890", "12345678901");
        assert_eq!(valid.value, "12345678901");
        assert!(valid.error.is_empty());

        let overlong = LiveField::ProfileIdentity.check_edit("12345678901", "123456789012");
        assert_eq!(overlong.value, "12345678901");
        assert!(overlong.error.contains("Yalnız rakam"));

        let letter = LiveField::ProfileIdentity.check_edit("12345", "1234a");
        assert_eq!(letter.value, "12345");
        assert!(letter.error.contains("Yalnız rakam"));

        let empty = LiveField::ProfileIdentity.check_edit("", "");
        assert!(empty.value.is_empty());
        assert!(empty.error.is_empty());
    }

    #[test]
    fn phone_allows_formatting_and_flags_partial_or_forbidden_edits() {
        let partial = LiveField::ProfilePhone.check_edit("", "0532");
        assert_eq!(partial.value, "0532");
        assert!(partial.error.contains("Telefon 0 (5XX)"));

        let formatted = "0 (532) 123 45 67";
        let r = LiveField::ProfilePhone.check_edit("0 (532) 123 45 6", formatted);
        assert_eq!(r.value, formatted);
        assert!(r.error.is_empty());

        let letter = LiveField::ProfilePhone.check_edit("0532", "0532a");
        assert_eq!(letter.value, "0532");
        assert!(letter.error.contains("Telefon 0 (5XX)"));

        let too_many_digits = LiveField::ProfilePhone.check_edit("05321234567890", "053212345678901");
        assert_eq!(too_many_digits.value, "05321234567890");
        assert!(too_many_digits.error.contains("Telefon 0 (5XX)"));

        let plus_late = LiveField::ProfilePhone.check_edit("0532", "05+32");
        assert_eq!(plus_late.value, "0532");
        assert!(!plus_late.error.is_empty());

        let empty = LiveField::ProfilePhone.check_edit("", "");
        assert!(empty.value.is_empty());
        assert!(empty.error.is_empty());
    }

    #[test]
    fn date_rules_flag_partial_and_impossible_dates_and_reject_letters() {
        let partial = LiveField::CaseProcessStartDate.check_edit("", "1");
        assert_eq!(partial.value, "1");
        assert!(partial.error.contains("Geçerli bir tarih"));

        let valid = LiveField::CaseProcessStartDate.check_edit("16.11.202", "16.11.2026");
        assert_eq!(valid.value, "16.11.2026");
        assert!(valid.error.is_empty());

        let impossible = LiveField::CaseProcessStartDate.check_edit("31.02.202", "31.02.2026");
        assert_eq!(impossible.value, "31.02.2026");
        assert!(impossible.error.contains("Geçerli bir tarih"));

        let letter = LiveField::CaseProcessStartDate.check_edit("16", "16a");
        assert_eq!(letter.value, "16");
        assert!(letter.error.contains("Tarih GG.AA.YYYY"));

        let overlong = LiveField::CaseProcessStartDate.check_edit("16.11.2026", "16.11.20261");
        assert_eq!(overlong.value, "16.11.2026");
        assert!(overlong.error.contains("Tarih GG.AA.YYYY"));

        let empty = LiveField::CaseProcessStartDate.check_edit("", "");
        assert!(empty.value.is_empty());
        assert!(empty.error.is_empty());
    }

    #[test]
    fn birth_dates_reject_future_dates() {
        let future = format_date(Some(Local::now().date_naive() + chrono::Duration::days(2)));
        let r = LiveField::PartyBirthDate.check_edit("", &future);
        assert_eq!(r.value, future);
        assert!(r.error.contains("gelecekte olamaz"));

        let past = LiveField::GuardianBirthDate.check_edit("", "16.11.1990");
        assert_eq!(past.value, "16.11.1990");
        assert!(past.error.is_empty());
    }

    #[test]
    fn generic_digits_and_time_rules() {
        let digits = check_form_input(FormInputKind::Digits, "1234", "12345", false);
        assert_eq!(digits.value, "12345");
        assert!(digits.error.is_empty());

        let digits_letter = check_form_input(FormInputKind::Digits, "1234", "1234x", false);
        assert_eq!(digits_letter.value, "1234");
        assert!(digits_letter.error.contains("Yalnız rakam"));

        let digits_overlong = check_form_input(FormInputKind::Digits, "1234567890", "12345678901", false);
        assert_eq!(digits_overlong.value, "1234567890");
        assert!(digits_overlong.error.contains("Yalnız rakam"));

        let time = check_form_input(FormInputKind::Time, "12:3", "12:30", false);
        assert_eq!(time.value, "12:30");
        assert!(time.error.is_empty());

        let time_partial = check_form_input(FormInputKind::Time, "", "12:", false);
        assert_eq!(time_partial.value, "12:");
        assert!(time_partial.error.contains("Geçerli bir saat"));

        let time_second_colon = check_form_input(FormInputKind::Time, "12:30", "12:30:", false);
        assert_eq!(time_second_colon.value, "12:30");
        assert!(time_second_colon.error.contains("Saat"));

        let time_letter = check_form_input(FormInputKind::Time, "12:30", "12:30a", false);
        assert_eq!(time_letter.value, "12:30");
        assert!(time_letter.error.contains("Saat"));
    }

    #[test]
    fn extension_days_rejects_forbidden_input_and_flags_range() {
        let ok = LiveField::PetitionDays.check_edit("2", "20");
        assert_eq!(ok.value, "20");
        assert!(ok.error.is_empty());

        let zero = LiveField::PetitionDays.check_edit("", "0");
        assert_eq!(zero.value, "0");
        assert!(zero.error.contains("1-20"));

        let too_big = LiveField::PetitionDays.check_edit("2", "25");
        assert_eq!(too_big.value, "25");
        assert!(too_big.error.contains("1-20"));

        let letter = LiveField::PetitionDays.check_edit("2", "2a");
        assert_eq!(letter.value, "2");
        assert!(letter.error.contains("1-20"));

        let three_digits = LiveField::PetitionDays.check_edit("20", "201");
        assert_eq!(three_digits.value, "20");
        assert!(three_digits.error.contains("1-20"));

        let empty = LiveField::PetitionDays.check_edit("20", "");
        assert_eq!(empty.value, "");
        assert!(empty.error.contains("1-20"));
    }

    #[test]
    fn delete_only_progress_is_allowed_for_legacy_invalid_text() {
        let r = LiveField::PetitionDays.check_edit("2a0", "20");
        assert_eq!(r.value, "20");
        assert!(r.error.is_empty());

        let r = LiveField::ProfileIdentity.check_edit("12a345", "1234");
        assert_eq!(r.value, "1234");
        assert!(r.error.contains("11 rakam"));

        let r = LiveField::PetitionDays.check_edit("2a0", "2b0");
        assert_eq!(r.value, "2a0");
        assert!(!r.error.is_empty());
    }

    #[test]
    fn phone_compact_rules_match_form_input_rules() {
        // +90 and 0090 forms are accepted by the shared rule and therefore pass live validation.
        let intl = LiveField::GuardianPhone.check_edit("", "+90 (532) 123 45 67");
        assert_eq!(intl.value, "+90 (532) 123 45 67");
        assert!(intl.error.is_empty());

        let zero_zero = LiveField::PartyPhone.check_edit("", "0090 532 123 45 67");
        assert_eq!(zero_zero.value, "0090 532 123 45 67");
        assert!(zero_zero.error.is_empty());
    }
}

// ---------------------------------------------------------------------------
// Input masks & quick-fill helpers used by the live edit path
// ---------------------------------------------------------------------------

/// IBAN validation shared by live edits and the profile save. Empty is allowed unless `required`.
/// Accepted shape: `TR` + 24 digits (whitespace ignored).
pub fn iban_error(value: &str, required: bool) -> Option<String> {
    let compact: String = value
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    if compact.is_empty() {
        return required.then(|| "IBAN girin.".to_string());
    }
    let valid = compact.len() == 26
        && compact.starts_with("TR")
        && compact[2..].chars().all(|c| c.is_ascii_digit());
    if valid {
        None
    } else {
        Some("TR ve ardından 24 rakam girin.".to_string())
    }
}

/// Compact human-readable backup size: bytes/KB for small archives, MB for larger ones.
fn format_backup_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb = bytes as f64 / 1024.0;
        if kb < 10.0 {
            format!("{kb:.1} KB")
        } else {
            format!("{:.0} KB", kb)
        }
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.2} MB", bytes as f64 / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
    }
}

/// Formats a valid phone number as `0532 123 45 67`, `+90 532 123 45 67` or
/// `0090 532 123 45 67`. Returns an empty string when the value is empty or invalid.
pub fn format_phone_display(value: &str) -> String {
    if value.trim().is_empty() || FormInputRules::phone_error(value, false).is_some() {
        return String::new();
    }
    let outcome = mask_phone("", value);
    if outcome.error.is_empty() { outcome.value } else { String::new() }
}

fn loaded_phone(value: &str) -> String {
    let formatted = format_phone_display(value);
    if formatted.is_empty() { value.to_string() } else { formatted }
}

/// Formats a valid IBAN in 4-character groups (returns the trimmed input when not valid).
pub fn format_iban_display(value: &str) -> String {
    let compact: String = value
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    if iban_error(&compact, false).is_some() {
        return value.trim().to_string();
    }
    group_chunks(&compact)
}

fn group_chunks(compact: &str) -> String {
    let chars: Vec<char> = compact.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        if index > 0 {
            out.push(' ');
        }
        let end = (index + 4).min(chars.len());
        out.extend(&chars[index..end]);
        index = end;
    }
    out
}

fn append_digit_groups(out: &mut String, digits: &[char], groups: &[usize]) {
    let mut index = 0;
    for &size in groups {
        if index >= digits.len() {
            break;
        }
        out.push(' ');
        let end = (index + size).min(digits.len());
        out.extend(&digits[index..end]);
        index = end;
    }
}

fn format_local_phone(digits: &str) -> String {
    let chars: Vec<char> = digits.chars().filter(|c| c.is_ascii_digit()).take(11).collect();
    let mut out: String = chars.iter().take(4).collect();
    let rest: &[char] = if chars.len() > 4 { &chars[4..] } else { &[] };
    append_digit_groups(&mut out, rest, &[3, 2, 2]);
    out
}

fn format_prefixed_phone(prefix: &str, subscriber: &str) -> String {
    let chars: Vec<char> = subscriber.chars().filter(|c| c.is_ascii_digit()).take(10).collect();
    let mut out = prefix.to_string();
    append_digit_groups(&mut out, &chars, &[3, 3, 2, 2]);
    out
}

/// Applies the field's auto-formatting mask and returns the text + inline error to keep.
/// Pure and shared with the unit tests; `Controller::live_edit` stores the outcome.
fn format_and_check_live_edit(field: LiveField, previous: &str, candidate: &str) -> LiveEditOutcome {
    // Legacy invalid text can still be repaired with delete-only edits (old behaviour).
    let kind = field.input_kind();
    if matches!(kind, FormInputKind::Identity | FormInputKind::Phone | FormInputKind::Date)
        && !FormInputRules::allows_edit(kind, previous)
        && is_delete_only(previous, candidate)
    {
        return field.check_edit(previous, candidate);
    }
    match field {
        LiveField::ProfileIdentity | LiveField::PartyIdentity | LiveField::GuardianIdentity => {
            mask_identity(previous, candidate)
        }
        LiveField::ProfilePhone | LiveField::PartyPhone | LiveField::GuardianPhone => {
            mask_phone(previous, candidate)
        }
        LiveField::ProfileIban => mask_iban(previous, candidate),
        LiveField::CaseAssignmentDate
        | LiveField::CaseDocumentsReceivedDate
        | LiveField::CaseProcessStartDate
        | LiveField::CaseReportDate
        | LiveField::PetitionDate => mask_date(previous, candidate, false),
        LiveField::PartyBirthDate | LiveField::GuardianBirthDate => mask_date(previous, candidate, true),
        LiveField::PetitionDays => check_extension_days_edit(previous, candidate),
    }
}

/// T.C. kimlik: yalnız 11 rakam. Gruplama boşluk/nokta/tireleri (yapıştırma) temizlenir,
/// 11 haneden fazlası yok sayılır; harf girişi reddedilir.
fn mask_identity(previous: &str, candidate: &str) -> LiveEditOutcome {
    if candidate.is_empty() {
        return LiveEditOutcome { value: String::new(), error: String::new() };
    }
    let stripped: String = candidate
        .chars()
        .filter(|c| !matches!(c, ' ' | '.' | '-' | '(' | ')' | '\t' | '\u{a0}'))
        .collect();
    if !stripped.chars().all(|c| c.is_ascii_digit()) {
        return LiveEditOutcome {
            value: previous.to_string(),
            error: rejection_message(FormInputKind::Identity, candidate),
        };
    }
    let masked: String = stripped.chars().take(11).collect();
    let error = FormInputRules::identity_error(&masked, false).unwrap_or_default();
    LiveEditOutcome { value: masked, error }
}

/// Telefon maskesi: `0532 123 45 67`, `+90 532 123 45 67`, `0090 532 123 45 67`.
/// Sonuç her zaman `FormInputRules::phone_error` ile uyumludur.
fn mask_phone(previous: &str, candidate: &str) -> LiveEditOutcome {
    if candidate.is_empty() {
        return LiveEditOutcome { value: String::new(), error: String::new() };
    }
    let allowed = candidate
        .chars()
        .all(|c| c.is_ascii_digit() || c == '+' || matches!(c, ' ' | '(' | ')' | '-' | '\t' | '\u{a0}'));
    let plus_count = candidate.chars().filter(|c| *c == '+').count();
    let plus_ok = plus_count == 0 || (plus_count == 1 && candidate.starts_with('+'));
    if !allowed || !plus_ok {
        return LiveEditOutcome {
            value: previous.to_string(),
            error: rejection_message(FormInputKind::Phone, candidate),
        };
    }
    let raw: String = candidate
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '+')
        .collect();
    let formatted = if let Some(digits) = raw.strip_prefix('+') {
        if digits.is_empty() {
            "+".to_string()
        } else if digits == "9" {
            "+9".to_string()
        } else if let Some(subscriber) = digits.strip_prefix("90") {
            format_prefixed_phone("+90", subscriber)
        } else {
            return LiveEditOutcome {
                value: previous.to_string(),
                error: FormInputRules::phone_error("+", false)
                    .unwrap_or_else(|| rejection_message(FormInputKind::Phone, candidate)),
            };
        }
    } else if let Some(subscriber) = raw.strip_prefix("0090") {
        format_prefixed_phone("0090", subscriber)
    } else if raw.len() >= 2 && raw.len() < 4 && raw.starts_with('0') && "0090".starts_with(&raw) {
        // "00" / "009": 0090 uluslararası öneki yazılıyor olabilir; kısmi hâli korunur.
        raw.clone()
    } else if raw.starts_with('0') {
        format_local_phone(&raw)
    } else {
        // Kullanıcı baştaki 0 olmadan yazdıysa (5xx / 2xx) yerel formata tamamlanır.
        format_local_phone(&format!("0{raw}"))
    };
    let error = FormInputRules::phone_error(&formatted, false).unwrap_or_default();
    LiveEditOutcome { value: formatted, error }
}

/// Tarih maskesi: rakamlar `gg.aa.yyyy` biçimine otomatik gruplanır; `yyyy-aa-gg` yapıştırması
/// `gg.aa.yyyy`'ye çevrilir. Kısmi/geçersiz tarihler `FormInputRules::date_error` ile işaretlenir.
fn mask_date(previous: &str, candidate: &str, no_future: bool) -> LiveEditOutcome {
    use chrono::Datelike;
    if candidate.is_empty() {
        return LiveEditOutcome { value: String::new(), error: String::new() };
    }
    if candidate.chars().all(|c| c.is_ascii_digit() || c == '.') {
        let digits: Vec<char> = candidate.chars().filter(|c| c.is_ascii_digit()).take(8).collect();
        let mut masked = String::new();
        if digits.len() <= 2 {
            masked.extend(&digits);
        } else if digits.len() <= 4 {
            masked.extend(&digits[..2]);
            masked.push('.');
            masked.extend(&digits[2..]);
        } else {
            masked.extend(&digits[..2]);
            masked.push('.');
            masked.extend(&digits[2..4]);
            masked.push('.');
            masked.extend(&digits[4..]);
        }
        let error = FormInputRules::date_error(&masked, false, no_future).unwrap_or_default();
        return LiveEditOutcome { value: masked, error };
    }
    if candidate.contains('-') {
        // ISO tarih yapıştırma: "2026-11-16" -> "16.11.2026"; kısmi ISO girişi eski kurallarla sürer.
        if let Some(date) = FormInputRules::try_date(candidate) {
            let masked = format!("{:02}.{:02}.{:04}", date.day(), date.month(), date.year());
            let error = FormInputRules::date_error(&masked, false, no_future).unwrap_or_default();
            return LiveEditOutcome { value: masked, error };
        }
    }
    check_form_input(FormInputKind::Date, previous, candidate, no_future)
}

/// IBAN maskesi: `TR` + 24 hane, 4'lü gruplar. Küçük harf `tr` büyütülür, yalnız rakam
/// yapıştırılırsa başına `TR` eklenir; geçersiz karakterler reddedilir.
fn mask_iban(previous: &str, candidate: &str) -> LiveEditOutcome {
    if candidate.is_empty() {
        return LiveEditOutcome { value: String::new(), error: String::new() };
    }
    let allowed = candidate.chars().all(|c| c.is_ascii_alphanumeric() || c.is_whitespace());
    if !allowed {
        return LiveEditOutcome {
            value: previous.to_string(),
            error: iban_error("D", false).unwrap_or_default(),
        };
    }
    let compact: String = candidate
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    let grouped = if compact == "T" {
        "T".to_string()
    } else if let Some(rest) = compact.strip_prefix("TR") {
        if !rest.chars().all(|c| c.is_ascii_digit()) {
            return LiveEditOutcome {
                value: previous.to_string(),
                error: iban_error("D", false).unwrap_or_default(),
            };
        }
        let capped: String = rest.chars().take(24).collect();
        group_chunks(&format!("TR{capped}"))
    } else if compact.chars().all(|c| c.is_ascii_digit()) {
        let capped: String = compact.chars().take(24).collect();
        group_chunks(&format!("TR{capped}"))
    } else {
        return LiveEditOutcome {
            value: previous.to_string(),
            error: iban_error("D", false).unwrap_or_default(),
        };
    };
    let error = iban_error(&grouped, false).unwrap_or_default();
    LiveEditOutcome { value: grouped, error }
}

#[cfg(test)]
mod live_format_tests {
    use super::*;

    fn edit(field: LiveField, previous: &str, candidate: &str) -> LiveEditOutcome {
        format_and_check_live_edit(field, previous, candidate)
    }

    #[test]
    fn iban_rule_accepts_tr_plus_24_digits_and_allows_empty() {
        assert_eq!(iban_error("", false), None);
        assert!(iban_error("", true).is_some());
        assert_eq!(iban_error("TR12 3456 7890 1234 5678 9012 34", false), None);
        assert_eq!(iban_error(" tr123456789012345678901234 ", false), None);
        assert_eq!(iban_error("TR000000000000000000000000", false), None);
        assert!(iban_error("TR12 3456 7890 1234 5678 9012 3", false).is_some());
        assert!(iban_error("TR12 3456 7890 1234 5678 9012 345", false).is_some());
        assert!(iban_error("DE89 3704 0044 0532 0130 00", false).is_some());
        assert!(iban_error("TR12 3456 7890 1234 5678 9012 3A", false).is_some());
        assert_eq!(format_iban_display("tr123456789012345678901234"), "TR12 3456 7890 1234 5678 9012 34");
    }

    #[test]
    fn iban_mask_formats_groups_autoprefixes_and_handles_delete() {
        let progressive = edit(LiveField::ProfileIban, "", "tr123456789012345678901234");
        assert_eq!(progressive.value, "TR12 3456 7890 1234 5678 9012 34");
        assert!(progressive.error.is_empty());

        let digits_only = edit(LiveField::ProfileIban, "", "123456789012345678901234");
        assert_eq!(digits_only.value, "TR12 3456 7890 1234 5678 9012 34");
        assert!(digits_only.error.is_empty());

        let partial = edit(LiveField::ProfileIban, "", "TR12");
        assert_eq!(partial.value, "TR12");
        assert!(partial.error.contains("TR ve ardından 24 rakam"));

        let t = edit(LiveField::ProfileIban, "", "t");
        assert_eq!(t.value, "T");
        assert!(t.error.contains("TR ve ardından 24 rakam"));

        let bad_letter = edit(LiveField::ProfileIban, "TR12", "TR12X");
        assert_eq!(bad_letter.value, "TR12");
        assert!(!bad_letter.error.is_empty());

        let bad_country = edit(LiveField::ProfileIban, "TR12", "DE89");
        assert_eq!(bad_country.value, "TR12");
        assert!(bad_country.error.contains("TR ve ardından 24 rakam"));

        let overlong = edit(LiveField::ProfileIban, "TR12 3456 7890 1234 5678 9012 34", "TR12 3456 7890 1234 5678 9012 349");
        assert_eq!(overlong.value, "TR12 3456 7890 1234 5678 9012 34");
        assert!(overlong.error.is_empty());

        let deleted = edit(LiveField::ProfileIban, "TR12 3456 7890 1234 5678 9012 34", "TR12 3456 7890 1234 5678 9012 3");
        assert_eq!(deleted.value, "TR12 3456 7890 1234 5678 9012 3");
        assert!(!deleted.error.is_empty());

        let cleared = edit(LiveField::ProfileIban, "TR12", "");
        assert_eq!(cleared.value, "");
        assert!(cleared.error.is_empty());
    }

    #[test]
    fn identity_mask_strips_paste_noise_caps_eleven_digits_and_rejects_letters() {
        let pasted = edit(LiveField::PartyIdentity, "", "123 456 789 01");
        assert_eq!(pasted.value, "12345678901");
        assert!(pasted.error.is_empty());

        let dashed = edit(LiveField::GuardianIdentity, "", "123-456-789-01");
        assert_eq!(dashed.value, "12345678901");
        assert!(dashed.error.is_empty());

        let overlong = edit(LiveField::PartyIdentity, "12345678901", "123456789012");
        assert_eq!(overlong.value, "12345678901");
        assert!(overlong.error.is_empty());

        let partial = edit(LiveField::ProfileIdentity, "", "12345");
        assert_eq!(partial.value, "12345");
        assert!(partial.error.contains("11 rakam"));

        let letter = edit(LiveField::ProfileIdentity, "12345", "1234a");
        assert_eq!(letter.value, "12345");
        assert!(letter.error.contains("Yalnız rakam"));

        let cleared = edit(LiveField::ProfileIdentity, "12345", "");
        assert_eq!(cleared.value, "");
        assert!(cleared.error.is_empty());
    }

    #[test]
    fn phone_mask_formats_local_and_international_forms_compatibly_with_form_input_rules() {
        // Tek tek yazma (kısa öneklerde panik olmamalı)
        let one = edit(LiveField::ProfilePhone, "", "0");
        assert_eq!(one.value, "0");
        assert!(one.error.contains("Telefon 0 (5XX)"));
        let two = edit(LiveField::ProfilePhone, "0", "05");
        assert_eq!(two.value, "05");
        let no_zero = edit(LiveField::ProfilePhone, "", "5");
        assert_eq!(no_zero.value, "05");
        let three = edit(LiveField::ProfilePhone, "05", "053");
        assert_eq!(three.value, "053");
        let four = edit(LiveField::ProfilePhone, "053", "0532");
        assert_eq!(four.value, "0532");
        let five = edit(LiveField::ProfilePhone, "0532", "05321");
        assert_eq!(five.value, "0532 1");

        // Yerel: 0532 123 45 67 (progressive + paste + missing leading zero)
        for typed in ["05321234567", "5321234567", "0 (532) 123 45 67"] {
            let r = edit(LiveField::ProfilePhone, "", typed);
            assert_eq!(r.value, "0532 123 45 67");
            assert!(r.error.is_empty());
            assert_eq!(FormInputRules::phone_error(&r.value, false), None);
        }
        let progressive = edit(LiveField::ProfilePhone, "0532 123 45", "0532 123 45 6");
        assert_eq!(progressive.value, "0532 123 45 6");
        assert!(progressive.error.contains("Telefon 0 (5XX)"));

        // +90 ve 0090 formları
        let intl = edit(LiveField::PartyPhone, "", "+905321234567");
        assert_eq!(intl.value, "+90 532 123 45 67");
        assert!(intl.error.is_empty());
        assert_eq!(FormInputRules::phone_error(&intl.value, false), None);

        let zero_zero = edit(LiveField::GuardianPhone, "", "00905321234567");
        assert_eq!(zero_zero.value, "0090 532 123 45 67");
        assert!(zero_zero.error.is_empty());
        assert_eq!(FormInputRules::phone_error(&zero_zero.value, false), None);

        let plus_partial = edit(LiveField::ProfilePhone, "", "+9");
        assert_eq!(plus_partial.value, "+9");
        assert!(plus_partial.error.contains("Telefon 0 (5XX)"));

        let plus_bad = edit(LiveField::ProfilePhone, "+9", "+95");
        assert_eq!(plus_bad.value, "+9");
        assert!(!plus_bad.error.is_empty());

        let prefix_partial = edit(LiveField::ProfilePhone, "", "009");
        assert_eq!(prefix_partial.value, "009");
        assert!(prefix_partial.error.contains("Telefon 0 (5XX)"));

        // Silme ve fazla hane
        let back = edit(LiveField::ProfilePhone, "0532 123 45 67", "0532 123 45 6");
        assert_eq!(back.value, "0532 123 45 6");
        let back2 = edit(LiveField::ProfilePhone, "0532 123 45 6", "0532 123 45 ");
        assert_eq!(back2.value, "0532 123 45");

        let overlong = edit(LiveField::ProfilePhone, "0532 123 45 67", "0532 123 45 678");
        assert_eq!(overlong.value, "0532 123 45 67");
        assert!(overlong.error.is_empty());

        let letter = edit(LiveField::ProfilePhone, "0532", "0532a");
        assert_eq!(letter.value, "0532");
        assert!(letter.error.contains("Telefon 0 (5XX)"));

        let plus_late = edit(LiveField::ProfilePhone, "0532", "05+32");
        assert_eq!(plus_late.value, "0532");
        assert!(!plus_late.error.is_empty());

        let cleared = edit(LiveField::ProfilePhone, "0532", "");
        assert_eq!(cleared.value, "");
        assert!(cleared.error.is_empty());

        assert_eq!(format_phone_display("05321234567"), "0532 123 45 67");
        assert_eq!(format_phone_display("+905321234567"), "+90 532 123 45 67");
        assert_eq!(format_phone_display("0090 532 123 45 67"), "0090 532 123 45 67");
        assert_eq!(format_phone_display("0532"), "");
        assert_eq!(format_phone_display(""), "");
    }

    #[test]
    fn date_mask_inserts_dots_converts_iso_and_flags_impossible_dates() {
        let mut value = String::new();
        for ch in "16112026".chars() {
            let next = format!("{value}{ch}");
            value = edit(LiveField::CaseReportDate, &value, &next).value;
        }
        assert_eq!(value, "16.11.2026");

        let iso = edit(LiveField::CaseProcessStartDate, "", "2026-11-16");
        assert_eq!(iso.value, "16.11.2026");
        assert!(iso.error.is_empty());

        let partial = edit(LiveField::CaseProcessStartDate, "", "1");
        assert_eq!(partial.value, "1");
        assert!(partial.error.contains("Geçerli bir tarih"));

        let masked_partial = edit(LiveField::CaseProcessStartDate, "", "161");
        assert_eq!(masked_partial.value, "16.1");
        assert!(masked_partial.error.contains("Geçerli bir tarih"));

        let impossible = edit(LiveField::CaseProcessStartDate, "", "31022026");
        assert_eq!(impossible.value, "31.02.2026");
        assert!(impossible.error.contains("Geçerli bir tarih"));

        let future = edit(LiveField::PartyBirthDate, "", "01012099");
        assert_eq!(future.value, "01.01.2099");
        assert!(future.error.contains("gelecekte olamaz"));

        let past = edit(LiveField::PartyBirthDate, "", "16111990");
        assert_eq!(past.value, "16.11.1990");
        assert!(past.error.is_empty());

        let letter = edit(LiveField::CaseProcessStartDate, "16", "16a");
        assert_eq!(letter.value, "16");
        assert!(letter.error.contains("Tarih GG.AA.YYYY"));

        let back = edit(LiveField::CaseProcessStartDate, "16.11.2026", "16.11.202");
        assert_eq!(back.value, "16.11.202");
        assert!(back.error.contains("Geçerli bir tarih"));

        let cleared = edit(LiveField::CaseProcessStartDate, "16.11.2026", "");
        assert_eq!(cleared.value, "");
        assert!(cleared.error.is_empty());
    }
}

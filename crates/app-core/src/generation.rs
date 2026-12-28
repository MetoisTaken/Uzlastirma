//! Belge hazırlama, dönüştürme ve yayımlama aşamaları.

use std::sync::atomic::{AtomicBool, Ordering};

use uzlastirma_documents::{fit_offers, fit_reports, DocumentResult, PageFit, PdfConverter};
use uzlastirma_persistence::{CaseDocumentCommit, GenerationInputs};

use super::*;

#[derive(Debug, Clone, Copy)]
pub enum GenerationKind {
    Offers,
    Report,
    Additional,
    Extension,
    Supplementary,
}

#[derive(Debug, Clone, Copy)]
pub struct GenerationProgress {
    pub current: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct GenerationCancelled;

enum DocumentData {
    Offer(OfferRecipientTarget),
    Report { report: Report, parties: Vec<Party>, items: Vec<PerformanceItem> },
    Extension { second: bool, days: i32, reason: String },
    Supplementary {
        definition: SupplementaryDocumentDefinition,
        recipients: Vec<Party>,
        details: SupplementaryDetails,
    },
}

struct PlannedDocument {
    data: DocumentData,
    target: PathBuf,
    stamp: ContentStamp,
    prior: Option<GeneratedDocumentRecord>,
}

impl PlannedDocument {
    fn new(
        data: DocumentData,
        target: PathBuf,
        stamps: &HashMap<PathBuf, ContentStamp>,
        prior: Option<GeneratedDocumentRecord>,
    ) -> Self {
        let stamp = stamps.get(&target).cloned().unwrap_or_default();
        Self { data, target, stamp, prior }
    }
}

pub struct PreparedGeneration {
    kind: GenerationKind,
    base_dir: PathBuf,
    case: CaseFile,
    prior_case: Option<CaseFile>,
    folder: PathBuf,
    template: PathBuf,
    mediator: MediatorProfile,
    form_case: Vec<String>,
    form_report: Vec<String>,
    prior_report: Option<ReportDraft>,
    planned_report: Option<ReportDraft>,
    documents: Vec<PlannedDocument>,
    actions: Vec<String>,
}

struct StagedDocument {
    data: DocumentData,
    target: PathBuf,
    prior: Option<GeneratedDocumentRecord>,
    pending: PendingDocument,
    docx: PathBuf,
    pdf: Option<PathBuf>,
}

pub struct CompletedGeneration {
    plan: PreparedGeneration,
    staged: Vec<StagedDocument>,
    issues: DocumentIssues,
}

fn generation_stale_message(kind: GenerationKind) -> &'static str {
    match kind {
        GenerationKind::Offers => "Teklif üretim sırasında değişti. Belgeyi yeniden oluşturun.",
        GenerationKind::Report => "Rapor üretim sırasında değişti. Belgeyi yeniden oluşturun.",
        GenerationKind::Extension => "Ek süre üretim sırasında değişti. Belgeyi yeniden oluşturun.",
        _ => "Ek belge üretim sırasında değişti. Belgeyi yeniden oluşturun.",
    }
}

fn dedup_parties<'a>(parties: impl IntoIterator<Item = &'a Party>) -> Vec<Party> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for party in parties {
        if seen.insert(party.id) {
            result.push(party.clone());
        }
    }
    result
}

fn expected_parties_for_data(data: &DocumentData) -> (Vec<Party>, bool) {
    match data {
        DocumentData::Report { parties, .. } => (parties.clone(), true),
        DocumentData::Offer(target) => {
            let mut parties = Vec::new();
            parties.push(target.recipient.clone());
            if let Some(represented) = &target.represented_party {
                parties.push(represented.clone());
            }
            if let Some(client) = &target.attorney_client {
                parties.push(client.clone());
            }
            (dedup_parties(parties.iter()), false)
        }
        DocumentData::Supplementary { recipients, .. } => {
            (dedup_parties(recipients.iter()), false)
        }
        DocumentData::Extension { .. } => (Vec::new(), false),
    }
}

fn staged_party_snapshot(staged: &[StagedDocument]) -> (Vec<Party>, bool) {
    for document in staged {
        if let DocumentData::Report { parties, .. } = &document.data {
            return (parties.clone(), true);
        }
    }
    let mut all = Vec::new();
    let mut seen = HashSet::new();
    for document in staged {
        let (parties, _) = expected_parties_for_data(&document.data);
        for party in parties {
            if seen.insert(party.id) {
                all.push(party);
            }
        }
    }
    (all, false)
}

impl DocumentData {
    fn render(&self, plan: &PreparedGeneration, path: &Path) -> DocumentResult {
        let case = &plan.case;
        let mediator = &plan.mediator;
        let template = &plan.template;
        match self {
            Self::Offer(target) => DocxTemplateService::generate_offer(
                case, &target.recipient, mediator, template, path,
                target.represented_party.as_ref(), target.attorney_client.as_ref(),
            ),
            Self::Report { report, parties, items } => {
                DocxTemplateService::generate_report(case, report, parties, mediator, template, path, items)
            }
            Self::Extension { second, days, reason } => {
                DocxTemplateService::generate_extension_petition(case, mediator, *second, *days, reason, template, path)
            }
            Self::Supplementary { definition, recipients, details } => {
                DocxTemplateService::generate_supplementary(definition.doc_type, case, recipients, mediator, details, template, path)
            }
        }
    }

    fn kind_and_recipient(&self) -> (&'static str, Option<Uuid>) {
        match self {
            Self::Offer(target) => ("Teklif", Some(target.recipient.id)),
            Self::Report { .. } => ("Rapor", None),
            Self::Extension { second, .. } => {
                (if *second { ExtensionPetition::SECOND_KIND } else { ExtensionPetition::FIRST_KIND }, None)
            }
            Self::Supplementary { definition, recipients, .. } => {
                let recipient = definition.needs_party().then(|| recipients[0].id);
                (definition.kind, recipient)
            }
        }
    }
}

impl PreparedGeneration {
    /// Arka planda çalışır. Taslakları hazırlar ve PDF'leri bir alt süreçte üretir.
    pub fn run(
        mut self,
        cancelled: &AtomicBool,
        mut progress: impl FnMut(GenerationProgress),
    ) -> Result<CompletedGeneration, GenerationCancelled> {
        let mut staged = Vec::new();
        let mut issues = DocumentIssues::default();
        let documents = std::mem::take(&mut self.documents);
        let total = documents.len();
        for (index, document) in documents.into_iter().enumerate() {
            if cancelled.load(Ordering::Relaxed) {
                return Err(GenerationCancelled);
            }
            progress(GenerationProgress { current: index + 1, total });
            let pending = match PendingDocument::new(&document.target, document.stamp) {
                Ok(pending) => pending,
                Err(error) => {
                    crate::errors::log_failure(&self.base_dir, "Belge klasörü", &error);
                    let message = crate::errors::failure_message("Belge klasörü hazırlanamadı", &error);
                    issues.unpublished.push(format!("{}: {message}{}", display_name(&document.target), kept_note(&document.target)));
                    continue;
                }
            };
            let result = document.data.render(&self, &pending.staged_docx());
            if !result.succeeded {
                for error in &result.errors {
                    crate::errors::log_failure(&self.base_dir, "Word belgesi", error);
                }
                // Eski belgenin durumu burada, belge gerçekten varsa yazılır.
                let known = result.errors.iter().find_map(|error| crate::errors::explanation(error)).map(|text| {
                    [" Mevcut belge korundu.", " Önceki belge korundu.", " Önceki dilekçe korundu."]
                        .iter()
                        .fold(text, |text, ending| text.trim_end_matches(ending))
                        .to_string()
                });
                let advice = match self.kind {
                    GenerationKind::Extension => "Ek süre Word şablonunu kontrol edin.",
                    GenerationKind::Supplementary => "Word şablonundaki alanları kontrol edin.",
                    _ => "Şablonu kontrol edin.",
                };
                let detail = match self.kind {
                    GenerationKind::Offers => known.clone().filter(|text| text.starts_with("Vekil teklifi:")),
                    GenerationKind::Extension | GenerationKind::Supplementary => {
                        Some(known.as_ref().map_or(advice.to_string(), |text| format!("{text} {advice}")))
                    }
                    _ => None,
                };
                if let Some(detail) = detail {
                    self.actions.push(format!("{detail}{}", kept_note(&document.target)));
                } else {
                    issues.unpublished.push(format!(
                        "{}: {} {advice}{}",
                        display_name(&document.target),
                        known.as_deref().unwrap_or("Word belgesi oluşturulamadı."),
                        kept_note(&document.target),
                    ));
                }
                continue;
            }
            staged.push(StagedDocument {
                data: document.data,
                target: document.target,
                prior: document.prior,
                pending,
                docx: PathBuf::from(result.output_path),
                pdf: None,
            });
        }
        if matches!(self.kind, GenerationKind::Offers | GenerationKind::Report) {
            // Word belgesi ve PDF aynı taslaktan çıkar; ikisi de iki sayfaya iner.
            let drafts: Vec<PathBuf> = staged.iter().map(|document| document.docx.clone()).collect();
            let is_report = matches!(self.kind, GenerationKind::Report);
            let fits = if is_report { fit_reports(&drafts, cancelled) } else { fit_offers(&drafts, cancelled) };
            for (document, fit) in staged.iter().zip(fits) {
                match fit {
                    PageFit::Tightened if is_report => {
                        self.actions.push("Rapor iki sayfaya sığsın diye boşluklar daraltıldı.".to_string());
                    }
                    PageFit::TooLong if is_report => issues.warnings.push(
                        "Rapor iki sayfayı aşıyor; boşluklar daraltılınca da sığmadı. Sürecin anlatımını kısaltabilirsiniz.".to_string(),
                    ),
                    PageFit::TooLong => issues.warnings.push(format!(
                        "{}: form iki sayfayı aşıyor. Adresi veya suç bilgisini kısaltabilirsiniz.",
                        display_name(&document.target)
                    )),
                    PageFit::Fits | PageFit::Tightened | PageFit::Unknown => {}
                }
            }
        }
        let jobs: Vec<_> = staged.iter().map(|document| (document.docx.as_path(), document.pending.stage_dir())).collect();
        let pdfs = PdfConverter::default().convert_many(&jobs, cancelled);
        for (document, result) in staged.iter_mut().zip(pdfs) {
            document.pdf = result.output_path.map(PathBuf::from);
            for error in &result.errors {
                crate::errors::log_failure(&self.base_dir, "PDF dönüştürme", error);
            }
            issues.pdf.extend(result.errors);
            if !result.missing_fonts.is_empty() {
                issues.warnings.push(format!("PDF için şu yazı tipleri bulunamadı: {}.", result.missing_fonts.join(", ")));
            }
        }
        if cancelled.load(Ordering::Relaxed) {
            return Err(GenerationCancelled);
        }
        Ok(CompletedGeneration { plan: self, staged, issues })
    }
}

impl Controller {
    /// Arayüz iş parçacığında doğrular ve üretim için gereken verileri kopyalar.
    pub fn prepare_generation(&mut self, kind: GenerationKind) -> Option<PreparedGeneration> {
        if self.reject_closed_case() {
            return None;
        }
        // Kimliği olmayan dosyanın belgesi, sonradan kaydedilen dosyadan ayrı bir kayda bağlanırdı.
        if self.current_case.is_none() && !self.save_case() {
            return None;
        }
        match kind {
            GenerationKind::Offers => self.prepare_offers(),
            GenerationKind::Report => self.prepare_report(),
            GenerationKind::Extension => self.prepare_extension_petition(),
            GenerationKind::Supplementary => self.prepare_supplementary(),
            GenerationKind::Additional if self.additional_type_index == 0 => self.prepare_extension_petition(),
            GenerationKind::Additional => self.prepare_supplementary(),
        }
    }

    pub(super) fn generate_synchronously(&mut self, kind: GenerationKind) -> bool {
        let Some(plan) = self.prepare_generation(kind) else { return false };
        let cancelled = AtomicBool::new(false);
        let result = plan.run(&cancelled, |_| {});
        self.finish_generation(result, &cancelled)
    }

    #[allow(clippy::too_many_arguments)]
    fn generation_plan(
        &self,
        kind: GenerationKind,
        case: CaseFile,
        folder: PathBuf,
        template: PathBuf,
        mediator: MediatorProfile,
        prior_report: Option<ReportDraft>,
        documents: Vec<PlannedDocument>,
        actions: Vec<String>,
    ) -> PreparedGeneration {
        let prior_case = self.cases.iter().find(|stored| stored.id == case.id).cloned()
            .or_else(|| self.current_case.clone());
        let root = self.store.root();
        let base_dir = root.parent().unwrap_or(root).to_path_buf();
        PreparedGeneration {
            kind, base_dir, case, folder, template, mediator, documents, actions, prior_report,
            prior_case,
            form_case: self.capture_case(),
            form_report: self.capture_report(),
            planned_report: None,
        }
    }

    /// Arayüz iş parçacığında taslakları onaylanan dosyaya taşır ve kaydeder.
    pub fn finish_generation(
        &mut self,
        result: Result<CompletedGeneration, GenerationCancelled>,
        cancelled: &AtomicBool,
    ) -> bool {
        let Ok(CompletedGeneration { plan, staged, mut issues }) = result else {
            self.notify_kind(MessageKind::Warning, "Belge üretimi iptal edildi.");
            return false;
        };
        if cancelled.load(Ordering::Relaxed) {
            self.notify_kind(MessageKind::Warning, "Belge üretimi iptal edildi.");
            return false;
        }
        let mut actions = plan.actions.clone();
        let mut successful = 0;
        let mut pdf_count = 0;
        let mut summary = match plan.kind {
            GenerationKind::Offers => "Teklif oluşturulamadı.",
            GenerationKind::Report => "Rapor oluşturulamadı.",
            GenerationKind::Extension => "Dilekçe oluşturulamadı.",
            _ => "Ek belge oluşturulamadı.",
        }.to_string();
        let directory = plan.folder.to_string_lossy();
        if !staged.is_empty() {
            let (party_snapshots, all_parties) = staged_party_snapshot(&staged);
            let inputs = GenerationInputs {
                prior_case: plan.prior_case.as_ref(),
                expected_case: &plan.case,
                expected_profile: Some(&plan.mediator),
                expected_parties: &party_snapshots,
                all_parties,
            };
            let precheck = match self.store.generation_inputs_match(&inputs) {
                Ok(value) => value,
                Err(error) => {
                    self.fail("Belge verisi okuma", "Kayıtlar okunamadı. Belge oluşturulamadı", &error);
                    return false;
                }
            };
            if !precheck {
                let missing = plan.prior_case.is_some()
                    && matches!(self.store.load_case_by_id(plan.case.id), Ok(None));
                if missing {
                    issues.unpublished.push("Belgenin ait olduğu dosya artık bulunamıyor.".to_string());
                } else {
                    issues.unpublished.push(generation_stale_message(plan.kind).to_string());
                }
            } else {
                for mut document in staged {
                    if let Err(error) = document.pending.publish(&document.docx, document.pdf.as_deref()) {
                        crate::errors::log_failure(&plan.base_dir, "Belge yayımlama", &error);
                        issues.unpublished.push(failure_text(&document.target, document.pending.had_previous(), &error));
                        continue;
                    }
                    let name = match self.save_generated_document(&plan, &document, successful == 0) {
                        Ok(name) => name,
                        Err(error) => {
                            let had_previous = document.pending.had_previous();
                            let error = match document.pending.abort() {
                                Some(note) => format!("{error} {note}"),
                                None => error,
                            };
                            issues.unpublished.push(failure_text(&document.target, had_previous, &error));
                            continue;
                        }
                    };
                    successful += 1;
                    let has_pdf = document.pending.pdf().is_some();
                    pdf_count += usize::from(has_pdf);
                    issues.kept_pdfs.extend(document.pending.kept_pdf_name());
                    document.pending.commit();
                    if matches!(plan.kind, GenerationKind::Extension) {
                        actions.push("Ek süre dosyanın süre hesabına işlendi.".to_string());
                    }
                    if !matches!(plan.kind, GenerationKind::Offers) {
                        summary = format!("{name} {} oluşturuldu.", if has_pdf { "Word ve PDF" } else { "Word" });
                    }
                }
            }
        }
        if successful > 0 {
            if matches!(plan.kind, GenerationKind::Offers) {
                summary = format!("{successful} teklif Word belgesi ve {pdf_count} PDF oluşturuldu.");
            }
            self.reload_cases();
            if self.current_case.as_ref().is_some_and(|file| file.id == plan.case.id) {
                self.current_case = self.cases.iter().find(|case| case.id == plan.case.id).cloned();
                self.reload_outputs_from_store(&plan.case.id);
            }
        }
        self.publish_document_result(&summary, &issues, &directory, &actions);
        successful > 0
    }

    fn save_generated_document(
        &mut self,
        plan: &PreparedGeneration,
        document: &StagedDocument,
        first: bool,
    ) -> Result<&'static str, String> {
        let case_id = plan.case.id;
        let (kind, recipient) = document.data.kind_and_recipient();
        let saved = self.build_document_record(
            kind, recipient, &document.target, document.pending.pdf(), document.prior.as_ref(), case_id,
        );
        let current = self.current_case.as_ref().map(|case| case.id);
        match &document.data {
            DocumentData::Offer(target) => {
                let (party_snapshot, all_parties) = expected_parties_for_data(&document.data);
                let inputs = GenerationInputs {
                    prior_case: plan.prior_case.as_ref(),
                    expected_case: &plan.case,
                    expected_profile: Some(&plan.mediator),
                    expected_parties: &party_snapshot,
                    all_parties,
                };
                let case_update = if first { Some(&plan.case) } else { None };
                let report_update = if first { plan.planned_report.as_ref() } else { None };
                let party = &target.recipient;
                let saved_result = self.store.save_offer_generation_document_checked(
                    &inputs,
                    case_update,
                    plan.prior_report.as_ref(),
                    report_update,
                    &saved,
                    party.id,
                    party.role_code,
                );
                let commit = self.storage("Teklif kaydetme", "Teklif kaydedilemedi", saved_result)?;
                if commit.case_saved && current == Some(case_id) {
                    self.mark_generated_case_fields(plan, &plan.case);
                }
                if let Some(planned) = report_update {
                    if current == Some(case_id) {
                        self.apply_report_commit(plan, planned, commit.report.as_ref(), commit.report_saved);
                    }
                }
                Ok("Teklif")
            }
            DocumentData::Report { .. } => {
                let planned = plan
                    .planned_report
                    .as_ref()
                    .ok_or_else(|| "Rapor taslağı hazırlanamadı.".to_string())?;
                let (party_snapshot, all_parties) = expected_parties_for_data(&document.data);
                let inputs = GenerationInputs {
                    prior_case: plan.prior_case.as_ref(),
                    expected_case: &plan.case,
                    expected_profile: Some(&plan.mediator),
                    expected_parties: &party_snapshot,
                    all_parties,
                };
                let saved_draft = self.store.save_report_generation_document_checked(
                    &inputs,
                    plan.prior_report.as_ref(),
                    planned,
                    &saved,
                );
                let commit = self.storage("Rapor kaydetme", "Rapor kaydedilemedi", saved_draft)?;
                if current == Some(case_id) {
                    self.current_case = Some(commit.case.clone());
                    self.case_folder_path = plan.folder.to_string_lossy().into_owned();
                    self.mark_generated_case_fields(plan, &commit.case);
                    self.apply_report_commit(plan, planned, Some(&commit.report), true);
                }
                Ok("Uzlaştırma raporu")
            }
            DocumentData::Extension { second, .. } => {
                if *second && !ExtensionPetition::has_recorded_first(Some(&plan.case)) {
                    return Err(ExtensionPetition::FIRST_REQUIRED.to_string());
                }
                let inputs = GenerationInputs {
                    prior_case: plan.prior_case.as_ref(),
                    expected_case: &plan.case,
                    expected_profile: Some(&plan.mediator),
                    expected_parties: &[],
                    all_parties: false,
                };
                let saved_result = self.store.save_generated_case_document(
                    &inputs,
                    plan.prior_report.as_ref(),
                    plan.planned_report.as_ref(),
                    &saved,
                );
                let commit = self.storage("Belge kaydetme", "Belge kaydedilemedi", saved_result)?;
                self.apply_case_document_commit(plan, &commit);
                Ok(if *second { "İkinci ek süre dilekçesi" } else { "Birinci ek süre dilekçesi" })
            }
            DocumentData::Supplementary { definition, .. } => {
                let (party_snapshot, all_parties) = expected_parties_for_data(&document.data);
                let inputs = GenerationInputs {
                    prior_case: plan.prior_case.as_ref(),
                    expected_case: &plan.case,
                    expected_profile: Some(&plan.mediator),
                    expected_parties: &party_snapshot,
                    all_parties,
                };
                let saved_result = self.store.save_generated_case_document(
                    &inputs,
                    plan.prior_report.as_ref(),
                    plan.planned_report.as_ref(),
                    &saved,
                );
                let commit = self.storage("Belge kaydetme", "Belge kaydedilemedi", saved_result)?;
                self.apply_case_document_commit(plan, &commit);
                Ok(definition.label)
            }
        }
    }

    fn apply_report_commit(
        &mut self,
        plan: &PreparedGeneration,
        planned: &ReportDraft,
        actual: Option<&ReportDraft>,
        report_saved: bool,
    ) {
        let Some(actual) = actual else { return };
        if report_saved {
            let same_form = self.capture_report() == plan.form_report
                && self.report_items == planned.items;
            if same_form {
                self.report_form.type_index = actual.report.report_type as usize;
                self.report_items = actual.items.clone();
                self.mark_report_saved();
            }
        }
        self.report = Some(actual.report.clone());
    }

    fn apply_case_document_commit(&mut self, plan: &PreparedGeneration, commit: &CaseDocumentCommit) {
        if !self.current_case.as_ref().is_some_and(|current| current.id == commit.case.id) {
            return;
        }
        self.current_case = Some(commit.case.clone());
        self.case_folder_path = plan.folder.to_string_lossy().into_owned();
        self.mark_generated_case_fields(plan, &commit.case);
        if let Some(planned) = plan.planned_report.as_ref() {
            self.apply_report_commit(plan, planned, commit.report.as_ref(), commit.report_saved);
        }
    }

    fn mark_generated_case_fields(&mut self, plan: &PreparedGeneration, file: &CaseFile) {
        if self.capture_case() == plan.form_case {
            self.editor_baseline.case = self.capture_case();
        }
        // Kullanıcı bunları elle değiştiremez. Eski kalsalardı sonraki kayıt verilen ek süreyi silerdi.
        self.case_form.extension1_enabled = file.extension1_enabled;
        self.case_form.extension2_enabled = file.extension2_enabled;
        self.editor_baseline.extensions = self.saved_extensions(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller(root: &Path) -> Controller {
        let store = Arc::new(Store::new(root.join("Veriler"), root.join("Dosyalar")).unwrap());
        let templates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
        let mut controller = Controller::new(store, templates);
        controller.profile_form.full_name = "Ayşe Uzlaştırmacı".into();
        controller.profile_form.tc_kimlik_no = "01234567890".into();
        controller.profile_form.registry_no = "12345".into();
        assert!(controller.save_profile(), "{}", controller.message);
        controller
    }

    fn new_case(controller: &mut Controller, number: &str) -> Uuid {
        controller.new_case();
        controller.case_form.agency_name = "Küçükçekmece".into();
        controller.case_form.conciliation_no = number.into();
        controller.case_form.investigation_no = "2026/100".into();
        controller.case_form.offense_summary = "Örnek suç".into();
        controller.case_form.process_start_date_text = "11.11.2026".into();
        assert!(controller.save_case(), "{}", controller.message);
        controller.current_case.as_ref().unwrap().id
    }

    fn draft_extension(controller: &mut Controller) -> PreparedGeneration {
        controller.set_petition_reason("Örnek gerekçe");
        controller.prepare_generation(GenerationKind::Extension).unwrap_or_else(|| panic!("{}", controller.message))
    }

    #[test]
    fn publishes_to_the_original_case_after_the_editor_switches() {
        let temp = tempfile::tempdir().unwrap();
        let mut controller = controller(temp.path());
        let first = new_case(&mut controller, "2026/11");
        let plan = draft_extension(&mut controller);
        assert!(controller.store.list_documents(first).unwrap().is_empty());
        let other = new_case(&mut controller, "2026/12");
        controller.case_form.offense_summary = "İkinci dosyada henüz kaydedilmedi".into();
        let result = std::thread::spawn(move || plan.run(&AtomicBool::new(false), |progress| {
            assert_eq!((progress.current, progress.total), (1, 1));
        })).join().unwrap();
        assert!(controller.finish_generation(result, &AtomicBool::new(false)), "{}", controller.message);
        let files = controller.store.list_documents(first).unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].pdf_path.as_ref().is_some_and(|path| Path::new(path).is_file()));
        assert_eq!(controller.current_case.as_ref().unwrap().id, other);
        assert_eq!(controller.case_form.offense_summary, "İkinci dosyada henüz kaydedilmedi");
        assert!(controller.store.list_documents(other).unwrap().is_empty());
        assert!(controller.has_unsaved_work());
    }

    #[test]
    fn cancelling_after_conversion_keeps_the_published_files_and_the_draft() {
        let temp = tempfile::tempdir().unwrap();
        let mut controller = controller(temp.path());
        let case_id = new_case(&mut controller, "2026/11");
        let first = draft_extension(&mut controller);
        let cancelled = AtomicBool::new(false);
        assert!(controller.finish_generation(first.run(&cancelled, |_| {}), &cancelled));
        let records = controller.store.list_documents(case_id).unwrap();
        let docx = Path::new(&records[0].docx_path);
        let pdf = Path::new(records[0].pdf_path.as_ref().unwrap());
        let original = (fs::read(docx).unwrap(), fs::read(pdf).unwrap());

        controller.confirm_overwrite = true;
        controller.set_petition_reason("Üretim başlayınca yazılan taslak");
        let plan = controller.prepare_generation(GenerationKind::Extension).unwrap();
        let result = plan.run(&cancelled, |_| {});
        assert!(result.is_ok());
        controller.set_petition_reason("Üretimden sonra yazılan taslak");
        cancelled.store(true, Ordering::Relaxed);
        assert!(!controller.finish_generation(result, &cancelled));
        assert_eq!((fs::read(docx).unwrap(), fs::read(pdf).unwrap()), original);
        assert_eq!(controller.store.list_documents(case_id).unwrap(), records);
        assert_eq!(controller.petition_reason(), "Üretimden sonra yazılan taslak");
        assert!(controller.has_unsaved_work());
        assert_eq!(fs::read_dir(docx.parent().unwrap()).unwrap().count(), 2);
    }

    #[test]
    fn editing_same_case_during_background_generation_keeps_edits_and_unsaved_state() {
        let temp = tempfile::tempdir().unwrap();
        let mut controller = controller(temp.path());
        let case_id = new_case(&mut controller, "2026/15");
        controller.reset_party_form();
        controller.party_form.first_name = "Ali".into();
        controller.party_form.last_name = "Kaya".into();
        controller.party_form.tc_kimlik_no = "10000000008".into();
        assert!(controller.add_party(), "{}", controller.message);
        controller.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
        controller.case_form.report_date_text = "19.11.2026".into();
        controller.case_form.report_place = "Küçükçekmece".into();
        controller.report_form.narrative = "İlk anlatım".into();

        let plan = controller
            .prepare_generation(GenerationKind::Report)
            .unwrap_or_else(|| panic!("{}", controller.message));
        controller.case_form.offense_summary = "Üretim sürerken değiştirilen suç".into();
        controller.report_form.narrative = "Üretim sürerken değiştirilen anlatım".into();

        let cancelled = AtomicBool::new(false);
        let result = std::thread::spawn(move || plan.run(&AtomicBool::new(false), |_| {}))
            .join()
            .unwrap();
        assert!(controller.finish_generation(result, &cancelled), "{}", controller.message);
        assert_eq!(controller.current_case.as_ref().unwrap().id, case_id);
        assert_eq!(controller.case_form.offense_summary, "Üretim sürerken değiştirilen suç");
        assert_eq!(controller.report_form.narrative, "Üretim sürerken değiştirilen anlatım");
        assert!(controller.has_unsaved_work());
        let docs = controller.store.list_documents(case_id).unwrap();
        assert_eq!(docs.len(), 1);
        assert!(docs[0].pdf_path.as_ref().is_some_and(|path| Path::new(path).is_file()));
    }

    #[test]
    fn multi_offer_generation_reports_progress_and_handles_mid_run_cancellation() {
        let temp = tempfile::tempdir().unwrap();
        let mut controller = controller(temp.path());
        let case_id = new_case(&mut controller, "2026/16");
        for (first, last, tc) in [
            ("Deniz", "Kaya", "10000000008"),
            ("Ece", "Demir", "10000000016"),
            ("Can", "Yılmaz", "10000000024"),
        ] {
            controller.reset_party_form();
            controller.party_form.first_name = first.into();
            controller.party_form.last_name = last.into();
            controller.party_form.tc_kimlik_no = tc.into();
            assert!(controller.add_party(), "{}", controller.message);
        }

        let plan = controller
            .prepare_generation(GenerationKind::Offers)
            .unwrap_or_else(|| panic!("{}", controller.message));
        let (result, steps) = std::thread::spawn(move || {
            let mut steps = Vec::new();
            let outcome = plan.run(&AtomicBool::new(false), |progress| {
                steps.push((progress.current, progress.total));
            });
            (outcome, steps)
        })
        .join()
        .unwrap();
        assert_eq!(steps, vec![(1, 3), (2, 3), (3, 3)]);
        assert!(controller.finish_generation(result, &AtomicBool::new(false)), "{}", controller.message);
        let docs = controller.store.list_documents(case_id).unwrap();
        assert_eq!(docs.len(), 3);
        let originals: Vec<(PathBuf, Vec<u8>, Vec<u8>)> = docs
            .iter()
            .map(|doc| {
                let docx = PathBuf::from(&doc.docx_path);
                let pdf = PathBuf::from(doc.pdf_path.as_ref().unwrap());
                (docx.clone(), fs::read(&docx).unwrap(), fs::read(&pdf).unwrap())
            })
            .collect();

        // İkinci üretim yarıda iptal edilince taslak klasörleri silinir, eski belgeler kalır.
        controller.confirm_overwrite = true;
        let plan = controller.prepare_generation(GenerationKind::Offers).unwrap();
        let cancelled = AtomicBool::new(false);
        let cancelled_result = plan.run(&cancelled, |progress| {
            if progress.current == 2 {
                cancelled.store(true, Ordering::Relaxed);
            }
        });
        assert!(cancelled_result.is_err());
        assert!(!controller.finish_generation(cancelled_result, &cancelled));
        for (docx, docx_bytes, pdf_bytes) in &originals {
            assert_eq!(&fs::read(docx).unwrap(), docx_bytes);
            assert_eq!(&fs::read(docx.with_extension("pdf")).unwrap(), pdf_bytes);
        }
        let folder = originals[0].0.parent().unwrap();
        let leftovers = fs::read_dir(folder)
            .unwrap()
            .filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().starts_with('.'))
            .count();
        assert_eq!(leftovers, 0);
    }
}

impl Controller {
    fn find_template(&self, name: &str) -> PathBuf {
        self.templates_dir.join(name)
    }

    fn path_key(path: &str) -> String {
        let normalized = path.replace('/', "\\");
        if cfg!(windows) {
            normalized.to_lowercase()
        } else {
            normalized
        }
    }

    fn path_key_of(path: &Path) -> String {
        Self::path_key(&path.to_string_lossy())
    }

    fn used_document_paths(&self) -> HashSet<String> {
        let mut used = HashSet::with_capacity(self.documents.len() * 2);
        for record in &self.documents {
            used.insert(Self::path_key(&record.docx_path));
            if let Some(pdf) = record.pdf_path.as_deref() {
                used.insert(Self::path_key(pdf));
            }
        }
        used
    }

    fn allocate_word_path(
        &self,
        case_folder: &Path,
        folder_kind: &str,
        file_stem: &str,
        prior: Option<&str>,
        used: &HashSet<String>,
        claimed: &mut HashSet<String>,
    ) -> PathBuf {
        let folder = case_folder.join(folder_kind);
        if let Some(prior) = prior {
            let prior_path = PathBuf::from(prior);
            if prior_path.starts_with(case_folder)
                && prior_path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("docx")).unwrap_or(false)
                && prior_path.is_file()
            {
                claimed.insert(Self::path_key_of(&prior_path));
                claimed.insert(Self::path_key_of(&prior_path.with_extension("pdf")));
                return prior_path;
            }
        }
        for suffix in 1..=10_000 {
            let name = if suffix == 1 {
                format!("{file_stem}.docx")
            } else {
                format!("{file_stem}-{suffix}.docx")
            };
            let candidate = folder.join(name);
            let pdf = candidate.with_extension("pdf");
            let candidate_key = Self::path_key_of(&candidate);
            let pdf_key = Self::path_key_of(&pdf);
            let in_use = used.contains(&candidate_key)
                || used.contains(&pdf_key)
                || claimed.contains(&candidate_key)
                || claimed.contains(&pdf_key);
            if !in_use && !candidate.exists() && !pdf.exists() {
                claimed.insert(candidate_key);
                claimed.insert(pdf_key);
                return candidate;
            }
        }
        folder.join(format!("{file_stem}-{}.docx", Uuid::new_v4().simple()))
    }

    fn offer_name_part(name: &str, fallback: &str) -> String {
        let mut result = String::new();
        for ch in name.trim().chars() {
            if ch.is_control() || ch.is_whitespace() || "<>:\"/\\|?*.-".contains(ch) {
                if !result.is_empty() && !result.ends_with('-') {
                    result.push('-');
                }
            } else {
                if result.chars().count() >= 64 {
                    break;
                }
                result.push(ch);
            }
        }
        let trimmed = result.trim_matches('-').to_string();
        if trimmed.is_empty() {
            fallback.to_string()
        } else {
            trimmed
        }
    }

    /// Resets per-run generation state and returns whether overwrite was pre-confirmed.
    fn begin_document_generation(&mut self) -> bool {
        self.overwrite_prompt = None;
        self.last_document_result = None;
        self.document_result_folder = None;
        let confirmed = std::mem::take(&mut self.confirm_overwrite);
        if !confirmed {
            self.overwrite_stamps = None;
        }
        confirmed
    }

    /// Existing DOCX/PDF outputs among the planned targets, as display names.
    fn existing_output_names(targets: &[PathBuf]) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for target in targets {
            for path in [target.clone(), target.with_extension("pdf")] {
                if path.is_file() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if !names.iter().any(|existing| existing == name) {
                            names.push(name.to_string());
                        }
                    }
                }
            }
        }
        names
    }

    /// Blocks generation when an existing document would be overwritten without confirmation.
    /// Returns the approved content of every target; publishing refuses a target that changed since.
    fn allow_overwrite(&mut self, targets: &[PathBuf], confirmed: bool) -> Option<HashMap<PathBuf, ContentStamp>> {
        let current: HashMap<PathBuf, ContentStamp> =
            targets.iter().map(|target| (target.clone(), content_stamp(target))).collect();
        let approved = self.overwrite_stamps.take();
        let names = Self::existing_output_names(targets);
        if names.is_empty() {
            return Some(current);
        }
        if confirmed {
            return Some(match approved {
                Some(approved) if targets.iter().all(|target| approved.contains_key(target)) => approved,
                _ => current,
            });
        }
        self.overwrite_stamps = Some(current);
        self.overwrite_prompt = Some(format!(
            "Belge zaten var: {}. Üzerine yazılsın mı?",
            names.join(", ")
        ));
        self.clear_message();
        None
    }

    fn publish_document_result(
        &mut self,
        summary: &str,
        issues: &DocumentIssues,
        directory: &str,
        actions: &[String],
    ) {
        let mut logged: Vec<&String> = Vec::new();
        for line in issues.unpublished.iter().chain(&issues.pdf).chain(&issues.warnings).chain(actions) {
            if !line.trim().is_empty() && !logged.contains(&line) {
                logged.push(line);
            }
        }
        if !logged.is_empty() && !directory.is_empty() {
            let log = Path::new(directory).join("Belge_Uretim_Ayrintilari.txt");
            if reject_links(&log).is_ok() {
                let text: Vec<&str> = logged.iter().map(|line| line.as_str()).collect();
                let _ = fs::write(&log, text.join("\r\n"));
            }
        }
        let note = issues.note();
        let mut text = summary.to_string();
        if !actions.is_empty() {
            let mut unique = Vec::new();
            for action in actions {
                if !unique.contains(action) {
                    unique.push(action.clone());
                }
            }
            text.push('\n');
            text.push_str(&unique.join("\n"));
        }
        text.push_str(&note);
        self.last_document_result = Some(text.clone());
        self.document_result_folder = if !directory.is_empty() && Path::new(directory).is_dir() {
            Some(directory.to_string())
        } else {
            None
        };
        let kind = if summary.contains("oluşturulamadı") || summary.contains("güncellenemedi") {
            MessageKind::Error
        } else if !issues.unpublished.is_empty() || !issues.pdf.is_empty() {
            MessageKind::Warning
        } else {
            MessageKind::Success
        };
        self.notify_kind(kind, text);
    }

    /// Okuma hatasını "kayıt yok" gibi göstermek yerine bildirir.
    fn read_or_report<T>(&mut self, result: Result<T, String>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.fail("Belge verisi okuma", "Kayıtlar okunamadı. Belge oluşturulamadı", &error);
                None
            }
        }
    }

    fn build_document_record(
        &self,
        kind: &str,
        recipient: Option<Uuid>,
        docx: &Path,
        pdf: Option<&Path>,
        prior: Option<&GeneratedDocumentRecord>,
        case_id: Uuid,
    ) -> GeneratedDocumentRecord {
        GeneratedDocumentRecord {
            id: prior.map(|p| p.id).unwrap_or_else(Uuid::new_v4),
            case_id,
            recipient_party_id: recipient,
            kind: kind.to_string(),
            docx_path: docx.to_string_lossy().to_string(),
            pdf_path: pdf.map(|p| p.to_string_lossy().to_string()),
            docx_sha256: sha256_file(docx).unwrap_or_default(),
            pdf_sha256: pdf.and_then(|p| sha256_file(p).ok()),
            created_at: prior.map(|p| p.created_at).unwrap_or_else(Utc::now),
        }
    }

    fn reload_outputs_from_store(&mut self, case_id: &Uuid) {
        if let Err(error) = self.store.list_offers(*case_id).and_then(|offers| {
            self.offers = offers;
            Ok(())
        }) {
            self.log_failure("Teklif okuma", &error);
        }
        match self.store.list_documents(*case_id) {
            Ok(documents) => self.documents = documents,
            Err(error) => self.log_failure("Belgeleri okuma", &error),
        }
        self.refresh_outputs();
    }

    fn report_from_form(&self, case: &CaseFile) -> Report {
        Report {
            id: self.report.as_ref().map(|r| r.id).unwrap_or_else(Uuid::new_v4),
            case_id: case.id,
            report_type: self.resolved_report_type(),
            narrative: self.report_form.narrative.trim().to_string(),
            result: case.result.clone(),
            report_date: case.report_date,
            report_place: case.report_place.clone(),
            docx_path: self.report.as_ref().and_then(|r| r.docx_path.clone()),
            pdf_path: self.report.as_ref().and_then(|r| r.pdf_path.clone()),
        }
    }

    fn validate_report_for_generation(&mut self) -> bool {
        let checks: Vec<_> = self.required_report_inputs().iter().map(|input| input.check()).collect();
        if !self.validate(4, &checks) {
            return false;
        }
        if self.report_form.narrative.trim().is_empty() {
            self.validation_failure(4, "Narrative", "Rapor metnini girin.".into());
            return false;
        }
        true
    }

    fn generation_folder(&mut self, case: &CaseFile) -> Option<PathBuf> {
        match self.store.case_folder(case.id, Some(&case.conciliation_no)) {
            Ok(folder) => Some(folder),
            Err(error) => {
                self.fail("Dosya klasörü", "Dosya klasörü hazırlanamadı", &error);
                None
            }
        }
    }

    fn prepare_offers(&mut self) -> Option<PreparedGeneration> {
        let overwrite_confirmed = self.begin_document_generation();
        let case = self.build_case(0)?;
        let Some(mediator) = self.read_or_report(self.store.load_profile()) else {
            return None;
        };
        let Some(mediator) = mediator else {
            self.notify_kind(MessageKind::Warning, "Teklif için uzlaştırmacı ve en az bir teklif alıcısı gereklidir.");
            return None;
        };
        let Some(parties) = self.read_or_report(self.store.list_parties(case.id)) else {
            return None;
        };
        let recipients = LegalRepresentation::select_offer_recipients(case.id, &parties, true);
        if recipients.is_empty() {
            self.notify_kind(MessageKind::Warning, "Teklif için uzlaştırmacı ve en az bir teklif alıcısı gereklidir.");
            return None;
        }
        let Some(offers) = self.read_or_report(self.store.list_offers(case.id)) else {
            return None;
        };
        let Some(history) = self.read_or_report(self.store.list_documents(case.id)) else {
            return None;
        };
        let template = self.find_template("Uzlastirma_Teklif_Formu_Sablon.docx");
        let case_folder = self.generation_folder(&case)?;
        // Tek geçişli indeksler: her alıcı için en son teklif ve en yeni teklif belgesi.
        // Seçim sırası önceki `max_by_key((updated_at, created_at))` ve ilk `find` ile aynıdır.
        let mut latest_offers: HashMap<Uuid, usize> = HashMap::with_capacity(offers.len());
        for (index, offer) in offers.iter().enumerate() {
            if offer.case_id != case.id {
                continue;
            }
            let replace = match latest_offers.get(&offer.recipient_party_id) {
                Some(&current) => {
                    let best = &offers[current];
                    (offer.updated_at, offer.created_at) >= (best.updated_at, best.created_at)
                }
                None => true,
            };
            if replace {
                latest_offers.insert(offer.recipient_party_id, index);
            }
        }
        let mut prior_documents: HashMap<Uuid, usize> = HashMap::with_capacity(history.len());
        for (index, record) in history.iter().enumerate() {
            if record.case_id != case.id || record.kind != "Teklif" {
                continue;
            }
            if let Some(recipient) = record.recipient_party_id {
                prior_documents.entry(recipient).or_insert(index);
            }
        }
        let mut actions: Vec<String> = Vec::new();
        let mut planned: Vec<(OfferRecipientTarget, Option<usize>, PathBuf)> = Vec::with_capacity(recipients.len());
        let used_paths = self.used_document_paths();
        let mut claimed: HashSet<String> = HashSet::with_capacity(recipients.len() * 2);
        for target_info in recipients {
            let party = &target_info.recipient;
            let prior_offer = latest_offers.get(&party.id).map(|&index| &offers[index]);
            let prior_record_index = prior_documents.get(&party.id).copied();
            let prior_record = prior_record_index.map(|index| &history[index]);
            if party.role_code == PartyRoleCode::Vekil {
                if let Some(problem) = AttorneyRepresentation::offer_error(party, target_info.attorney_client.as_ref()) {
                    actions.push(problem);
                    continue;
                }
            }
            let target = self.allocate_word_path(
                &case_folder,
                "Teklifler",
                &format!(
                    "Teklif-Formu-{}-{}",
                    Self::offer_name_part(&party.first_name, "Taraf"),
                    Self::offer_name_part(&party.last_name, "Soyadı")
                ),
                prior_offer
                    .and_then(|o| o.docx_path.as_deref())
                    .or(prior_record.map(|r| r.docx_path.as_str())),
                &used_paths,
                &mut claimed,
            );
            let target = if !target.starts_with(&case_folder) { return None; } else { target };
            planned.push((target_info, prior_record_index, target));
        }
        let planned_targets: Vec<PathBuf> = planned.iter().map(|(_, _, target)| target.clone()).collect();
        let Some(stamps) = self.allow_overwrite(&planned_targets, overwrite_confirmed) else {
            return None;
        };
        let documents = planned.into_iter().map(|(recipient, prior_index, target)| {
            let prior = prior_index.map(|index| history[index].clone());
            PlannedDocument::new(DocumentData::Offer(recipient), target, &stamps, prior)
        }).collect();
        let report = self.report_from_form(&case);
        let planned_report = self
            .report_draft_should_persist(&report)
            .then(|| ReportDraft { report, items: self.report_items.clone() });
        let prior_report = if planned_report.is_some() {
            self.read_or_report(self.store.load_report(case.id))?
        } else {
            None
        };
        let mut plan = self.generation_plan(GenerationKind::Offers, case, case_folder, template, mediator, prior_report, documents, actions);
        plan.planned_report = planned_report;
        Some(plan)
    }

    fn prepare_report(&mut self) -> Option<PreparedGeneration> {
        let overwrite_confirmed = self.begin_document_generation();
        if !self.validate_case_fields() || !self.validate_report_for_generation() {
            return None;
        }
        let case = self.build_case(0)?;
        let report = self.report_from_form(&case);
        let Some(mediator) = self.read_or_report(self.store.load_profile()) else {
            return None;
        };
        let Some(mediator) = mediator else {
            self.notify_kind(MessageKind::Warning, "Rapor için uzlaştırmacı ve en az bir taraf gereklidir.");
            return None;
        };
        let Some(parties) = self.read_or_report(self.store.list_parties(case.id)) else {
            return None;
        };
        if parties.is_empty() {
            self.notify_kind(MessageKind::Warning, "Rapor için uzlaştırmacı ve en az bir taraf gereklidir.");
            return None;
        }
        let template = self.find_template("Uzlastirma_Raporu_Sablon.docx");
        let folder = self.generation_folder(&case)?;
        let used_paths = self.used_document_paths();
        let target = self.allocate_word_path(
            &folder,
            "Rapor",
            "Uzlastirma_Raporu",
            report.docx_path.as_deref(),
            &used_paths,
            &mut HashSet::new(),
        );
        let Some(stamps) = self.allow_overwrite(std::slice::from_ref(&target), overwrite_confirmed) else {
            return None;
        };
        let prior_record = self
            .documents
            .iter()
            .find(|d| d.kind == "Rapor" && d.recipient_party_id.is_none())
            .cloned();
        let prior_report = self.read_or_report(self.store.load_report(case.id))?;
        let planned_report = ReportDraft { report: report.clone(), items: self.report_items.clone() };
        let output_items = if report.report_type.includes_performance() {
            self.report_items.clone()
        } else {
            Vec::new()
        };
        let mut actions = Vec::new();
        if !report.report_type.includes_performance() {
            let omitted = performance_item_lines(&self.report_items).len();
            if omitted > 0 {
                actions.push(format!(
                    "Seçilen sonuç edim içermediği için kayıtlı {omitted} edim rapora eklenmedi; kayıtlar silinmedi."
                ));
            }
        }
        let data = DocumentData::Report { report, parties, items: output_items };
        let document = PlannedDocument::new(data, target, &stamps, prior_record);
        let mut plan = self.generation_plan(GenerationKind::Report, case, folder, template, mediator, prior_report, vec![document], actions);
        plan.planned_report = Some(planned_report);
        Some(plan)
    }

    fn prepare_extension_petition(&mut self) -> Option<PreparedGeneration> {
        let overwrite_confirmed = self.begin_document_generation();
        let second = self.petition_type_index == 1;
        if second && !ExtensionPetition::has_recorded_first(self.current_case.as_ref()) {
            self.publish_document_result("Dilekçe oluşturulamadı.", &DocumentIssues::default(), "", &[ExtensionPetition::FIRST_REQUIRED.to_string()]);
            return None;
        }
        let days_text = self.petition_days_text();
        let Some(days) = FormInputRules::parse_extension_days(&days_text) else {
            self.publish_document_result(
                "Dilekçe oluşturulamadı.",
                &DocumentIssues::default(),
                "",
                &["Ek süre 1-20 gün arasında olmalıdır.".to_string()],
            );
            return None;
        };
        let reason = self.petition_reason();
        if reason.trim().is_empty() {
            self.publish_document_result(
                "Dilekçe oluşturulamadı.",
                &DocumentIssues::default(),
                "",
                &["Ek süre talebinin gerekçesini yazın.".to_string()],
            );
            return None;
        }
        self.pending_record_extension = if second { 2 } else { 1 };
        let build_result = self.build_case(self.pending_record_extension);
        self.pending_record_extension = 0;
        let Some(file) = build_result else {
            return None;
        };
        if let Err(validation) = ExtensionPetition::validate(&file, second, days, reason.trim()) {
            self.publish_document_result("Dilekçe oluşturulamadı.", &DocumentIssues::default(), "", &[validation]);
            return None;
        }
        let Some(mediator) = self.read_or_report(self.store.load_profile()) else {
            return None;
        };
        let Some(mediator) = mediator else {
            self.notify_kind(MessageKind::Warning, "Önce uzlaştırmacı profilini kaydedin.");
            return None;
        };
        let folder = self.generation_folder(&file)?;
        let kind = if second { ExtensionPetition::SECOND_KIND } else { ExtensionPetition::FIRST_KIND };
        let file_name = if second { "2-Ek-Sure-Talep-Dilekcesi.docx" } else { "1-Ek-Sure-Talep-Dilekcesi.docx" };
        let prior = self
            .documents
            .iter()
            .find(|d| d.kind == kind && d.recipient_party_id.is_none())
            .cloned();
        let target = match prior.as_ref().and_then(|d| {
            let p = PathBuf::from(&d.docx_path);
            p.starts_with(folder.join(ExtensionPetition::FOLDER)).then_some(p)
        }) {
            Some(path) if path.is_file() => path,
            _ => folder.join(ExtensionPetition::FOLDER).join(file_name),
        };
        let Some(stamps) = self.allow_overwrite(std::slice::from_ref(&target), overwrite_confirmed) else {
            return None;
        };
        let data = DocumentData::Extension { second, days, reason: reason.trim().to_string() };
        let document = PlannedDocument::new(data, target, &stamps, prior);
        let template = self.find_template(ExtensionPetition::TEMPLATE);
        let report = self.report_from_form(&file);
        let planned_report = self
            .report_draft_should_persist(&report)
            .then(|| ReportDraft { report, items: self.report_items.clone() });
        let prior_report = if planned_report.is_some() {
            self.read_or_report(self.store.load_report(file.id))?
        } else {
            None
        };
        let mut plan = self.generation_plan(GenerationKind::Extension, file, folder, template, mediator, prior_report, vec![document], Vec::new());
        plan.planned_report = planned_report;
        Some(plan)
    }

    fn prepare_supplementary(&mut self) -> Option<PreparedGeneration> {
        let overwrite_confirmed = self.begin_document_generation();
        let definition = SupplementaryDocuments::definition(self.current_supplementary_type());
        let Some(file) = self.build_case(0) else {
            return None;
        };
        let Some(mediator) = self.read_or_report(self.store.load_profile()) else {
            return None;
        };
        let Some(parties_all) = self.read_or_report(self.store.list_parties(file.id)) else {
            return None;
        };
        let selected_party = if definition.needs_party() {
            parties_all
                .iter()
                .find(|p| Some(p.id) == self.supplementary_party_id)
                .cloned()
        } else {
            None
        };
        let recipients: Vec<Party> = if definition.needs_party() {
            match selected_party.clone() {
                Some(party) => vec![party],
                None => {
                    self.publish_document_result("Ek belge oluşturulamadı.", &DocumentIssues::default(), "", &["Bu dosyadan bir taraf seçin.".to_string()]);
                    return None;
                }
            }
        } else {
            parties_all
                .iter()
                .filter(|p| self.service_selected.contains(&p.id))
                .cloned()
                .collect()
        };
        if !definition.needs_party() && recipients.is_empty() {
            self.publish_document_result("Ek belge oluşturulamadı.", &DocumentIssues::default(), "", &["Tebligat için en az bir taraf seçin.".to_string()]);
            return None;
        }
        if let Err(validation) = SupplementaryDocuments::validate(definition.doc_type, &file, &recipients) {
            self.publish_document_result("Ek belge oluşturulamadı.", &DocumentIssues::default(), "", &[validation]);
            return None;
        }
        let Some(mediator) = mediator else {
            self.notify_kind(MessageKind::Warning, "Önce uzlaştırmacı profilini kaydedin.");
            return None;
        };
        let template = self.find_template(definition.template_name);
        if !template.is_file() {
            self.publish_document_result("Ek belge oluşturulamadı.", &DocumentIssues::default(), "", &["Ek belge Word şablonu bulunamadı.".to_string()]);
            return None;
        }
        let folder = self.generation_folder(&file)?;
        let prior = self
            .documents
            .iter()
            .find(|d| d.kind == definition.kind && d.recipient_party_id == selected_party.as_ref().map(|p| p.id))
            .cloned();
        let mut stem = definition.file_stem.to_string();
        if let Some(recipient) = &selected_party {
            stem.push_str(&format!(
                "-{}-{}",
                Self::offer_name_part(&recipient.first_name, "Taraf"),
                Self::offer_name_part(&recipient.last_name, "Soyadı")
            ));
        }
        let used_paths = self.used_document_paths();
        let target = self.allocate_word_path(
            &folder,
            SupplementaryDocuments::FOLDER,
            &stem,
            prior.as_ref().map(|d| d.docx_path.as_str()),
            &used_paths,
            &mut HashSet::new(),
        );
        let Some(stamps) = self.allow_overwrite(std::slice::from_ref(&target), overwrite_confirmed) else {
            return None;
        };
        let details = SupplementaryDetails {
            prison: self.supplementary_prison.clone(),
            authority: self.supplementary_authority.clone(),
        };
        let data = DocumentData::Supplementary { definition, recipients, details };
        let document = PlannedDocument::new(data, target, &stamps, prior);
        let report = self.report_from_form(&file);
        let planned_report = self
            .report_draft_should_persist(&report)
            .then(|| ReportDraft { report, items: self.report_items.clone() });
        let prior_report = if planned_report.is_some() {
            self.read_or_report(self.store.load_report(file.id))?
        } else {
            None
        };
        let mut plan = self.generation_plan(GenerationKind::Supplementary, file, folder, template, mediator, prior_report, vec![document], Vec::new());
        plan.planned_report = planned_report;
        Some(plan)
    }
}

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, TimerMode};
use uzlastirma_app_core::{
    CompletedGeneration, GenerationCancelled, GenerationKind, GenerationProgress, MessageKind,
};

use super::{focus_first_invalid, open_target, request_leave, LeaveAction};
use crate::collect::collect_visible;
use crate::dialogs::{show_dialog, PendingDialog};
use crate::notification::{kind_name, sync_message};
use crate::sync::{
    sync_editor_status, sync_petition_date, sync_petition_form, sync_report_form,
    sync_supp_authority_suggestions, sync_view,
};
use crate::{view, AppState, MainWindow};

/// Bundan kısa süren üretimde ilerleme gösterilmez; ekran yanıp sönmez.
const PROGRESS_DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy)]
pub(crate) enum GenerateAction {
    Offers,
    Report,
    Additional,
}

type GenerationResult = Result<CompletedGeneration, GenerationCancelled>;

enum GenerationEvent {
    Progress(GenerationProgress),
    Done(GenerationResult),
}

/// Arka planda süren tek belge üretimi.
pub(crate) struct RunningGeneration {
    cancelled: Arc<AtomicBool>,
    events: Receiver<GenerationEvent>,
    /// Bitmiş ama açık bir soru cevaplanmadığı için henüz yayımlanmamış sonuç.
    /// `Some(None)`: iş parçacığı sonuç vermeden durdu.
    result: Option<Option<GenerationResult>>,
    progress: GenerationProgress,
    started: Instant,
    case_id: Option<uuid::Uuid>,
    case_no: String,
    quit_after: bool,
    _timer: slint::Timer,
}

pub(crate) fn run_generate_action(ui: &MainWindow, st: &mut AppState, action: GenerateAction) {
    if st.generation.is_some() {
        return;
    }
    let kind = match action {
        GenerateAction::Offers => GenerationKind::Offers,
        GenerateAction::Report => GenerationKind::Report,
        GenerateAction::Additional => {
            let index = view(ui).get_additional_type_index();
            st.controller
                .set_additional_type_index(index.clamp(0, 4) as usize);
            GenerationKind::Additional
        }
    };
    let was_saved = st.controller.current_case.is_some();
    let Some(plan) = st.controller.prepare_generation(kind) else {
        show_generation_outcome(ui, st, Some(action), true);
        if !was_saved && st.controller.current_case.is_none() {
            focus_first_invalid(ui, &st.controller);
        }
        return;
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let (sender, events) = std::sync::mpsc::channel();
    let pause = qa_document_pause();
    let stop = cancelled.clone();
    let worker = std::thread::Builder::new()
        .name("belge".into())
        .spawn(move || {
            let result = plan.run(&stop, |progress| {
                let _ = sender.send(GenerationEvent::Progress(progress));
                let until = Instant::now() + pause;
                while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
            let _ = sender.send(GenerationEvent::Done(result));
        });
    if worker.is_err() {
        st.controller.notify_kind(
            MessageKind::Error,
            "Belge hazırlama başlatılamadı. Programı yeniden açıp deneyin.",
        );
        sync_view(ui, st);
        return;
    }
    // Sonuç zamanlayıcıyla alınır: durum o anda başka bir işlemdeyse (dosya seçme penceresi gibi)
    // kaybolmaz, sonraki adımda yeniden denenir.
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(50), move || {
        if let Some(ui) = weak.upgrade() {
            view(&ui).invoke_generation_tick();
        }
    });
    let current = st.controller.current_case.as_ref();
    st.generation = Some(RunningGeneration {
        cancelled,
        events,
        result: None,
        progress: GenerationProgress {
            current: 1,
            total: 1,
        },
        started: Instant::now(),
        case_id: current.map(|case| case.id),
        case_no: st.controller.case_form.conciliation_no.trim().to_string(),
        quit_after: false,
        _timer: timer,
    });
    // Önceki işlemin bildirimi yeni işin sonucu sanılmasın.
    st.controller.clear_message();
    if was_saved {
        sync_message(ui, st);
    } else {
        sync_view(ui, st);
    }
}

/// Sınama kancası: her belgeden önce bekler; üretim sırasındaki davranış denenebilsin diye.
fn qa_document_pause() -> Duration {
    std::env::var("UZ_QA_GENERATION_PAUSE_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|ms| *ms <= 10_000)
        .map_or(Duration::ZERO, Duration::from_millis)
}

pub(crate) fn generation_tick(ui: &MainWindow, st: &mut AppState) {
    let Some(run) = st.generation.as_mut() else {
        return;
    };
    while run.result.is_none() {
        match run.events.try_recv() {
            Ok(GenerationEvent::Progress(progress)) => run.progress = progress,
            Ok(GenerationEvent::Done(result)) => run.result = Some(Some(result)),
            Err(TryRecvError::Disconnected) => run.result = Some(None),
            Err(TryRecvError::Empty) => break,
        }
    }
    // Açık soru cevaplanmadan yayımlanmaz: cevap sonucu değiştirebilir, sonuç da sorunun yerine geçmez.
    if st.dialog.is_none() {
        if let Some(result) = run.result.take() {
            finish_generation(ui, st, result);
            return;
        }
    }
    let cancelling = run.cancelled.load(Ordering::Relaxed);
    if run.started.elapsed() >= PROGRESS_DELAY || cancelling {
        let GenerationProgress { current, total } = run.progress;
        let text = if cancelling {
            "Belge hazırlama iptal ediliyor".to_string()
        } else if total > 1 {
            format!("{current} / {total} belge hazırlanıyor")
        } else {
            "Belge hazırlanıyor".to_string()
        };
        view(ui).set_generation_cancelling(cancelling);
        view(ui).set_generation_text(text.into());
        view(ui).set_generation_active(true);
    }
}

fn finish_generation(ui: &MainWindow, st: &mut AppState, result: Option<GenerationResult>) {
    let Some(run) = st.generation.take() else {
        return;
    };
    view(ui).set_generation_active(false);
    view(ui).set_generation_cancelling(false);
    // Üretim sürerken yazılanlar "kaydedildi" sayılmasın diye önce ekran toplanır.
    collect_visible(ui, &mut st.controller);
    let c = &mut st.controller;
    let same_case =
        c.is_case_editor_visible && c.current_case.as_ref().map(|case| case.id) == run.case_id;
    match result {
        Some(result) => {
            c.finish_generation(result, &run.cancelled);
        }
        None => c.notify_kind(
            MessageKind::Error,
            "Belge hazırlanırken beklenmeyen bir hata oluştu. Yeniden deneyin.",
        ),
    }
    if run.quit_after {
        sync_view(ui, st);
        request_leave(ui, st, LeaveAction::Quit);
        return;
    }
    if !same_case && !run.case_no.is_empty() {
        let c = &mut st.controller;
        c.message = format!("{} numaralı dosya: {}", run.case_no, c.message);
    }
    show_generation_outcome(ui, st, None, same_case);
}

pub(crate) fn cancel_generation(ui: &MainWindow, st: &mut AppState) {
    if let Some(run) = &st.generation {
        run.cancelled.store(true, Ordering::Relaxed);
    }
    generation_tick(ui, st);
}

/// Üretimi durdurur; iş parçacığı bitip taslaklar silinince program kapanır.
pub(crate) fn cancel_generation_and_quit(ui: &MainWindow, st: &mut AppState) {
    match st.generation.as_mut() {
        Some(run) => run.quit_after = true,
        None => return request_leave(ui, st, LeaveAction::Quit),
    }
    cancel_generation(ui, st);
}

/// Üretim sürerken kapatma isteği. İş bitene kadar pencere açık kalır.
pub(crate) fn ask_quit_during_generation(ui: &MainWindow, st: &mut AppState) {
    if st.generation.as_ref().is_some_and(|run| run.quit_after) {
        return;
    }
    st.controller.cancel_delete_party();
    show_dialog(
        ui,
        st,
        PendingDialog::QuitDuringGeneration,
        "Belge hazırlanıyor",
        "Şimdi çıkarsanız belge hazırlama iptal edilir. Daha önce oluşturulan belgeler olduğu gibi kalır.",
        "İptal et ve çık",
        "",
        "Beklemeye devam et",
    );
}

/// Kayıtları değiştiren büyük işlemler üretimin bitmesini bekler.
pub(crate) fn blocked_by_generation(ui: &MainWindow, st: &mut AppState, action: &str) -> bool {
    if st.generation.is_none() {
        return false;
    }
    st.controller.notify_kind(
        MessageKind::Warning,
        format!("Belge hazırlanıyor. {action} için işlemin bitmesini bekleyin veya iptal edin."),
    );
    sync_message(ui, st);
    true
}

/// Üzerine yazma sorusunu ya da belge sonucunu gösterir. Başka bir dosyaya geçildiyse sonuç yalnız bildirimdir.
fn show_generation_outcome(
    ui: &MainWindow,
    st: &mut AppState,
    action: Option<GenerateAction>,
    same_case: bool,
) {
    if same_case && st.controller.additional_type_index == 0 {
        sync_petition_date(ui, &st.controller);
    }
    let prompt = st.controller.take_overwrite_prompt();
    if let (Some(action), Some(prompt)) = (action, prompt) {
        st.controller.clear_message();
        show_dialog(
            ui,
            st,
            PendingDialog::ConfirmOverwrite(action),
            "Belge zaten var",
            prompt,
            "Üzerine yaz",
            "",
            "Vazgeç",
        );
        sync_view(ui, st);
        return;
    }
    let folder = st
        .controller
        .document_result_folder
        .take()
        .filter(|folder| !folder.is_empty() && Path::new(folder).is_dir());
    let result = st.controller.last_document_result.take();
    if let Some(message) = result.filter(|_| same_case) {
        let title = st.controller.notification_title.clone();
        let kind = st.controller.message_kind;
        st.controller.clear_message();
        let primary = if folder.is_some() {
            "Klasörü aç"
        } else {
            ""
        };
        show_dialog(
            ui,
            st,
            PendingDialog::DocumentResult(folder),
            &title,
            message,
            primary,
            "",
            "Kapat",
        );
        if matches!(kind, MessageKind::Error | MessageKind::Warning) {
            view(ui).set_dialog_kind(kind_name(kind).into());
        }
    }
    sync_view(ui, st);
}

pub(crate) fn action_generate_report(ui: &MainWindow, st: &mut AppState) {
    run_generate_action(ui, st, GenerateAction::Report);
}

pub(crate) fn action_generate_offers(ui: &MainWindow, st: &mut AppState) {
    run_generate_action(ui, st, GenerateAction::Offers);
}

pub(crate) fn action_generate_additional(ui: &MainWindow, st: &mut AppState) {
    run_generate_action(ui, st, GenerateAction::Additional);
}

pub(crate) fn action_petition_type_changed(ui: &MainWindow, st: &mut AppState) {
    let new_index = view(ui).get_petition_type_index().clamp(0, 1) as usize;
    // collect_visible ekrandaki gün ve gerekçeyi önceki türe kaydetti; tür ondan sonra değişir.
    if new_index != st.controller.petition_type_index {
        st.controller.petition_type_index = new_index;
        sync_petition_form(ui, &st.controller);
    }
    sync_editor_status(ui, &st.controller);
}

pub(crate) fn action_report_result_changed(ui: &MainWindow, st: &mut AppState) {
    sync_report_form(ui, &st.controller);
    sync_editor_status(ui, &st.controller);
}

pub(crate) fn action_remove_extension(ui: &MainWindow, st: &mut AppState) {
    if !st.controller.show_remove_extension_action() {
        return;
    }
    let which = if st.controller.petition_type_index == 1 {
        "İkinci"
    } else {
        "Birinci"
    };
    show_dialog(
        ui,
        st,
        PendingDialog::RemoveExtension,
        "Ek süreyi kaldır",
        format!("{which} ek süre dosyanın süre hesabından çıkarılacak ve son gün yeniden hesaplanacak. Oluşturulan dilekçeler silinmez."),
        "Ek süreyi kaldır",
        "",
        "Vazgeç",
    );
}

pub(crate) fn perform_remove_extension(ui: &MainWindow, st: &mut AppState) {
    if st.controller.remove_recorded_extension() {
        sync_petition_form(ui, &st.controller);
    }
    sync_view(ui, st);
}

pub(crate) fn action_additional_type_changed(ui: &MainWindow, st: &mut AppState) {
    st.controller
        .set_additional_type_index(view(ui).get_additional_type_index().clamp(0, 4) as usize);
    if st.controller.additional_type_index == 3 {
        sync_supp_authority_suggestions(ui, &st.controller, "");
    }
    sync_editor_status(ui, &st.controller);
}

pub(crate) fn action_supp_authority_query_changed(ui: &MainWindow, st: &AppState, query: String) {
    sync_supp_authority_suggestions(ui, &st.controller, &query);
}

pub(crate) fn action_supp_authority_selected(ui: &MainWindow, st: &mut AppState, value: String) {
    st.controller.supplementary_authority = value.trim().to_string();
    sync_editor_status(ui, &st.controller);
}

pub(crate) fn action_toggle_service_party(ui: &MainWindow, st: &mut AppState, id: String) {
    if let Ok(uuid) = uuid::Uuid::parse_str(&id) {
        if !st.controller.service_selected.remove(&uuid) {
            st.controller.service_selected.insert(uuid);
        }
    }
    sync_view(ui, st);
}

pub(crate) fn action_open_doc(ui: &MainWindow, st: &mut AppState, id: String, pdf: bool) {
    if let Ok(uuid) = uuid::Uuid::parse_str(&id) {
        if let Some(record) = st.controller.documents.iter().find(|d| d.id == uuid) {
            let path = if pdf {
                record.pdf_path.clone()
            } else {
                Some(record.docx_path.clone())
            };
            match path {
                Some(path) if Path::new(&path).is_file() => open_target(st, &path),
                _ => st.controller.notify_kind(
                    uzlastirma_app_core::MessageKind::Error,
                    "Belge artık dosya klasöründe bulunmuyor. Gerekirse yeniden üretin.",
                ),
            }
        }
    }
    sync_message(ui, st);
}

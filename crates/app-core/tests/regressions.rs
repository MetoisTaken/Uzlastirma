//! Düzeltilmiş hataların yeniden ortaya çıkmasını önleyen sınamalar.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use tempfile::TempDir;
use uuid::Uuid;

use uzlastirma_app_core::*;
use uzlastirma_domain::DeadlineCalculator;
use uzlastirma_persistence::Store;

fn start(base: &Path) -> Controller {
    let templates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    Controller::new(Arc::new(Store::attach_portable(base).unwrap()), templates)
}

fn workspace() -> (TempDir, Controller) {
    let dir = tempfile::tempdir().unwrap();
    let mut c = start(dir.path());
    assert!(c.data_error.is_none(), "{:?}", c.data_error);
    c.profile_form.full_name = "Ayşe Uzlaştırmacı".into();
    c.profile_form.tc_kimlik_no = "01234567890".into();
    c.profile_form.registry_no = "12345".into();
    assert!(c.save_profile(), "{}", c.message);
    (dir, c)
}

/// Doldurulmuş ama kaydedilmemiş yeni dosya.
fn typed_case(c: &mut Controller, number: &str) {
    c.new_case();
    c.case_form.agency_name = "Küçükçekmece".into();
    c.case_form.conciliation_no = number.into();
    c.case_form.investigation_no = "2026/100".into();
    c.case_form.offense_summary = "Örnek suç".into();
    c.case_form.process_start_date_text = "11.11.2026".into();
}

fn saved_case(c: &mut Controller, number: &str) -> Uuid {
    typed_case(c, number);
    assert!(c.save_case(), "{}", c.message);
    c.current_case.as_ref().unwrap().id
}

fn add_party(c: &mut Controller, first: &str, tc: &str, phone: &str) {
    c.reset_party_form();
    c.party_form.first_name = first.into();
    c.party_form.last_name = "Örnek".into();
    c.party_form.tc_kimlik_no = tc.into();
    c.party_form.phone = phone.into();
    assert!(c.add_party(), "{}", c.message);
}

fn petition(c: &mut Controller) -> PreparedGeneration {
    c.set_petition_reason("Örnek gerekçe");
    c.prepare_generation(GenerationKind::Extension).unwrap_or_else(|| panic!("{}", c.message))
}

fn finish(c: &mut Controller, plan: PreparedGeneration) -> bool {
    let cancelled = AtomicBool::new(false);
    let result = plan.run(&cancelled, |_| {});
    c.finish_generation(result, &cancelled)
}

#[test]
fn bos_klasorde_ilk_acilis_profil_ekranini_gosterir() {
    let dir = tempfile::tempdir().unwrap();
    let c = start(dir.path());
    assert!(c.data_error.is_none(), "{:?}", c.data_error);
    assert!(c.is_first_run && c.storage_warning.is_none());
    assert!(dir.path().join(".uzlastirma-storage-id").is_file(), "konum kimliği kayıtlardan sonra oluşur");
}

#[test]
fn ilk_kurulum_basarisizsa_konum_kimligi_olusmaz_ve_yeniden_denenebilir() {
    let dir = tempfile::tempdir().unwrap();
    // Veri klasörünün adında bir dosya varsa veritabanı oluşturulamaz.
    fs::write(dir.path().join("Veriler"), "engel").unwrap();
    let mut c = start(dir.path());
    assert!(c.data_error.is_some());
    assert!(!dir.path().join(".uzlastirma-storage-id").exists());
    fs::remove_file(dir.path().join("Veriler")).unwrap();
    assert!(c.retry_data(), "{:?}", c.data_error);
    assert!(c.is_first_run);
}

#[test]
fn uretim_surerken_kaydetmek_ikinci_dosya_olusturmaz() {
    let (_dir, mut c) = workspace();
    typed_case(&mut c, "2026/22");
    let plan = petition(&mut c);
    assert!(c.save_case(), "{}", c.message);
    assert!(finish(&mut c, plan), "{}", c.message);
    let cases = c.store.list_cases().unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(c.current_case.as_ref().unwrap().id, cases[0].id);
    assert!(cases[0].extension1_enabled);
    assert_eq!(c.store.list_documents(cases[0].id).unwrap().len(), 1);
}

#[test]
fn uretim_surerken_degisen_dosya_sonradan_ayni_kayda_yazilir() {
    let (_dir, mut c) = workspace();
    typed_case(&mut c, "2026/23");
    let plan = petition(&mut c);
    c.case_form.offense_summary = "Üretim sürerken yazılan".into();
    assert!(finish(&mut c, plan), "{}", c.message);
    assert!(c.has_unsaved_work());
    assert!(c.save_case(), "{}", c.message);
    let cases = c.store.list_cases().unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].offense_summary, "Üretim sürerken yazılan");
    assert!(cases[0].extension1_enabled, "belgenin ek süresi kayıtta kalır");
}

#[test]
fn iptal_edilen_uretimde_dosya_kayitli_kalir_ve_klasoru_degismez() {
    let (_dir, mut c) = workspace();
    typed_case(&mut c, "2026/24");
    let plan = petition(&mut c);
    let cancelled = AtomicBool::new(true);
    let result = plan.run(&cancelled, |_| {});
    assert!(!c.finish_generation(result, &cancelled));
    assert_eq!(c.store.list_cases().unwrap().len(), 1);
    assert!(c.save_case(), "{}", c.message);
    assert!(c.case_folder_path.ends_with("Uzl.No.2026-24"), "{}", c.case_folder_path);
}

#[test]
fn kaydedilemeyen_dosyada_uretim_baslamaz_ve_ilk_yanlis_alan_bildirilir() {
    let (_dir, mut c) = workspace();
    for kind in [
        GenerationKind::Offers,
        GenerationKind::Report,
        GenerationKind::Extension,
        GenerationKind::Supplementary,
    ] {
        typed_case(&mut c, "");
        c.set_petition_reason("Örnek gerekçe");
        assert!(c.prepare_generation(kind).is_none());
        let target = c.first_invalid_target().unwrap();
        assert_eq!((target.field, target.tab), ("ConciliationNo", 0), "{kind:?}");
        assert!(c.store.list_cases().unwrap().is_empty());
    }
    // Dosya bilgileri tamsa her türde önce dosya kaydedilir; eksik kalan belge bilgisi ayrıca söylenir.
    for (index, kind) in [GenerationKind::Offers, GenerationKind::Report, GenerationKind::Supplementary].into_iter().enumerate() {
        typed_case(&mut c, &format!("2026/{index}"));
        assert!(c.prepare_generation(kind).is_none());
        assert!(c.current_case.is_some(), "{kind:?}: {}", c.message);
        assert_eq!(c.store.list_cases().unwrap().len(), index + 1);
    }
}

#[test]
fn uretim_surerken_kaydetmek_dilekceyi_reddettirmez() {
    let (_dir, mut c) = workspace();
    let id = saved_case(&mut c, "2026/30");
    let plan = petition(&mut c);
    assert!(c.save_case(), "{}", c.message);
    assert!(finish(&mut c, plan), "{}", c.message);
    assert!(c.current_case.as_ref().unwrap().extension1_enabled);
    assert_eq!(c.store.list_documents(id).unwrap().len(), 1);
    assert!(!c.has_unsaved_work());
}

#[test]
fn uretimde_degisen_gerekce_kaybolmaz_ve_kayitli_ek_sureyi_silmez() {
    let (_dir, mut c) = workspace();
    let id = saved_case(&mut c, "2026/31");
    let plan = petition(&mut c);
    c.set_petition_reason("Üretim sürerken yazılan gerekçe");
    assert!(c.save_case(), "{}", c.message);
    // Üretim sırasında kaydedilen gerekçe ne belgeyle ne de sonraki kayıtla ezilir.
    assert!(!finish(&mut c, plan), "{}", c.message);
    assert!(c.message.contains("Ek süre üretim sırasında değişti"), "{}", c.message);
    assert_eq!(c.petition_reason(), "Üretim sürerken yazılan gerekçe");
    let stored = c.store.list_cases().unwrap().into_iter().find(|file| file.id == id).unwrap();
    assert_eq!(stored.extension1_reason, "Üretim sürerken yazılan gerekçe");
    assert!(!stored.extension1_enabled);
    assert!(!c.has_unsaved_work());
    assert!(c.save_case(), "{}", c.message);
    let stored = c.store.list_cases().unwrap().into_iter().find(|file| file.id == id).unwrap();
    assert_eq!(stored.extension1_reason, "Üretim sürerken yazılan gerekçe");
}

#[test]
fn etkin_ek_surenin_degismesi_cakisma_sayilir() {
    let (_dir, mut c) = workspace();
    saved_case(&mut c, "2026/32");
    let plan = petition(&mut c);
    assert!(finish(&mut c, plan), "{}", c.message);
    let edits: [fn(&mut Controller); 3] = [
        |c| c.set_petition_days_text("7"),
        |c| c.set_petition_date_text("12.12.2026"),
        |c| c.set_petition_reason("Başka gerekçe"),
    ];
    for edit in edits {
        c.confirm_overwrite = true;
        let plan = c.prepare_generation(GenerationKind::Extension).unwrap();
        edit(&mut c);
        assert!(c.save_case(), "{}", c.message);
        assert!(!finish(&mut c, plan));
        assert!(c.message.contains("Ek süre üretim sırasında değişti"), "{}", c.message);
    }
}

#[test]
fn etkin_olmayan_ek_surenin_gunu_ve_tarihi_saklanir_ama_sureye_eklenmez() {
    let (_dir, mut c) = workspace();
    let id = saved_case(&mut c, "2026/21");
    for (index, days, date) in [(0, "10", "01.12.2026"), (1, "7", "25.12.2026")] {
        c.petition_type_index = index;
        c.set_petition_days_text(days);
        c.set_petition_date_text(date);
    }
    let before = DeadlineCalculator::calculate_deadline(c.current_case.as_ref().unwrap()).unwrap();
    assert!(c.save_case(), "{}", c.message);
    assert_eq!(c.message, "Dosya kaydedildi.");
    assert!(!c.has_unsaved_work());
    c.cancel_case();
    c.reload_cases();
    assert!(c.open_case(id));
    assert!(!c.has_unsaved_work());
    for (index, days, date) in [(0, "10", "01.12.2026"), (1, "7", "25.12.2026")] {
        c.petition_type_index = index;
        assert_eq!((c.petition_days_text().as_str(), c.petition_date_text().as_str()), (days, date));
    }
    let file = c.current_case.as_ref().unwrap();
    assert!(!file.extension1_enabled && !file.extension2_enabled);
    assert_eq!(DeadlineCalculator::calculate_deadline(file).unwrap(), before);
    let row = &c.dashboard().rows[0];
    assert!(!row.has_extensions && row.extension_badge_text.is_empty());
}

#[test]
fn gecersiz_ek_sure_yazisi_kaydi_engellemez_ama_kaydedilmis_sayilmaz() {
    let (_dir, mut c) = workspace();
    saved_case(&mut c, "2026/22");
    let edits: [(fn(&mut Controller), &str); 3] = [
        (|c| c.set_petition_days_text("45"), "PetitionDaysText"),
        (|c| c.set_petition_days_text(""), "PetitionDaysText"),
        (|c| c.set_petition_date_text("31.02"), "PetitionDateText"),
    ];
    for (edit, field) in edits {
        c.set_petition_days_text("20");
        c.set_petition_date_text("");
        edit(&mut c);
        c.case_form.offense_summary.push('x');
        assert!(c.save_case(), "{}", c.message);
        assert_eq!(c.current_case.as_ref().unwrap().offense_summary, c.case_form.offense_summary);
        assert!(c.message.contains("ek süre"), "{}", c.message);
        assert!(c.has_unsaved_work(), "{field}");
        // "Kaydet ve çık" yazıyı sessizce atmaz; ilgili alanı gösterir.
        assert!(!c.save_unsaved_work());
        let target = c.first_invalid_target().unwrap();
        assert_eq!((target.field, target.tab), (field, 3));
        // Kapalı dosyada düzeltilemeyeceği için dosya da kapanmaz.
        c.case_form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
        c.case_form.report_date_text = "19.11.2026".into();
        c.case_form.report_place = "Küçükçekmece".into();
        assert!(!c.close_case());
        assert!(!c.is_case_closed());
    }
    c.set_petition_date_text("");
    assert!(c.save_case(), "{}", c.message);
    assert!(!c.has_unsaved_work());
    assert!(c.close_case(), "{}", c.message);
}

#[test]
fn bir_ek_sureyi_kaldirmak_digerindeki_yaziyi_kaydedilmis_saymaz() {
    let (_dir, mut c) = workspace();
    saved_case(&mut c, "2026/25");
    for index in 0..2 {
        c.petition_type_index = index;
        let plan = petition(&mut c);
        assert!(finish(&mut c, plan), "{}", c.message);
    }
    c.petition_type_index = 0;
    c.set_petition_reason("Yeni yazılan gerekçe");
    c.petition_type_index = 1;
    assert!(c.remove_recorded_extension(), "{}", c.message);
    assert!(c.has_unsaved_work());
    c.petition_type_index = 0;
    c.set_petition_reason("Örnek gerekçe");
    assert!(!c.has_unsaved_work(), "kaldırılan ek süre kaydedilmiş sayılır");
}

#[test]
fn telefon_her_yazimla_bulunur_kisa_sayi_telefonla_eslesmez() {
    let (_dir, mut c) = workspace();
    saved_case(&mut c, "2026/27");
    add_party(&mut c, "Selin", "10000000008", "0532 123 45 67");
    saved_case(&mut c, "2026/28");
    add_party(&mut c, "Can", "10000000016", "0531 051 23 45");
    c.reload_cases();
    let mut found = |query: &str| -> Vec<String> {
        c.set_search_text(query);
        c.dashboard().rows.into_iter().map(|row| row.conciliation_no).collect()
    };
    for query in [
        "0532 123 45 67", "05321234567", "5321234567", "+905321234567", "+90 532 123 45 67",
        "00905321234567", "0090 532 123 45 67", "905321234567", "0532-123-45-67", "(0532) 123 45 67",
        "+90 (532) 123-45-67", "1234567", "selin 05321234567", "selin +90 532 123 45 67",
    ] {
        assert_eq!(found(query), ["2026/27"], "{query}");
    }
    // 0531 051 23 45 bitişik yazılınca içinde 105, 5105 ve 510512 geçer.
    for query in ["105", "5105", "3105", "510512", "can 105"] {
        assert!(found(query).is_empty(), "{query}");
    }
    assert!(found("selin 05310512345").is_empty(), "başka kişinin telefonu");
    assert_eq!(found("10000000016"), ["2026/28"], "T.C. araması değişmez");
}

// ---------------------------------------------------------------- Arama özeti

#[test]
fn arama_ozeti_silinen_dosyalari_yalniz_silinenler_gorunumunde_sayar() {
    let (_dir, mut c) = workspace();
    for number in ["2026/41", "2026/42", "2026/43"] {
        saved_case(&mut c, number);
    }
    let mut trashed = c.current_case.clone().unwrap();
    trashed.status = uzlastirma_domain::CaseStatus::TrashedOpen;
    c.store.save_case(&trashed).unwrap();
    c.reload_cases();
    c.set_search_text("2026/41");
    assert_eq!(c.dashboard().search_result_summary, "1 / 2 dosya");
    c.set_search_text("");
    c.set_case_filter_index(3);
    assert_eq!(c.dashboard().search_result_summary, "1 / 1 dosya");
}

#[test]
fn yarim_kalan_geri_yuklemeden_sonra_program_eski_kayitlarla_acilir() {
    let (dir, mut c) = workspace();
    saved_case(&mut c, "2026/34");
    drop(c);
    let base = dir.path();
    fs::rename(base.join("Veriler"), base.join(".Veriler-previous-1")).unwrap();
    fs::create_dir(base.join(".Veriler-restore-1")).unwrap();
    let c = start(base);
    assert!(c.data_error.is_none(), "{:?}", c.data_error);
    assert!(!c.is_first_run);
    assert_eq!(c.cases_count(), 1);
}

#[test]
fn belirsiz_durumda_kurtarma_ekrani_kayitlarin_yerini_yazar() {
    let (dir, c) = workspace();
    drop(c);
    let base = dir.path();
    fs::rename(base.join("Veriler"), base.join(".Veriler-previous-1")).unwrap();
    fs::create_dir(base.join(".Veriler-previous-2")).unwrap();
    // Konum kimliği olmasa da boş kurulum açılmaz.
    fs::remove_file(base.join(".uzlastirma-storage-id")).unwrap();
    let c = start(base);
    let detail = c.data_error.clone().unwrap_or_default();
    assert!(c.is_data_error_visible() && !c.is_first_run);
    assert!(detail.contains(".Veriler-previous-1") && detail.contains(".Veriler-previous-2"), "{detail}");
    assert!(!base.join("Veriler").exists());
}

#[cfg(windows)]
#[test]
fn yayimlanamayan_belgenin_adi_ve_onceki_belge_bilgisi_dogru_yazilir() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_dir, mut c) = workspace();
    let id = saved_case(&mut c, "2026/26");
    add_party(&mut c, "Deniz", "10000000008", "");
    add_party(&mut c, "Ece", "10000000016", "");
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap();
    assert!(finish(&mut c, plan), "{}", c.message);
    let documents = c.store.list_documents(id).unwrap();
    let pdf = documents.iter().find_map(|d| d.pdf_path.clone().filter(|p| p.contains("Ece"))).unwrap();
    let old = fs::read(&pdf).unwrap();
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(&pdf).unwrap();
    c.confirm_overwrite = true;
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap();
    assert!(finish(&mut c, plan), "öteki teklif yayımlanır");
    drop(held);
    assert!(c.message.contains("Teklif-Formu-Ece-Örnek.pdf"), "{}", c.message);
    assert!(!c.message.contains("Teklif-Formu-Deniz"), "{}", c.message);
    assert!(c.message.contains("Önceki belge korundu."), "{}", c.message);
    assert_eq!(fs::read(&pdf).unwrap(), old);
}

#[test]
fn onceki_belge_yoksa_korundu_denmez() {
    let (_dir, mut c) = workspace();
    saved_case(&mut c, "2026/27");
    let plan = petition(&mut c);
    // Onaydan sonra aynı adda bir klasör oluşursa yeni belge yerine konamaz; eski belge yoktur.
    fs::create_dir_all(PathBuf::from(&c.case_folder_path).join("Ek Süre Dilekçeleri").join("1-Ek-Sure-Talep-Dilekcesi.docx")).unwrap();
    assert!(!finish(&mut c, plan));
    assert!(c.message.contains("1-Ek-Sure-Talep-Dilekcesi.docx"), "{}", c.message);
    assert!(!c.message.contains("korundu"), "{}", c.message);
    assert!(!c.message.contains("os error"), "{}", c.message);
}

#[cfg(windows)]
#[test]
fn belge_acikken_geri_yukleme_anlasilir_neden_yazar() {
    use std::os::windows::fs::OpenOptionsExt;
    let (dir, mut c) = workspace();
    saved_case(&mut c, "2026/33");
    let document = dir.path().join("Dosyalar").join("acik.docx");
    fs::write(&document, "örnek").unwrap();
    c.manual_backup();
    let archive = c.backup_items[0].full_path.clone();
    c.choose_backup_file(&archive);
    assert!(c.prepare_restore_backup().is_some(), "{}", c.message);
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(&document).unwrap();
    assert!(!c.confirm_restore_backup());
    drop(held);
    assert!(!c.message.contains("os error"), "{}", c.message);
    assert!(c.message.starts_with("Yedek geri yüklenemedi."), "{}", c.message);
    assert!(c.message.contains("Açık belge varsa kapatıp yeniden deneyin."), "{}", c.message);
    assert_eq!(c.store.list_cases().unwrap().len(), 1);
}

#[test]
fn teklifi_olan_tarafin_silinmeme_nedeni_ekranda_gorunur() {
    let (_dir, mut c) = workspace();
    saved_case(&mut c, "2026/40");
    add_party(&mut c, "Deniz", "10000000008", "");
    let plan = c.prepare_generation(GenerationKind::Offers).unwrap();
    assert!(finish(&mut c, plan), "{}", c.message);
    let party = c.parties[0].id;
    c.request_delete_party(party);
    assert!(!c.confirm_delete_party());
    assert_eq!(
        c.message,
        "Taraf silinemedi. Bu dosyada üretilmiş belge veya tarafa ait teklif kaydı var; geçmişi korumak için taraf silinmedi. Taraf bilgilerini düzenleyebilirsiniz."
    );
}

#[cfg(windows)]
#[test]
fn yol_ve_sistem_hatasi_ekranda_gorunmez() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_dir, mut c) = workspace();
    saved_case(&mut c, "2026/41");
    let folder = PathBuf::from(&c.case_folder_path);
    let held = fs::OpenOptions::new().write(true).create(true).truncate(true).share_mode(1).open(folder.join("acik.txt")).unwrap();
    assert!(!c.delete_current_case(uzlastirma_persistence::CaseDeletionMode::WithOutputs));
    drop(held);
    assert!(c.message.starts_with("Dosya silinemedi. "), "{}", c.message);
    assert!(!c.message.contains("os error") && !c.message.contains('\\'), "{}", c.message);

    // Belge klasöründeki engel, kendi yazdığımız nedeni ve yapılacak işi gösterir.
    let file = folder.join("acik.txt");
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions.clone()).unwrap();
    assert!(!c.delete_current_case(uzlastirma_persistence::CaseDeletionMode::WithOutputs));
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&file, permissions).unwrap();
    assert_eq!(c.message, "Dosya silinemedi. Belge klasöründe salt okunur bir dosya var. Salt okunur işaretini kaldırıp yeniden deneyin.");
    assert_eq!(c.store.list_cases().unwrap().len(), 1);
}

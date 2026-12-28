//! Takvim, onay penceresi, bildirim ve arka planda üretimin ekransız denetimleri.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};
use uzlastirma_app_core::Controller;
use uzlastirma_persistence::Store;

use crate::actions::ask_quit_during_generation;
use crate::callbacks::register_callbacks;
use crate::inputs::tests::Driver;
use crate::sync::{picker_date_for, sync_case_form, sync_view};
use crate::{view, AppState};

fn driver() -> Driver {
    let d = Driver::new();
    d.ui.global::<crate::AppTheme>().set_motion(false);
    d
}

fn shifted(d: &Driver, key: Key) {
    d.send(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    d.key(key);
    d.send(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
}

/// Odak görevlendirme tarihi kutusundayken takvimi `start` tarihinde açar.
fn open_calendar(d: &Driver, start: &str) {
    view(&d.ui).set_cf_assignment_date(start.into());
    view(&d.ui).set_cal_cf_assignment(picker_date_for(start));
    d.key(Key::Tab);
    d.key(Key::Return);
}

#[test]
fn takvim_klavyeyle_kullanilir() {
    let d = driver();
    view(&d.ui).set_is_dashboard(false);
    view(&d.ui).set_is_editor(true);
    view(&d.ui).set_today_date(picker_date_for("16.11.2026"));
    let date = || view(&d.ui).get_cf_assignment_date();
    d.tab_to('1', |ui| view(ui).get_cf_assignment_date());

    let picks = |start: &str, keys: &[Key], expected: &str| {
        open_calendar(&d, start);
        for key in keys {
            d.key(*key);
        }
        d.key(Key::Return);
        assert_eq!(date(), expected, "{start} üzerinde {} tuş", keys.len());
    };
    picks("16.11.2026", &[Key::LeftArrow], "15.11.2026");
    picks("31.01.2026", &[Key::RightArrow], "01.02.2026");
    picks("01.01.2026", &[Key::LeftArrow], "31.12.2025");
    picks("16.11.2026", &[Key::DownArrow, Key::DownArrow, Key::DownArrow], "07.12.2026");
    picks("03.03.2024", &[Key::UpArrow], "25.02.2024");
    picks("31.01.2026", &[Key::PageDown], "28.02.2026");
    picks("31.03.2024", &[Key::PageUp], "29.02.2024");
    // 18.11.2026 çarşambadır.
    picks("18.11.2026", &[Key::Home], "16.11.2026");
    picks("18.11.2026", &[Key::End], "22.11.2026");
    picks("01.12.2026", &[Key::Home], "30.11.2026");

    // Yıl: Shift+PageUp bir yıl; başlık ay ve yıl seçimini açar.
    open_calendar(&d, "29.02.2024");
    shifted(&d, Key::PageUp);
    d.key(Key::Return);
    assert_eq!(date(), "28.02.2023");
    open_calendar(&d, "16.11.2026");
    for key in [
        Key::Tab, Key::Return, // aylar
        Key::Tab, Key::Return, // yıllar
        Key::PageUp, Key::PageUp, Key::Home, // 1980 – 1999
        Key::DownArrow, Key::RightArrow, Key::RightArrow, // 1986
        Key::Return, Key::Home, Key::RightArrow, // şubat
        Key::Return, Key::Return,
    ] {
        d.key(key);
    }
    assert_eq!(date(), "16.02.1986");

    // Esc tarihi değiştirmez ve odağı tarih kutusuna verir.
    open_calendar(&d, "16.11.2026");
    d.key(Key::PageDown);
    d.key(Key::Escape);
    assert_eq!(date(), "16.11.2026");
    d.key(Key::End);
    d.key(Key::Backspace);
    assert_eq!(date(), "16.11.202");
}

#[test]
fn bildirim_turune_gore_kapanir_ve_fare_ustundeyken_bekler() {
    let d = driver();
    let v = view(&d.ui);
    let closed = Rc::new(RefCell::new(0));
    let count = closed.clone();
    let weak = d.ui.as_weak();
    v.on_dismiss_message(move || {
        *count.borrow_mut() += 1;
        view(&weak.unwrap()).set_has_message(false);
    });
    let show = |kind: &str| {
        v.set_message("Örnek ileti".into());
        v.set_message_kind(kind.into());
        v.set_message_revision(v.get_message_revision() + 1);
        v.set_has_message(true);
        d.ring(); // kutu ilk çizimde oluşur
    };
    let pointer = |x: f32, y: f32| {
        d.send(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        })
    };
    for (kind, seconds) in [("success", 7), ("warning", 15)] {
        *closed.borrow_mut() = 0;
        show(kind);
        d.skip(Duration::from_secs(seconds - 1));
        assert_eq!(*closed.borrow(), 0, "{kind} erken kapandı");
        // Yeni ileti süreyi baştan başlatır.
        show(kind);
        d.skip(Duration::from_secs(seconds - 1));
        assert_eq!(*closed.borrow(), 0, "{kind} yeni ileti gelince erken kapandı");
        d.skip(Duration::from_secs(2));
        assert_eq!(*closed.borrow(), 1, "{kind} kapanmadı");
    }
    *closed.borrow_mut() = 0;
    show("error");
    d.skip(Duration::from_secs(600));
    assert_eq!(*closed.borrow(), 0, "hata kendiliğinden kapandı");

    // Bildirim içerik sütununun altında ortadadır.
    show("success");
    pointer(800.0, 830.0);
    d.skip(Duration::from_secs(60));
    assert_eq!(*closed.borrow(), 0, "fare üstündeyken kapandı");
    pointer(800.0, 300.0);
    d.skip(Duration::from_secs(8));
    assert_eq!(*closed.borrow(), 1, "fare çekilince kapanmadı");
}

#[test]
fn onay_penceresi_klavyeyle_guvenlidir() {
    let d = driver();
    let v = view(&d.ui);
    let log = Rc::new(RefCell::new(Vec::new()));
    for (name, index) in [("vazgeç", 0), ("ikinci", 1), ("ana", 2)] {
        let log = log.clone();
        let note = move || log.borrow_mut().push(name);
        match index {
            0 => v.on_dialog_cancel(note),
            1 => v.on_dialog_secondary(note),
            _ => v.on_dialog_primary(note),
        }
    }
    let open = |primary: &str, secondary: &str, focus_primary: bool| {
        v.set_dialog_visible(false);
        v.set_dialog_primary_text(primary.into());
        v.set_dialog_secondary_text(secondary.into());
        v.set_dialog_focus_primary(focus_primary);
        v.set_dialog_revision(v.get_dialog_revision() + 1);
        v.set_dialog_visible(true);
        d.ring();
    };
    let press = |keys: &[Key], expected: &str| {
        log.borrow_mut().clear();
        for key in keys {
            d.key(*key);
        }
        assert_eq!(*log.borrow(), [expected], "{} tuş", keys.len());
    };
    open("Sil", "", false);
    assert_eq!(d.ring(), None, "açılışta halka görünmez");
    press(&[Key::Return], "vazgeç");
    press(&[Key::Tab, Key::Return], "ana");
    press(&[Key::Tab, Key::Return], "vazgeç");
    press(&[Key::Escape], "vazgeç");
    open("Kaydı ve belgeleri sil", "Yalnız kaydı sil", false);
    press(&[Key::Return], "vazgeç");
    press(&[Key::Tab, Key::Return], "ikinci");
    press(&[Key::Tab, Key::Return], "ana");
    press(&[Key::Tab, Key::Return], "vazgeç");
    shifted(&d, Key::Tab);
    press(&[Key::Return], "ana");
    // Kapanmadan yerine gelen pencere odağı yeniden kurar.
    open("Sil", "", false);
    press(&[Key::Return], "vazgeç");
    open("Kaydet ve çık", "Kaydetmeden çık", true);
    press(&[Key::Return], "ana");
}

struct App {
    d: Driver,
    state: Rc<RefCell<AppState>>,
    root: PathBuf,
}

impl App {
    /// Üç teklif alıcısı olan uydurma dosya açıkken gerçek geri çağrılarla çalışan pencere.
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("uzl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::new(root.join("Veriler"), root.join("Dosyalar")).unwrap();
        let templates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
        let mut c = Controller::new(store.into(), templates);
        c.profile_form.full_name = "Ayşe Uzlaştırmacı".into();
        c.profile_form.tc_kimlik_no = "01234567890".into();
        c.profile_form.registry_no = "12345".into();
        assert!(c.save_profile(), "{}", c.message);
        c.new_case();
        c.case_form.agency_name = "Küçükçekmece".into();
        c.case_form.conciliation_no = "2026/11".into();
        c.case_form.investigation_no = "2026/100".into();
        c.case_form.offense_summary = "Örnek suç".into();
        c.case_form.process_start_date_text = "11.11.2026".into();
        assert!(c.save_case(), "{}", c.message);
        for (first, tc) in [
            ("Deniz", "10000000008"),
            ("Ece", "10000000016"),
            ("Can", "10000000024"),
        ] {
            c.reset_party_form();
            c.party_form.first_name = first.into();
            c.party_form.last_name = "Örnek".into();
            c.party_form.tc_kimlik_no = tc.into();
            assert!(c.add_party(), "{}", c.message);
        }
        c.clear_message();
        let d = driver();
        crate::sync::init_editor_options(&d.ui);
        let state = Rc::new(RefCell::new(AppState::new(c, root.clone(), 0, (false, [0, 0, 0]))));
        {
            let mut st = state.borrow_mut();
            sync_case_form(&d.ui, &st.controller);
            sync_view(&d.ui, &mut st);
        }
        register_callbacks(&d.ui, state.clone());
        Self { d, state, root }
    }

    fn wait(&self, what: &str, done: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(60);
        while !done() {
            assert!(Instant::now() < until, "Beklenen olmadı: {what}");
            std::thread::sleep(Duration::from_millis(10));
            slint::platform::update_timers_and_animations();
        }
    }

    fn idle(&self) -> bool {
        self.state.borrow().generation.is_none()
    }

    /// Dosya klasöründeki bütün dosyaların adı ve içeriği.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(folder: &Path, found: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else {
                    found.push((path.clone(), std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.root.join("Dosyalar"), &mut found);
        found.sort();
        found
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn vekiller_iki_listede_de_muvekkilin_altinda_ve_bilgileri_bagli() {
    use uzlastirma_domain::{Party, PartyRoleCode};
    let app = App::new("vekil-grup");
    let ui = &app.d.ui;
    let (case, client, lawyer) = {
        let mut st = app.state.borrow_mut();
        let c = &mut st.controller;
        let person = c.parties[0].clone();
        let mut id = String::new();
        for name in ["Özgür", "Özge"] {
            let attorney = Party {
                case_id: person.case_id, first_name: name.into(), last_name: "Temsil".into(),
                role_code: PartyRoleCode::Vekil, role_display_name: "Vekil".into(),
                bar_association: "İstanbul".into(), bar_registration_no: "123".into(),
                attorney_client_id: Some(person.id), turkey_address: "Deneme Mahallesi".into(),
                ..Default::default()
            };
            c.store.save_party(&attorney).unwrap();
            id = attorney.id.to_string();
        }
        c.reload_cases();
        assert!(c.open_case(person.case_id));
        c.selected_tab = 1;
        sync_view(ui, &mut st);
        (person.case_id.to_string(), person.id.to_string(), id)
    };
    app.d.ring();
    let rows = view(ui).get_party_rows();
    assert_eq!(rows.row_data(0).unwrap().id.as_str(), client);
    assert!(rows.row_data(1).unwrap().role_text.contains("Deniz Örnek"));
    assert_eq!(rows.row_data(2).unwrap().id.as_str(), lawyer);
    let info = ui.global::<crate::PersonInfo>();
    for key in ["", case.as_str()] {
        let fields = info.invoke_lookup(key.into(), lawyer.as_str().into());
        assert!(fields.iter().any(|f| f.label == "Müvekkil" && f.value == "Deniz Örnek"));
        assert!(fields.iter().any(|f| f.label == "Adres" && f.value == "Deneme Mahallesi"));
        let fields = info.invoke_lookup(key.into(), client.as_str().into());
        assert_eq!(fields.iter().filter(|f| f.label == "Vekil").count(), 2);
        assert!(fields.iter().any(|f| f.identity && f.value == "•••••••0008"));
        assert_eq!(info.invoke_identity_for_copy(key.into(), client.as_str().into()), "10000000008");
    }
    {
        let mut st = app.state.borrow_mut();
        st.controller.cancel_case();
        sync_view(ui, &mut st);
    }
    app.d.ring();
    let card = view(ui).get_case_rows().row_data(0).unwrap();
    let first = card.groups.row_data(0).unwrap();
    assert_eq!(card.lines, 3);
    assert_eq!(first.people.row_count(), 3);
    assert_eq!(first.people.row_data(0).unwrap().id.as_str(), client);
    assert_eq!(first.people.row_data(2).unwrap().id.as_str(), lawyer);
}

#[test]
fn uretim_arka_planda_surer_iptal_edilince_eski_belgeler_kalir() {
    let app = App::new("uretim");
    let v = view(&app.d.ui);
    v.invoke_generate_offers();
    assert!(!app.idle(), "üretim çağrısı sonucu beklemeden döner");
    // İkinci istek yeni üretim başlatmaz; dosya bu sırada silinemez.
    v.invoke_generate_report();
    v.invoke_delete_case();
    assert!(!v.get_dialog_visible());
    assert!(v.get_has_message());
    // Üretim sürerken yazılan korunur ve kaydedilmemiş sayılır.
    v.set_cf_offense_summary("Üretim sürerken yazıldı".into());
    app.wait("üretimin bitmesi", || app.idle());
    assert!(v.get_dialog_visible(), "sonuç penceresi");
    assert!(!v.get_has_message(), "aynı ileti bildirim olarak çıkmaz");
    assert_eq!(v.get_offer_docs().row_count(), 3);
    assert_eq!(v.get_cf_offense_summary(), "Üretim sürerken yazıldı");
    assert!(app.state.borrow().controller.has_unsaved_work());
    v.invoke_dialog_cancel();
    let originals = app.files();

    v.invoke_generate_offers();
    assert!(v.get_dialog_visible(), "üzerine yazma sorusu");
    assert!(!v.get_has_message(), "soru sürerken bildirim çıkmaz");
    v.invoke_dialog_primary();
    assert!(!app.idle());
    v.invoke_cancel_generation();
    assert!(v.get_generation_active() && v.get_generation_cancelling());
    app.wait("iptalin bitmesi", || app.idle());
    assert!(!v.get_generation_active());
    assert!(!v.get_dialog_visible());
    assert_eq!(v.get_message(), "Belge üretimi iptal edildi.");
    assert!(app.files() == originals, "iptal belgeleri değiştirdi veya taslak bıraktı");
}

#[test]
fn uretim_sirasinda_kapatma_once_sorar_sonra_temiz_kapanir() {
    let app = App::new("kapatma");
    let v = view(&app.d.ui);
    let before = app.files();
    v.invoke_generate_offers();
    ask_quit_during_generation(&app.d.ui, &mut app.state.borrow_mut());
    assert!(v.get_dialog_visible());
    // Soru açıkken üretim bitse de belge yayımlanmaz.
    let until = Instant::now() + Duration::from_secs(4);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
        slint::platform::update_timers_and_animations();
    }
    assert!(!app.idle() && v.get_dialog_visible());
    v.invoke_dialog_primary();
    app.wait("iptalin bitmesi", || app.idle());
    assert!(app.files() == before, "kapatma belge veya taslak bıraktı");
    assert!(!app.d.ui.window().is_visible(), "pencere kapanmadı");
}

#[test]
fn baska_dosyaya_gecilince_sonuc_yalniz_bildirimdir() {
    let app = App::new("gecis");
    let v = view(&app.d.ui);
    v.invoke_generate_offers();
    v.invoke_home();
    assert!(v.get_is_dashboard());
    app.wait("üretimin bitmesi", || app.idle());
    assert!(!v.get_dialog_visible());
    assert!(v.get_has_message());
    assert!(v.get_message().starts_with("2026/11 numaralı dosya: 3 teklif"), "{}", v.get_message());
}

#[test]
fn kaydedilmemis_dosyada_uretim_once_kaydeder_hatada_alana_gider() {
    let app = App::new("b1");
    let v = view(&app.d.ui);
    v.invoke_new_case();
    v.set_additional_type_index(0);
    v.set_petition_reason("Örnek gerekçe".into());
    v.set_cf_conciliation_no("2026/99".into());
    let revision = v.get_focus_revision();
    v.invoke_generate_additional_document();
    assert!(app.idle(), "eksik bilgiyle üretim başlamaz");
    assert_eq!((v.get_selected_tab(), v.get_focus_field().as_str()), (0, "AgencyName"));
    assert!(v.get_focus_revision() > revision);
    assert!(!v.get_err_agency().is_empty());

    v.set_cf_agency_name("İstanbul".into());
    v.set_cf_process_no("2026/5".into());
    v.set_cf_offense_summary("Örnek suç".into());
    v.invoke_generate_additional_document();
    assert!(app.idle(), "sürecin başlangıcı girilmeden üretim başlamaz");
    assert_eq!((v.get_selected_tab(), v.get_focus_field().as_str()), (0, "ProcessStartDateText"));
    assert!(!v.get_err_start_date().is_empty());

    v.set_cf_start_date("11.11.2026".into());
    v.invoke_generate_additional_document();
    assert!(!app.idle(), "{}", v.get_message());
    assert!(v.get_has_saved_case(), "üretim başlarken dosya kayıtlı görünür");
    v.invoke_save_case();
    app.wait("üretimin bitmesi", || app.idle());
    let state = app.state.borrow();
    let numbers: Vec<_> = state.controller.store.list_cases().unwrap().into_iter().map(|file| file.conciliation_no).collect();
    assert_eq!(numbers.iter().filter(|number| *number == "2026/99").count(), 1);
    assert_eq!(v.get_additional_docs().row_count(), 1);
}

#[test]
fn uretim_surerken_dosya_kapanmaz_ve_yedek_alinmaz() {
    let app = App::new("b8");
    let v = view(&app.d.ui);
    let backups = || std::fs::read_dir(app.root.join("Veriler/backups")).unwrap().flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "zip")).count();
    let marker = app.root.join("Veriler/backups/last-auto-backup.txt");
    {
        let mut st = app.state.borrow_mut();
        let form = &mut st.controller.case_form;
        form.report_result = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.".into();
        form.report_date_text = "19.11.2026".into();
        form.report_place = "Küçükçekmece".into();
        sync_case_form(&app.d.ui, &st.controller);
    }
    let before = backups();
    std::fs::remove_file(&marker).unwrap(); // otomatik yedeğin zamanı gelmiş sayılır
    v.invoke_generate_offers();
    assert!(!app.idle());
    v.invoke_close_case();
    assert!(!app.state.borrow().controller.is_case_closed());
    assert!(v.get_message().contains("Dosyayı kapatmak"), "{}", v.get_message());
    v.invoke_manual_backup();
    assert!(v.get_message().contains("Yedek almak"), "{}", v.get_message());
    crate::actions::automatic_backup_tick(&app.d.ui, &mut app.state.borrow_mut());
    crate::actions::deferred_backup_tick(&app.d.ui, &mut app.state.borrow_mut());
    assert_eq!(backups(), before, "üretim sürerken yedek alınmaz");
    app.wait("üretimin bitmesi", || app.idle());
    v.invoke_dialog_cancel();
    crate::actions::deferred_backup_tick(&app.d.ui, &mut app.state.borrow_mut());
    assert_eq!(backups(), before + 1, "ertelenen otomatik yedek alınır");
    assert!(marker.is_file());
    v.invoke_close_case();
    assert!(app.state.borrow().controller.is_case_closed(), "{}", v.get_message());
}

#[test]
fn gun_degisince_kalan_sure_yenilenir_yazilanlar_bozulmaz() {
    let app = App::new("b13");
    let v = view(&app.d.ui);
    let stale = app.state.borrow().day.pred_opt().unwrap();
    let tick = || crate::sync::refresh_day(&app.d.ui, &mut app.state.borrow_mut());

    // Düzenleyici: yalnız tarih bilgisi yenilenir, yazılmakta olan alanlara dokunulmaz.
    v.set_cf_offense_summary("Yazılıyor".into());
    v.set_deadline_summary("dünkü bilgi".into());
    tick();
    assert_eq!(v.get_deadline_summary(), "dünkü bilgi", "gün değişmediyse yenilenmez");
    app.state.borrow_mut().day = stale;
    tick();
    assert!(v.get_deadline_summary().starts_with("Son gün: "), "{}", v.get_deadline_summary());
    assert_eq!(v.get_cf_offense_summary(), "Yazılıyor");

    // Anasayfa: arama kutusunda bekleyen yazı korunur.
    app.state.borrow_mut().controller.cancel_case();
    sync_view(&app.d.ui, &mut app.state.borrow_mut());
    assert!(v.get_is_dashboard());
    let mut row = v.get_case_rows().row_data(0).unwrap();
    let expected = row.days_text.clone();
    row.days_text = "dünkü bilgi".into();
    v.get_case_rows().set_row_data(0, row);
    v.set_search_text("2026/1".into());
    app.state.borrow_mut().pending_search = Some("2026/1".into());
    app.state.borrow_mut().day = stale;
    tick();
    assert_eq!(v.get_case_rows().row_data(0).unwrap().days_text, expected);
    assert_eq!(v.get_search_text(), "2026/1");
    assert_eq!(app.state.borrow().pending_search.as_deref(), Some("2026/1"));
}

#[test]
fn rapor_sonucu_ve_ek_sure_karari_formdan_tek_kaynaktan_okunur() {
    let app = App::new("form-tek-kaynak");
    let ui = &app.d.ui;
    let v = view(ui);
    app.d.ring();

    // Rapor sonucu seçimi türü ve hazır anlatımı günceller; özel anlatım korunur.
    v.set_selected_tab(4);
    crate::actions::action_tab_changed(ui, &mut app.state.borrow_mut(), 4);
    let result_options = v.get_result_options();
    let edimli_row = (0..result_options.row_count())
        .find(|index| result_options.row_data(*index).map(|text| text.as_str() == "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.").unwrap_or(false))
        .expect("edimli sonuç seçeneği");
    v.set_cf_result_index(edimli_row as i32);
    v.invoke_report_result_changed();
    {
        let st = app.state.borrow();
        assert_eq!(st.controller.case_form.report_result, "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.");
        assert_eq!(st.controller.report_form.type_index, uzlastirma_domain::ReportType::WithPerformance as usize);
        assert_eq!(st.controller.report_form.narrative, uzlastirma_domain::report_narrative_preset(1));
    }
    assert_eq!(v.get_report_narrative(), uzlastirma_domain::report_narrative_preset(1));
    assert!(v.get_is_case_dirty());
    v.set_report_narrative("Kullanıcının özel anlatımı".into());
    let anlamsiz_row = (0..result_options.row_count())
        .find(|index| result_options.row_data(*index).map(|text| text.as_str() == "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.").unwrap_or(false))
        .unwrap();
    v.set_cf_result_index(anlamsiz_row as i32);
    v.invoke_report_result_changed();
    assert_eq!(v.get_report_narrative(), "Kullanıcının özel anlatımı");
    {
        let st = app.state.borrow();
        assert_eq!(st.controller.report_form.type_index, uzlastirma_domain::ReportType::WithoutPerformance as usize);
    }

    // Kayıtlı edimler rapor ekranındaki kompakt listede görünür.
    {
        let mut st = app.state.borrow_mut();
        let case_id = st.controller.current_case.as_ref().unwrap().id;
        st.controller.report_items = vec![uzlastirma_domain::PerformanceItem {
            report_id: uuid::Uuid::new_v4(),
            description: "Örnek edim".into(),
            recipient: "Deniz Örnek".into(),
            sort_order: 1,
            ..Default::default()
        }];
        let _ = case_id;
        st.controller.selected_tab = 4;
        sync_view(ui, &mut st);
    }
    app.d.ring();
    let lines: Vec<String> = v.get_report_item_lines().iter().map(|line| line.to_string()).collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("1. Açıklama: Örnek edim"), "{lines:?}");
    assert!(lines[0].contains("Alıcı: Deniz Örnek"), "{lines:?}");
    assert!(v.get_report_item_lines().row_count() == 1);
}

#[test]
fn dugme_yok_olunca_kisayol_odagi_kaybolmaz() {
    let d = driver();
    let v = view(&d.ui);
    let home_hits = Rc::new(RefCell::new(0));
    {
        let hits = home_hits.clone();
        v.on_home(move || *hits.borrow_mut() += 1);
    }

    // 1. Dosyayı kapat / Dosyayı yeniden aç (case_closed değişimi)
    v.set_is_dashboard(false);
    v.set_is_editor(true);
    v.set_has_saved_case(true);
    v.set_selected_tab(4);
    v.set_is_case_closed(false);
    d.ring();
    v.set_is_case_closed(true);
    d.ring();
    *home_hits.borrow_mut() = 0;
    d.key(Key::Escape);
    assert_eq!(*home_hits.borrow(), 1, "Dosya kapatılınca Esc çalışmalı");

    v.set_is_case_closed(false);
    d.ring();
    *home_hits.borrow_mut() = 0;
    d.key(Key::Escape);
    assert_eq!(*home_hits.borrow(), 1, "Dosya yeniden açılınca Esc çalışmalı");

    // 2. Bildirimi kullanıcı kapattığında odak shortcut-scope'a döner, otomatik kapanma yazılan kutudan odak çalmaz
    v.set_is_editor(false);
    v.set_is_profile(true);
    v.set_can_profile_back(true);
    let back_hits = Rc::new(RefCell::new(0));
    {
        let hits = back_hits.clone();
        v.on_profile_back(move || *hits.borrow_mut() += 1);
    }
    let weak = d.ui.as_weak();
    v.on_dismiss_message(move || view(&weak.unwrap()).set_has_message(false));
    v.set_message("Örnek bilgi".into());
    v.set_message_kind("success".into());
    v.set_message_revision(v.get_message_revision() + 1);
    v.set_has_message(true);
    d.ring();
    // İlk alan "Ad ve soyad"a odaklan ve 8 sn ilerlet: otomatik kapanma odağı çalmamalı.
    v.set_focus_field("FullName".into());
    v.set_focus_revision(v.get_focus_revision() + 1);
    d.skip(Duration::from_millis(50));
    d.skip(Duration::from_secs(8));
    assert!(!v.get_has_message(), "bildirim süresinde kapanmalı");
    d.send(WindowEvent::KeyPressed { text: "A".into() });
    d.send(WindowEvent::KeyReleased { text: "A".into() });
    assert_eq!(v.get_pf_full_name(), "A", "otomatik kapanan bildirim yazı odağını çalmamalı");
}

#[test]
fn ilk_kurulumda_odak_ad_ve_soyad_alanindadir() {
    let d = driver();
    let v = view(&d.ui);
    v.set_is_dashboard(false);
    v.set_is_profile(true);
    v.set_can_profile_back(false);
    v.set_focus_field("FullName".into());
    v.set_focus_revision(v.get_focus_revision() + 1);
    // İlk çizim ProfileScreen'i oluşturup init => focus-pending zamanlayıcısını başlatır.
    d.ring();
    d.skip(Duration::from_millis(50));
    d.send(WindowEvent::KeyPressed { text: "Z".into() });
    d.send(WindowEvent::KeyReleased { text: "Z".into() });
    assert_eq!(v.get_pf_full_name(), "Z", "ilk kurulumda doğrudan Ad ve soyad yazılabilmeli");
}

#[test]
fn hos_geldin_ekrani_elle_kurulum_ve_geri_donus_akisi() {
    let dir = std::env::temp_dir().join(format!("uzl-welcome-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = std::sync::Arc::new(Store::open_portable(&dir).unwrap());
    let controller = Controller::new(store, dir.join("Templates"));
    let d = driver();
    let state = Rc::new(RefCell::new(AppState::new(
        controller,
        dir.clone(),
        0,
        (false, [0, 103, 192]),
    )));
    crate::callbacks::register_callbacks(&d.ui, state.clone());
    crate::sync::sync_view(&d.ui, &mut state.borrow_mut());
    d.ring();

    let v = view(&d.ui);
    assert!(v.get_is_welcome(), "Profil yokken Hoş Geldiniz ekranı açılmalı");
    assert!(!v.get_is_profile());

    // Elle kuruluma geç -> Profil ekranı açılır ve Ad ve soyad odaklanır.
    v.invoke_start_manual_setup();
    d.ring();
    assert!(!v.get_is_welcome());
    assert!(v.get_is_profile());
    assert!(v.get_can_return_welcome());

    // Kurulum seçimine geri dön -> tekrar Hoş Geldiniz görünür.
    v.invoke_return_to_welcome();
    d.ring();
    assert!(v.get_is_welcome());
    assert!(!v.get_is_profile());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn yedek_silme_otomatik_yedek_ac_kapa_ve_ozel_baslik_kapatma_korumasi() {
    let d = Driver::new();
    let dir = std::env::temp_dir().join(format!(
        "uzl-backup-chrome-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let store = std::sync::Arc::new(Store::open_portable(&dir).unwrap());
    let mut controller = Controller::new(store.clone(), dir.join("Templates"));
    controller.profile_form.full_name = "Ayşe Demir".into();
    controller.profile_form.tc_kimlik_no = "10000000146".into();
    controller.profile_form.registry_no = "54321".into();
    assert!(controller.save_profile());

    let state = Rc::new(RefCell::new(AppState::new(
        controller,
        dir.clone(),
        0,
        (false, [0, 103, 192]),
    )));
    register_callbacks(&d.ui, state.clone());
    sync_view(&d.ui, &mut state.borrow_mut());
    d.ring();

    let v = view(&d.ui);
    v.invoke_open_backups();
    assert!(v.get_is_backup());
    assert!(v.get_auto_backup_enabled());

    // 1) Otomatik yedeklemeyi tek tıkla kapat ve yeniden aç.
    v.invoke_toggle_auto_backup();
    assert!(!v.get_auto_backup_enabled());
    v.invoke_toggle_auto_backup();
    assert!(v.get_auto_backup_enabled());

    // 2) Elle yedek oluştur ve uygulama içinden onay kutusuyla sil.
    v.invoke_manual_backup();
    let count_before = state.borrow().controller.backup_items.len();
    assert!(count_before >= 1);
    let target_path = state.borrow().controller.backup_items[0].full_path.clone();

    v.invoke_start_restore_row(target_path.clone().into());
    assert!(v.get_dialog_visible());
    v.invoke_dialog_cancel();
    assert!(!v.get_dialog_visible());

    v.invoke_request_delete_backup(target_path.clone().into());
    assert!(v.get_dialog_visible());
    v.invoke_dialog_primary();
    assert!(!v.get_dialog_visible());
    assert!(!std::path::Path::new(&target_path).exists());
    assert_eq!(state.borrow().controller.backup_items.len(), count_before - 1);

    // 3) Özel başlık çubuğu kapatma düğmesi kaydedilmemiş değişiklik varken onay penceresi açmalı.
    v.invoke_new_case();
    v.set_cf_offense_summary("Kaydedilmemiş deneme".into());
    v.invoke_window_close();
    assert!(v.get_dialog_visible(), "Özel × düğmesi kaydedilmemiş işte onay sormalı");
    v.invoke_dialog_cancel();
    assert!(!v.get_dialog_visible());

    let _ = std::fs::remove_dir_all(&dir);
}

//! Giriş kutularının Slint'te yazılamayan yardımcıları.

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{InputSupport, MainWindow};

const HISTORY_LIMIT: usize = 128;

pub fn register(ui: &MainWindow) {
    let input = ui.global::<InputSupport>();
    input.on_append_edit(append_edit);
    input.on_caret_after_mask(|raw, caret, formatted| caret_after_mask(&raw, caret, &formatted));
    input.on_next_prefix(next_prefix);
}

/// Maske metni baştan yazdığı için Slint'in geri alma geçmişi silinir; maskeli kutu kendininkini tutar.
fn append_edit(history: ModelRc<SharedString>, current: i32, previous: SharedString, next: SharedString) -> ModelRc<SharedString> {
    let count = (current + 1).max(0) as usize;
    let mut entries: Vec<_> = history.iter().take(count).skip(count.saturating_sub(HISTORY_LIMIT)).collect();
    if entries.is_empty() {
        entries.push(previous);
    }
    entries.push(next);
    ModelRc::new(VecModel::from(entries))
}

/// İmleç, solundaki rakam sayısını korur. Maske başa rakam eklediyse (telefonda 0) o da sayılır.
fn caret_after_mask(raw: &str, caret: i32, formatted: &str) -> i32 {
    let digits = |text: &str| text.bytes().filter(u8::is_ascii_digit).count();
    let caret = caret.max(0) as usize;
    let left = raw.bytes().take(caret).filter(u8::is_ascii_digit).count();
    if left == 0 {
        let prefix = formatted.bytes().take_while(|b| b.is_ascii_alphabetic() || *b == b'+').count();
        return caret.min(prefix) as i32;
    }
    let wanted = left + digits(formatted).saturating_sub(digits(raw));
    formatted
        .bytes()
        .enumerate()
        .filter(|(_, byte)| byte.is_ascii_digit())
        .nth(wanted - 1)
        .map_or(formatted.len(), |(index, _)| index + 1) as i32
}

/// Listede verilen harfle başlayan sonraki satır; yoksa -1.
fn next_prefix(options: ModelRc<SharedString>, current: i32, key: SharedString) -> i32 {
    fn lower(letter: char) -> char {
        match letter {
            'I' => 'ı',
            'İ' => 'i',
            _ => letter.to_lowercase().next().unwrap_or(letter),
        }
    }
    let Some(letter) = key.chars().next().filter(|c| c.is_alphanumeric()).map(lower) else {
        return -1;
    };
    let first = (current + 1).max(0) as usize;
    let count = options.row_count();
    (0..count)
        .map(|offset| (first + offset) % count)
        .find(|&index| options.row_data(index).and_then(|row| row.chars().next()).map(lower) == Some(letter))
        .map_or(-1, |index| index as i32)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::view;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Clipboard, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
    use slint::{Color, LogicalPosition, PlatformError, Rgb8Pixel};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    #[test]
    fn imlec_soldaki_rakam_sayisini_korur() {
        assert_eq!(caret_after_mask("0532 1923 45 67", 7, "0532 192 34 56"), 7);
        assert_eq!(caret_after_mask("05329 123 45 67", 5, "0532 912 34 56"), 6);
        assert_eq!(caret_after_mask("16.12.2026", 2, "16.12.2026"), 2);
        assert_eq!(caret_after_mask("TR162 3456", 5, "TR16 2345 6"), 6);
        assert_eq!(caret_after_mask("532 123 45 67", 0, "0532 123 45 67"), 0);
    }

    #[test]
    fn maske_basa_rakam_ekleyince_imlec_yazilanin_arkasindadir() {
        assert_eq!(caret_after_mask("5", 1, "05"), 2);
        assert_eq!(caret_after_mask("33", 2, "TR33"), 4);
    }

    #[test]
    fn harfle_atlama_turkce_harfleri_tanir_ve_basa_doner() {
        let options = ModelRc::new(VecModel::from(["Isparta", "İzmir", "Şırnak", "Iğdır"].map(SharedString::from).to_vec()));
        let next = |current, key: &str| next_prefix(options.clone(), current, key.into());
        assert_eq!(next(-1, "ı"), 0);
        assert_eq!(next(0, "I"), 3);
        assert_eq!(next(3, "ı"), 0);
        assert_eq!(next(0, "i"), 1);
        assert_eq!(next(0, "ş"), 2);
        assert_eq!(next(0, "z"), -1);
        assert_eq!(next(0, " "), -1);
    }

    #[test]
    fn gecmis_ilk_hali_saklar_ve_ileri_adimlari_atar() {
        let first = append_edit(ModelRc::default(), -1, "".into(), "1".into());
        assert_eq!(first.iter().collect::<Vec<_>>(), ["", "1"]);
        let branched = append_edit(first, 0, "".into(), "2".into());
        assert_eq!(branched.iter().collect::<Vec<_>>(), ["", "2"]);
    }

    /// Pencere açmadan gerçek arayüzü sürer; panosu bellektedir, kullanıcının panosuna dokunmaz.
    struct Headless(Rc<MinimalSoftwareWindow>, Rc<RefCell<String>>, Instant, Rc<Cell<Duration>>);

    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
        fn duration_since_start(&self) -> Duration {
            self.2.elapsed() + self.3.get()
        }
        fn set_clipboard_text(&self, text: &str, _: Clipboard) {
            *self.1.borrow_mut() = text.into();
        }
        fn clipboard_text(&self, _: Clipboard) -> Option<String> {
            Some(self.1.borrow().clone())
        }
    }

    const SIZE: (usize, usize) = (1366, 860);

    pub(crate) struct Driver {
        window: Rc<MinimalSoftwareWindow>,
        pub(crate) ui: MainWindow,
        clipboard: Rc<RefCell<String>>,
        skipped: Rc<Cell<Duration>>,
    }

    impl Driver {
        pub(crate) fn new() -> Self {
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            let clipboard = Rc::new(RefCell::new(String::new()));
            let skipped = Rc::new(Cell::new(Duration::ZERO));
            slint::platform::set_platform(Box::new(Headless(window.clone(), clipboard.clone(), Instant::now(), skipped.clone()))).unwrap();
            let ui = MainWindow::new().unwrap();
            register(&ui);
            window.set_size(slint::PhysicalSize::new(SIZE.0 as u32, SIZE.1 as u32));
            ui.show().unwrap();
            window.dispatch_event(WindowEvent::WindowActiveChanged(true));
            Self { window, ui, clipboard, skipped }
        }
        /// Beklemeden saati ileri alır.
        pub(crate) fn skip(&self, time: Duration) {
            self.skipped.set(self.skipped.get() + time);
            slint::platform::update_timers_and_animations();
        }
        pub(crate) fn send(&self, event: WindowEvent) {
            self.ui.window().dispatch_event(event);
            slint::platform::update_timers_and_animations();
        }
        pub(crate) fn key(&self, key: impl Into<SharedString>) {
            let text = key.into();
            self.send(WindowEvent::KeyPressed { text: text.clone() });
            self.send(WindowEvent::KeyReleased { text });
        }
        pub(crate) fn write(&self, text: &str) {
            for letter in text.chars() {
                self.key(letter);
            }
        }
        fn ctrl(&self, letter: char) {
            self.send(WindowEvent::KeyPressed { text: Key::Control.into() });
            self.key(letter);
            self.send(WindowEvent::KeyReleased { text: Key::Control.into() });
        }
        fn altgr(&self, letter: char) {
            self.send(WindowEvent::KeyPressed { text: Key::Control.into() });
            self.send(WindowEvent::KeyPressed { text: Key::Alt.into() });
            self.key(letter);
            self.send(WindowEvent::KeyReleased { text: Key::Alt.into() });
            self.send(WindowEvent::KeyReleased { text: Key::Control.into() });
        }
        fn hover(&self, (x, y): (f32, f32)) {
            self.send(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) });
        }
        fn wait_ms(&self, ms: u64) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            slint::platform::update_timers_and_animations();
        }
        fn click(&self, (x, y): (f32, f32)) {
            let (position, button) = (LogicalPosition::new(x, y), PointerEventButton::Left);
            self.send(WindowEvent::PointerPressed { position, button });
            self.send(WindowEvent::PointerReleased { position, button });
        }
        /// Çizilen karede odak halkasının ortası; halka yoksa `None`. Halka rengi başka yerde kullanılmaz.
        pub(crate) fn ring(&self) -> Option<(f32, f32)> {
            let (left, right, top, bottom) = self.ring_bounds()?;
            Some(((left + right) as f32 / 2.0, (top + bottom) as f32 / 2.0))
        }
        fn ring_bounds(&self) -> Option<(usize, usize, usize, usize)> {
            self.ui.global::<crate::AppTheme>().set_accent_focus(Color::from_rgb_u8(255, 0, 255));
            slint::platform::update_timers_and_animations();
            self.window.request_redraw();
            let mut frame = vec![Rgb8Pixel::default(); SIZE.0 * SIZE.1];
            self.window.draw_if_needed(|renderer| {
                renderer.render(&mut frame, SIZE.0);
            });
            let marked = || frame.iter().enumerate().filter(|(_, p)| (p.r, p.g, p.b) == (255, 0, 255)).map(|(i, _)| i);
            let (left, right) = (marked().map(|i| i % SIZE.0).min()?, marked().map(|i| i % SIZE.0).max()?);
            let (top, bottom) = (marked().next()? / SIZE.0, marked().last()? / SIZE.0);
            Some((left, right, top, bottom))
        }
        /// Tab ile `stops` denetimi gezer, her birine tıklar; halkası tıklamadan sonra da kalanların sayısını verir.
        fn count_rings_after_click(&self, stops: usize) -> usize {
            let mut kept = 0;
            for stop in 0..stops {
                self.key(Key::Tab);
                let center = self.ring().unwrap_or_else(|| panic!("Tab halkayı göstermedi: durak {stop}"));
                self.click(center);
                let after_click = self.ring();
                self.click((2.0, 2.0)); // açılan listeyi kapatır, odağı değiştirmez
                assert_eq!(self.ring(), after_click, "liste kapanınca halka değişti: durak {stop}");
                kept += usize::from(after_click.is_some());
                self.send(WindowEvent::WindowActiveChanged(false));
                self.send(WindowEvent::WindowActiveChanged(true));
                assert_eq!(self.ring(), after_click, "pencere yeniden etkinleşince halka değişti: durak {stop}");
                self.key(Key::Alt);
                assert_eq!(self.ring(), after_click, "yalnız Alt halkayı değiştirdi: durak {stop}");
                self.key(Key::F5);
                assert_eq!(self.ring(), Some(center), "tuşa basılınca halka görünmedi: durak {stop}");
                self.send(WindowEvent::WindowActiveChanged(false));
                self.send(WindowEvent::WindowActiveChanged(true));
                assert_eq!(self.ring(), Some(center), "klavye halkası pencere değişince kayboldu: durak {stop}");
            }
            kept
        }
        /// Tab ile ilerler; yazılan harf aranan alana düşünce durur ve alanı boş bırakır.
        pub(crate) fn tab_to(&self, probe: char, value: impl Fn(&MainWindow) -> SharedString) {
            for _ in 0..40 {
                self.key(Key::Tab);
                let before = value(&self.ui);
                self.key(probe);
                if value(&self.ui) != before {
                    self.ctrl('a');
                    self.key(Key::Delete);
                    return;
                }
            }
            panic!("Alana Tab ile ulaşılamadı");
        }
    }

    #[test]
    fn adli_kurumlar_dar_pencerede_arama_klavye_ve_fareyle_secilir() {
        let d = Driver::new();
        d.window.set_size(slint::PhysicalSize::new(640, 480));
        let view = view(&d.ui);
        view.set_is_dashboard(false);
        view.set_is_editor(true);
        view.set_cf_agency_name("".into());

        // Gerçek HSK kataloğuyla canlı arama bağla.
        let weak = d.ui.as_weak();
        view.on_agency_query_changed(move |query| {
            let Some(ui) = weak.upgrade() else { return };
            let (items, total) = uzlastirma_domain::search_agencies(&query, &[], 40);
            let rows: Vec<crate::AgencyOptionRow> = items
                .into_iter()
                .map(|s| crate::AgencyOptionRow {
                    name: s.name.into(),
                    detail: s.detail.into(),
                    is_custom: s.is_custom,
                })
                .collect();
            crate::view(&ui).set_agency_suggestions(ModelRc::new(VecModel::from(rows)));
            crate::view(&ui).set_agency_suggestion_footer(format!("{total} adliye").into());
        });
        let _ = d.ring_bounds();

        let input = d.ui.global::<InputSupport>();
        input.set_focus_label("Adli kurum".into());
        input.set_focus_revision(1);
        d.skip(Duration::from_millis(16));
        d.key(Key::F5);
        let (left, right, top, bottom) = d.ring_bounds().expect("Kurum kutusu odaklandı");
        let combo_center = ((left + right) as f32 / 2.0, (top + bottom) as f32 / 2.0);

        // 1. Açılır pencere açılır, "kadıköy" yazılınca bağlı adliye "İstanbul Anadolu" Enter ile seçilir.
        d.click(combo_center);
        d.write("kadıköy");
        assert!(view.get_agency_suggestions().row_count() >= 1);
        assert_eq!(
            view.get_agency_suggestions().row_data(0).unwrap().name.as_str(),
            "İstanbul Anadolu"
        );
        d.key(Key::Return);
        assert_eq!(view.get_cf_agency_name().as_str(), "İstanbul Anadolu");

        // 2. Klavye oklarıyla eş adlı "ereğli" sonuçları arasında gezip ikinci kaydı seçme.
        d.click(combo_center);
        d.write("ereğli");
        assert!(view.get_agency_suggestions().row_count() >= 2);
        d.key(Key::DownArrow);
        d.key(Key::Return);
        assert_eq!(view.get_cf_agency_name().as_str(), "Ereğli (Zonguldak)");

        // 3. Listede olmayan yeni/özel adliye serbestçe yazılabilmeli.
        d.click(combo_center);
        d.write("Örnek Yeni Adliye");
        d.key(Key::Return);
        assert_eq!(view.get_cf_agency_name().as_str(), "Örnek Yeni Adliye");

        // 4. Açık listede Esc mevcut seçimi değiştirmeden kapatır.
        d.click(combo_center);
        d.write("ankara");
        d.key(Key::Escape);
        assert_eq!(view.get_cf_agency_name().as_str(), "Örnek Yeni Adliye");
    }

    #[test]
    fn istinabe_talimat_bassavciligi_aranabilir_hsk_listesinden_secilir() {
        let d = Driver::new();
        d.window.set_size(slint::PhysicalSize::new(960, 700));
        let view = view(&d.ui);
        view.set_is_dashboard(false);
        view.set_is_editor(true);
        view.set_selected_tab(3); // Ek belgeler
        view.set_additional_type_index(3); // İstinabe dilekçesi
        view.set_supp_authority("".into());

        let weak = d.ui.as_weak();
        view.on_supp_authority_query_changed(move |query| {
            let Some(ui) = weak.upgrade() else { return };
            let (items, total) = uzlastirma_domain::search_agencies(&query, &[], 40);
            let rows: Vec<crate::AgencyOptionRow> = items
                .into_iter()
                .map(|s| crate::AgencyOptionRow {
                    name: s.name.into(),
                    detail: s.detail.into(),
                    is_custom: s.is_custom,
                })
                .collect();
            crate::view(&ui).set_supp_authority_suggestions(ModelRc::new(VecModel::from(rows)));
            crate::view(&ui).set_supp_authority_footer(format!("{total} adliye").into());
        });
        let _ = d.ring_bounds();

        let input = d.ui.global::<InputSupport>();
        input.set_focus_label("Talimatın gönderileceği başsavcılık".into());
        input.set_focus_revision(1);
        d.skip(Duration::from_millis(16));
        d.key(Key::F5);
        let (left, right, top, bottom) = d.ring_bounds().expect("İstinabe başsavcılık kutusu odaklandı");
        let combo_center = ((left + right) as f32 / 2.0, (top + bottom) as f32 / 2.0);

        d.click(combo_center);
        d.write("sincan");
        assert!(view.get_supp_authority_suggestions().row_count() >= 1);
        assert_eq!(
            view.get_supp_authority_suggestions().row_data(0).unwrap().name.as_str(),
            "Ankara Batı"
        );
        d.key(Key::Return);
        assert_eq!(view.get_supp_authority().as_str(), "Ankara Batı");
    }

    #[test]
    fn profil_kutulari_dar_ve_genis_pencerede_ortak_sutunlara_hizalanir() {
        let d = Driver::new();
        view(&d.ui).set_is_dashboard(false);
        view(&d.ui).set_is_profile(true);
        let input = d.ui.global::<InputSupport>();
        let fields = [
            "Ad ve soyad", "T.C. kimlik numarası", "Uzlaştırmacı sicil numarası",
            "Telefon", "E-posta adresi", "Banka / şube", "IBAN", "Adres",
        ];
        for (width, height, columns) in [(640, 730, 2), (1024, 730, 3), (1366, 860, 3)] {
            d.window.set_size(slint::PhysicalSize::new(width, height));
            let _ = d.ring_bounds();
            let bounds: Vec<_> = fields.iter().map(|&name| {
                input.set_focus_label(name.into());
                input.set_focus_revision(input.get_focus_revision() + 1);
                d.skip(Duration::from_millis(16));
                d.ring_bounds().unwrap_or_else(|| panic!("{name} alanı görünür ve odaklanabilir olmalı"))
            }).collect();
            let (left, right, _, _) = bounds[0];
            for (index, &(l, r, _, _)) in bounds[..6].iter().enumerate() {
                assert!((r - l).abs_diff(right - left) <= 1, "{} genişliği", fields[index]);
                assert_eq!(l, bounds[index % columns].0, "{} sütunu", fields[index]);
            }
            assert_eq!((bounds[6].0, bounds[6].1), (bounds[7].0, bounds[7].1), "IBAN ve adres kenarları");
            assert_eq!(bounds[6].0, left);
        }
    }

    fn contrast(a: Color, b: Color) -> f64 {
        let luminance = |c: Color| {
            let part = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(c.red()) + 0.7152 * part(c.green()) + 0.0722 * part(c.blue())
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    // Slint platformu iş parçacığı başınadır; her test kendi penceresini kurar.
    #[test]
    fn giris_kutulari_klavye_pano_fare_ve_kontrast() {
        let d = Driver::new();
        d.ui.global::<crate::AppTheme>().set_motion(false);

        // Odak halkası. Ana ekran: yeni dosya, 6 menü, yeni dosya, arama, durum listesi
        assert_eq!(d.ring(), None);
        assert_eq!(d.count_rings_after_click(10), 1, "tıklamadan sonra yalnız arama kutusunda halka kalır");
        // Ek belge: 7 yan menü, başlıktaki 3 düğme, 5 sekme, 2 liste, onay kutusu
        view(&d.ui).set_is_dashboard(false);
        view(&d.ui).set_is_editor(true);
        view(&d.ui).set_has_saved_case(true);
        view(&d.ui).set_case_title("2026/1".into());
        view(&d.ui).set_selected_tab(3);
        view(&d.ui).set_additional_type_index(4);
        view(&d.ui).set_supplementary_parties(ModelRc::new(VecModel::from(vec!["Ayşe Örnek".into()])));
        view(&d.ui).set_service_parties(ModelRc::new(VecModel::from(vec![crate::OptionRow { id: "1".into(), label: "Ayşe Örnek".into(), selected: false }])));
        assert_eq!(d.count_rings_after_click(7 + 3 + 5 + 3), 0);
        // Yedekleme ekranı: otomatik yedek düğmesi, 2 yedek düğmesi, 2 satır düğmesi
        view(&d.ui).set_is_editor(false);
        view(&d.ui).set_is_backup(true);
        view(&d.ui).set_backup_rows(ModelRc::new(VecModel::from(vec![crate::BackupRow {
            path: "C:\\yedek.zip".into(),
            file_name: "yedek.zip".into(),
            title: "24 Aralık 2026, 07:59 · Elle alındı · 810 KB".into(),
            ..Default::default()
        }])));
        assert_eq!(d.count_rings_after_click(7 + 5), 0);
        // İletişim penceresi Tab'ı kendisi dağıtır
        view(&d.ui).set_dialog_primary_text("Tamam".into());
        view(&d.ui).set_dialog_visible(true);
        assert_eq!(d.ring(), None);
        d.key(Key::Tab);
        let cancel = d.ring().expect("Tab ilk düğmede halkayı göstermedi");
        d.key(Key::Tab);
        assert!(d.ring().is_some_and(|primary| primary != cancel));
        view(&d.ui).set_dialog_visible(false);
        view(&d.ui).set_is_backup(false);

        // Tek satır: seçme, pano, geri alma
        view(&d.ui).set_is_profile(true);
        d.tab_to('x', |ui| view(ui).get_pf_full_name());
        d.write("Çağrı Işık");
        assert_eq!(view(&d.ui).get_pf_full_name(), "Çağrı Işık");
        d.ctrl('a');
        d.ctrl('c');
        assert_eq!(*d.clipboard.borrow(), "Çağrı Işık");
        d.ctrl('x');
        assert_eq!(view(&d.ui).get_pf_full_name(), "");
        d.ctrl('v');
        assert_eq!(view(&d.ui).get_pf_full_name(), "Çağrı Işık");
        d.ctrl('z');
        assert_eq!(view(&d.ui).get_pf_full_name(), "");

        // Maskeli kutu: 0 kendiliğinden eklenir, satır ortasında imleç yerinde kalır, geri alınır
        let folder = std::env::temp_dir().join(format!("uzl-giris-{}", std::process::id()));
        let store = uzlastirma_persistence::Store::new(folder.join("Veriler"), folder.join("Dosyalar")).unwrap();
        let controller = RefCell::new(uzlastirma_app_core::Controller::new(store.into(), folder.clone()));
        let weak = d.ui.as_weak();
        view(&d.ui).on_live_edited(move |field, text| {
            let ui = weak.unwrap();
            let field = uzlastirma_app_core::LiveField::from_ui_key(&field).unwrap();
            let outcome = controller.borrow_mut().live_edit(field, &text);
            if field == uzlastirma_app_core::LiveField::ProfilePhone {
                view(&ui).set_pf_phone(outcome.value.into());
            }
        });
        d.tab_to('1', |ui| view(ui).get_pf_phone());
        d.write("5321234567");
        assert_eq!(view(&d.ui).get_pf_phone(), "0532 123 45 67");
        d.key(Key::Home);
        for _ in 0..3 {
            d.key(Key::RightArrow);
        }
        d.key(Key::Delete);
        d.write("5");
        assert_eq!(view(&d.ui).get_pf_phone(), "0535 123 45 67");
        d.key(Key::Delete);
        d.key(Key::Backspace);
        d.write("2");
        assert_eq!(view(&d.ui).get_pf_phone(), "0532 123 45 67");
        let before = view(&d.ui).get_pf_phone();
        d.key(Key::Backspace);
        assert_ne!(view(&d.ui).get_pf_phone(), before);
        d.ctrl('z');
        assert_eq!(view(&d.ui).get_pf_phone(), before);
        view(&d.ui).on_live_edited(|_, _| {});
        let _ = std::fs::remove_dir_all(&folder);

        // Çok satır: Enter yeni satır açar
        d.tab_to('x', |ui| view(ui).get_pf_address());
        d.write("Bir");
        d.key(Key::Return);
        d.write("İki");
        assert_eq!(view(&d.ui).get_pf_address(), "Bir\nİki");

        // Liste
        view(&d.ui).set_is_profile(false);
        view(&d.ui).set_is_dashboard(true);
        let options: Vec<SharedString> = (0..12).map(|i| format!("{} seçenek", (b'a' + i) as char).into()).collect();
        view(&d.ui).set_filter_options(ModelRc::new(VecModel::from(options)));
        let picked = Rc::new(RefCell::new(Vec::new()));
        let log = picked.clone();
        view(&d.ui).on_filter_changed(move |index| log.borrow_mut().push(index));
        view(&d.ui).set_filter_index(0);
        d.tab_to('x', |ui| view(ui).get_search_text());
        d.key(Key::Tab);
        d.key(Key::DownArrow);
        assert_eq!(view(&d.ui).get_filter_index(), 1);
        d.key('h');
        assert_eq!(view(&d.ui).get_filter_index(), 7);
        d.key(Key::Return);
        d.key(Key::End);
        assert_eq!(view(&d.ui).get_filter_index(), 7, "açık listede ok tuşları yalnız vurguyu taşır");
        d.key(Key::Escape);
        assert_eq!(view(&d.ui).get_filter_index(), 7);
        d.key(Key::Return);
        d.key(Key::Home);
        d.key(Key::DownArrow);
        d.key(Key::Return);
        assert_eq!(view(&d.ui).get_filter_index(), 1);
        assert_eq!(*picked.borrow(), [1, 7, 1]);
        // Tekerlek sayfanın her yerinde kapalı listeyi değiştirmez
        for x in (300..1340).step_by(40) {
            for y in (20..400).step_by(20) {
                let position = LogicalPosition::new(x as f32, y as f32);
                d.send(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -120.0 });
            }
        }
        assert_eq!(view(&d.ui).get_filter_index(), 1);
        let position = LogicalPosition::new(2.0, 2.0);
        d.send(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        d.send(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });

        // Kontrast: iki tema, farklı Windows vurgu renkleri (sarı, açık sarı, camgöbeği dahil)
        for accent in [
            [0, 120, 212],
            [136, 23, 152],
            [169, 77, 193],
            [255, 185, 0],
            [255, 241, 0],
            [0, 183, 195],
            [16, 124, 16],
            [232, 17, 35],
            [76, 74, 72],
        ] {
            for dark in [false, true] {
                crate::theme::apply_theme(&d.ui, 0, dark, accent);
                assert_eq!(view(&d.ui).get_theme_label(), "Tema: Windows");
                assert_eq!(view(&d.ui).get_theme_mode(), 0);
                let t = d.ui.global::<crate::AppTheme>();
                let check = |name: &str, front: Color, back: Color, least: f64| {
                    let ratio = contrast(front, back);
                    assert!(ratio >= least, "{name}: {ratio:.2} < {least} (koyu={dark}, vurgu={accent:?})");
                    if accent == [136, 23, 152] {
                        println!("koyu={dark} {name}: {ratio:.2}");
                    }
                };
                for (place, back) in [
                    ("kart", t.get_surface()),
                    ("panel", t.get_surface_2()),
                    ("zemin", t.get_canvas()),
                    ("menü", t.get_sidebar()),
                ] {
                    check(&format!("text-3 / {place}"), t.get_text_3(), back, 4.5);
                    check(&format!("text-2 / {place}"), t.get_text_2(), back, 4.5);
                }
                check("kutu kenarlığı / kart", t.get_input_line(), t.get_surface(), 3.0);
                check("kutu kenarlığı / panel", t.get_input_line(), t.get_surface_2(), 3.0);
                check("hata kenarlığı ve yazısı / kart", t.get_danger(), t.get_surface(), 4.5);
                check("hata yazısı / panel", t.get_danger(), t.get_surface_2(), 4.5);
                check("odak halkası / kart", t.get_accent_focus(), t.get_surface(), 3.0);
                check("pasif düğme", t.get_disabled_text(), t.get_disabled_bg(), 3.0);
                check("ana düğme", t.get_on_accent(), t.get_accent(), 4.5);
                check("ana düğme (hover)", t.get_on_accent(), t.get_accent_hover(), 4.5);
                check("ana düğme (basılı)", t.get_on_accent(), t.get_accent_pressed(), 4.5);
                check("vurgu yazısı / kart", t.get_accent_text(), t.get_surface(), 4.5);
                check("vurgu yazısı / panel", t.get_accent_text(), t.get_surface_2(), 4.5);
                check("kırmızı düğme", t.get_on_danger(), t.get_danger_fill(), 4.5);
                check("kırmızı yazılı düğme", t.get_danger_text(), t.get_surface(), 4.5);
                if accent == [255, 185, 0] {
                    // Sarı vurgu kahverengiye çökmemeli; canlı sarı kalıp koyu metin kullanmalı.
                    let a = t.get_accent();
                    assert!(a.red() >= 240 && a.green() >= 175 && a.blue() <= 40, "sarı vurgu bozuldu: {a:?}");
                    assert!(t.get_on_accent().red() < 40, "sarı üzerinde koyu metin beklenir");
                }
            }
        }
        crate::theme::apply_theme(&d.ui, 1, false, [0, 120, 212]);
        assert_eq!(view(&d.ui).get_theme_label(), "Tema: Açık");
        assert_eq!(view(&d.ui).get_theme_mode(), 1);
        crate::theme::apply_theme(&d.ui, 2, true, [0, 120, 212]);
        assert_eq!(view(&d.ui).get_theme_label(), "Tema: Koyu");
        assert_eq!(view(&d.ui).get_theme_mode(), 2);

        // Kısayollar (U-6): metin kutusunda yazarken de çalışır, onay penceresinde çalışmaz, AltGr çakışmaz.
        let events = Rc::new(RefCell::new(Vec::<String>::new()));
        let push = |name: &'static str| {
            let log = events.clone();
            move || log.borrow_mut().push(name.into())
        };
        view(&d.ui).on_save_case(push("save_case"));
        view(&d.ui).on_save_profile(push("save_profile"));
        view(&d.ui).on_new_case(push("new_case"));
        view(&d.ui).on_focus_search(push("focus_search"));
        view(&d.ui).on_home(push("home"));
        view(&d.ui).on_profile_back(push("profile_back"));
        view(&d.ui).on_open_about(push("open_about"));
        view(&d.ui).on_close_about(push("close_about"));
        view(&d.ui).on_dialog_cancel(push("dialog_cancel"));
        {
            let log = events.clone();
            view(&d.ui).on_tab_changed(move |idx| log.borrow_mut().push(format!("tab:{idx}")));
        }

        // Düzenleyicide metin kutusundayken Ctrl+S, Ctrl+N, Ctrl+F, Ctrl+1..5, F1, Esc
        view(&d.ui).set_is_dashboard(false);
        view(&d.ui).set_is_profile(false);
        view(&d.ui).set_is_backup(false);
        view(&d.ui).set_is_about(false);
        view(&d.ui).set_is_editor(true);
        view(&d.ui).set_selected_tab(0);
        d.tab_to('x', |ui| view(ui).get_cf_conciliation_no());
        events.borrow_mut().clear();

        // AltGr (Windows'ta Ctrl+Alt) ile Türkçe Q karakterleri hiçbir kısayolu tetiklemez.
        for ch in ['@', '€', '#', '{', '[', 's', 'n', 'f', '1', '2', '3'] {
            d.altgr(ch);
        }
        assert!(events.borrow().is_empty(), "AltGr kısayol tetikledi: {:?}", *events.borrow());
        // AltGr ile yazılan karakterler metin kutusuna ulaşır.
        let typed = view(&d.ui).get_cf_conciliation_no();
        assert!(typed.contains('@') && typed.contains('#') && typed.contains('['));

        d.ctrl('s');
        d.ctrl('n');
        d.ctrl('f');
        for digit in ['1', '2', '3', '4', '5'] {
            d.ctrl(digit);
        }
        d.key(Key::F1);
        d.key(Key::Escape);
        assert_eq!(
            *events.borrow(),
            vec![
                "save_case",
                "new_case",
                "focus_search",
                "tab:0",
                "tab:1",
                "tab:2",
                "tab:3",
                "tab:4",
                "open_about",
                "home"
            ]
        );

        // Profil ekranında Ctrl+S profili kaydeder, Esc geri döner.
        events.borrow_mut().clear();
        view(&d.ui).set_is_editor(false);
        view(&d.ui).set_is_profile(true);
        view(&d.ui).set_can_profile_back(true);
        d.tab_to('x', |ui| view(ui).get_pf_full_name());
        d.ctrl('s');
        d.key(Key::Escape);
        assert_eq!(*events.borrow(), vec!["save_profile", "profile_back"]);

        // Ayarlar ve hakkında ekranında Esc kapatır.
        events.borrow_mut().clear();
        view(&d.ui).set_is_profile(false);
        view(&d.ui).set_is_about(true);
        d.key(Key::Escape);
        assert_eq!(*events.borrow(), vec!["close_about"]);

        // Onay penceresi açıkken kısayollar çalışmaz, yalnız Esc pencereyi kapatır.
        events.borrow_mut().clear();
        view(&d.ui).set_is_about(false);
        view(&d.ui).set_is_editor(true);
        view(&d.ui).set_dialog_primary_text("Tamam".into());
        view(&d.ui).set_dialog_cancel_text("Vazgeç".into());
        view(&d.ui).set_dialog_visible(true);
        d.ctrl('s');
        d.ctrl('n');
        d.ctrl('f');
        d.ctrl('2');
        d.key(Key::F1);
        assert!(events.borrow().is_empty(), "diyalog açıkken kısayol çalıştı: {:?}", *events.borrow());
        d.key(Key::Escape);
        assert_eq!(*events.borrow(), vec!["dialog_cancel"]);
        view(&d.ui).set_dialog_visible(false);

        // Ctrl+F anasayfada arama kutusuna odaklanır (başka ekrandan geçerken de, anasayfadayken de).
        view(&d.ui).set_is_editor(false);
        view(&d.ui).set_focus_search_on_open(true);
        view(&d.ui).set_is_dashboard(true);
        view(&d.ui).set_search_text("".into());
        slint::platform::update_timers_and_animations();
        d.window.request_redraw();
        let mut full_frame = vec![Rgb8Pixel::default(); SIZE.0 * SIZE.1];
        d.window.draw_if_needed(|r| { r.render(&mut full_frame, SIZE.0); });
        slint::platform::update_timers_and_animations();
        d.write("2026");
        assert_eq!(view(&d.ui).get_search_text(), "2026");
        // Anasayfadayken başka düğmeye odaklanıp tekrar Ctrl+F (search_focus_seq) ile arama kutusuna dön:
        d.key(Key::Tab);
        view(&d.ui).set_search_text("".into());
        view(&d.ui).set_search_focus_seq(view(&d.ui).get_search_focus_seq() + 1);
        slint::platform::update_timers_and_animations();
        d.write("105");
        assert_eq!(view(&d.ui).get_search_text(), "105");

        // İpucu (U-6): gecikmeli, fare ve klavye odağıyla çıkar, kısayol gösterir, pencereden taşmaz.
        let tip = d.ui.global::<crate::TooltipState>();
        tip.set_delay(40);
        d.window.set_size(slint::PhysicalSize::new(640, 560));
        d.send(WindowEvent::Resized { size: slint::LogicalSize::new(640.0, 560.0) });
        d.window.request_redraw();
        let mut small_frame = vec![Rgb8Pixel::default(); 640 * 560];
        d.window.draw_if_needed(|r| { r.render(&mut small_frame, 640); });

        // Dar pencerede sol menü simgeleri 40×40 (x: 16..56). Yeni dosya düğmesine fareyle gel:
        d.hover((36.0, 88.0));
        assert!(tip.get_active(), "fare üzerine gelince ipucu zamanlayıcısı başlamalı");
        assert!(!tip.get_shown(), "ipucu gecikme dolmadan görünmemeli");
        assert_eq!(tip.get_text(), "Yeni dosya (Ctrl+N)");
        d.wait_ms(60);
        assert!(tip.get_shown(), "gecikme dolunca ipucu görünmeli");
        assert!(tip.get_popup_x() >= 0.0 && tip.get_popup_x() + tip.get_popup_w() <= 640.0);
        assert!(tip.get_popup_y() >= 0.0 && tip.get_popup_y() + tip.get_popup_h() <= 560.0);

        // Fare ayrılınca ipucu kaybolur.
        d.hover((300.0, 300.0));
        assert!(!tip.get_shown());

        // Klavye odağıyla (Tab) dar menüdeki simge düğmesine gelince de gecikmeli ipucu çıkar.
        for _ in 0..6 {
            d.key(Key::Tab);
            if tip.get_active() {
                break;
            }
        }
        assert!(tip.get_active(), "klavye odağıyla ipucu zamanlayıcısı başlamalı");
        assert!(!tip.get_shown(), "klavye ipucu gecikme dolmadan görünmemeli");
        assert_eq!(tip.get_text(), "Yeni dosya (Ctrl+N)");
        d.wait_ms(60);
        assert!(tip.get_shown(), "gecikme dolunca klavye ipucu görünmeli");
        assert!(tip.get_popup_x() >= 0.0 && tip.get_popup_x() + tip.get_popup_w() <= 640.0);
        assert!(tip.get_popup_y() >= 0.0 && tip.get_popup_y() + tip.get_popup_h() <= 560.0);
        // Sonraki dar menü öğesi (Anasayfa) de klavye odağıyla ipucu gösterir.
        d.key(Key::Tab);
        assert_eq!(tip.get_text(), "Anasayfa");
        d.wait_ms(60);
        assert!(tip.get_shown(), "Anasayfa simge ipucu görünmeli");

        // Düzenleyici başlığı: geri düğmesi (Esc) ve kaydet düğmesi (Ctrl+S) ipuçları pencereden taşmaz.
        view(&d.ui).set_is_dashboard(false);
        view(&d.ui).set_is_editor(true);
        view(&d.ui).set_has_saved_case(true);
        view(&d.ui).set_case_title("2026/105".into());
        d.window.request_redraw();
        d.window.draw_if_needed(|r| { r.render(&mut small_frame, 640); });
        // Açık açılır listede Esc listeyi kapatır, düzenleyiciden çıkmaz.
        events.borrow_mut().clear();
        view(&d.ui).set_selected_tab(0);
        view(&d.ui).set_cf_agency_name("İstanbul".into());
        d.window.request_redraw();
        d.window.draw_if_needed(|r| { r.render(&mut small_frame, 640); });
        // Adli kurum listesini odaklayıp aç ve Esc'ye bas (38px özel başlık çubuğu + 1px kenarlık)
        const CHROME_Y: f32 = 39.0;
        d.hover((105.0, 29.0 + CHROME_Y));
        d.wait_ms(60);
        assert!(tip.get_shown(), "geri düğmesi ipucu görünmeli");
        assert_eq!(tip.get_text(), "Anasayfaya dön (Esc)");
        assert!(tip.get_popup_x() >= 0.0 && tip.get_popup_x() + tip.get_popup_w() <= 640.0);
        assert!(tip.get_popup_y() >= 0.0 && tip.get_popup_y() + tip.get_popup_h() <= 560.0);

        // Sağ üstteki Kaydet düğmesi (Ctrl+S) ipucu sağ kenardan taşmaz.
        d.hover((590.0, 29.0 + CHROME_Y));
        d.wait_ms(60);
        assert!(tip.get_shown(), "kaydet düğmesi ipucu görünmeli");
        assert_eq!(tip.get_text(), "Dosyayı kaydet (Ctrl+S)");
        assert!(tip.get_popup_x() >= 0.0 && tip.get_popup_x() + tip.get_popup_w() <= 640.0);
        assert!(tip.get_popup_y() >= 0.0 && tip.get_popup_y() + tip.get_popup_h() <= 560.0);

        // Onay penceresi açılınca ipucu gizlenir.
        view(&d.ui).set_dialog_visible(true);
        d.wait_ms(10);
        assert!(!tip.get_shown(), "onay penceresi açılınca ipucu kapanmalı");
        view(&d.ui).set_dialog_visible(false);

        // Anasayfa klavyeyle kart açma, 1000 dosyada liste, sıralama hatırlama ve yedek akışları
        test_klavyeyle_kart_acma_ve_bin_dosya(&d);
        test_siralama_ve_yedek_akisi(&d);
    }

    #[test]
    fn kartta_taraf_sayfalama_dosyayi_acmadan_basa_doner() {
        let d = Driver::new();
        let v = view(&d.ui);
        v.set_is_dashboard(true);
        v.set_has_cases(true);
        v.set_has_no_filtered_cases(false);
        let opened = Rc::new(Cell::new(false));
        let flag = opened.clone();
        v.on_open_case(move |_| flag.set(true));
        let mut row = make_case_row(0);
        let sample = (1..=5).map(|i| uzlastirma_app_core::PartyPreview {
            id: uuid::Uuid::from_u128(i), full_name: format!("Deneme {i}"), role_text: "Deneme".into(), linked: i == 2,
        }).collect::<Vec<_>>();
        (row.groups, row.lines) = crate::sync::person_columns(&sample);
        row.person_count = 5;
        let tip = d.ui.global::<crate::PersonInfo>();
        tip.on_identity_for_copy(|_, _| "12345678901".into());
        tip.on_lookup(|_, id| ModelRc::new(VecModel::from(vec![
            crate::PersonField { identity: false, label: "Ad soyad".into(), value: format!("Deneme {}", id.chars().last().unwrap()).into() },
            crate::PersonField { identity: false, label: "Adres".into(), value: "Örnek Sokak\nNo 12".into() },
            crate::PersonField { identity: true, label: "T.C. kimlik no".into(), value: "•••••••8901".into() },
            crate::PersonField { identity: false, label: "Müvekkil".into(), value: "Örnek Kişi".into() },
        ])));
        v.set_case_rows(ModelRc::new(VecModel::from(vec![row])));
        // 1366 px genişlikte ilk dört kişi iki sütunda. Son sayfada ikinci satır boş.
        const CHROME_Y: f32 = 39.0;
        let second_row_visible = || {
            d.skip(Duration::from_millis(200));
            d.window.request_redraw();
            let mut frame = vec![Rgb8Pixel::default(); SIZE.0 * SIZE.1];
            d.window.draw_if_needed(|renderer| { renderer.render(&mut frame, SIZE.0); });
            (375..412).any(|y| (770..960).any(|x| frame[y * SIZE.0 + x].r > 120))
        };
        assert!(second_row_visible());
        d.hover((798.0, 304.0 + CHROME_Y));
        d.skip(Duration::from_millis(200));
        assert!(!tip.get_shown());
        d.skip(Duration::from_millis(300));
        assert!(tip.get_shown());
        assert!(tip.get_person_id().ends_with("1"));
        d.ring();
        d.hover((730.0, 390.0 + CHROME_Y));
        d.skip(Duration::from_millis(400));
        assert!(tip.get_shown(), "Bilgi kutusuna geçerken kapanmamalı");
        d.click((730.0, 390.0 + CHROME_Y));
        assert_eq!(tip.get_copied(), 1);
        assert_eq!(*d.clipboard.borrow(), "Örnek Sokak\nNo 12");
        d.click((681.0, 435.0 + CHROME_Y));
        assert_eq!(*d.clipboard.borrow(), "12345678901");
        d.click((730.0, 477.0 + CHROME_Y));
        assert_eq!(*d.clipboard.borrow(), "Örnek Kişi");
        d.key(Key::Escape);
        assert!(!tip.get_shown());
        d.hover((798.0, 351.0 + CHROME_Y));
        d.skip(Duration::from_millis(500));
        assert!(tip.get_shown() && tip.get_person_id().ends_with("2"));
        d.hover((1280.0, 271.0 + CHROME_Y));
        d.skip(Duration::from_millis(400));
        assert!(!tip.get_shown());
        d.click((1280.0, 271.0 + CHROME_Y));
        assert!(!second_row_visible());
        d.hover((798.0, 304.0 + CHROME_Y));
        d.skip(Duration::from_millis(500));
        assert!(tip.get_shown() && tip.get_person_id().ends_with("5"));
        d.hover((1280.0, 271.0 + CHROME_Y));
        d.click((1280.0, 271.0 + CHROME_Y));
        assert!(second_row_visible());
        assert!(!opened.get());
        d.click((798.0, 304.0 + CHROME_Y));
        assert!(opened.get());
    }

    #[test]
    fn rapor_alanlari_sekme_degisiminde_korunur_ve_hataya_odaklanir() {
        let d = Driver::new();
        let v = view(&d.ui);
        v.set_is_dashboard(false);
        v.set_is_editor(true);
        v.set_selected_tab(4);
        v.set_cf_report_place("Silivri".into());
        v.set_cf_report_date("24.12.2026".into());
        v.set_cf_result_index(1);
        d.ring();
        v.set_selected_tab(0);
        d.ring();
        v.set_selected_tab(4);
        for (i, (field, label)) in [("ReportResult", "Uzlaştırma sonucu"),
            ("ReportDateText", "Rapor tarihi"), ("ReportPlace", "Rapor yeri"),
            ("Narrative", "Sürecin anlatımı")].iter().enumerate() {
            v.set_focus_field((*field).into());
            v.set_focus_revision(i as i32 + 1);
            // Önce sekme ve changed bildirimleri, sonra odak ve kaydırma zamanlayıcıları.
            d.ring();
            d.skip(Duration::from_millis(20));
            d.skip(Duration::from_millis(40));
            assert_eq!(d.ui.global::<InputSupport>().get_focus_label().as_str(), *label);
            d.ring();
        }
        assert_eq!(v.get_cf_report_place(), "Silivri");
        assert_eq!(v.get_cf_report_date(), "24.12.2026");
        assert_eq!(v.get_cf_result_index(), 1);
    }

    fn make_case_row(index: usize) -> crate::CaseRow {
        crate::CaseRow {
            id: format!("case-{index}").into(),
            agency: "Küçükçekmece".into(),
            conciliation_no: format!("2026/{}", 1000 + index).into(),
            offense: "Hakaret ve basit yaralama".into(),
            status_text: "Açık".into(),
            days_text: "15 gün kaldı".into(),
            process_no_text: format!("Soruşturma: 2026/{}", 5000 + index).into(),
            is_open: true,
            parties_text: "Deneme Kişi · Şüpheli; Örnek Kişi · Müşteki".into(),
            person_count: 2,
            groups: ModelRc::new(VecModel::from(vec![crate::PeopleColumn {
                offset: 0,
                people: ModelRc::new(VecModel::from(vec![
                    crate::PartyPreview { id: "1".into(), name: "Deneme Kişi".into(), role: "Şüpheli".into() },
                    crate::PartyPreview { id: "2".into(), name: "Örnek Kişi".into(), role: "Müşteki".into() },
                ])),
            }])),
            deadline_hint: "Son gün: 15.01.2027".into(),
            ..Default::default()
        }
    }

    fn test_klavyeyle_kart_acma_ve_bin_dosya(d: &Driver) {
        view(&d.ui).set_is_profile(false);
        view(&d.ui).set_is_backup(false);
        view(&d.ui).set_is_editor(false);
        view(&d.ui).set_is_dashboard(true);
        view(&d.ui).set_has_cases(true);
        view(&d.ui).set_has_no_filtered_cases(false);
        view(&d.ui).set_search_text("".into());

        let opened = Rc::new(RefCell::new(Vec::<String>::new()));
        let log = opened.clone();
        view(&d.ui).on_open_case(move |id| log.borrow_mut().push(id.to_string()));

        let five: Vec<_> = (0..5).map(make_case_row).collect();
        view(&d.ui).set_case_rows(ModelRc::new(VecModel::from(five)));
        let _ = d.ring();

        // Arama kutusuna Tab ile gel, ardından Durum -> Sıralama -> Liste odağına geç
        d.tab_to('x', |ui| view(ui).get_search_text());
        d.key(Key::Tab); // Durum
        d.key(Key::Tab); // Sıralama
        d.key(Key::Tab); // Dosya listesi
        assert!(d.ring().is_some(), "Tab ile dosya listesine geçince odak halkası görünmeli");

        d.key(Key::DownArrow);
        d.key(Key::DownArrow);
        d.key(Key::Return);
        d.key(Key::UpArrow);
        d.key(Key::Space);
        d.key(Key::End);
        d.key(Key::Return);
        d.key(Key::Home);
        d.key(Key::Return);
        assert_eq!(*opened.borrow(), ["case-2", "case-1", "case-4", "case-0"]);

        // 1000 dosyada sanallaştırılmış liste: tekerlek, PageDown/PageUp, Home/End ve son satırı açma
        opened.borrow_mut().clear();
        let thousand: Vec<_> = (0..1000).map(make_case_row).collect();
        view(&d.ui).set_case_rows(ModelRc::new(VecModel::from(thousand)));
        let _ = d.ring();

        let scroll_pos = LogicalPosition::new(700.0, 500.0);
        for _ in 0..5 {
            d.send(WindowEvent::PointerScrolled { position: scroll_pos, delta_x: 0.0, delta_y: -180.0 });
        }
        let _ = d.ring();
        d.key(Key::PageDown);
        let _ = d.ring();
        d.key(Key::PageUp);
        let _ = d.ring();
        d.key(Key::End);
        let _ = d.ring();
        d.key(Key::Return);
        d.key(Key::Home);
        let _ = d.ring();
        d.key(Key::Return);
        assert_eq!(*opened.borrow(), ["case-999", "case-0"]);
        view(&d.ui).on_open_case(|_| {});
    }

    fn test_siralama_ve_yedek_akisi(d: &Driver) {
        let folder = std::env::temp_dir().join(format!("uzl-ui-akisi-{}", uuid::Uuid::new_v4().simple()));
        let store = std::sync::Arc::new(uzlastirma_persistence::Store::open_portable(&folder).unwrap());
        let today = chrono::Local::now().date_naive();
        let created = chrono::Utc::now() - chrono::Duration::hours(1);

        let mut profile = uzlastirma_domain::MediatorProfile::default();
        profile.full_name = "Deneme Uzlaştırmacı".into();
        profile.tc_kimlik_no = "10000000146".into();
        profile.registry_no = "34567".into();
        profile.phone = "05321112233".into();
        store.save_profile(&profile).unwrap();

        for (i, (no, start, status)) in [
            ("2025/300", -40, uzlastirma_domain::CaseStatus::Open),
            ("2026/99", -25, uzlastirma_domain::CaseStatus::Open),
            ("2026/105", -5, uzlastirma_domain::CaseStatus::Closed),
        ]
        .into_iter()
        .enumerate()
        {
            store
                .save_case(&uzlastirma_domain::CaseFile {
                    conciliation_no: no.into(),
                    investigation_no: "2026/1".into(),
                    agency_name: "İstanbul".into(),
                    offense_summary: "Hakaret".into(),
                    process_start_date: Some(today + chrono::Duration::days(start)),
                    status,
                    created_at: created + chrono::Duration::minutes(i as i64),
                    ..Default::default()
                })
                .unwrap();
        }

        let mut controller = uzlastirma_app_core::Controller::new(store.clone(), folder.clone());
        controller.set_case_sort(crate::actions::initial_case_sort(&folder));
        let state = Rc::new(RefCell::new(crate::AppState::new(controller, folder.clone(), 1, (false, [0, 120, 212]))));
        crate::callbacks::register_callbacks(&d.ui, state.clone());
        {
            let mut st = state.borrow_mut();
            crate::sync::sync_view(&d.ui, &mut st);
        }

        // Varsayılan: son tarihe göre, geciken en üstte; Tümü filtresinde kapalı sonda
        view(&d.ui).set_filter_index(2);
        view(&d.ui).invoke_filter_changed(2);
        let rows: Vec<_> = view(&d.ui).get_case_rows().iter().map(|r| r.conciliation_no.to_string()).collect();
        assert_eq!(rows, ["2025/300", "2026/99", "2026/105"]);

        // Dosya numarasına göre sırala ve tercihin kaydedildiğini doğrula
        view(&d.ui).set_sort_index(2);
        view(&d.ui).invoke_sort_changed(2);
        let rows: Vec<_> = view(&d.ui).get_case_rows().iter().map(|r| r.conciliation_no.to_string()).collect();
        assert_eq!(rows, ["2026/105", "2026/99", "2025/300"]);
        assert_eq!(
            crate::actions::initial_case_sort(&folder),
            uzlastirma_app_core::CaseListSort::CaseNumber
        );

        // Elle yedek oluşturma ve tek onayda geri yükleme
        view(&d.ui).invoke_open_backups();
        view(&d.ui).invoke_manual_backup();
        let manual_row = view(&d.ui)
            .get_backup_rows()
            .iter()
            .find(|r| r.title.contains("Elle alındı"))
            .expect("elle yedek listede görünmeli");

        // Veritabanını değiştir ki geri yüklemede eski kaydın geldiği kanıtlansın
        let mut cases = store.list_cases().unwrap();
        cases[0].offense_summary = "DEGISEN SUC".into();
        store.save_case(&cases[0]).unwrap();

        // Satırda Geri yükle -> doğrudan onay penceresi açılır -> onayla -> veri geri gelir
        view(&d.ui).invoke_start_restore_row(manual_row.path.clone());
        assert!(view(&d.ui).get_dialog_visible());
        assert!(view(&d.ui).get_dialog_message().contains(" dosya"));
        view(&d.ui).invoke_dialog_primary();
        assert!(!view(&d.ui).get_dialog_visible());
        assert!(store.list_cases().unwrap().iter().all(|c| c.offense_summary == "Hakaret"));

        let _ = std::fs::remove_dir_all(&folder);
    }

    /// 1, 200 ve 1000 dosyada 1900x980 yazılımla çizim kaydırma kare süresini ölçer.
    /// `cargo test --release -p uzlastirma-ui bench_liste_kare_suresi -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_liste_kare_suresi() {
        let size = (1900usize, 980usize);
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let clipboard = Rc::new(RefCell::new(String::new()));
        slint::platform::set_platform(Box::new(Headless(window.clone(), clipboard, Instant::now(), Rc::new(Cell::new(Duration::ZERO))))).unwrap();
        let ui = MainWindow::new().unwrap();
        register(&ui);
        ui.global::<crate::AppTheme>().set_motion(false);
        window.set_size(slint::PhysicalSize::new(size.0 as u32, size.1 as u32));
        ui.show().unwrap();
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        view(&ui).set_is_dashboard(true);
        view(&ui).set_has_cases(true);
        let mut frame = vec![Rgb8Pixel::default(); size.0 * size.1];
        let pos = LogicalPosition::new(900.0, 520.0);

        for count in [1usize, 200, 1000] {
            let rows: Vec<_> = (0..count).map(make_case_row).collect();
            view(&ui).set_case_rows(ModelRc::new(VecModel::from(rows)));
            // Isınma karesi
            window.request_redraw();
            window.draw_if_needed(|renderer| {
                renderer.render(&mut frame, size.0);
            });
            let mut times = Vec::with_capacity(25);
            for step in 0..25 {
                let delta = if step % 2 == 0 { -240.0 } else { -160.0 };
                ui.window().dispatch_event(WindowEvent::PointerScrolled {
                    position: pos,
                    delta_x: 0.0,
                    delta_y: delta,
                });
                slint::platform::update_timers_and_animations();
                window.request_redraw();
                let start = std::time::Instant::now();
                window.draw_if_needed(|renderer| {
                    renderer.render(&mut frame, size.0);
                });
                times.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            times.sort_by(|a, b| a.total_cmp(b));
            let median = times[times.len() / 2];
            let p95 = times[(times.len() * 95) / 100];
            println!("BENCH_FRAME count={count} median_ms={median:.2} p95_ms={p95:.2}");
            assert!(
                median <= 16.7,
                "{count} dosyada kaydırma kare süresi ortancası {median:.2} ms > 16.7 ms"
            );
        }
    }
}

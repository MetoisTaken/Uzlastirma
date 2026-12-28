use std::path::Path;

use slint::language::ColorScheme;
use slint::{Color, ComponentHandle};

use crate::{startup, view, AppState, AppTheme, MainWindow};

const THEME_FILE: &str = ".uzlastirma-theme";

pub(crate) fn initial_theme_mode(base_dir: &Path) -> usize {
    match startup::read_preference(base_dir, THEME_FILE)
        .as_deref()
        .map(str::trim)
    {
        Some("light") => 1,
        Some("dark") => 2,
        _ => 0,
    }
}

pub(crate) fn select_backend(dark: bool) -> Result<(), slint::PlatformError> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_window_attributes_hook(move |attributes| {
            let attributes = attributes.with_theme(Some(title_theme(dark)));
            #[cfg(windows)]
            let attributes = {
                use slint::winit_030::winit::platform::windows::{
                    CornerPreference, WindowAttributesExtWindows,
                };
                attributes
                    .with_undecorated_shadow(true)
                    .with_corner_preference(CornerPreference::Round)
            };
            attributes
        })
        .select()
}

fn title_theme(dark: bool) -> slint::winit_030::winit::window::Theme {
    use slint::winit_030::winit::window::Theme;
    if dark {
        Theme::Dark
    } else {
        Theme::Light
    }
}

pub(crate) fn apply_title_theme(ui: &MainWindow, dark: bool) {
    use slint::winit_030::WinitWindowAccessor;
    ui.window()
        .with_winit_window(|window| window.set_theme(Some(title_theme(dark))));
}

pub(crate) fn system_animations_enabled() -> bool {
    if let Ok(value) = std::env::var("UZ_REDUCED_MOTION") {
        if value == "1" || value.eq_ignore_ascii_case("true") {
            return false;
        }
    }
    #[cfg(windows)]
    {
        // SPI_GETCLIENTAREAANIMATION (0x1042): FALSE when "Show animations in Windows" is off.
        #[link(name = "user32")]
        extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, data: *mut i32, win_ini: u32) -> i32;
        }
        let mut enabled: i32 = 1;
        let ok = unsafe { SystemParametersInfoW(0x1042, 0, &mut enabled as *mut i32, 0) };
        return ok == 0 || enabled != 0;
    }
    #[cfg(not(windows))]
    {
        true
    }
}

// ---------------------------------------------------------------------------
// Windows theme / accent detection & live registry watcher (zero extra crates)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win_theme {
    use std::ffi::c_void;
    use std::thread::JoinHandle;

    type Hkey = *mut c_void;
    type Handle = *mut c_void;

    const HKEY_CURRENT_USER: Hkey = 0xFFFF_FFFF_8000_0001usize as Hkey;
    const KEY_READ: u32 = 0x20019;
    const KEY_NOTIFY: u32 = 0x0010;
    const REG_NOTIFY_CHANGE_LAST_SET: u32 = 0x0000_0004;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const WAIT_OBJECT_0: u32 = 0;

    const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    const ACCENT_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent";
    const DWM_KEY: &str = r"Software\Microsoft\Windows\DWM";

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: Hkey,
            subkey: *const u16,
            options: u32,
            sam: u32,
            result: *mut Hkey,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: Hkey,
            name: *const u16,
            reserved: *mut u32,
            ty: *mut u32,
            data: *mut u8,
            size: *mut u32,
        ) -> i32;
        fn RegNotifyChangeKeyValue(
            hkey: Hkey,
            watch_subtree: i32,
            notify_filter: u32,
            event: Handle,
            asynchronous: i32,
        ) -> i32;
        fn RegCloseKey(hkey: Hkey) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateEventW(
            attributes: *const c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> Handle;
        fn SetEvent(handle: Handle) -> i32;
        fn ResetEvent(handle: Handle) -> i32;
        fn WaitForSingleObject(handle: Handle, timeout_ms: u32) -> u32;
        fn WaitForMultipleObjects(
            count: u32,
            handles: *const Handle,
            wait_all: i32,
            timeout_ms: u32,
        ) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
    }
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmGetColorizationColor(colorization: *mut u32, opaque_blend: *mut i32) -> i32;
    }

    fn encode_wide(text: &str, buf: &mut [u16; 128]) -> Option<*const u16> {
        let mut len = 0;
        for unit in text.encode_utf16() {
            if len + 1 >= buf.len() {
                return None;
            }
            buf[len] = unit;
            len += 1;
        }
        buf[len] = 0;
        Some(buf.as_ptr())
    }

    fn open_hkcu(subkey: &str, sam: u32) -> Option<Hkey> {
        let mut sub_buf = [0u16; 128];
        let sub = encode_wide(subkey, &mut sub_buf)?;
        let mut key: Hkey = std::ptr::null_mut();
        let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sub, 0, sam, &mut key) };
        (status == 0 && !key.is_null()).then_some(key)
    }

    fn query(subkey: &str, name: &str, out: &mut [u8]) -> Option<u32> {
        let mut val_buf = [0u16; 128];
        let value = encode_wide(name, &mut val_buf)?;
        let key = open_hkcu(subkey, KEY_READ)?;
        unsafe {
            let mut kind = 0u32;
            let mut size = out.len() as u32;
            let status = RegQueryValueExW(
                key,
                value,
                std::ptr::null_mut(),
                &mut kind,
                out.as_mut_ptr(),
                &mut size,
            );
            RegCloseKey(key);
            (status == 0).then_some(size)
        }
    }

    fn query_abgr_dword(subkey: &str, name: &str) -> Option<[u8; 3]> {
        let mut data = [0u8; 4];
        let size = query(subkey, name, &mut data)?;
        if size < 4 {
            return None;
        }
        // Windows stores AccentColor / AccentColorMenu as 0xAABBGGRR (little-endian: R, G, B, A).
        let rgb = [data[0], data[1], data[2]];
        rgb.iter().any(|&c| c > 0).then_some(rgb)
    }

    /// `Some(true)` when Windows apps use the light theme (`AppsUseLightTheme` != 0).
    pub fn apps_use_light_theme() -> Option<bool> {
        let mut data = [0u8; 4];
        query(PERSONALIZE_KEY, "AppsUseLightTheme", &mut data)?;
        Some(u32::from_le_bytes(data) != 0)
    }

    /// The live Windows accent color matching `UISettings.GetColorValue(UIColorType::Accent)`.
    ///
    /// Windows 10/11 `AccentPalette` holds 8 RGBA entries:
    /// `[0..=2]` Light3..Light1, `[3]` Accent (bytes 12..15), `[4..=6]` Dark1..Dark3,
    /// `[7]` deprecated `Complement` (fixed purple `#881798` on many systems — never read).
    pub fn accent_base() -> Option<[u8; 3]> {
        let mut data = [0u8; 32];
        if let Some(size) = query(ACCENT_KEY, "AccentPalette", &mut data) {
            if let Some(rgb) = super::parse_accent_palette(&data[..size as usize]) {
                return Some(rgb);
            }
        }
        if let Some(rgb) = query_abgr_dword(DWM_KEY, "AccentColor") {
            return Some(rgb);
        }
        if let Some(rgb) = query_abgr_dword(ACCENT_KEY, "AccentColorMenu") {
            return Some(rgb);
        }
        let mut colorization = 0u32;
        let mut blend = 0i32;
        unsafe {
            if DwmGetColorizationColor(&mut colorization, &mut blend) >= 0 {
                let rgb = [
                    (colorization >> 16) as u8,
                    (colorization >> 8) as u8,
                    colorization as u8,
                ];
                if rgb.iter().any(|&c| c > 0) {
                    return Some(rgb);
                }
            }
        }
        None
    }

    struct SendHandle(Handle);
    // Win32 synchronization/registry handles are thread-safe kernel objects.
    unsafe impl Send for SendHandle {}

    /// Event-driven Windows registry watcher (0% idle CPU, instant reaction on theme/accent
    /// changes in Windows 10 and Windows 11).
    pub struct RegistryWatcher {
        stop_event: Handle,
        thread: Option<JoinHandle<()>>,
    }

    impl RegistryWatcher {
        pub fn start<F>(on_change: F) -> Option<Self>
        where
            F: Fn() + Send + 'static,
        {
            let stop_event = unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
            if stop_event.is_null() {
                return None;
            }
            let mut watched: Vec<(SendHandle, SendHandle)> = Vec::with_capacity(3);
            for subkey in [PERSONALIZE_KEY, ACCENT_KEY, DWM_KEY] {
                let Some(key) = open_hkcu(subkey, KEY_NOTIFY) else {
                    continue;
                };
                let event = unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
                if event.is_null() {
                    unsafe { RegCloseKey(key) };
                    continue;
                }
                let ok = unsafe {
                    RegNotifyChangeKeyValue(key, 0, REG_NOTIFY_CHANGE_LAST_SET, event, 1)
                };
                if ok != 0 {
                    unsafe {
                        CloseHandle(event);
                        RegCloseKey(key);
                    }
                    continue;
                }
                watched.push((SendHandle(key), SendHandle(event)));
            }
            if watched.is_empty() {
                unsafe { CloseHandle(stop_event) };
                return None;
            }
            let stop_in_thread = SendHandle(stop_event);
            let thread = std::thread::Builder::new()
                .name("win-theme-watch".into())
                .spawn(move || {
                    let stop = stop_in_thread;
                    let entries = watched;
                    let mut handles: Vec<Handle> = Vec::with_capacity(entries.len() + 1);
                    handles.push(stop.0);
                    for (_, event) in &entries {
                        handles.push(event.0);
                    }
                    loop {
                        let waited = unsafe {
                            WaitForMultipleObjects(
                                handles.len() as u32,
                                handles.as_ptr(),
                                0,
                                INFINITE,
                            )
                        };
                        if waited == WAIT_OBJECT_0 || waited >= WAIT_OBJECT_0 + handles.len() as u32
                        {
                            break;
                        }
                        // Windows writes AccentPalette + DWM\AccentColor + Personalize in a quick
                        // burst; wait briefly while staying immediately interruptible on shutdown.
                        if unsafe { WaitForSingleObject(stop.0, 60) } == WAIT_OBJECT_0 {
                            break;
                        }
                        for (key, event) in &entries {
                            if unsafe { WaitForSingleObject(event.0, 0) } == WAIT_OBJECT_0 {
                                unsafe {
                                    ResetEvent(event.0);
                                    let _ = RegNotifyChangeKeyValue(
                                        key.0,
                                        0,
                                        REG_NOTIFY_CHANGE_LAST_SET,
                                        event.0,
                                        1,
                                    );
                                }
                            }
                        }
                        on_change();
                    }
                    for (key, event) in entries {
                        unsafe {
                            CloseHandle(event.0);
                            RegCloseKey(key.0);
                        }
                    }
                })
                .ok()?;
            Some(Self {
                stop_event,
                thread: Some(thread),
            })
        }
    }

    impl Drop for RegistryWatcher {
        fn drop(&mut self) {
            unsafe { SetEvent(self.stop_event) };
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
            unsafe { CloseHandle(self.stop_event) };
        }
    }
}

/// Extracts `UIColorType::Accent` (slot 3, bytes `12..15`) from a Windows `AccentPalette` blob.
fn parse_accent_palette(data: &[u8]) -> Option<Rgb> {
    if data.len() < 16 {
        return None;
    }
    let rgb = [data[12], data[13], data[14]];
    rgb.iter().any(|&c| c > 0).then_some(rgb)
}

fn system_is_dark() -> bool {
    #[cfg(windows)]
    {
        if let Some(light) = win_theme::apps_use_light_theme() {
            return !light;
        }
    }
    false
}

fn system_accent_base() -> Rgb {
    // Ekran görüntüleri için: yalnız geliştirme derlemesinde Windows rengi yerine geçer (RRGGBB).
    #[cfg(debug_assertions)]
    if let Some(rgb) = std::env::var("UZ_QA_ACCENT").ok().and_then(|hex| u32::from_str_radix(&hex, 16).ok()) {
        let [_, r, g, b] = rgb.to_be_bytes();
        return [r, g, b];
    }
    #[cfg(windows)]
    {
        if let Some(base) = win_theme::accent_base() {
            return base;
        }
    }
    [13, 124, 134] // signature teal when Windows exposes no accent color
}

pub(crate) struct ThemeWatcher {
    #[cfg(windows)]
    _registry: Option<win_theme::RegistryWatcher>,
    _fallback_timer: Option<slint::Timer>,
}

/// Watches Windows theme & accent changes live. Uses zero-CPU kernel registry notifications
/// on Windows and falls back to a lightweight timer if notifications cannot be registered.
pub(crate) fn start_theme_watcher(ui: &MainWindow) -> ThemeWatcher {
    let weak = ui.as_weak();
    #[cfg(windows)]
    {
        let notify_weak = weak.clone();
        if let Some(watcher) = win_theme::RegistryWatcher::start(move || {
            let _ = notify_weak.upgrade_in_event_loop(|ui| {
                ui.global::<AppTheme>().invoke_system_theme_changed();
            });
        }) {
            return ThemeWatcher {
                _registry: Some(watcher),
                _fallback_timer: None,
            };
        }
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_secs(2),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<AppTheme>().invoke_system_theme_changed();
                }
            },
        );
        ThemeWatcher {
            _registry: None,
            _fallback_timer: Some(timer),
        }
    }
    #[cfg(not(windows))]
    {
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_secs(3),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<AppTheme>().invoke_system_theme_changed();
                }
            },
        );
        ThemeWatcher {
            _fallback_timer: Some(timer),
        }
    }
}

// ---------------------------------------------------------------------------
// Palette derivation: every surface/text/status color follows the Windows
// light/dark scheme and dynamically adapts to ANY Windows accent color
// (including bright accents like yellow/cyan with dark ink text).
// ---------------------------------------------------------------------------

pub(crate) type Rgb = [u8; 3];

const WHITE: Rgb = [255, 255, 255];
const DARK_INK: Rgb = [17, 19, 24];

fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let blend = |x: u8, y: u8| {
        (x as f32 * (1.0 - t) + y as f32 * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [blend(a[0], b[0]), blend(a[1], b[1]), blend(a[2], b[2])]
}

fn srgb_luminance(c: Rgb) -> f32 {
    let linear = |v: u8| {
        let x = v as f32 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])
}

fn contrast_ratio(a: Rgb, b: Rgb) -> f32 {
    let la = srgb_luminance(a);
    let lb = srgb_luminance(b);
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn darken_to_contrast(mut c: Rgb, against: Rgb, min_ratio: f32) -> Rgb {
    for _ in 0..48 {
        if contrast_ratio(c, against) >= min_ratio {
            break;
        }
        c = mix_rgb(c, [0, 0, 0], 0.05);
    }
    c
}

fn lighten_to_contrast(mut c: Rgb, against: Rgb, min_ratio: f32) -> Rgb {
    for _ in 0..48 {
        if contrast_ratio(c, against) >= min_ratio {
            break;
        }
        c = mix_rgb(c, WHITE, 0.05);
    }
    c
}

fn ensure_min_luminance(mut c: Rgb, min_luminance: f32) -> Rgb {
    for _ in 0..24 {
        if srgb_luminance(c) >= min_luminance {
            break;
        }
        c = mix_rgb(c, WHITE, 0.08);
    }
    c
}

fn rgb(c: Rgb) -> Color {
    Color::from_rgb_u8(c[0], c[1], c[2])
}

fn rgba(c: Rgb, alpha: u8) -> Color {
    Color::from_argb_u8(alpha, c[0], c[1], c[2])
}

pub(crate) fn apply_theme(ui: &MainWindow, mode: usize, dark: bool, accent_base: Rgb) {
    // Metin kutularının Windows bağlam menüsü de seçili temayı izler.
    ui.set_widget_color_scheme(if dark {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    });
    let g = ui.global::<AppTheme>();
    g.set_dark(dark);
    g.set_motion(system_animations_enabled());

    // Keep subtle surface tinting grounded so even very bright accents (yellow/cyan)
    // tint surfaces warmly without washing out dark-mode text contrast.
    let surface_tint = ensure_min_luminance(darken_to_contrast(accent_base, WHITE, 4.0), 0.03);
    let (surface, surface_2) = if dark {
        (
            mix_rgb([24, 26, 35], surface_tint, 0.06),
            mix_rgb([31, 34, 45], surface_tint, 0.07),
        )
    } else {
        (WHITE, mix_rgb([245, 247, 251], surface_tint, 0.04))
    };

    // Bright Windows accents (yellow, gold, cyan, lime, etc.) preserve their true vibrant
    // hue and switch primary button text to crisp dark ink instead of darkening into brown.
    let use_dark_ink = srgb_luminance(accent_base) >= 0.24;
    let on_accent = if use_dark_ink { DARK_INK } else { WHITE };

    let (accent, accent_hover, accent_pressed, brand_a, brand_b) = if use_dark_ink {
        let primary = lighten_to_contrast(accent_base, DARK_INK, 5.2);
        let hover = lighten_to_contrast(
            mix_rgb(primary, WHITE, if dark { 0.14 } else { 0.10 }),
            DARK_INK,
            5.2,
        );
        let pressed = lighten_to_contrast(mix_rgb(primary, [0, 0, 0], 0.12), DARK_INK, 4.7);
        let brand_a = primary;
        let brand_b = lighten_to_contrast(mix_rgb(primary, WHITE, 0.26), DARK_INK, 5.2);
        (primary, hover, pressed, brand_a, brand_b)
    } else {
        let lifted = if dark {
            mix_rgb(accent_base, WHITE, 0.10)
        } else {
            accent_base
        };
        let primary = ensure_min_luminance(darken_to_contrast(lifted, WHITE, 4.7), 0.028);
        let hover = darken_to_contrast(
            mix_rgb(primary, WHITE, if dark { 0.12 } else { 0.08 }),
            WHITE,
            4.55,
        );
        let pressed = mix_rgb(primary, [0, 0, 0], 0.16);
        let brand_a = primary;
        let brand_b = darken_to_contrast(
            mix_rgb(primary, WHITE, if dark { 0.22 } else { 0.18 }),
            WHITE,
            4.55,
        );
        (primary, hover, pressed, brand_a, brand_b)
    };

    let (accent_text, accent_focus, accent_soft, accent_soft_hover, accent_line) = if dark {
        let text_seed = mix_rgb(accent_base, WHITE, if use_dark_ink { 0.14 } else { 0.42 });
        let text = lighten_to_contrast(text_seed, surface_2, 5.0);
        let focus = lighten_to_contrast(text, surface, 3.5);
        let soft = mix_rgb(surface_tint, [28, 31, 41], 0.78);
        let soft_hover = mix_rgb(surface_tint, [28, 31, 41], 0.68);
        let line = mix_rgb(accent_base, [28, 31, 41], 0.45);
        (text, focus, soft, soft_hover, line)
    } else {
        let text = darken_to_contrast(accent_base, surface_2, 4.8);
        let focus = darken_to_contrast(accent_base, surface, 3.3);
        let soft = mix_rgb(accent_base, WHITE, 0.87);
        let soft_hover = mix_rgb(accent_base, WHITE, 0.79);
        let line = mix_rgb(darken_to_contrast(accent_base, WHITE, 2.6), WHITE, 0.48);
        (text, focus, soft, soft_hover, line)
    };

    g.set_accent(rgb(accent));
    g.set_accent_focus(rgb(accent_focus));
    g.set_accent_hover(rgb(accent_hover));
    g.set_accent_pressed(rgb(accent_pressed));
    g.set_accent_text(rgb(accent_text));
    g.set_accent_soft(rgb(accent_soft));
    g.set_accent_soft_hover(rgb(accent_soft_hover));
    g.set_accent_line(rgb(accent_line));
    g.set_on_accent(rgb(on_accent));
    g.set_on_danger(rgb(WHITE));
    g.set_brand_a(rgb(brand_a));
    g.set_brand_b(rgb(brand_b));

    if dark {
        g.set_canvas(rgb(mix_rgb([11, 12, 17], surface_tint, 0.055)));
        g.set_canvas_top(rgb(mix_rgb([16, 18, 26], surface_tint, 0.09)));
        g.set_sidebar(rgb(mix_rgb([14, 15, 21], surface_tint, 0.055)));
        g.set_surface(rgb(surface));
        g.set_surface_2(rgb(surface_2));
        g.set_surface_3(rgb(mix_rgb([40, 44, 56], surface_tint, 0.09)));
        g.set_line(rgb(mix_rgb([47, 51, 65], surface_tint, 0.09)));
        g.set_line_strong(rgb(mix_rgb([66, 71, 88], surface_tint, 0.12)));
        g.set_text(rgb(mix_rgb([240, 243, 249], surface_tint, 0.04)));
        g.set_text_2(rgb(mix_rgb([177, 185, 202], surface_tint, 0.07)));
        g.set_text_3(rgb([143, 152, 170]));
        g.set_input_line(rgb([129, 139, 157]));
        g.set_hover(rgb(mix_rgb([40, 44, 56], surface_tint, 0.10)));
        g.set_pressed(rgb(mix_rgb([50, 55, 70], surface_tint, 0.10)));
        g.set_party_bg(rgb(surface_2));
        g.set_overlay(rgba([0, 0, 0], 150));
        g.set_shadow(rgba([0, 0, 0], 128));
        g.set_disabled_bg(rgb(mix_rgb([42, 46, 58], surface_tint, 0.06)));
        g.set_disabled_text(rgb([146, 154, 171]));
        g.set_success_bg(rgb(mix_rgb([19, 46, 38], [52, 211, 153], 0.05)));
        g.set_success_text(rgb([110, 231, 183]));
        g.set_warning_bg(rgb([56, 43, 17]));
        g.set_warning_text(rgb([252, 211, 77]));
        g.set_warning_line(rgb([110, 84, 30]));
        g.set_danger(rgb([248, 113, 113]));
        g.set_danger_bg(rgb([58, 29, 34]));
        g.set_danger_text(rgb([252, 165, 165]));
        g.set_danger_line(rgb([128, 60, 68]));
        g.set_danger_hover(rgb([74, 36, 42]));
        g.set_extension_bg(rgb([28, 45, 70]));
        g.set_extension_text(rgb([147, 197, 253]));
        g.set_closed_bg(rgb(mix_rgb([36, 40, 52], surface_tint, 0.05)));
        g.set_closed_text(rgb([154, 164, 181]));
        g.set_overdue_bg(rgb([58, 29, 34]));
        g.set_overdue_text(rgb([252, 165, 165]));
    } else {
        g.set_canvas(rgb(mix_rgb([241, 244, 250], surface_tint, 0.035)));
        g.set_canvas_top(rgb(mix_rgb([248, 249, 253], surface_tint, 0.03)));
        g.set_sidebar(rgb(mix_rgb([250, 251, 254], surface_tint, 0.03)));
        g.set_surface(rgb(surface));
        g.set_surface_2(rgb(surface_2));
        g.set_surface_3(rgb(mix_rgb([238, 241, 247], surface_tint, 0.05)));
        g.set_line(rgb(mix_rgb([224, 228, 237], surface_tint, 0.05)));
        g.set_line_strong(rgb(mix_rgb([203, 209, 220], surface_tint, 0.06)));
        g.set_text(rgb(mix_rgb([17, 21, 31], surface_tint, 0.04)));
        g.set_text_2(rgb(mix_rgb([77, 87, 105], surface_tint, 0.05)));
        g.set_text_3(rgb([98, 107, 124]));
        g.set_input_line(rgb([128, 137, 153]));
        g.set_hover(rgb(mix_rgb([240, 242, 248], surface_tint, 0.06)));
        g.set_pressed(rgb(mix_rgb([231, 234, 242], surface_tint, 0.06)));
        g.set_party_bg(rgb(mix_rgb([246, 247, 251], surface_tint, 0.035)));
        g.set_overlay(rgba([15, 18, 28], 92));
        g.set_shadow(rgba([15, 23, 42], 28));
        g.set_disabled_bg(rgb(mix_rgb([240, 241, 246], surface_tint, 0.03)));
        g.set_disabled_text(rgb([101, 111, 130]));
        g.set_success_bg(rgb([231, 246, 239]));
        g.set_success_text(rgb([17, 97, 73]));
        g.set_warning_bg(rgb([255, 246, 229]));
        g.set_warning_text(rgb([138, 90, 0]));
        g.set_warning_line(rgb([241, 208, 138]));
        g.set_danger(rgb([198, 40, 40]));
        g.set_danger_bg(rgb([253, 236, 236]));
        g.set_danger_text(rgb([161, 38, 44]));
        g.set_danger_line(rgb([233, 183, 183]));
        g.set_danger_hover(rgb([251, 233, 233]));
        g.set_extension_bg(rgb([232, 241, 251]));
        g.set_extension_text(rgb([47, 92, 143]));
        g.set_closed_bg(rgb([238, 241, 245]));
        g.set_closed_text(rgb([91, 107, 127]));
        g.set_overdue_bg(rgb([253, 236, 236]));
        g.set_overdue_text(rgb([161, 38, 44]));
    }
    let label = match mode {
        1 => "Tema: Açık",
        2 => "Tema: Koyu",
        _ => "Tema: Windows",
    };
    view(ui).set_theme_mode(mode as i32);
    view(ui).set_theme_label(label.into());
}

pub(crate) fn theme_snapshot(mode: usize) -> (bool, Rgb) {
    let dark = match mode {
        1 => false,
        2 => true,
        _ => system_is_dark(),
    };
    (dark, system_accent_base())
}

pub(crate) fn action_theme_selected(ui: &MainWindow, st: &mut AppState, mode: i32) {
    let mode = mode.clamp(0, 2) as usize;
    st.theme_mode = mode;
    let snapshot = theme_snapshot(mode);
    st.theme_snapshot = snapshot;
    apply_theme(ui, mode, snapshot.0, snapshot.1);
    apply_title_theme(ui, snapshot.0);
    if let Some(handle) = st.uyap.as_ref() {
        handle.set_dark(snapshot.0);
    }
    let marker = match mode {
        1 => "light",
        2 => "dark",
        _ => "system",
    };
    startup::write_preference(&st.base_dir, THEME_FILE, marker);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_palette_reads_slot_3_and_ignores_deprecated_purple_slot_7() {
        // Real Windows 10 yellow AccentPalette blob: slot 3 = #FFB900, slot 7 = fixed #881798.
        let mut blob = [0u8; 32];
        blob[0..4].copy_from_slice(&[0xFF, 0xEA, 0x99, 0x00]); // Light3
        blob[4..8].copy_from_slice(&[0xFF, 0xDC, 0x66, 0x00]); // Light2
        blob[8..12].copy_from_slice(&[0xFF, 0xCA, 0x33, 0x00]); // Light1
        blob[12..16].copy_from_slice(&[0xFF, 0xB9, 0x00, 0x00]); // Accent (Yellow!)
        blob[16..20].copy_from_slice(&[0xCC, 0x94, 0x00, 0x00]); // Dark1
        blob[20..24].copy_from_slice(&[0x99, 0x6F, 0x00, 0x00]); // Dark2
        blob[24..28].copy_from_slice(&[0x66, 0x4A, 0x00, 0x00]); // Dark3
        blob[28..32].copy_from_slice(&[0x88, 0x17, 0x98, 0x00]); // Complement (unused purple)
        assert_eq!(parse_accent_palette(&blob), Some([0xFF, 0xB9, 0x00]));
        assert_eq!(parse_accent_palette(&blob[..12]), None);
        assert_eq!(parse_accent_palette(&[0u8; 32]), None);
    }
}

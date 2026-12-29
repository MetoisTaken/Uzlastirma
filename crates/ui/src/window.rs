use std::path::Path;

use slint::winit_030::{winit::event::WindowEvent, EventResult, WinitWindowAccessor};
use slint::ComponentHandle;

use crate::{startup, view, MainWindow};

#[cfg(windows)]
mod windows;

const WINDOW_FILE: &str = ".uzlastirma-window";
const DEFAULT_SIZE: (f32, f32) = (1366.0, 860.0);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    size: (f32, f32),
    position: Option<(i32, i32)>,
    maximized: bool,
}

impl Placement {
    fn parse(text: &str) -> Option<Self> {
        let mut fields = text.trim().split(',').map(str::trim);
        let width = fields.next()?.parse::<f32>().ok()?;
        let height = fields.next()?.parse::<f32>().ok()?;
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return None;
        }
        let (position, maximized) = match fields.next() {
            None => (None, false),
            Some(x) => {
                let position = (x.parse().ok()?, fields.next()?.parse().ok()?);
                let maximized = match fields.next()? {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                };
                (Some(position), maximized)
            }
        };
        if fields.next().is_some() {
            return None;
        }
        Some(Self {
            size: (width.clamp(640.0, 7680.0), height.clamp(420.0, 4320.0)),
            position,
            maximized,
        })
    }

    fn serialize(self) -> String {
        let (width, height) = self.size;
        match self.position {
            Some((x, y)) => format!(
                "{width:.0},{height:.0},{x},{y},{}",
                u8::from(self.maximized)
            ),
            None => format!("{width:.0},{height:.0}"),
        }
    }
}

pub(crate) fn prepare_window(ui: &MainWindow, base_dir: &Path) {
    let placement = startup::read_preference(base_dir, WINDOW_FILE)
        .and_then(|text| Placement::parse(&text))
        .unwrap_or(Placement {
            size: DEFAULT_SIZE,
            position: None,
            maximized: false,
        });
    #[cfg(windows)]
    if windows::apply_placement(ui, placement) {
        return;
    }
    ui.window()
        .set_size(slint::LogicalSize::new(placement.size.0, placement.size.1));
    ui.window().set_maximized(placement.maximized);
}

/// Çerçevesiz (`no-frame: true`) özel pencere başlık çubuğunun platform kipini (macOS / Win-Linux),
/// tam ekran/ekranı kapla durumunu ve odak durumunu winit olaylarıyla eşzamanlı senkronize eder.
pub(crate) fn install_window_chrome_hooks(ui: &MainWindow) {
    let is_macos = cfg!(target_os = "macos")
        || std::env::var("UZ_FORCE_MACOS_CHROME")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
    let initial_max = ui.window().is_maximized();
    let v = view(ui);
    v.set_is_macos(is_macos);
    v.set_window_maximized(initial_max);
    v.set_window_focused(true);
    #[cfg(windows)]
    windows::sync_corner_preference(ui, initial_max);

    let weak = ui.as_weak();
    ui.window().on_winit_window_event(move |win, event| {
        match event {
            WindowEvent::Resized(_)
            | WindowEvent::Moved(_)
            | WindowEvent::ScaleFactorChanged { .. } => {
                // macOS'ta winit bunu yanıtlarken çerçevesiz pencerenin biçimini geçici değiştirir;
                // pencere oynar, yeni Moved/Resized gelir ve döngü hiç bitmez (winit#4071).
                // Orada Slint'in izlediği durum okunur.
                #[cfg(target_os = "macos")]
                let maximized = win.is_maximized();
                #[cfg(not(target_os = "macos"))]
                let maximized = win
                    .with_winit_window(|w| w.is_maximized())
                    .unwrap_or_else(|| win.is_maximized());
                if let Some(ui) = weak.upgrade() {
                    if view(&ui).get_window_maximized() != maximized {
                        view(&ui).set_window_maximized(maximized);
                        #[cfg(windows)]
                        windows::sync_corner_preference(&ui, maximized);
                    }
                }
            }
            WindowEvent::Focused(focused) => {
                if let Some(ui) = weak.upgrade() {
                    view(&ui).set_window_focused(*focused);
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

pub(crate) fn minimize_window(ui: &MainWindow) {
    ui.window().set_minimized(true);
}

pub(crate) fn toggle_maximize_window(ui: &MainWindow) {
    let next = !ui.window().is_maximized();
    ui.window().set_maximized(next);
    view(ui).set_window_maximized(next);
    #[cfg(windows)]
    windows::sync_corner_preference(ui, next);
}

pub(crate) fn save_window(ui: &MainWindow, base_dir: &Path) {
    #[cfg(windows)]
    let placement = windows::current_placement(ui);
    #[cfg(not(windows))]
    let placement = {
        let size = ui.window().size().to_logical(ui.window().scale_factor());
        Some(Placement {
            size: (size.width, size.height),
            position: None,
            maximized: ui.window().is_maximized(),
        })
    };
    if let Some(placement) = placement {
        startup::write_preference(base_dir, WINDOW_FILE, &placement.serialize());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pencere_ayarlari_okunur_ve_yazilir() {
        assert_eq!(Placement::parse("640,560").unwrap().size, (640., 560.));
        let restored = Placement::parse("1024,700,-1200,50,1").unwrap();
        assert_eq!(restored.position, Some((-1200, 50)));
        assert!(restored.maximized);
        assert_eq!(Placement::parse(&restored.serialize()), Some(restored));
        assert!(Placement::parse("NaN,700").is_none());
        assert!(Placement::parse("100,200,10,10,3").is_none());
    }
}

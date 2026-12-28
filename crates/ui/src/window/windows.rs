use std::ffi::c_void;
use std::mem::size_of;

use slint::winit_030::{
    winit::platform::windows::{CornerPreference, WindowExtWindows},
    winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
    WinitWindowAccessor,
};
use slint::ComponentHandle;

use super::Placement;
use crate::MainWindow;

type Handle = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Rect {
    fn width(self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    fn height(self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
}

#[repr(C)]
#[derive(Default)]
struct MonitorInfo {
    size: u32,
    monitor: Rect,
    work: Rect,
    flags: u32,
}

#[repr(C)]
#[derive(Default)]
struct WindowPlacement {
    length: u32,
    flags: u32,
    show: u32,
    min_position: Point,
    max_position: Point,
    normal: Rect,
}

#[link(name = "user32")]
extern "system" {
    fn SetThreadDpiAwarenessContext(context: Handle) -> Handle;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn MonitorFromPoint(point: Point, flags: u32) -> Handle;
    fn MonitorFromRect(rect: *const Rect, flags: u32) -> Handle;
    fn MonitorFromWindow(window: Handle, flags: u32) -> Handle;
    fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfo) -> i32;
    fn GetWindowPlacement(window: Handle, placement: *mut WindowPlacement) -> i32;
}

#[link(name = "shcore")]
extern "system" {
    fn GetDpiForMonitor(monitor: Handle, kind: u32, x: *mut u32, y: *mut u32) -> i32;
}

const DEFAULT_TO_PRIMARY: u32 = 1;
const DEFAULT_TO_NEAREST: u32 = 2;

fn monitor_info(handle: Handle) -> Option<MonitorInfo> {
    let mut info = MonitorInfo {
        size: size_of::<MonitorInfo>() as u32,
        ..Default::default()
    };
    // Tam boyutlu MONITORINFO yalnız çağrı süresince ödünç verilir.
    (unsafe { GetMonitorInfoW(handle, &mut info) } != 0).then_some(info)
}

fn monitor_dpi(monitor: Handle) -> u32 {
    let (mut x, mut y) = (96, 96);
    if unsafe { GetDpiForMonitor(monitor, 0, &mut x, &mut y) } == 0 && x > 0 {
        x
    } else {
        96
    }
}

fn frame_size(_dpi: u32) -> (i32, i32) {
    // Çerçevesiz (`no-frame: true`) özel başlık çubuğunda işletim sistemi dış çerçevesi 0 px'tir.
    (0, 0)
}

pub(super) fn sync_corner_preference(ui: &MainWindow, maximized: bool) {
    let pref = if maximized {
        CornerPreference::DoNotRound
    } else {
        CornerPreference::Round
    };
    ui.window()
        .with_winit_window(|window| window.set_corner_preference(pref));
}

fn scale_override() -> Option<f32> {
    std::env::var("SLINT_SCALE_FACTOR")
        .ok()?
        .parse::<f32>()
        .ok()
        .filter(|scale| scale.is_finite() && *scale > 0.0)
}

fn fit(
    placement: Placement,
    work: Rect,
    dpi: u32,
    scale: f32,
) -> (slint::PhysicalPosition, slint::PhysicalSize) {
    let (border_width, border_height) = frame_size(dpi);
    let width = ((placement.size.0 * scale).round() as i32)
        .clamp(1, (work.width() - border_width - 32).max(1));
    let height = ((placement.size.1 * scale).round() as i32)
        .clamp(1, (work.height() - border_height - 32).max(1));
    let (right, bottom) = (
        work.right - width - border_width,
        work.bottom - height - border_height,
    );
    let (x, y) = placement.position.unwrap_or((
        work.left + (right - work.left) / 2,
        work.top + (bottom - work.top) / 2,
    ));
    (
        slint::PhysicalPosition::new(
            x.clamp(work.left, right.max(work.left)),
            y.clamp(work.top, bottom.max(work.top)),
        ),
        slint::PhysicalSize::new(width as u32, height as u32),
    )
}

pub(super) fn apply_placement(ui: &MainWindow, mut placement: Placement) -> bool {
    let scale = scale_override();
    // Monitör koordinatları ve görev çubuğu da fiziksel piksel cinsinden alınır.
    let previous_dpi = unsafe { SetThreadDpiAwarenessContext(-4_isize as Handle) };
    let monitor = if let Some((x, y)) = placement.position {
        // Kayıtlı (x, y) fiziksel pikseldir; önce bu noktanın bulunduğu monitörün DPI'sıyla
        // gerçek fiziksel dikdörtgen hesaplanır ki karma DPI çoklu monitörde doğru ekran seçilsin.
        let origin_mon = unsafe { MonitorFromPoint(Point { x, y }, 0) };
        let origin_scale = if !origin_mon.is_null() {
            scale.unwrap_or(monitor_dpi(origin_mon) as f32 / 96.0)
        } else {
            scale.unwrap_or(1.0)
        };
        let rect = Rect {
            left: x,
            top: y,
            right: x.saturating_add((placement.size.0 * origin_scale).round() as i32),
            bottom: y.saturating_add((placement.size.1 * origin_scale).round() as i32),
        };
        let saved = unsafe { MonitorFromRect(&rect, 0) };
        if saved.is_null() {
            placement.position = None;
            unsafe { MonitorFromRect(&rect, DEFAULT_TO_PRIMARY) }
        } else {
            saved
        }
    } else {
        let mut cursor = Point::default();
        unsafe { GetCursorPos(&mut cursor) };
        unsafe { MonitorFromPoint(cursor, DEFAULT_TO_NEAREST) }
    };
    let info = monitor_info(monitor);
    let dpi = monitor_dpi(monitor);
    if !previous_dpi.is_null() {
        unsafe { SetThreadDpiAwarenessContext(previous_dpi) };
    }
    let Some(info) = info else { return false };
    let (position, size) = fit(
        placement,
        info.work,
        dpi,
        scale.unwrap_or(dpi as f32 / 96.0),
    );
    ui.window().set_position(position);
    if scale.is_some() {
        ui.window().set_size(size);
    } else {
        // Winit ilk yer değiştirmede monitörler arasında mantıksal boyutu korur.
        ui.window().set_size(size.to_logical(dpi as f32 / 96.0));
    }
    ui.window().set_maximized(placement.maximized);
    true
}

pub(super) fn current_placement(ui: &MainWindow) -> Option<Placement> {
    ui.window()
        .with_winit_window(|window| {
            let RawWindowHandle::Win32(window) = window.window_handle().ok()?.as_raw() else {
                return None;
            };
            let handle = window.hwnd.get() as Handle;
            let mut placement = WindowPlacement {
                length: size_of::<WindowPlacement>() as u32,
                ..Default::default()
            };
            if unsafe { GetWindowPlacement(handle, &mut placement) } == 0 {
                return None;
            }
            let monitor = unsafe { MonitorFromWindow(handle, DEFAULT_TO_NEAREST) };
            let info = monitor_info(monitor)?;
            let dpi = monitor_dpi(monitor);
            let scale = scale_override().unwrap_or(dpi as f32 / 96.0);
            let (border_width, border_height) = frame_size(dpi);
            let (width, height) = (
                placement.normal.width() - border_width,
                placement.normal.height() - border_height,
            );
            if width <= 0 || height <= 0 {
                return None;
            }
            // WINDOWPLACEMENT çalışma alanına, Winit ekran koordinatlarına göre konum tutar.
            let x = placement.normal.left + info.work.left - info.monitor.left;
            let y = placement.normal.top + info.work.top - info.monitor.top;
            Some(Placement {
                size: (width as f32 / scale, height as f32 / scale),
                position: Some((x, y)),
                maximized: placement.show == 3 || (placement.show == 2 && placement.flags & 2 != 0),
            })
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yuksek_olcekte_pencere_gorev_cubuguna_tasmaz() {
        let monitors = [
            // Düşük çözünürlük / dizüstü
            (Rect { left: 0, top: 0, right: 1024, bottom: 560 }, 96, 1.0_f32),
            (Rect { left: 0, top: 0, right: 1280, bottom: 680 }, 144, 1.5_f32),
            (Rect { left: 0, top: 0, right: 1366, bottom: 728 }, 120, 1.25_f32),
            // İkincil monitör (negatif koordinat + üst görev çubuğu) 100%..200%
            (Rect { left: -1920, top: 48, right: 0, bottom: 1080 }, 96, 1.0_f32),
            (Rect { left: -1920, top: 48, right: 0, bottom: 1080 }, 120, 1.25_f32),
            (Rect { left: -1920, top: 48, right: 0, bottom: 1080 }, 144, 1.5_f32),
            (Rect { left: -1920, top: 48, right: 0, bottom: 1080 }, 168, 1.75_f32),
            (Rect { left: -1920, top: 48, right: 0, bottom: 1080 }, 192, 2.0_f32),
            // 4K UHD @ 150%, 200%, 250%
            (Rect { left: 0, top: 0, right: 3840, bottom: 2080 }, 144, 1.5_f32),
            (Rect { left: 0, top: 0, right: 3840, bottom: 2080 }, 192, 2.0_f32),
            (Rect { left: 0, top: 0, right: 3840, bottom: 2080 }, 240, 2.5_f32),
            // 5K ultrawide @ 100%
            (Rect { left: 0, top: 0, right: 5120, bottom: 2120 }, 96, 1.0_f32),
        ];
        for (work, dpi, scale) in monitors {
            let placement = Placement {
                size: super::super::DEFAULT_SIZE,
                position: None,
                maximized: false,
            };
            let (pos, size) = fit(placement, work, dpi, scale);
            let (frame_w, frame_h) = frame_size(dpi);
            assert!(pos.x >= work.left && pos.y >= work.top, "dpi={dpi} scale={scale}");
            assert!(pos.x + size.width as i32 + frame_w <= work.right, "dpi={dpi} scale={scale}");
            assert!(pos.y + size.height as i32 + frame_h <= work.bottom, "dpi={dpi} scale={scale}");
            assert!(
                (pos.x - work.left - (work.right - pos.x - size.width as i32 - frame_w)).abs() <= 1
            );
        }
    }
}

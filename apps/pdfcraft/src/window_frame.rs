//! Keeps the custom (integrated) title bar's undecorated window truly borderless on Windows
//! (#8845, #8793, #9040).
//!
//! winit 0.30 gives an undecorated window the `WS_CAPTION | WS_BORDER` styles and hides the
//! non-client area by spreading the client rect over it (`WM_NCCALCSIZE`). On some systems the
//! desktop compositor still reserves that frame for the window surface: the content is drawn
//! offset by the caption and border, leaving a black bar at the top, while the pointer keeps the
//! un-offset client coordinates, so a click lands above the control that is drawn under it.
//!
//! PhotoCraft (storytold/photocraft#2401, #2246), VectorCraft, FigCraft and DesignCraft fixed the
//! same symptom the same way: strip `WS_CAPTION`/`WS_BORDER` and have Windows recalculate the
//! frame. winit puts the styles back whenever it changes the window flags (maximize, restore,
//! ...), so the guard runs every frame; once they are gone it only reads the style.
//!
//! The Windows calls go through safe `winsafe` wrappers; the workspace forbids `unsafe`, and
//! winsafe cannot wrap a raw handle without it, so the window is found among the UI thread's
//! windows by its handle, as `window_placement` does.

use std::sync::Weak;

use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use winsafe::{HWND, HwndPlace, POINT, RECT, SIZE, co};

/// A guard that keeps `window` borderless; call it once per frame on the UI thread. `None` when
/// the window's handle is not a Win32 one.
pub(super) fn guard(window: &std::sync::Arc<winit::window::Window>) -> Option<Box<dyn FnMut()>> {
    let RawWindowHandle::Win32(raw) = window.window_handle().ok()?.as_raw() else { return None };
    let target = raw.hwnd.get();
    let root: Weak<winit::window::Window> = std::sync::Arc::downgrade(window);
    let mut last_attempt = None;
    let mut guard = move || {
        // The window is gone once the app is closing.
        let Some(window) = root.upgrade() else { return };
        let fullscreen = window.fullscreen().is_some();
        let _ = winsafe::EnumThreadWindows(winsafe::GetCurrentThreadId(), |hwnd| {
            if hwnd.ptr() as isize == target {
                strip(&hwnd);
                if fullscreen || hwnd.IsIconic() || !hwnd.IsZoomed() {
                    last_attempt = None;
                } else if let Err(error) = fit_maximized(&hwnd, &mut last_attempt) {
                    log::warn!("could not fit PDF++ to the desktop work area: {error}");
                }
            }
            true
        });
    };
    guard();
    Some(Box::new(guard))
}

/// Removes `WS_CAPTION`/`WS_BORDER` and has Windows recalculate the frame. A no-op once they are
/// gone, so it is cheap to call every frame.
fn strip(hwnd: &HWND) {
    let style = hwnd.style();
    let without = borderless(style);
    if without.raw() == style.raw() {
        return;
    }
    hwnd.set_style(without);
    let _ = hwnd.SetWindowPos(
        HwndPlace::None,
        POINT::new(),
        SIZE::new(),
        co::SWP::FRAMECHANGED | co::SWP::NOMOVE | co::SWP::NOSIZE | co::SWP::NOZORDER | co::SWP::NOACTIVATE,
    );
}

// winit already constrains the maximized client rectangle to rcWork in WM_NCCALCSIZE.
// The outer HWND can still cover the reserved taskbar strip after removing its caption.
// Correct the outer bounds too, without changing z-order, activation, or the maximized state.
fn fit_maximized(hwnd: &HWND, last_attempt: &mut Option<[i32; 8]>) -> winsafe::SysResult<()> {
    let monitor = hwnd.MonitorFromWindow(co::MONITOR::DEFAULTTONEAREST).GetMonitorInfo()?;
    let outer = hwnd.GetWindowRect()?;
    let work = monitor.rcWork;
    if !overlaps_reserved_area(outer, work, monitor.rcMonitor) {
        *last_attempt = None;
        return Ok(());
    }
    // If Windows refuses the same correction, do not generate a resize event every frame.
    let attempt = [outer.left, outer.top, outer.right, outer.bottom, work.left, work.top, work.right, work.bottom];
    if *last_attempt == Some(attempt) {
        return Ok(());
    }
    *last_attempt = Some(attempt);
    hwnd.SetWindowPos(
        HwndPlace::None,
        POINT { x: work.left, y: work.top },
        SIZE { cx: work.right - work.left, cy: work.bottom - work.top },
        co::SWP::NOZORDER | co::SWP::NOACTIVATE | co::SWP::FRAMECHANGED,
    )
}

fn overlaps_reserved_area(outer: RECT, work: RECT, monitor: RECT) -> bool {
    if work.right <= work.left || work.bottom <= work.top {
        return false;
    }
    (work.left > monitor.left && outer.left < work.left)
        || (work.top > monitor.top && outer.top < work.top)
        || (work.right < monitor.right && outer.right > work.right)
        || (work.bottom < monitor.bottom && outer.bottom > work.bottom)
}

/// `style` without the OS title bar and frame (`WS_CAPTION`, which already includes `WS_BORDER`).
/// The sizing border (`WS_THICKFRAME`) stays, so edge resizing and Aero snap keep working.
fn borderless(style: co::WS) -> co::WS {
    style & !(co::WS::CAPTION | co::WS::BORDER)
}

#[cfg(test)]
mod tests {
    use super::{borderless, overlaps_reserved_area};
    use winsafe::{RECT, co};

    #[test]
    fn maximized_outer_bounds_respect_taskbars_on_any_edge() {
        let monitor = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
        for work in [
            RECT { bottom: 1040, ..monitor },
            RECT { top: 40, ..monitor },
            RECT { left: -1880, ..monitor },
            RECT { right: -40, ..monitor },
        ] {
            assert!(overlaps_reserved_area(monitor, work, monitor));
            assert!(!overlaps_reserved_area(work, work, monitor));
        }
        assert!(!overlaps_reserved_area(monitor, monitor, monitor));
    }

    #[test]
    fn the_borderless_style_drops_the_caption_and_border_only() {
        // `WS_CAPTION` is 0x00c0_0000 and already contains `WS_BORDER` (0x0080_0000).
        let decorated = co::WS::CAPTION | co::WS::BORDER | co::WS::SYSMENU | co::WS::THICKFRAME | co::WS::MAXIMIZEBOX | co::WS::MINIMIZEBOX;
        let bare = borderless(decorated);
        assert!(!bare.has(co::WS::CAPTION), "caption gone");
        assert!(!bare.has(co::WS::BORDER), "border gone");
        assert!(bare.has(co::WS::THICKFRAME), "edge resizing kept");
        assert!(bare.has(co::WS::MAXIMIZEBOX) && bare.has(co::WS::SYSMENU), "window buttons kept");
        // Already borderless: unchanged, so the per-frame call does nothing.
        assert_eq!(bare.raw(), borderless(bare).raw());
    }
}

//! Полный экран окна: для F11 и для видео во весь экран.

use std::cell::RefCell;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    /// Где стояло окно до полного экрана — у каждого окна своё.
    static SAVED: RefCell<Vec<(isize, WINDOWPLACEMENT)>> = const { RefCell::new(Vec::new()) };
}

fn saved(window: HWND) -> bool {
    SAVED.with(|s| s.borrow().iter().any(|(w, _)| *w == window.0 as isize))
}

fn take_saved(window: HWND) -> Option<WINDOWPLACEMENT> {
    SAVED.with(|s| {
        let mut s = s.borrow_mut();
        let i = s.iter().position(|(w, _)| *w == window.0 as isize)?;
        Some(s.remove(i).1)
    })
}

pub fn set_fullscreen(window: HWND, on: bool) {
    unsafe {
        let style = GetWindowLongW(window, GWL_STYLE) as u32;
        if on {
            if saved(window) {
                return;
            }
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let _ = GetWindowPlacement(window, &mut placement);
            SAVED.with(|s| s.borrow_mut().push((window.0 as isize, placement)));
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            SetWindowLongW(window, GWL_STYLE, (style & !WS_OVERLAPPEDWINDOW.0) as i32);
            let r = info.rcMonitor;
            let _ = SetWindowPos(
                window,
                Some(HWND_TOP),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
        } else if let Some(placement) = take_saved(window) {
            SetWindowLongW(window, GWL_STYLE, (style | WS_OVERLAPPEDWINDOW.0) as i32);
            let _ = SetWindowPlacement(window, &placement);
            let _ = SetWindowPos(
                window,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
        }
    }
}

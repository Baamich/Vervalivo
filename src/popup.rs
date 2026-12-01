//! Окно кнопки расширения: своё всплывающее окно под кнопкой с WebView2 внутри.
//! Закрывается, когда теряет фокус, как у Chrome.

use windows::core::{w, Result as WinResult};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::browser::Event;

const CLASS: windows::core::PCWSTR = w!("VervalivoPopup");

pub fn create(owner: HWND, x: i32, y: i32, width: i32, height: i32) -> WinResult<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        // второй раз класс уже есть: это не ошибка
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("Vervalivo"),
            WS_POPUP | WS_BORDER,
            x,
            y,
            width,
            height,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = ShowWindow(window, SW_SHOW);
        Ok(window)
    }
}

extern "system" fn proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // ушёл фокус (щелчок мимо, Alt+Tab) — закрываемся
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            crate::push(Event::ClosePopup);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
}

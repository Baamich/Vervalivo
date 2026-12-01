//! Окно браузера целиком под чужим активным окном (игра на весь экран, развёрнутая программа):
//! его страница не видна, но WebView2 этого не знает и рисует её дальше. Мы считаем такое окно
//! свёрнутым — страница перестаёт рисоваться, звук играет. Замер 2026-11-30: анимированная
//! страница 4,3 % процессора открытой и 0,05 % свёрнутой, на 100 МБ меньше памяти.
//! Узнаём о смене активного окна от Windows (`EVENT_SYSTEM_FOREGROUND`), без опроса и без событий мыши.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, EVENT_SYSTEM_FOREGROUND, GWL_EXSTYLE, WINEVENT_OUTOFCONTEXT, WS_EX_LAYERED,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

/// Подписаться на смену активного окна. Вызов приходит в поток окон через его очередь сообщений.
pub fn watch() {
    unsafe {
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        if hook.is_invalid() {
            eprintln!(
                "[vervalivo] не слышно смены активного окна: перекрытые окна будут рисоваться"
            );
        }
    }
}

unsafe extern "system" fn foreground_changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    crate::push(crate::browser::Event::Foreground);
}

/// Видимая рамка окна (без тени), а если DWM не ответил — обычный прямоугольник.
fn frame(window: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    let dwm = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut _ as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if dwm.is_ok() || unsafe { GetWindowRect(window, &mut rect) }.is_ok() {
        Some(rect)
    } else {
        None
    }
}

fn class_of(window: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(window, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Окна самой Windows во весь экран, которые не прячут окна под собой: рабочий стол и панель
/// задач лежат под окнами, а Alt+Tab, «Пуск», поиск и центр уведомлений показывают их живыми —
/// спрятанная страница там была бы тёмной (так и было 2026-11-30 в Alt+Tab).
fn is_shell(class: &str) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "MultitaskingViewFrame"
            | "XamlExplorerHostIslandWindow"
            | "ForegroundStaging"
            | "TaskSwitcherWnd"
            | "TaskSwitcherOverlayWnd"
            | "Windows.UI.Core.CoreWindow"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
    )
}

/// Закрыт ли прямоугольник `inner` прямоугольником `outer` целиком.
pub fn contains(outer: &RECT, inner: &RECT) -> bool {
    outer.left <= inner.left
        && outer.top <= inner.top
        && outer.right >= inner.right
        && outer.bottom >= inner.bottom
        && inner.right > inner.left
        && inner.bottom > inner.top
}

/// Закрывает ли активное окно `front` наше окно `ours` целиком. Сомнение — «не закрывает»:
/// лишняя работа страницы лучше, чем пустая страница, которую человек видит.
pub fn covers(front: HWND, ours: HWND) -> bool {
    if front.is_invalid() || front == ours {
        return false;
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(front, Some(&mut pid));
        // свои окна (меню, всплывающие окна расширений) страницу не прячут
        if pid == GetCurrentProcessId() {
            return false;
        }
        if !IsWindowVisible(front).as_bool() || IsIconic(front).as_bool() {
            return false;
        }
        let ex = GetWindowLongPtrW(front, GWL_EXSTYLE) as u32;
        // полупрозрачные и сквозные окна (оверлеи) могут показывать то, что под ними
        if ex & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) != 0 {
            return false;
        }
        // наше окно поверх всех не закрыть
        let ours_ex = GetWindowLongPtrW(ours, GWL_EXSTYLE) as u32;
        if ours_ex & WS_EX_TOPMOST.0 != 0 {
            return false;
        }
        let mut cloaked = 0u32;
        let hidden = DwmGetWindowAttribute(
            front,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0;
        if hidden {
            return false;
        }
    }
    if is_shell(&class_of(front)) {
        return false;
    }
    match (frame(front), frame(ours)) {
        (Some(a), Some(b)) => contains(&a, &b),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn windows_own_switchers_never_cover() {
        assert!(is_shell("MultitaskingViewFrame"));
        assert!(is_shell("XamlExplorerHostIslandWindow"));
        assert!(is_shell("Windows.UI.Core.CoreWindow"));
        assert!(!is_shell("UnrealWindow"));
    }

    #[test]
    fn only_a_window_over_all_of_ours_covers_it() {
        let screen = r(0, 0, 1920, 1080);
        // игра на весь экран над развёрнутым окном (рабочая область без панели задач)
        assert!(contains(&screen, &r(0, 0, 1920, 1032)));
        // окно наполовину на втором мониторе — видно
        assert!(!contains(&screen, &r(1500, 100, 2500, 900)));
        // окно рядом, не под игрой
        assert!(!contains(&r(0, 0, 960, 1080), &r(960, 0, 1920, 1080)));
        // пустое окно не «закрыто»
        assert!(!contains(&screen, &r(10, 10, 10, 10)));
    }
}

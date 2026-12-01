//! Окна, которые расширения открывают мимо нас (`chrome.tabs.create`, `openOptionsPage`):
//! WebView2 показывает их отдельным окном, а мы через миг забираем адрес своей вкладкой
//! (`Browser::adopt`). Чтобы окно не мелькало, прячем его в момент показа. Если вкладкой его
//! так и не забрали (окно-вопрос расширения, своё окно сайта), через миг показываем обратно.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetWindow, GetWindowLongPtrW, IsWindow, KillTimer, SetTimer,
    ShowWindowAsync, EVENT_OBJECT_SHOW, GA_ROOT, GWL_STYLE, GW_OWNER, OBJID_WINDOW, SW_HIDE,
    SW_SHOWNA, WINEVENT_OUTOFCONTEXT, WS_CAPTION, WS_THICKFRAME,
};

/// Сколько окно ждёт, пока его заберут вкладкой.
const HOLD: Duration = Duration::from_millis(1500);
/// Инструменты разработчика — тоже окно WebView2; его не трогаем.
const DEVTOOLS_GRACE: Duration = Duration::from_secs(5);

thread_local! {
    static WATCHED: Cell<u32> = const { Cell::new(0) };
    static HIDDEN: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
    static TIMER: Cell<usize> = const { Cell::new(0) };
    static DEVTOOLS: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Следить за окнами процесса браузера WebView2 (один на все окна Vervalivo).
pub fn watch(browser_pid: u32) {
    if browser_pid == 0 || WATCHED.with(|w| w.get()) == browser_pid {
        return;
    }
    let hook = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            None,
            Some(shown),
            browser_pid,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    if hook.is_invalid() {
        eprintln!("[vervalivo] окна расширений будут мелькать: нет слежения за показом окон");
        return;
    }
    WATCHED.with(|w| w.set(browser_pid));
}

/// Сейчас откроются инструменты разработчика: их окно не прятать.
pub fn devtools_opening() {
    DEVTOOLS.with(|d| d.set(Some(Instant::now())));
}

/// Обычное окно верхнего уровня с рамкой — так выглядит окно браузера, которое открыло
/// расширение. Выпадающие списки, подсказки и меню страниц — без рамки, их не трогаем.
fn is_browser_window(window: HWND) -> bool {
    unsafe {
        if GetAncestor(window, GA_ROOT) != window
            || GetWindow(window, GW_OWNER).is_ok_and(|o| !o.is_invalid())
        {
            return false;
        }
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        if style & WS_CAPTION.0 != WS_CAPTION.0 || style & WS_THICKFRAME.0 == 0 {
            return false;
        }
        let mut buf = [0u16; 32];
        let n = GetClassNameW(window, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize]) == "Chrome_WidgetWin_1"
    }
}

unsafe extern "system" fn shown(
    _: HWINEVENTHOOK,
    _: u32,
    window: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW.0 || !is_browser_window(window) {
        return;
    }
    if DEVTOOLS.with(|d| d.get().is_some_and(|t| t.elapsed() < DEVTOOLS_GRACE)) {
        return;
    }
    let _ = ShowWindowAsync(window, SW_HIDE);
    HIDDEN.with(|h| {
        let mut h = h.borrow_mut();
        if !h.contains(&(window.0 as isize)) && h.len() < 16 {
            h.push(window.0 as isize);
        }
    });
    TIMER.with(|t| {
        let id = SetTimer(None, t.get(), HOLD.as_millis() as u32, Some(release));
        t.set(id);
    });
}

/// Срок вышел: окна, которые не закрылись (их не забрали вкладкой), — показать.
unsafe extern "system" fn release(_: HWND, _: u32, id: usize, _: u32) {
    let _ = KillTimer(None, id);
    TIMER.with(|t| t.set(0));
    for window in HIDDEN.with(|h| std::mem::take(&mut *h.borrow_mut())) {
        let window = HWND(window as *mut _);
        if IsWindow(Some(window)).as_bool() {
            let _ = ShowWindowAsync(window, SW_SHOWNA);
        }
    }
}

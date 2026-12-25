#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// на Linux и macOS часть общего кода (импорт, Efirra, расширения) не нужна
#![cfg_attr(not(windows), allow(dead_code))]

/// `eprintln!` из std паникует, если писать некуда: программа, что нас запустила, закрыла свой конец
/// stderr. Паника внутри обработчика Windows — конец процесса: так 0.2.6 падала 19.12.2026 от своей
/// же строки диагностики. Здесь ошибка записи не важна; имя то же, чтобы не ошибиться случайно.
macro_rules! eprintln {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

// общее для всех систем: адресная строка, история, закладки, сессия, настройки, свои страницы
mod address;
mod bookmarks;
mod files;
mod history;
mod keys;
mod pages;
mod profiles;
mod session;
mod settings;
mod spaces;
mod themes;
mod tiles;
mod vpn;

// Windows: свой Win32 и WebView2
#[cfg(windows)]
mod browser;
#[cfg(windows)]
mod clip;
#[cfg(windows)]
mod cover;
#[cfg(windows)]
mod default;
#[cfg(windows)]
mod downloads;
#[cfg(windows)]
mod efirra;
#[cfg(windows)]
mod errors;
#[cfg(windows)]
mod extensions;
#[cfg(windows)]
mod extwin;
#[cfg(windows)]
mod import;
#[cfg(windows)]
mod journal;
#[cfg(windows)]
mod menu;
#[cfg(windows)]
mod mixer;
#[cfg(windows)]
mod page_translate;
#[cfg(windows)]
mod passwords;
#[cfg(windows)]
mod permissions;
#[cfg(windows)]
mod pip;
#[cfg(windows)]
mod popup;
#[cfg(windows)]
mod rename;
#[cfg(windows)]
mod side;
#[cfg(windows)]
mod single;
#[cfg(windows)]
mod store;
#[cfg(windows)]
mod tab_audio;
#[cfg(windows)]
mod trail;
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod win;
#[cfg(windows)]
mod winauth;
#[cfg(windows)]
mod window;
#[cfg(windows)]
pub(crate) use win::{new_window, push};

// Linux и macOS: tao и wry (WebKitGTK, WKWebView)
#[cfg(not(windows))]
mod unix;

fn main() {
    #[cfg(windows)]
    win::main();
    #[cfg(not(windows))]
    unix::main();
}

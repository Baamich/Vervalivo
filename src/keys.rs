//! Клавиши браузера. Решаем сразу, в обработчике WebView2: наша ли это клавиша.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewTab,
    NewWindow,
    /// Ctrl+Shift+N: окно без следов.
    PrivateWindow,
    CloseTab,
    ReopenTab,
    NextTab,
    PrevTab,
    /// Ctrl+1…8 — вкладка по номеру с нуля.
    Tab(usize),
    LastTab,
    FocusAddress,
    Reload,
    Back,
    Forward,
    Fullscreen,
    DevTools,
    History,
    Bookmark,
    BookmarkPage,
    Settings,
    Passwords,
    Downloads,
    Print,
    Find,
    /// Ctrl+S — сохранить страницу.
    SavePage,
    /// Ctrl+U — исходный код страницы в новой вкладке.
    ViewSource,
    /// Ctrl+0: масштаб по умолчанию из настроек, а не 100 %.
    ZoomReset,
    /// Ctrl+Tab — прошлая открытая вкладка (как Alt+Tab): с зажатым Ctrl — дальше назад.
    RecentTab,
    /// Ctrl+Shift+Tab — на шаг обратно в том же переборе.
    RecentTabBack,
    /// Ctrl+O — панель перевода справа.
    Translator,
    /// Esc во весь экран (F11) — выйти.
    ExitFullscreen,
}

#[derive(Clone, Copy, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

const TAB: u32 = 0x09;
pub const ESCAPE: u32 = 0x1B;
const PAGE_UP: u32 = 0x21;
const PAGE_DOWN: u32 = 0x22;
const LEFT: u32 = 0x25;
const RIGHT: u32 = 0x27;
const NUMPAD_0: u32 = 0x60;
const F4: u32 = 0x73;
const F5: u32 = 0x74;
const F6: u32 = 0x75;
const F11: u32 = 0x7A;
const F12: u32 = 0x7B;

pub fn action(vk: u32, m: Mods) -> Option<Action> {
    use Action::*;
    let letter = |c: u8| vk == c as u32;
    Some(match (m.ctrl, m.shift, m.alt) {
        (true, false, false) => match vk {
            // Ctrl+N — новая вкладка (новое окно — Ctrl+Alt+N). Ctrl+T не наш: просьба владельца
            // 2026-12-11 — новая вкладка одна, Ctrl+N, а Ctrl+T остаётся сайтам
            _ if letter(b'N') => NewTab,
            _ if letter(b'O') => Translator,
            _ if letter(b'W') || vk == F4 => CloseTab,
            _ if letter(b'L') => FocusAddress,
            _ if letter(b'R') => Reload,
            _ if letter(b'H') => History,
            _ if letter(b'D') => Bookmark,
            _ if letter(b'J') => Downloads,
            _ if letter(b'P') => Print,
            _ if letter(b'F') => Find,
            _ if letter(b'S') => SavePage,
            _ if letter(b'U') => ViewSource,
            TAB => RecentTab,
            PAGE_DOWN => NextTab,
            PAGE_UP => PrevTab,
            0x31..=0x38 => Tab((vk - 0x31) as usize),
            0x39 => LastTab,
            0x30 | NUMPAD_0 => ZoomReset,
            _ => return None,
        },
        (true, true, false) => match vk {
            _ if letter(b'T') => ReopenTab,
            _ if letter(b'N') => PrivateWindow,
            _ if letter(b'O') => BookmarkPage,
            _ if letter(b'I') => DevTools,
            TAB => RecentTabBack,
            _ => return None,
        },
        (true, false, true) => match vk {
            _ if letter(b'N') => NewWindow,
            _ => return None,
        },
        (false, false, true) => match vk {
            LEFT => Back,
            RIGHT => Forward,
            _ if letter(b'D') => FocusAddress,
            _ => return None,
        },
        (false, false, false) => match vk {
            F5 => Reload,
            F6 => FocusAddress,
            F11 => Fullscreen,
            F12 => DevTools,
            _ => return None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Mods = Mods {
        ctrl: true,
        shift: false,
        alt: false,
    };

    #[test]
    fn shortcuts() {
        assert_eq!(action(b'T' as u32, CTRL), None);
        assert_eq!(action(b'N' as u32, CTRL), Some(Action::NewTab));
        assert_eq!(action(b'O' as u32, CTRL), Some(Action::Translator));
        let ctrl_alt = Mods { alt: true, ..CTRL };
        assert_eq!(action(b'N' as u32, ctrl_alt), Some(Action::NewWindow));
        assert_eq!(action(0x31, CTRL), Some(Action::Tab(0)));
        assert_eq!(action(0x38, CTRL), Some(Action::Tab(7)));
        assert_eq!(action(0x39, CTRL), Some(Action::LastTab));
        assert_eq!(action(0x30, CTRL), Some(Action::ZoomReset));
        assert_eq!(action(b'U' as u32, CTRL), Some(Action::ViewSource));
        let ctrl_shift = Mods {
            shift: true,
            ..CTRL
        };
        assert_eq!(action(b'T' as u32, ctrl_shift), Some(Action::ReopenTab));
        assert_eq!(action(TAB, ctrl_shift), Some(Action::RecentTabBack));
        assert_eq!(action(TAB, CTRL), Some(Action::RecentTab));
        assert_eq!(action(PAGE_DOWN, CTRL), Some(Action::NextTab));
        assert_eq!(action(b'N' as u32, ctrl_shift), Some(Action::PrivateWindow));
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        assert_eq!(action(LEFT, alt), Some(Action::Back));
        assert_eq!(action(F5, Mods::default()), Some(Action::Reload));
        // буквы без модификаторов и Ctrl+C сайту не мешаем
        assert_eq!(action(b'T' as u32, Mods::default()), None);
        assert_eq!(action(b'C' as u32, CTRL), None);
    }
}

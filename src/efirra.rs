//! Связь с Efirra (только этот компьютер, только этот пользователь Windows).
//! Где Vervalivo и его профиль — в `HKCU\Software\Vervalivo` (пишем при каждом запуске основного
//! профиля). Команды — `WM_COPYDATA` с меткой `MAGIC` и JSON в UTF-16, окно ищется по классу:
//! - `{"cmd":"open","url":"…","neverSleep":false,"background":false}` — открыть вкладку;
//!   она не засыпает никогда, `neverSleep` — ещё и сайт в «не усыплять»;
//! - `{"cmd":"tabs"}` — список вкладок в `efirra-tabs.json` папки данных, файл готов до ответа;
//! - `{"cmd":"tabAudio","tab":…,"url":"…","pipe":"…","ask":false}` — слать звук вкладки в канал
//!   Efirra (`tab_audio`); ответ 1 — вкладка есть, канал держит Efirra, подключились; 0 — нет;
//!   2 — человек отказал этому сайту, окно не покажем, пока Efirra не пришлёт `ask: true`;
//! - `{"cmd":"capture","window":…,"seconds":10}` — Efirra снимает окно Vervalivo `window` (номер
//!   окна) ещё `seconds` секунд (до 60), 0 — перестала. Пока срок не кончился, страница этого окна
//!   рисуется и под чужим окном, и свёрнутым. Ответ 1 — окно наше.
//!
//! Подробно для Efirra — `docs/EFIRRA.md`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Метка команд Efirra в WM_COPYDATA («VZO2»).
pub const MAGIC: usize = 0x565A_4F32;
const KEY: &str = r"Software\Vervalivo";

/// Ответы на команду: принято, нет, нет доступа (человек отказал сайту).
pub const NO: isize = 0;
pub const YES: isize = 1;
pub const DENIED: isize = 2;

thread_local! {
    /// Готовый список вкладок (обновляется с панелью) и папка, куда его писать.
    static TABS: RefCell<String> = RefCell::new("[]".into());
    static ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    /// Запомненные ответы на звук вкладки (копия из настроек: окно отвечает Efirra сразу,
    /// не трогая браузер).
    static RULES: RefCell<Vec<crate::settings::AudioRule>> = const { RefCell::new(Vec::new()) };
}

/// Что Efirra попросила.
#[derive(Debug)]
pub enum Ask {
    Open(Open),
    /// Слать звук вкладки в канал Efirra: канал уже открыт и проверен.
    TabAudio(TabAudio),
    /// Efirra снимает окно (номер окна) ещё столько секунд; 0 — перестала.
    Capture(isize, u32),
}

#[derive(Debug)]
pub struct TabAudio {
    pub tab: u32,
    pub pipe: std::fs::File,
    pub app: crate::tab_audio::App,
    /// Человек нажал в Efirra «Дать доступ снова»: спросить, даже если отказывал.
    pub ask: bool,
}

/// Запомненные ответы изменились (настройки загрузили или сохранили).
pub fn set_rules(rules: &[crate::settings::AudioRule]) {
    RULES.with(|r| *r.borrow_mut() = rules.to_vec());
}

/// Человек отказал сайту в звуке вкладки для программы.
fn denied(origin: &str, exe: &str) -> bool {
    RULES.with(|r| {
        r.borrow()
            .iter()
            .any(|a| !a.allow && a.origin == origin && a.exe == exe)
    })
}

/// Вкладка по номеру, нет — первая с тем же адресом, нет — с того же сайта: номера меняются
/// после перезапуска, а вкладку могли закрыть и открыть заново. Номер и адрес.
fn find_tab(tab: u64, url: &str) -> Option<(u32, String)> {
    let list: Vec<Value> = TABS.with(|t| serde_json::from_str(&t.borrow())).ok()?;
    let site = crate::permissions::origin(url);
    let found = list
        .iter()
        .find(|v| v["id"].as_u64() == Some(tab))
        .or_else(|| list.iter().find(|v| v["url"].as_str() == Some(url)))
        .or_else(|| {
            list.iter().find(|v| {
                v["url"]
                    .as_str()
                    .is_some_and(|u| web(u) && crate::permissions::origin(u) == site)
            })
        })?;
    let id = found["id"].as_u64().and_then(|n| u32::try_from(n).ok())?;
    Some((id, found["url"].as_str().unwrap_or_default().to_string()))
}

fn web(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Что Efirra попросила открыть.
#[derive(Debug, PartialEq)]
pub struct Open {
    pub url: String,
    pub never_sleep: bool,
    pub background: bool,
}

pub fn set_root(root: &Path) {
    ROOT.with(|r| *r.borrow_mut() = Some(root.to_path_buf()));
}

pub fn cache_tabs(list: Value) {
    TABS.with(|t| *t.borrow_mut() = list.to_string());
}

/// Команда из WM_COPYDATA: ответ (`YES`, `NO`, `DENIED`) и что сделать.
pub fn handle(text: &str) -> (isize, Option<Ask>) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return (NO, None);
    };
    match v["cmd"].as_str() {
        Some("tabs") => {
            let Some(root) = ROOT.with(|r| r.borrow().clone()) else {
                return (NO, None);
            };
            let file = root.join("efirra-tabs.json");
            let temp = file.with_extension("json.tmp");
            let ok = TABS
                .with(|t| std::fs::write(&temp, t.borrow().as_bytes()))
                .and_then(|_| std::fs::rename(&temp, &file))
                .is_ok();
            (ok as isize, None)
        }
        Some("open") => {
            let url = v["url"].as_str().unwrap_or_default().trim();
            let lower = url.to_ascii_lowercase();
            // только сайты: свои страницы и прочие схемы Efirra открывать незачем
            if !(lower.starts_with("https://") || lower.starts_with("http://")) || url.len() > 8192
            {
                return (NO, None);
            }
            (
                YES,
                Some(Ask::Open(Open {
                    url: url.to_string(),
                    never_sleep: v["neverSleep"].as_bool().unwrap_or(false),
                    background: v["background"].as_bool().unwrap_or(false),
                })),
            )
        }
        Some("capture") => {
            let window = v["window"].as_i64().unwrap_or(0) as isize;
            let seconds = v["seconds"].as_u64().unwrap_or(10).min(60) as u32;
            if !our_window(window) {
                return (NO, None);
            }
            (YES, Some(Ask::Capture(window, seconds)))
        }
        Some("tabAudio") => {
            let pipe = v["pipe"].as_str().unwrap_or_default();
            let url = v["url"].as_str().unwrap_or_default();
            let ask = v["ask"].as_bool().unwrap_or(false);
            if !crate::tab_audio::pipe_ok(pipe) || url.len() > 8192 {
                return (NO, None);
            }
            let Some((tab, tab_url)) = find_tab(v["tab"].as_u64().unwrap_or(u64::MAX), url) else {
                return (NO, None);
            };
            if !web(&tab_url) {
                return (NO, None);
            }
            // отказ — до канала: подключение заняло бы единственный экземпляр канала Efirra
            let origin = crate::permissions::origin(&tab_url);
            if !ask && denied(&origin, crate::tab_audio::APP_EXE) {
                return (DENIED, None);
            }
            match crate::tab_audio::open(pipe) {
                Ok((pipe, app)) => (
                    YES,
                    Some(Ask::TabAudio(TabAudio {
                        tab,
                        pipe,
                        app,
                        ask,
                    })),
                ),
                Err(e) => {
                    eprintln!("[vervalivo] звук вкладки для Efirra: {e}");
                    (NO, None)
                }
            }
        }
        _ => (NO, None),
    }
}

/// Записать, где Vervalivo: Efirra так узнаёт, что он установлен.
pub fn register(root: &Path, class: &str, args: &str) {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let values = [
        ("Exe", exe),
        ("Data", root.display().to_string()),
        ("Profile", root.join("Profile").display().to_string()),
        ("Extensions", root.join("Extensions").display().to_string()),
        ("WindowClass", class.to_string()),
        ("Version", env!("CARGO_PKG_VERSION").to_string()),
        // параметры окружения WebView2, кроме расширений и схемы `vervalivo`: см. docs/EFIRRA.md
        ("BrowserArguments", args.to_string()),
        // что умеем сверх `open` и `tabs`: Efirra показывает «Вкладка Vervalivo…» в микшере
        // `tabAudioGrant` (0.1.9): ответ 2 «нет доступа», поле `ask`, своё окно разрешения
        // `capture` (0.2.4): Efirra говорит, что снимает окно, — его страница не прячется
        ("Features", "tabAudio,tabAudioGrant,capture".to_string()),
    ];
    for (name, value) in values {
        if let Err(e) = unsafe { crate::default::write(KEY, name, &value) } {
            eprintln!("[vervalivo] реестр для Efirra: {e}");
            return;
        }
    }
}

/// Параметры движка, с которыми Efirra входит в папку профиля (записала прошлая версия).
pub fn registered_arguments() -> Option<String> {
    crate::rename::read_text(KEY, "BrowserArguments")
}

/// Окно этого процесса Vervalivo (снимать Efirra может только его окна браузера).
fn our_window(window: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};
    let window = HWND(window as *mut _);
    if window.is_invalid() || !unsafe { IsWindow(Some(window)) }.as_bool() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid == std::process::id()
}

/// Вкладка для списка: что видит Efirra.
pub fn tab_value(id: u32, url: &str, title: &str, space: u32, active: bool, audio: bool) -> Value {
    json!({ "id": id, "url": url, "title": title, "space": space, "active": active, "audio": audio })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_only_for_our_windows() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetDesktopWindow, WINDOW_EX_STYLE, WS_POPUP,
        };
        let ours = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                windows::core::w!("STATIC"),
                windows::core::PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let cmd = |w: isize, extra: &str| format!(r#"{{"cmd":"capture","window":{w}{extra}}}"#);
        let (ok, ask) = handle(&cmd(ours.0 as isize, r#","seconds":10"#));
        assert_eq!(ok, YES);
        assert!(matches!(ask, Some(Ask::Capture(w, 10)) if w == ours.0 as isize));
        // срок не больше минуты, без срока — 10 с, 0 — перестала
        assert!(matches!(
            handle(&cmd(ours.0 as isize, r#","seconds":9999"#)).1,
            Some(Ask::Capture(_, 60))
        ));
        assert!(matches!(
            handle(&cmd(ours.0 as isize, "")).1,
            Some(Ask::Capture(_, 10))
        ));
        assert!(matches!(
            handle(&cmd(ours.0 as isize, r#","seconds":0"#)).1,
            Some(Ask::Capture(_, 0))
        ));
        // чужое окно (рабочий стол) и несуществующее — нет
        let desktop = unsafe { GetDesktopWindow() };
        assert_eq!(handle(&cmd(desktop.0 as isize, "")).0, NO);
        assert_eq!(handle(&cmd(0, "")).0, NO);
        unsafe {
            let _ = DestroyWindow(ours);
        }
        assert_eq!(handle(&cmd(ours.0 as isize, "")).0, NO);
    }

    #[test]
    fn commands() {
        let (ok, open) =
            handle(r#"{"cmd":"open","url":"https://www.twitch.tv/x","neverSleep":true}"#);
        assert_eq!(ok, YES);
        let Some(Ask::Open(open)) = open else {
            panic!("не открыть")
        };
        assert_eq!(
            open,
            Open {
                url: "https://www.twitch.tv/x".into(),
                never_sleep: true,
                background: false
            }
        );
        let no = |text: &str| {
            let (answer, ask) = handle(text);
            answer == NO && ask.is_none()
        };
        assert!(no(r#"{"cmd":"open","url":"vervalivo://passwords"}"#));
        assert!(no(r#"{"cmd":"open","url":"javascript:alert(1)"}"#));
        assert!(no("not json"));

        let dir = std::env::temp_dir().join(format!("vervalivo-efirra-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        set_root(&dir);
        cache_tabs(json!([
            tab_value(3, "https://a.b/x", "A", 1, true, false),
            tab_value(4, "vervalivo://newtab", "N", 1, false, false),
        ]));
        assert_eq!(handle(r#"{"cmd":"tabs"}"#).0, YES);
        let text = std::fs::read_to_string(dir.join("efirra-tabs.json")).unwrap();
        assert!(text.contains("https://a.b/x"));
        let _ = std::fs::remove_dir_all(&dir);

        // звук вкладки: по номеру, иначе по адресу, иначе по сайту
        assert_eq!(
            find_tab(3, "https://other/"),
            Some((3, "https://a.b/x".into()))
        );
        assert_eq!(
            find_tab(99, "https://a.b/x"),
            Some((3, "https://a.b/x".into()))
        );
        assert_eq!(
            find_tab(99, "https://a.b/y"),
            Some((3, "https://a.b/x".into()))
        );
        assert_eq!(find_tab(99, "https://other/"), None);
        let ask = |tab: u64, url: &str, again: bool| {
            let pipe = r"\\.\pipe\efirra-tab-audio-1-0-ab";
            handle(
                &json!({ "cmd": "tabAudio", "tab": tab, "url": url, "pipe": pipe, "ask": again })
                    .to_string(),
            )
            .0
        };
        // нет вкладки, своя страница, чужой канал — нет
        assert_eq!(ask(99, "https://other/", false), NO);
        assert_eq!(ask(4, "vervalivo://newtab", false), NO);
        assert!(no(
            &json!({ "cmd": "tabAudio", "tab": 3, "url": "", "pipe": r"\\.\pipe\x" }).to_string()
        ));
        // канала такого нет — нет
        assert_eq!(ask(3, "https://a.b/x", false), NO);
        // отказ сайту: 2 без канала; «Дать доступ снова» — дальше к каналу (его нет — 0)
        set_rules(&[crate::settings::AudioRule {
            origin: "https://a.b".into(),
            exe: "efirra.exe".into(),
            name: "Efirra".into(),
            allow: false,
        }]);
        assert_eq!(ask(3, "https://a.b/x", false), DENIED);
        assert_eq!(ask(3, "https://a.b/x", true), NO);
        set_rules(&[]);
    }
}

//! Связь с Efirra (только этот компьютер, только этот пользователь Windows).
//! Где Vervalivo и его профиль — в `HKCU\Software\Vervalivo` (пишем при каждом запуске основного
//! профиля). Команды — `WM_COPYDATA` с меткой `MAGIC` и JSON в UTF-16, окно ищется по классу:
//! - `{"cmd":"open","url":"…","neverSleep":false,"background":false}` — открыть вкладку;
//!   она не засыпает никогда, `neverSleep` — ещё и сайт в «не усыплять»;
//! - `{"cmd":"tabs"}` — список вкладок в `efirra-tabs.json` папки данных, файл готов до ответа.
//!
//! Подробно для Efirra — `docs/EFIRRA.md`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Метка команд Efirra в WM_COPYDATA («VZO2»).
pub const MAGIC: usize = 0x565A_4F32;
const KEY: &str = r"Software\Vervalivo";

thread_local! {
    /// Готовый список вкладок (обновляется с панелью) и папка, куда его писать.
    static TABS: RefCell<String> = RefCell::new("[]".into());
    static ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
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

/// Команда из WM_COPYDATA. `Some(open)` — открыть вкладку; `true` — команда наша и принята.
pub fn handle(text: &str) -> (bool, Option<Open>) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return (false, None);
    };
    match v["cmd"].as_str() {
        Some("tabs") => {
            let Some(root) = ROOT.with(|r| r.borrow().clone()) else {
                return (false, None);
            };
            let file = root.join("efirra-tabs.json");
            let temp = file.with_extension("json.tmp");
            let ok = TABS
                .with(|t| std::fs::write(&temp, t.borrow().as_bytes()))
                .and_then(|_| std::fs::rename(&temp, &file))
                .is_ok();
            (ok, None)
        }
        Some("open") => {
            let url = v["url"].as_str().unwrap_or_default().trim();
            let lower = url.to_ascii_lowercase();
            // только сайты: свои страницы и прочие схемы Efirra открывать незачем
            if !(lower.starts_with("https://") || lower.starts_with("http://")) || url.len() > 8192
            {
                return (false, None);
            }
            (
                true,
                Some(Open {
                    url: url.to_string(),
                    never_sleep: v["neverSleep"].as_bool().unwrap_or(false),
                    background: v["background"].as_bool().unwrap_or(false),
                }),
            )
        }
        _ => (false, None),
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
    ];
    for (name, value) in values {
        if let Err(e) = unsafe { crate::default::write(KEY, name, &value) } {
            eprintln!("[vervalivo] реестр для Efirra: {e}");
            return;
        }
    }
}

/// Вкладка для списка: что видит Efirra.
pub fn tab_value(id: u32, url: &str, title: &str, space: u32, active: bool, audio: bool) -> Value {
    json!({ "id": id, "url": url, "title": title, "space": space, "active": active, "audio": audio })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        let (ok, open) =
            handle(r#"{"cmd":"open","url":"https://www.twitch.tv/x","neverSleep":true}"#);
        assert!(ok);
        assert_eq!(
            open,
            Some(Open {
                url: "https://www.twitch.tv/x".into(),
                never_sleep: true,
                background: false
            })
        );
        assert_eq!(
            handle(r#"{"cmd":"open","url":"vervalivo://passwords"}"#),
            (false, None)
        );
        assert_eq!(
            handle(r#"{"cmd":"open","url":"javascript:alert(1)"}"#),
            (false, None)
        );
        assert_eq!(handle("not json"), (false, None));

        let dir = std::env::temp_dir().join(format!("vervalivo-efirra-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        set_root(&dir);
        cache_tabs(json!([tab_value(3, "https://a.b/", "A", 1, true, false)]));
        assert_eq!(handle(r#"{"cmd":"tabs"}"#), (true, None));
        let text = std::fs::read_to_string(dir.join("efirra-tabs.json")).unwrap();
        assert!(text.contains("https://a.b/"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Сессия: окна и их вкладки между запусками. Файл `session.json` рядом с профилем.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    pub favicon: String,
    pub pinned: bool,
    /// Номер группы в `SavedWin::groups`.
    pub group: Option<usize>,
    /// Пространство вкладки (0 — первое).
    pub space: u32,
    /// Открытая вкладка своего пространства.
    pub current: bool,
    /// Открыта из Efirra: не засыпает.
    pub keep_awake: bool,
}

/// Группа вкладок окна.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedGroup {
    pub name: String,
    pub color: String,
    pub collapsed: bool,
    pub pinned: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SavedWindow {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub maximized: bool,
}

/// Одно окно: где стояло, его вкладки и открытая.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedWin {
    pub window: Option<SavedWindow>,
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    pub groups: Vec<SavedGroup>,
    /// Открытое пространство окна (0 — первое).
    pub space: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub windows: Vec<SavedWin>,
}

/// Больше окон не храним.
const WINDOW_LIMIT: usize = 50;

/// Больше вкладок не храним: файл и запуск не должны расти без предела.
const TAB_LIMIT: usize = 500;

pub fn path(dir: &Path) -> PathBuf {
    dir.join("session.json")
}

impl Session {
    pub fn to_json(&self) -> String {
        let windows: Vec<_> = self
            .windows
            .iter()
            .take(WINDOW_LIMIT)
            .map(SavedWin::to_value)
            .collect();
        json!({ "version": 2, "windows": windows }).to_string()
    }

    /// Версия 1 — одно окно прямо в корне.
    pub fn from_json(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let windows = match v["windows"].as_array() {
            Some(list) => list
                .iter()
                .take(WINDOW_LIMIT)
                .filter_map(SavedWin::from_value)
                .filter(|w| !w.tabs.is_empty())
                .collect(),
            None => SavedWin::from_value(&v).into_iter().collect(),
        };
        Some(Self { windows })
    }
}

impl SavedWin {
    fn to_value(&self) -> Value {
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .take(TAB_LIMIT)
            .map(|t| {
                json!({
                    "url": t.url, "title": t.title, "favicon": t.favicon,
                    "pinned": t.pinned, "group": t.group,
                    "space": t.space, "current": t.current, "keepAwake": t.keep_awake,
                })
            })
            .collect();
        let groups: Vec<_> = self
            .groups
            .iter()
            .map(|g| json!({ "name": g.name, "color": g.color, "collapsed": g.collapsed, "pinned": g.pinned }))
            .collect();
        let window = self.window.map(|w| {
            json!({
                "left": w.left, "top": w.top, "right": w.right, "bottom": w.bottom,
                "maximized": w.maximized,
            })
        });
        json!({
            "window": window, "tabs": tabs, "active": self.active, "groups": groups,
            "space": self.space,
        })
    }

    fn from_value(v: &Value) -> Option<Self> {
        let str_of = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        let groups: Vec<SavedGroup> = v["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .take(TAB_LIMIT)
            .map(|g| SavedGroup {
                name: str_of(g, "name").chars().take(100).collect(),
                color: str_of(g, "color"),
                collapsed: g["collapsed"].as_bool().unwrap_or(false),
                pinned: g["pinned"].as_bool().unwrap_or(false),
            })
            .collect();
        let tabs: Vec<SavedTab> = v["tabs"]
            .as_array()?
            .iter()
            .take(TAB_LIMIT)
            .map(|t| SavedTab {
                url: str_of(t, "url"),
                title: str_of(t, "title"),
                favicon: str_of(t, "favicon"),
                pinned: t["pinned"].as_bool().unwrap_or(false),
                group: t["group"]
                    .as_u64()
                    .map(|g| g as usize)
                    .filter(|g| *g < groups.len()),
                space: t["space"].as_u64().unwrap_or(0) as u32,
                current: t["current"].as_bool().unwrap_or(false),
                keep_awake: t["keepAwake"].as_bool().unwrap_or(false),
            })
            .filter(|t| !crate::pages::is_blank(&t.url))
            .collect();
        let int = |w: &Value, k: &str| w[k].as_i64().map(|x| x as i32);
        let w = &v["window"];
        let window = (|| {
            Some(SavedWindow {
                left: int(w, "left")?,
                top: int(w, "top")?,
                right: int(w, "right")?,
                bottom: int(w, "bottom")?,
                maximized: w["maximized"].as_bool().unwrap_or(false),
            })
        })()
        .filter(|w| w.right - w.left >= 200 && w.bottom - w.top >= 150);
        let active = (v["active"].as_u64().unwrap_or(0) as usize).min(tabs.len().saturating_sub(1));
        Some(Self {
            window,
            tabs,
            active,
            groups,
            space: v["space"].as_u64().unwrap_or(0) as u32,
        })
    }
}

pub fn load(dir: &Path) -> Option<Session> {
    let file = path(dir);
    let data = match crate::files::read(&file) {
        Ok(data) => data?,
        Err(e) => {
            eprintln!("[vervalivo] сессия не читается: {e}");
            crate::files::suspect(&file);
            return load_backup(dir);
        }
    };
    let session = Session::from_json(&String::from_utf8_lossy(&data));
    if session.is_none() {
        // повреждена (выключили питание посреди записи): копия последнего запуска с вкладками
        eprintln!("[vervalivo] сессия повреждена: берём прошлую");
        crate::files::keep(&file);
        return load_backup(dir);
    }
    session
}

fn backup_path(dir: &Path) -> PathBuf {
    dir.join("session.prev.json")
}

/// Запуск с вкладками прошлого раза: копия сессии на случай, если вкладки потом пропадут
/// (сбой, закрыли окно с ними по ошибке). Пустой сессией копию не затираем.
pub fn backup(dir: &Path, session: &Session) {
    let has_tabs = session
        .windows
        .iter()
        .flat_map(|w| w.tabs.iter())
        .any(|t| !crate::pages::is_blank(&t.url));
    if has_tabs {
        let _ = std::fs::copy(path(dir), backup_path(dir));
    }
}

/// Копия сессии с последнего запуска, где были вкладки.
pub fn load_backup(dir: &Path) -> Option<Session> {
    Session::from_json(&std::fs::read_to_string(backup_path(dir)).ok()?)
}

/// Записать сейчас и дождаться (выход, перезапуск).
pub fn save(dir: &Path, session: &Session) {
    if let Err(e) = crate::files::write(&path(dir), session.to_json().as_bytes()) {
        eprintln!("[vervalivo] сессия не сохранилась: {e}");
    }
}

/// Записать в фоне; то же самое, что в прошлый раз, не пишем.
pub fn save_later(dir: &Path, session: &Session) {
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let text = session.to_json();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != text {
        last.clone_from(&text);
        crate::files::write_later(&path(dir), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let one = SavedWin {
            window: Some(SavedWindow {
                left: 10,
                top: 20,
                right: 1290,
                bottom: 820,
                maximized: true,
            }),
            tabs: vec![
                SavedTab {
                    url: "https://example.com/".into(),
                    title: "Пример \"в кавычках\"".into(),
                    favicon: String::new(),
                    pinned: true,
                    group: None,
                    space: 0,
                    current: false,
                    keep_awake: false,
                },
                SavedTab {
                    url: "https://www.wikipedia.org/".into(),
                    title: "Wikipedia".into(),
                    favicon: "https://www.wikipedia.org/favicon.ico".into(),
                    pinned: false,
                    group: Some(0),
                    space: 2,
                    current: true,
                    keep_awake: true,
                },
            ],
            active: 1,
            groups: vec![SavedGroup {
                name: "Работа".into(),
                color: "blue".into(),
                collapsed: true,
                pinned: true,
            }],
            space: 2,
        };
        let s = Session {
            windows: vec![
                one.clone(),
                SavedWin {
                    window: None,
                    ..one
                },
            ],
        };
        assert_eq!(Session::from_json(&s.to_json()), Some(s));
    }

    #[test]
    fn broken_input() {
        assert_eq!(Session::from_json("not json"), None);
        let s = Session::from_json(
            r#"{"tabs":[{"url":"about:blank"},{"url":"https://a.b/"}],"active":9,"window":{"left":0,"top":0,"right":50,"bottom":50}}"#,
        )
        .unwrap();
        // старый формат: одно окно в корне
        let w = &s.windows[0];
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(w.active, 0);
        assert_eq!(w.window, None);
    }
}

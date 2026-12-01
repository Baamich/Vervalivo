//! Перенос из браузеров на Chromium (Chrome, Opera GX, Edge): закладки и история.
//! Пароли не читаем: свежий Chrome шифрует их так, что чужой программе не открыть, и правильно.
//! Для паролей — выгрузка CSV самим браузером (шаг 3.5).

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::bookmarks::Bookmarks;
use crate::history::History;

#[derive(Clone, Debug)]
pub struct Source {
    pub key: &'static str,
    pub name: &'static str,
    /// Папка профиля: в ней `Bookmarks` и `History`.
    pub dir: PathBuf,
}

/// Браузеры, у которых на этом компьютере есть профиль.
pub fn sources() -> Vec<Source> {
    let local = std::env::var("LOCALAPPDATA").map(PathBuf::from).ok();
    let roaming = std::env::var("APPDATA").map(PathBuf::from).ok();
    let mut out = Vec::new();
    let mut add = |key, name, dir: Option<PathBuf>| {
        if let Some(dir) = dir {
            if dir.join("Bookmarks").is_file() || dir.join("History").is_file() {
                out.push(Source { key, name, dir });
            }
        }
    };
    let chromium = |base: Option<&PathBuf>, sub: &str| base.map(|b| b.join(sub).join("Default"));
    add(
        "chrome",
        "Google Chrome",
        chromium(local.as_ref(), "Google\\Chrome\\User Data"),
    );
    // у Opera профиль прямо в папке, у новых версий — в Default
    let opera = |sub: &str| {
        roaming.as_ref().map(|r| {
            let o = r.join("Opera Software").join(sub);
            if o.join("Default").join("Bookmarks").is_file() {
                o.join("Default")
            } else {
                o
            }
        })
    };
    add("operagx", "Opera GX", opera("Opera GX Stable"));
    add("opera", "Opera", opera("Opera Stable"));
    add(
        "edge",
        "Microsoft Edge",
        chromium(local.as_ref(), "Microsoft\\Edge\\User Data"),
    );
    add(
        "yandex",
        "Яндекс Браузер",
        chromium(local.as_ref(), "Yandex\\YandexBrowser\\User Data"),
    );
    add(
        "brave",
        "Brave",
        chromium(local.as_ref(), "BraveSoftware\\Brave-Browser\\User Data"),
    );
    add(
        "vivaldi",
        "Vivaldi",
        chromium(local.as_ref(), "Vivaldi\\User Data"),
    );
    out
}

/// Закладки из файла `Bookmarks` (JSON). Возвращает, сколько добавлено новых.
pub fn bookmarks(file: &Path, into: &Bookmarks) -> usize {
    let Ok(text) = std::fs::read_to_string(file) else {
        return 0;
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return 0;
    };
    let mut found = Vec::new();
    // папки у нас одним уровнем: папка первого уровня — своей папкой, ссылки корня — в папку корня
    // (у панели — без папки). У Opera свой корень: экспресс-панель, «Мои папки», «Несортированные»;
    // корзину и Pinboard не берём.
    let roots = &v["roots"];
    let custom = &roots["custom_root"];
    let all = [
        (&roots["bookmark_bar"], Some("")),
        (&roots["other"], None),
        (&roots["synced"], None),
        (&custom["speedDial"], None),
        (&custom["userRoot"], None),
        (&custom["unsorted"], None),
    ];
    for (root, name) in all {
        let name = name.unwrap_or_else(|| root["name"].as_str().unwrap_or_default());
        for c in root["children"].as_array().into_iter().flatten() {
            let folder = if c["type"] == "folder" {
                c["name"].as_str().unwrap_or(name)
            } else {
                name
            };
            collect(c, folder, &mut found, 1);
        }
    }
    let mut added = 0;
    for (url, title, folder) in found {
        if into.add_to(&url, &title, &folder) {
            added += 1;
        }
    }
    added
}

fn collect(node: &Value, folder: &str, out: &mut Vec<(String, String, String)>, depth: usize) {
    if depth > 32 {
        return;
    }
    match node["type"].as_str() {
        Some("url") => {
            if let Some(url) = node["url"].as_str() {
                let lower = url.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    let title = node["name"].as_str().unwrap_or_default();
                    out.push((url.to_string(), title.to_string(), folder.to_string()));
                }
            }
        }
        _ => {
            if let Some(children) = node["children"].as_array() {
                for c in children {
                    collect(c, folder, out, depth + 1);
                }
            }
        }
    }
}

/// История из файла `History` (SQLite). Берём последние `limit` адресов.
/// Возвращает, сколько перенесено.
pub fn history(file: &Path, into: &History, limit: usize) -> usize {
    read_history(file, limit)
        .map(|rows| into.import_all(&rows))
        .unwrap_or(0)
}

/// Браузер держит файл открытым с исключительной блокировкой: читаем как неизменяемый
/// (`immutable=1`), без копии — у Opera GX файл бывает в сотни мегабайт.
fn read_history(file: &Path, limit: usize) -> rusqlite::Result<Vec<(String, String, i64, i64)>> {
    let db = Connection::open_with_flags(
        sqlite_uri(file),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    let mut stmt = db.prepare(
        "SELECT url, title, visit_count, last_visit_time FROM urls
         WHERE hidden = 0 ORDER BY last_visit_time DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64], |r| {
        let last = r.get::<_, i64>(3).unwrap_or(0);
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1).unwrap_or_default(),
            r.get::<_, i64>(2).unwrap_or(1).max(1),
            // время Chromium — микросекунды с 1601 года
            last / 1_000_000 - 11_644_473_600,
        ))
    })?;
    Ok(rows.flatten().collect())
}

/// `file:///C:/путь?immutable=1`; `%`, `?`, `#` и пробел — через `%XX`.
fn sqlite_uri(file: &Path) -> String {
    let mut out = String::from("file:///");
    for ch in file.to_string_lossy().chars() {
        match ch {
            '\\' => out.push('/'),
            '%' | '?' | '#' | ' ' => out.push_str(&format!("%{:02X}", ch as u32)),
            c => out.push(c),
        }
    }
    out.push_str("?immutable=1");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_files() {
        let dir =
            std::env::temp_dir().join(format!("vervalivo-import-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let json = r#"{"roots": {
            "bookmark_bar": {"type": "folder", "children": [
                {"type": "url", "name": "Пример", "url": "https://example.com/"},
                {"type": "folder", "name": "Папка", "children": [
                    {"type": "url", "name": "Вики", "url": "https://ru.wikipedia.org/"},
                    {"type": "url", "name": "Скрипт", "url": "javascript:alert(1)"}
                ]}
            ]},
            "other": {"type": "folder", "name": "Другие закладки", "children": [
                {"type": "url", "name": "Ещё", "url": "https://example.org/"}
            ]},
            "synced": {"type": "folder", "children": []},
            "custom_root": {
                "speedDial": {"type": "folder", "name": "Speed Dials", "children": [
                    {"type": "folder", "name": "Экспресс", "children": [
                        {"type": "url", "name": "Опера", "url": "https://opera.com/"}
                    ]}
                ]},
                "trash": {"type": "folder", "name": "Корзина", "children": [
                    {"type": "url", "name": "Мусор", "url": "https://trash.example/"}
                ]}
            }
        }}"#;
        std::fs::write(dir.join("Bookmarks"), json).unwrap();
        let b = Bookmarks::open(&dir.join("b.db")).unwrap();
        assert_eq!(bookmarks(&dir.join("Bookmarks"), &b), 4);
        assert_eq!(bookmarks(&dir.join("Bookmarks"), &b), 0);
        let folders: Vec<_> = b.all().into_iter().map(|x| x.folder).collect();
        assert_eq!(folders, ["", "Папка", "Другие закладки", "Экспресс"]);

        let src = Connection::open(dir.join("History")).unwrap();
        src.execute_batch(
            "CREATE TABLE urls (id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER,
                                typed_count INTEGER, last_visit_time INTEGER, hidden INTEGER);
             INSERT INTO urls VALUES (1, 'https://example.com/', 'Пример', 7, 0, 13340000000000000, 0);
             INSERT INTO urls VALUES (2, 'https://hidden.com/', 'Скрыто', 1, 0, 13340000000000000, 1);
             INSERT INTO urls VALUES (3, 'chrome://settings', 'Настройки', 1, 0, 13340000000000000, 0);",
        )
        .unwrap();
        drop(src);
        let h = History::open(&dir.join("h.db")).unwrap();
        assert_eq!(history(&dir.join("History"), &h, 100), 1);
        let got = h.suggest("пример", 5);
        assert_eq!(got[0].visits, 7);
        assert_eq!(
            got[0].last,
            13_340_000_000_000_000 / 1_000_000 - 11_644_473_600
        );
        assert_eq!(
            sqlite_uri(Path::new(r"C:\Users\a b\50%#?\History")),
            "file:///C:/Users/a%20b/50%25%23%3F/History?immutable=1"
        );
        drop(h);
        drop(b);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

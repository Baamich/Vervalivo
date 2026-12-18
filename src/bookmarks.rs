//! Закладки в SQLite (`bookmarks.db`): список с порядком, как панель закладок, и папки
//! одним уровнем (пустая папка — прямо на панели).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    pub folder: String,
}

pub struct Bookmarks {
    db: Connection,
}

/// Больше не храним: панель и подсказки не должны тормозить.
const LIMIT: i64 = 10_000;

impl Bookmarks {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::with(Connection::open(path)?)
    }

    #[cfg(test)]
    fn memory() -> rusqlite::Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(db: Connection) -> rusqlite::Result<Self> {
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS bookmarks (
                 url     TEXT PRIMARY KEY,
                 title   TEXT NOT NULL DEFAULT '',
                 search  TEXT NOT NULL,
                 pos     INTEGER NOT NULL,
                 created INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS icons (host TEXT PRIMARY KEY, icon TEXT NOT NULL);",
        )?;
        // папки появились позже: старой базе — новый столбец
        let has_folder = db.prepare("SELECT folder FROM bookmarks LIMIT 0").is_ok();
        if !has_folder {
            db.execute_batch("ALTER TABLE bookmarks ADD COLUMN folder TEXT NOT NULL DEFAULT ''")?;
        }
        Ok(Self { db })
    }

    /// Значок сайта для панели закладок: адрес значка или `data:`.
    pub fn icon_of(&self, host: &str) -> Option<String> {
        self.db
            .query_row("SELECT icon FROM icons WHERE host = ?1", [host], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten()
    }

    /// Есть ли закладка на этом сайте (с `www.` или без).
    pub fn has_host(&self, host: &str) -> bool {
        let found: Option<i64> = self
            .db
            .query_row(
                "SELECT 1 FROM bookmarks WHERE url LIKE ?1 OR url LIKE ?2 OR url LIKE ?3 OR url LIKE ?4 LIMIT 1",
                params![
                    format!("%://{host}/%"),
                    format!("%://www.{host}/%"),
                    format!("%://{host}"),
                    format!("%://www.{host}"),
                ],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        found.is_some()
    }

    pub fn set_icon(&self, host: &str, icon: &str) {
        let _ = self.db.execute(
            "INSERT INTO icons (host, icon) VALUES (?1, ?2)
             ON CONFLICT(host) DO UPDATE SET icon = ?2",
            params![host, icon],
        );
    }

    pub fn contains(&self, url: &str) -> bool {
        self.db
            .query_row("SELECT 1 FROM bookmarks WHERE url = ?1", [url], |_| Ok(()))
            .optional()
            .ok()
            .flatten()
            .is_some()
    }

    /// Добавить в конец или убрать. Возвращает, есть ли закладка теперь.
    pub fn toggle(&self, url: &str, title: &str) -> bool {
        if url.is_empty() || url == "about:blank" {
            return false;
        }
        if self.contains(url) {
            let _ = self
                .db
                .execute("DELETE FROM bookmarks WHERE url = ?1", [url]);
            return false;
        }
        let count: i64 = self
            .db
            .query_row("SELECT COUNT(*) FROM bookmarks", [], |r| r.get(0))
            .unwrap_or(0);
        if count >= LIMIT {
            return false;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let search = format!("{} {}", url.to_lowercase(), title.to_lowercase());
        let result = self.db.execute(
            "INSERT INTO bookmarks (url, title, search, pos, created)
             VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(pos), 0) + 1 FROM bookmarks), ?4)",
            params![url, title, search, now],
        );
        result.is_ok()
    }

    /// Добавить сразу в папку (перенос из другого браузера).
    pub fn add_to(&self, url: &str, title: &str, folder: &str) -> bool {
        if self.contains(url) || !self.toggle(url, title) {
            return false;
        }
        self.set_folder(url, folder);
        true
    }

    pub fn set_folder(&self, url: &str, folder: &str) {
        let folder: String = folder.trim().chars().take(100).collect();
        let _ = self.db.execute(
            "UPDATE bookmarks SET folder = ?2 WHERE url = ?1",
            params![url, folder],
        );
    }

    pub fn rename(&self, url: &str, title: &str) {
        let search = format!("{} {}", url.to_lowercase(), title.to_lowercase());
        let _ = self.db.execute(
            "UPDATE bookmarks SET title = ?2, search = ?3 WHERE url = ?1",
            params![url, title, search],
        );
    }

    pub fn remove(&self, url: &str) {
        let _ = self
            .db
            .execute("DELETE FROM bookmarks WHERE url = ?1", [url]);
    }

    /// Поставить закладки `urls` (одну или всю папку) перед закладкой `before`, без неё — в конец.
    /// `folder` — положить их в эту папку (пусто — вынуть на панель), `None` — папку не менять.
    pub fn place(&self, urls: &[&str], before: Option<&str>, folder: Option<&str>) {
        let (moved, mut all): (Vec<_>, Vec<_>) = self
            .all()
            .into_iter()
            .partition(|b| urls.contains(&b.url.as_str()));
        let at = before
            .and_then(|u| all.iter().position(|b| b.url == u))
            .unwrap_or(all.len());
        all.splice(at..at, moved);
        if let Some(folder) = folder {
            for url in urls {
                self.set_folder(url, folder);
            }
        }
        let Ok(tx) = self.db.unchecked_transaction() else {
            return;
        };
        for (i, b) in all.iter().enumerate() {
            let _ = tx.execute(
                "UPDATE bookmarks SET pos = ?2 WHERE url = ?1",
                params![b.url, i as i64],
            );
        }
        let _ = tx.commit();
    }

    pub fn all(&self) -> Vec<Bookmark> {
        self.query(
            "SELECT url, title, folder FROM bookmarks ORDER BY pos",
            "",
            LIMIT,
        )
    }

    /// Для подсказок адресной строки.
    pub fn search(&self, input: &str, limit: usize) -> Vec<Bookmark> {
        let q = input.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut like = String::from("%");
        for c in q.chars() {
            if matches!(c, '%' | '_' | '\\') {
                like.push('\\');
            }
            like.push(c);
        }
        like.push('%');
        self.query(
            "SELECT url, title, folder FROM bookmarks WHERE search LIKE ?1 ESCAPE '\\' ORDER BY pos LIMIT ?2",
            &like,
            limit as i64,
        )
    }

    fn query(&self, sql: &str, arg: &str, limit: i64) -> Vec<Bookmark> {
        let Ok(mut stmt) = self.db.prepare_cached(sql) else {
            return Vec::new();
        };
        let map = |r: &rusqlite::Row| {
            Ok(Bookmark {
                url: r.get(0)?,
                title: r.get(1)?,
                folder: r.get(2)?,
            })
        };
        let rows = if sql.contains("?1") {
            stmt.query_map(params![arg, limit], map)
        } else {
            stmt.query_map([], map)
        };
        rows.map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }
}

/// Сайт закладки без `www.` и порта: по нему храним значок.
pub fn host_of(url: &str) -> Option<String> {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#', ':']).next()?;
    let host = host.trim_start_matches("www.");
    (!host.is_empty()).then(|| host.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_order_search() {
        let b = Bookmarks::memory().unwrap();
        assert_eq!(
            host_of("https://WWW.Example.com:8080/a?b"),
            Some("example.com".into())
        );
        assert_eq!(host_of("vervalivo://history"), None);
        b.set_icon("example.com", "https://example.com/favicon.ico");
        b.set_icon("example.com", "data:image/png;base64,AA==");
        assert_eq!(
            b.icon_of("example.com").as_deref(),
            Some("data:image/png;base64,AA==")
        );
        assert!(b.toggle("https://www.example.com/page", "Пример"));
        assert!(b.has_host("example.com") && !b.has_host("ample.com"));
        b.remove("https://www.example.com/page");
        assert!(b.toggle("https://a.com/", "Альфа"));
        assert!(b.toggle("https://b.com/", "Бета"));
        assert!(b.toggle("https://c.com/", "Гамма"));
        assert!(!b.toggle("about:blank", "x"));
        assert!(b.contains("https://b.com/"));
        assert_eq!(b.search("БЕТ", 5).len(), 1);
        assert_eq!(b.search("%", 5).len(), 0);

        b.place(&["https://c.com/"], Some("https://a.com/"), None);
        let order = || b.all().into_iter().map(|x| x.url).collect::<Vec<_>>();
        assert_eq!(
            order(),
            ["https://c.com/", "https://a.com/", "https://b.com/"]
        );
        // папка целиком — в конец, порядок внутри прежний; закладка — в папку и обратно
        b.place(&["https://c.com/", "https://a.com/"], None, Some("Дом"));
        assert_eq!(
            order(),
            ["https://b.com/", "https://c.com/", "https://a.com/"]
        );
        assert_eq!(b.all()[1].folder, "Дом");
        b.place(
            &["https://a.com/", "https://c.com/"],
            Some("https://b.com/"),
            Some(""),
        );
        assert_eq!(
            order(),
            ["https://c.com/", "https://a.com/", "https://b.com/"]
        );
        assert!(b.all().iter().all(|x| x.folder.is_empty()));

        assert!(!b.toggle("https://a.com/", ""));
        assert!(!b.contains("https://a.com/"));
        b.rename("https://b.com/", "Новое");
        assert_eq!(b.search("новое", 5)[0].url, "https://b.com/");
        b.set_folder("https://b.com/", "  Работа ");
        assert_eq!(b.all()[1].folder, "Работа");
        assert!(b.add_to("https://d.com/", "Д", "Дом"));
        assert!(!b.add_to("https://d.com/", "Д", "Дом"));
        assert_eq!(b.all()[2].folder, "Дом");
        b.remove("https://b.com/");
        b.remove("https://d.com/");
        assert_eq!(b.all().len(), 1);
    }
}

//! История посещений в SQLite (`history.db` рядом с профилем): на диске, не в памяти.
//! Одна строка на адрес: сколько раз и когда последний раз. Только http и https.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub url: String,
    pub title: String,
    pub visits: i64,
    pub last: i64,
}

pub struct History {
    db: Connection,
}

/// Адрес без схемы и `www.` — по нему ищем совпадение с началом ввода.
fn bare(url: &str) -> String {
    let lower = url.to_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    rest.strip_prefix("www.").unwrap_or(rest).to_string()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Экранирование для LIKE: `%`, `_` и `\` ищутся как есть.
fn like(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Дописать ввод до адреса из истории, как в Chrome: «you» → «youtube.com».
/// Только до конца домена или до следующей части пути, без схемы и `www.`.
pub fn complete(input: &str, url: &str) -> Option<String> {
    let typed = input.trim_start();
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return None;
    }
    let b = bare(url);
    let lower = typed.to_lowercase();
    if !b.starts_with(&lower) || b.len() == lower.len() {
        return None;
    }
    // ввод кончается внутри домена — дописываем домен, иначе — до следующего `/`
    let rest = &b[lower.len()..];
    let cut = if lower.contains('/') {
        rest.find(['/', '?', '#']).unwrap_or(rest.len())
    } else {
        rest.find('/').unwrap_or(rest.len())
    };
    let tail = &rest[..cut];
    (!tail.is_empty()).then(|| format!("{typed}{tail}"))
}

pub fn recordable(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")) && url.len() <= 4096
}

impl History {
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
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS pages (
                 url    TEXT PRIMARY KEY,
                 title  TEXT NOT NULL DEFAULT '',
                 bare   TEXT NOT NULL,
                 search TEXT NOT NULL,
                 visits INTEGER NOT NULL DEFAULT 0,
                 last   INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS pages_last ON pages(last);
             CREATE TABLE IF NOT EXISTS top_hidden (url TEXT PRIMARY KEY);",
        )?;
        Ok(Self { db })
    }

    pub fn visit(&self, url: &str, title: &str) {
        if !recordable(url) {
            return;
        }
        let bare = bare(url);
        let search = format!("{bare} {}", title.to_lowercase());
        let result = self.db.execute(
            "INSERT INTO pages (url, title, bare, search, visits, last) VALUES (?1, ?2, ?3, ?4, 1, ?5)
             ON CONFLICT(url) DO UPDATE SET visits = visits + 1, last = ?5,
                 title = CASE WHEN ?2 = '' THEN title ELSE ?2 END,
                 search = CASE WHEN ?2 = '' THEN search ELSE ?4 END",
            params![url, title, bare, search, now()],
        );
        if let Err(e) = result {
            eprintln!("[vervalivo] история: {e}");
        }
    }

    /// Записи из другого браузера одной транзакцией: посещения складываются, время — позднее
    /// из двух. Строки — (адрес, заголовок, посещений, время unix). Возвращает, сколько принято.
    pub fn import_all(&self, rows: &[(String, String, i64, i64)]) -> usize {
        let Ok(tx) = self.db.unchecked_transaction() else {
            return 0;
        };
        let mut n = 0;
        for (url, title, visits, last) in rows {
            if !recordable(url) {
                continue;
            }
            let bare = bare(url);
            let search = format!("{bare} {}", title.to_lowercase());
            if tx
                .execute(
                    "INSERT INTO pages (url, title, bare, search, visits, last) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(url) DO UPDATE SET visits = visits + ?5, last = MAX(last, ?6)",
                    params![url, title, bare, search, visits, last],
                )
                .is_ok()
            {
                n += 1;
            }
        }
        if tx.commit().is_err() {
            return 0;
        }
        n
    }

    pub fn set_title(&self, url: &str, title: &str) {
        if !recordable(url) || title.is_empty() {
            return;
        }
        let search = format!("{} {}", bare(url), title.to_lowercase());
        let _ = self.db.execute(
            "UPDATE pages SET title = ?2, search = ?3 WHERE url = ?1",
            params![url, title, search],
        );
    }

    fn query(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Vec<Entry> {
        let Ok(mut stmt) = self.db.prepare_cached(sql) else {
            return Vec::new();
        };
        stmt.query_map(p, |r| {
            Ok(Entry {
                url: r.get(0)?,
                title: r.get(1)?,
                visits: r.get(2)?,
                last: r.get(3)?,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Подсказки адресной строки: сначала адреса, которые начинаются с ввода, потом частые.
    pub fn suggest(&self, input: &str, limit: usize) -> Vec<Entry> {
        let q = input.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let q = like(&q);
        let prefix = format!("{q}%");
        let anywhere = format!("%{q}%");
        self.query(
            "SELECT url, title, visits, last FROM pages
             WHERE search LIKE ?2 ESCAPE '\\'
             ORDER BY (bare LIKE ?1 ESCAPE '\\') DESC, visits DESC, last DESC
             LIMIT ?3",
            &[&prefix, &anywhere, &(limit as i64)],
        )
    }

    /// Для страницы истории: новые сверху, с поиском.
    pub fn recent(&self, input: &str, offset: usize, limit: usize) -> Vec<Entry> {
        let anywhere = format!("%{}%", like(&input.trim().to_lowercase()));
        self.query(
            "SELECT url, title, visits, last FROM pages
             WHERE search LIKE ?1 ESCAPE '\\'
             ORDER BY last DESC LIMIT ?2 OFFSET ?3",
            &[&anywhere, &(limit as i64), &(offset as i64)],
        )
    }

    pub fn remove(&self, url: &str) {
        let _ = self.db.execute("DELETE FROM pages WHERE url = ?1", [url]);
    }

    pub fn clear(&self) {
        let _ = self.db.execute("DELETE FROM pages", []);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visits_and_suggestions() {
        let h = History::memory().unwrap();
        h.visit("https://www.youtube.com/", "YouTube");
        h.visit("https://www.youtube.com/", "");
        h.visit("https://example.com/you", "Пример про YOU");
        h.visit("https://ru.wikipedia.org/wiki/Ёж", "Ёж — Википедия");
        h.visit("about:blank", "");
        h.visit("javascript:alert(1)", "");

        let s = h.suggest("you", 8);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].url, "https://www.youtube.com/");
        assert_eq!(s[0].visits, 2);
        assert_eq!(s[0].title, "YouTube");

        // кириллица без учёта регистра
        assert_eq!(h.suggest("ЁЖ", 8).len(), 1);
        assert_eq!(h.suggest("википедия", 8).len(), 1);
        // LIKE-знаки ищутся как есть
        assert!(h.suggest("%", 8).is_empty());
        assert!(h.suggest("", 8).is_empty());

        h.set_title("https://example.com/you", "Новое имя");
        assert_eq!(h.recent("новое", 0, 10).len(), 1);
        assert_eq!(h.recent("", 0, 10).len(), 3);

        assert_eq!(
            complete("you", "https://www.youtube.com/watch?v=1").as_deref(),
            Some("youtube.com")
        );
        assert_eq!(
            complete("YouTube.com/wa", "https://www.youtube.com/watch?v=1").as_deref(),
            Some("YouTube.com/watch")
        );
        assert_eq!(complete("youtube.com", "https://youtube.com/"), None);
        assert_eq!(complete("tube", "https://youtube.com/"), None);
        assert_eq!(complete("a b", "https://a.com/"), None);
        h.remove("https://example.com/you");
        assert_eq!(h.recent("", 0, 10).len(), 2);
        h.clear();
        assert!(h.recent("", 0, 10).is_empty());
    }
}

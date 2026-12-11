//! Плитки новой вкладки (`tiles.json` в профиле): имя, адрес, значок.
//! Значок берём с самого сайта один раз и храним внутри файла (`data:`), чтобы новая вкладка
//! никуда не ходила. Сторонних сервисов значков нет: `curl.exe` читает страницу сайта,
//! ищет `<link rel=icon>` и качает картинку.

use std::io::Read;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Сколько читаем от страницы в поисках `<link rel=icon>`: он в `<head>`.
const HTML_LIMIT: usize = 400 * 1024;
/// Самый большой значок, который храним.
const ICON_LIMIT: usize = 300 * 1024;
const LIMIT: usize = 48;

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub id: u32,
    pub title: String,
    pub url: String,
    /// `data:image/…` или пусто (ещё не скачан или сайт без значка).
    pub icon: String,
    /// Значок свой, не с сайта: не перекачиваем.
    pub custom: bool,
}

pub struct Tiles {
    path: PathBuf,
    pub list: Vec<Tile>,
}

/// Первые плитки: потом только свои.
const START: [(&str, &str); 3] = [
    ("YouTube", "https://www.youtube.com/"),
    ("Twitch", "https://www.twitch.tv/"),
    ("VK", "https://vk.com/"),
];

pub fn url_ok(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && url.len() <= 2048
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn icon_ok(icon: &str) -> bool {
    icon.is_empty() || (icon.starts_with("data:image/") && icon.len() <= ICON_LIMIT * 4 / 3 + 64)
}

impl Tiles {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("tiles.json");
        let list = match std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        {
            Some(Value::Array(items)) => items.iter().filter_map(from_value).take(LIMIT).collect(),
            _ => START
                .iter()
                .enumerate()
                .map(|(i, (title, url))| Tile {
                    id: i as u32 + 1,
                    title: title.to_string(),
                    url: url.to_string(),
                    icon: String::new(),
                    custom: false,
                })
                .collect(),
        };
        Self { path, list }
    }

    pub fn save(&self) {
        let temp = self.path.with_extension("json.tmp");
        let text = self.to_value().to_string();
        let result = std::fs::write(&temp, text).and_then(|_| std::fs::rename(&temp, &self.path));
        if let Err(e) = result {
            eprintln!("[vervalivo] плитки не сохранились: {e}");
        }
    }

    pub fn to_value(&self) -> Value {
        Value::Array(
            self.list
                .iter()
                .map(|t| {
                    json!({ "id": t.id, "title": t.title, "url": t.url, "icon": t.icon, "custom": t.custom })
                })
                .collect(),
        )
    }

    /// Новая плитка (`id` нет или 0) или правка. Возвращает id, если значок надо скачать с сайта.
    pub fn upsert(&mut self, v: &Value) -> Result<Option<u32>, ()> {
        let url = v["url"].as_str().unwrap_or_default().trim().to_string();
        if !url_ok(&url) {
            return Err(());
        }
        let title: String = v["title"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(60)
            .collect();
        let icon = v["icon"].as_str().unwrap_or_default();
        if !icon_ok(icon) {
            return Err(());
        }
        let custom = !icon.is_empty() && v["custom"].as_bool().unwrap_or(false);
        let id = v["id"].as_u64().unwrap_or(0) as u32;
        let index = self.list.iter().position(|t| t.id == id && id != 0);
        let tile = match index {
            Some(i) => &mut self.list[i],
            None => {
                if self.list.len() >= LIMIT {
                    return Err(());
                }
                let id = self.list.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                self.list.push(Tile {
                    id,
                    title: String::new(),
                    url: String::new(),
                    icon: String::new(),
                    custom: false,
                });
                self.list.last_mut().expect("только что добавили")
            }
        };
        let moved = tile.url != url;
        tile.title = title;
        tile.url = url;
        if custom {
            tile.icon = icon.to_string();
            tile.custom = true;
        } else if tile.custom || moved || v["custom"] == false {
            // вернули значок сайта или сменили адрес: качаем заново
            tile.icon.clear();
            tile.custom = false;
        }
        Ok((!tile.custom && tile.icon.is_empty()).then_some(tile.id))
    }

    /// Переставить плитку на место `to` (считая без неё).
    pub fn move_to(&mut self, id: u32, to: usize) {
        if let Some(from) = self.list.iter().position(|t| t.id == id) {
            let tile = self.list.remove(from);
            self.list.insert(to.min(self.list.len()), tile);
        }
    }

    pub fn remove(&mut self, id: u32) {
        self.list.retain(|t| t.id != id);
    }

    /// Значок с сайта пришёл: ставим, если плитка всё та же и значок не свой.
    pub fn set_icon(&mut self, id: u32, url: &str, icon: &str) -> bool {
        match self.list.iter_mut().find(|t| t.id == id) {
            Some(t) if t.url == url && !t.custom && icon_ok(icon) => {
                t.icon = icon.to_string();
                true
            }
            _ => false,
        }
    }
}

fn from_value(v: &Value) -> Option<Tile> {
    let url = v["url"].as_str()?;
    let icon = v["icon"].as_str().unwrap_or_default();
    if !url_ok(url) || !icon_ok(icon) {
        return None;
    }
    Some(Tile {
        id: v["id"].as_u64()? as u32,
        title: v["title"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(60)
            .collect(),
        url: url.to_string(),
        icon: icon.to_string(),
        custom: v["custom"].as_bool().unwrap_or(false) && !icon.is_empty(),
    })
}

// ---------- значок с сайта ----------

/// Значок сайта как `data:`; `None` — не нашли. Работает долго (сеть): только в своём потоке.
pub fn fetch_icon(url: &str) -> Option<String> {
    if !url_ok(url) {
        return None;
    }
    let html = curl(url, HTML_LIMIT).unwrap_or_default();
    let html = String::from_utf8_lossy(&html);
    let mut tries: Vec<String> = icon_links(&html)
        .into_iter()
        .filter_map(|href| resolve(url, &href))
        .collect();
    tries.push(format!("{}/favicon.ico", origin(url)?));
    for href in tries {
        if let Some(rest) = href.strip_prefix("data:image/") {
            if icon_ok(&href) && !rest.starts_with("svg") {
                return Some(href);
            }
            continue;
        }
        if let Some(bytes) = curl(&href, ICON_LIMIT + 1).filter(|b| b.len() <= ICON_LIMIT) {
            if let Some(mime) = mime(&bytes) {
                return Some(format!(
                    "data:{mime};base64,{}",
                    crate::pages::base64(&bytes)
                ));
            }
        }
    }
    None
}

/// Картинка значка по его адресу (`FaviconUri` вкладки) как `data:`. Только http и https.
pub fn fetch_image(href: &str) -> Option<String> {
    let bytes = curl(href, ICON_LIMIT + 1).filter(|b| b.len() <= ICON_LIMIT)?;
    let mime = mime(&bytes)?;
    Some(format!(
        "data:{mime};base64,{}",
        crate::pages::base64(&bytes)
    ))
}

/// Первые `limit` байт ответа: дальше не читаем, `curl` закрываем.
fn curl(url: &str, limit: usize) -> Option<Vec<u8>> {
    if !url_ok(url) {
        return None;
    }
    // curl есть в Windows 10 с 1803, в macOS и почти в каждом Linux
    let mut command = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let mut child = command
        // -g: [] и {} в адресе — просто знаки; адрес отдельным аргументом после «--»
        .args([
            "-sSLfg",
            "--max-time",
            "10",
            "--max-redirs",
            "5",
            "--proto",
            "=http,https",
        ])
        .args(["-A", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Vervalivo"])
        .arg("--")
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = Vec::new();
    let read = child
        .stdout
        .take()?
        .take(limit as u64)
        .read_to_end(&mut out);
    let _ = child.kill();
    let status = child.wait().ok()?;
    // убили сами на пределе — это не ошибка
    (read.is_ok() && (status.success() || out.len() >= limit) && !out.is_empty()).then_some(out)
}

/// `href` из `<link rel="…icon…">`, лучшие вперёд: apple-touch-icon (крупный), потом по размеру.
fn icon_links(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut found: Vec<(u32, String)> = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<link") {
        let start = at + i;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        let tag = &html[start..end];
        let tag_lower = &lower[start..end];
        at = end;
        let Some(rel) = attr(tag, tag_lower, "rel") else {
            continue;
        };
        let rel = rel.to_ascii_lowercase();
        if !rel
            .split_whitespace()
            .any(|r| r == "icon" || r.starts_with("apple-touch-icon"))
        {
            continue;
        }
        let Some(href) = attr(tag, tag_lower, "href") else {
            continue;
        };
        let size = attr(tag, tag_lower, "sizes")
            .and_then(|s| s.split(['x', 'X']).next()?.trim().parse::<u32>().ok())
            .unwrap_or(if rel.contains("apple") { 180 } else { 16 });
        // svg <img> покажет, но храним только растр: svg бывает огромным
        if href.to_ascii_lowercase().ends_with(".svg") {
            continue;
        }
        found.push((size.min(512), href.replace("&amp;", "&")));
    }
    // ближе всего к 64–192 точкам
    found.sort_by_key(|(size, _)| {
        if *size >= 48 {
            size.abs_diff(128)
        } else {
            1000 - size
        }
    });
    found.into_iter().map(|(_, h)| h).collect()
}

fn attr(tag: &str, lower: &str, name: &str) -> Option<String> {
    let mut at = 0;
    while let Some(i) = lower[at..].find(name) {
        let pos = at + i;
        at = pos + name.len();
        let before = lower[..pos].chars().last();
        if !matches!(before, Some(c) if c.is_whitespace()) {
            continue;
        }
        let rest = lower[at..].trim_start();
        if !rest.starts_with('=') {
            continue;
        }
        let value_at = lower.len() - rest[1..].trim_start().len();
        let value = &tag[value_at..];
        return Some(match value.chars().next()? {
            q @ ('"' | '\'') => value[1..].split(q).next()?.to_string(),
            _ => value.split_whitespace().next()?.to_string(),
        });
    }
    None
}

/// `https://example.com:8080` из адреса.
fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then(|| format!("{scheme}://{host}"))
}

fn resolve(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() {
        return None;
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(href.to_string());
    }
    if let Some(rest) = href.strip_prefix("//") {
        let scheme = base.split_once("://")?.0;
        return Some(format!("{scheme}://{rest}"));
    }
    let origin = origin(base)?;
    if href.starts_with('/') {
        return Some(format!("{origin}{href}"));
    }
    if lower.contains(':') {
        // javascript:, file: и прочее
        return None;
    }
    let path = base[origin.len()..].split(['?', '#']).next().unwrap_or("");
    let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    Some(format!("{origin}{dir}/{href}"))
}

fn mime(bytes: &[u8]) -> Option<&'static str> {
    Some(match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0, 0, 1, 0, ..] => "image/x-icon",
        [0xFF, 0xD8, ..] => "image/jpeg",
        [b'G', b'I', b'F', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_paths() {
        let html = r#"<head><link rel="stylesheet" href="a.css">
            <link rel="shortcut icon" href="/favicon.ico">
            <LINK REL=icon sizes="32x32" href='/i/32.png'>
            <link href="/apple.png?v=1&amp;x=2" rel="apple-touch-icon" sizes="180x180">
            <link rel="icon" href="/logo.svg"></head>"#;
        assert_eq!(
            icon_links(html),
            ["/apple.png?v=1&x=2", "/i/32.png", "/favicon.ico"]
        );
        let base = "https://www.example.com/a/b/page?q=1";
        assert_eq!(origin(base).unwrap(), "https://www.example.com");
        assert_eq!(
            resolve(base, "/x.png").unwrap(),
            "https://www.example.com/x.png"
        );
        assert_eq!(
            resolve(base, "x.png").unwrap(),
            "https://www.example.com/a/b/x.png"
        );
        assert_eq!(
            resolve(base, "//cdn.example.com/x.png").unwrap(),
            "https://cdn.example.com/x.png"
        );
        assert_eq!(resolve(base, "javascript:alert(1)"), None);
        assert_eq!(mime(&[0x89, b'P', b'N', b'G', 1]), Some("image/png"));
        assert_eq!(mime(b"<svg"), None);
        assert!(url_ok("https://vk.com/") && !url_ok("file:///c:/x") && !url_ok("https://a b"));
    }

    #[test]
    fn edit_and_keep() {
        let dir = std::env::temp_dir().join(format!("vervalivo-tiles-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(dir.join("tiles.json"));
        let mut t = Tiles::load(&dir);
        assert_eq!(t.list.len(), 3);
        // новая: значок качать
        let id = t
            .upsert(&json!({ "title": "Пример", "url": "https://example.com/" }))
            .unwrap()
            .unwrap();
        assert!(t.set_icon(id, "https://example.com/", "data:image/png;base64,AA=="));
        // свой значок не перебивается сайтом
        assert_eq!(
            t.upsert(&json!({ "id": id, "title": "П", "url": "https://example.com/", "icon": "data:image/png;base64,BB==", "custom": true })),
            Ok(None)
        );
        assert!(!t.set_icon(id, "https://example.com/", "data:image/png;base64,CC=="));
        assert!(t.upsert(&json!({ "url": "javascript:alert(1)" })).is_err());
        assert!(t
            .upsert(&json!({ "url": "https://x.com/", "icon": "data:text/html,<script>" }))
            .is_err());
        t.move_to(id, 0);
        assert_eq!(t.list[0].id, id);
        t.move_to(id, 99);
        assert_eq!(t.list.last().unwrap().id, id);
        t.remove(1);
        t.save();
        let back = Tiles::load(&dir);
        assert_eq!(back.list, t.list);
        assert_eq!(back.list.last().unwrap().icon, "data:image/png;base64,BB==");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

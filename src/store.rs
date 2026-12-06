//! Установка расширения со страницы Chrome Web Store: скачать пакет CRX, снять заголовок,
//! распаковать в `Extensions/<id>`. Качают и распаковывают `curl.exe` и `tar.exe` из Windows 10:
//! своего HTTP и ZIP в программе нет. Работает в отдельном потоке, окно не ждёт.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Без мигающего окна консоли.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Id расширения из адреса страницы магазина (старого и нового).
pub fn store_id(url: &str) -> Option<String> {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://chromewebstore.google.com/detail/")
        .or_else(|| lower.strip_prefix("https://chrome.google.com/webstore/detail/"))?;
    rest.split(['/', '?', '#'])
        .find(|part| is_id(part))
        .map(str::to_string)
}

/// Id расширения: 32 буквы a–p.
pub fn is_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// Тело ZIP из пакета CRX (версии 2 и 3).
pub fn crx_zip(data: &[u8]) -> Option<&[u8]> {
    if data.get(..4)? != b"Cr24" {
        return None;
    }
    let u32_at = |i: usize| -> Option<usize> {
        Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?) as usize)
    };
    let start = match u32_at(4)? {
        3 => 12 + u32_at(8)?,
        2 => 16 + u32_at(8)? + u32_at(12)?,
        _ => return None,
    };
    let zip = data.get(start..)?;
    (zip.get(..2)? == b"PK").then_some(zip)
}

/// Номер расширения из его открытого ключа, как считает Chrome: первые 16 байт SHA-256,
/// каждая половинка байта — буква от `a` до `p`.
pub fn id_of_key(key: &[u8]) -> Option<String> {
    let hash = crate::update::sha256_bytes(key)?;
    Some(
        hash[..16]
            .iter()
            .flat_map(|b| [b >> 4, b & 15])
            .map(|n| (b'a' + n) as char)
            .collect(),
    )
}

/// Целое без знака protobuf: значение и сколько байт заняло.
fn varint(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for (i, b) in data.iter().take(10).enumerate() {
        value |= u64::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

/// Поля protobuf с длиной (тип 2): номер поля и байты. Остальные типы пропускаем.
fn len_fields(mut data: &[u8]) -> Vec<(u64, &[u8])> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let Some((tag, n)) = varint(data) else { break };
        data = &data[n..];
        let skip = match tag & 7 {
            0 => varint(data).map(|(_, n)| n),
            1 => Some(8),
            5 => Some(4),
            2 => varint(data).and_then(|(len, n)| {
                let end = n.checked_add(usize::try_from(len).ok()?)?;
                out.push((tag >> 3, data.get(n..end)?));
                Some(end)
            }),
            _ => None,
        };
        match skip {
            Some(s) if s <= data.len() => data = &data[s..],
            _ => break,
        }
    }
    out
}

/// Открытые ключи из заголовка пакета: CRX2 — один, CRX3 — ключи всех подписей (RSA и ECDSA).
pub fn crx_keys(data: &[u8]) -> Vec<&[u8]> {
    if data.get(..4) != Some(b"Cr24") {
        return Vec::new();
    }
    let u32_at = |i: usize| -> Option<usize> {
        Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?) as usize)
    };
    match u32_at(4) {
        Some(2) => u32_at(8)
            .and_then(|len| data.get(16..16 + len))
            .into_iter()
            .collect(),
        Some(3) => {
            let Some(header) = u32_at(8).and_then(|len| data.get(12..12 + len)) else {
                return Vec::new();
            };
            // CrxFileHeader: 2 — sha256_with_rsa, 3 — sha256_with_ecdsa; в них 1 — public_key
            len_fields(header)
                .into_iter()
                .filter(|(field, _)| *field == 2 || *field == 3)
                .flat_map(|(_, proof)| len_fields(proof))
                .filter(|(field, _)| *field == 1)
                .map(|(_, key)| key)
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Ключ пакета, который даёт ровно номер `id` из магазина, — для `"key"` в manifest.json.
/// С ним у распакованного расширения тот же номер, что в магазине и у Chrome: расширения,
/// которые сверяют свой номер с сервером (Urban VPN), работают, а данные не теряются при переезде.
pub fn store_key(data: &[u8], id: &str) -> Option<String> {
    crx_keys(data)
        .into_iter()
        .find(|key| id_of_key(key).as_deref() == Some(id))
        .map(crate::extensions::base64)
}

/// Вписать `"key"` в manifest.json, если его там нет. Текст файла иначе не трогаем.
pub fn add_key(manifest: &Path, key: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return false;
    };
    let body = text.trim_start_matches('\u{feff}');
    let has_key = serde_json::from_str::<serde_json::Value>(body)
        .map(|m| m.get("key").is_some())
        .unwrap_or(true);
    let Some(open) = body.find('{') else {
        return false;
    };
    if has_key {
        return false;
    }
    let fixed = format!(
        "{}{{\"key\": \"{key}\",{}",
        &body[..open],
        &body[open + 1..]
    );
    std::fs::write(manifest, fixed).is_ok()
}

/// Метка: в пакете магазина нет ключа этого номера, переустанавливать ради ключа незачем.
const NO_KEY: &str = ".nokey";

fn manifest_of(dir: &Path) -> Option<serde_json::Value> {
    std::fs::read_to_string(dir.join("manifest.json"))
        .ok()
        .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
}

/// В manifest.json есть `"key"`: номер расширения — из ключа, не из пути.
pub fn has_key(dir: &Path) -> bool {
    manifest_of(dir).is_some_and(|m| m.get("key").is_some())
}

/// Ставили из магазина, а ключа в manifest.json нет: номер не тот, что в магазине.
fn missing_key(dir: &Path) -> bool {
    !dir.join(NO_KEY).exists() && manifest_of(dir).is_some_and(|m| m.get("key").is_none())
}

/// Скачанное, но ещё не подтверждённое человеком: `Extensions/.pending/<id>`. Точка в начале —
/// загрузка расширений такие папки не берёт, при запуске остатки стираются.
pub const PENDING: &str = ".pending";

/// Скачать и распаковать в `.pending`. `Ok(папка)` — показать разрешения и ждать «Установить».
pub fn install(id: &str, browser_version: &str, extensions: &Path) -> Result<PathBuf, String> {
    install_to(id, browser_version, &extensions.join(PENDING).join(id))
}

/// Человек согласился: из `.pending` на место. Папка для WebView2.
pub fn commit(extensions: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_id(id) {
        return Err("не тот id".into());
    }
    let from = extensions.join(PENDING).join(id);
    let to = extensions.join(id);
    let _ = std::fs::remove_dir_all(&to);
    std::fs::rename(&from, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

/// Человек отказался: скачанное стереть.
pub fn discard(extensions: &Path, id: &str) {
    if is_id(id) {
        let _ = std::fs::remove_dir_all(extensions.join(PENDING).join(id));
    }
}

/// Что расширение просит: доступ к сайтам и возможности с предупреждением (как у Chrome).
#[derive(Debug, Default, PartialEq)]
pub struct Perms {
    pub name: String,
    /// Все сайты (`<all_urls>`, `*://*/*` …).
    pub all_sites: bool,
    /// Отдельные сайты, без повторов.
    pub sites: Vec<String>,
    /// Ключи словаря панели (`perm_ext_<ключ>`), по порядку списка ниже.
    pub apis: Vec<&'static str>,
    /// Повышенный риск: все сайты, прокси, отладчик, свои программы, управление расширениями.
    pub risky: bool,
}

/// Возможности, о которых предупреждаем, и чем они опасны: ключ словаря и риск.
const WARN: [(&[&str], &str, bool); 19] = [
    (&["debugger"], "debugger", true),
    (&["proxy"], "proxy", true),
    (&["nativeMessaging"], "native", true),
    (&["management"], "management", true),
    (&["history"], "history", false),
    (&["tabs", "webNavigation"], "tabs", false),
    (&["bookmarks"], "bookmarks", false),
    (&["downloads"], "downloads", false),
    (&["clipboardRead"], "clipRead", false),
    (&["clipboardWrite"], "clipWrite", false),
    (
        &[
            "webRequest",
            "webRequestBlocking",
            "declarativeNetRequest",
            "declarativeNetRequestWithHostAccess",
        ],
        "requests",
        false,
    ),
    (&["privacy"], "privacy", false),
    (&["contentSettings"], "contentSettings", false),
    (&["geolocation"], "geo", false),
    (&["notifications"], "notifications", false),
    (&["topSites"], "topSites", false),
    (&["tabCapture", "desktopCapture"], "capture", false),
    (&["pageCapture"], "pageCapture", false),
    (&["identity"], "identity", false),
];

/// Сайт из шаблона адресов (`https://*.example.com/*`) или `None`, если это не шаблон.
/// `Some("*")` — все сайты.
fn pattern_host(pattern: &str) -> Option<String> {
    if pattern == "<all_urls>" {
        return Some("*".into());
    }
    let (scheme, rest) = pattern.split_once("://")?;
    if !matches!(
        scheme,
        "*" | "http" | "https" | "ws" | "wss" | "file" | "ftp"
    ) {
        return None;
    }
    if scheme == "file" {
        return Some("file".into());
    }
    let host = rest.split('/').next()?.split(':').next()?;
    if host.is_empty() {
        return None;
    }
    if host == "*" {
        return Some("*".into());
    }
    Some(host.trim_start_matches("*.").to_ascii_lowercase())
}

/// Разрешения из manifest.json: MV3 `host_permissions`, MV2 — сайты прямо в `permissions`,
/// и сайты скриптов на страницах (`content_scripts[].matches`). Необязательные (`optional_*`)
/// расширение спросит само, позже.
pub fn permissions(manifest: &serde_json::Value) -> Perms {
    let strings = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect()
    };
    let asked = strings(&manifest["permissions"]);
    let mut patterns = strings(&manifest["host_permissions"]);
    patterns.extend(asked.iter().cloned());
    for script in manifest["content_scripts"].as_array().into_iter().flatten() {
        patterns.extend(strings(&script["matches"]));
    }
    let mut perms = Perms::default();
    for host in patterns.iter().filter_map(|p| pattern_host(p)) {
        if host == "*" {
            perms.all_sites = true;
        } else if !perms.sites.contains(&host) {
            perms.sites.push(host);
        }
    }
    for (names, key, risky) in WARN {
        if names.iter().any(|n| asked.iter().any(|a| a == n)) {
            perms.apis.push(key);
            perms.risky |= risky;
        }
    }
    perms.risky |= perms.all_sites;
    perms
}

/// Разрешения и имя распакованного расширения (имя `__MSG_…__` — из `_locales`).
pub fn describe_folder(dir: &Path) -> Option<Perms> {
    let read = |p: PathBuf| -> Option<serde_json::Value> {
        let text = std::fs::read_to_string(p).ok()?;
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
    };
    let manifest = read(dir.join("manifest.json"))?;
    let mut perms = permissions(&manifest);
    let raw = manifest["name"].as_str().unwrap_or_default();
    perms.name = match raw
        .strip_prefix("__MSG_")
        .and_then(|r| r.strip_suffix("__"))
    {
        Some(key) => {
            let locale = manifest["default_locale"].as_str().unwrap_or("en");
            let safe = !locale.contains(['/', '\\', '.']);
            safe.then(|| read(dir.join("_locales").join(locale).join("messages.json")))
                .flatten()
                .and_then(|m| {
                    m.as_object()?
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(key))
                        .and_then(|(_, v)| v["message"].as_str().map(str::to_string))
                })
                .unwrap_or_else(|| raw.to_string())
        }
        None => raw.to_string(),
    };
    perms.name = perms.name.chars().take(80).collect();
    Some(perms)
}

/// Папка обновлений: качаем сюда, на место встают при следующем запуске (файлы работающего
/// расширения не подменяем).
const UPDATES: &str = ".updates";

/// Скачанные обновления — на место старых папок. До установки расширений в WebView2.
pub fn apply_updates(extensions: &Path) {
    let Ok(entries) = std::fs::read_dir(extensions.join(UPDATES)) else {
        return;
    };
    for entry in entries.flatten() {
        let new = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_id(&name) || !new.join("manifest.json").is_file() {
            let _ = std::fs::remove_dir_all(&new);
            continue;
        }
        let old = extensions.join(&name);
        let _ = std::fs::remove_dir_all(&old);
        if let Err(e) = std::fs::rename(&new, &old) {
            eprintln!("[vervalivo] обновление {name} не встало: {e}");
        }
    }
}

/// Какие расширения ждут перезапуска, чтобы обновиться.
pub fn pending(extensions: &Path) -> Vec<String> {
    std::fs::read_dir(extensions.join(UPDATES))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| is_id(n))
        .collect()
}

/// `a` новее `b`: версии расширений — до четырёх чисел через точку.
pub fn newer(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> { v.split('.').map(|x| x.parse().unwrap_or(0)).collect() };
    let (a, b) = (parse(a), parse(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// Версия из ответа магазина на `updatecheck`, если там есть обновление.
pub fn update_version(xml: &str) -> Option<String> {
    let at = xml.find("<updatecheck")?;
    let tag = &xml[at..at + xml[at..].find('>')?];
    let attr = |name: &str| -> Option<String> {
        let key = format!("{name}=\"");
        let start = tag.find(&key)? + key.len();
        Some(tag[start..start + tag[start..].find('"')?].to_string())
    };
    (attr("status").as_deref() == Some("ok"))
        .then(|| attr("version"))
        .flatten()
}

/// Проверить расширения из магазина и скачать новые версии в `.updates`. В отдельном потоке.
pub fn check_updates(extensions: &Path, browser_version: &str) -> usize {
    let mut found = 0;
    for entry in std::fs::read_dir(extensions)
        .into_iter()
        .flatten()
        .flatten()
    {
        let id = entry.file_name().to_string_lossy().into_owned();
        if !is_id(&id) {
            continue;
        }
        // поставлено раньше без ключа: тот же пакет ещё раз, теперь с ключом (встанет при перезапуске)
        if missing_key(&entry.path())
            && install_to(&id, browser_version, &extensions.join(UPDATES).join(&id)).is_ok()
        {
            found += 1;
            continue;
        }
        let Some(current) = std::fs::read_to_string(entry.path().join("manifest.json"))
            .ok()
            // manifest с BOM Chromium принимает — и мы
            .and_then(|t| {
                serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok()
            })
            .and_then(|m| m["version"].as_str().map(str::to_string))
        else {
            continue;
        };
        let url = format!(
            "https://clients2.google.com/service/update2/crx?response=updatecheck&prodversion={browser_version}\
             &acceptformat=crx3&x=id%3D{id}%26v%3D{current}%26installsource%3Dondemand%26uc"
        );
        let Ok(out) = Command::new("curl.exe")
            .args(["-sSf", "--max-time", "30"])
            .arg(&url)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            continue;
        };
        let xml = String::from_utf8_lossy(&out.stdout);
        let Some(version) = update_version(&xml) else {
            continue;
        };
        if newer(&version, &current)
            && install_to(&id, browser_version, &extensions.join(UPDATES).join(&id)).is_ok()
        {
            found += 1;
        }
    }
    found
}

fn install_to(id: &str, browser_version: &str, target: &Path) -> Result<PathBuf, String> {
    if !is_id(id) {
        return Err("не тот id".into());
    }
    let temp = std::env::temp_dir().join(format!("vervalivo-{id}-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&temp);
    let crx = temp.join("ext.crx");
    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion={browser_version}\
         &acceptformat=crx2,crx3&x=id%3D{id}%26installsource%3Dondemand%26uc"
    );
    let status = Command::new("curl.exe")
        .args([
            "-sSLf",
            "--max-time",
            "120",
            "--max-filesize",
            "209715200",
            "-o",
        ])
        .arg(&crx)
        .arg(&url)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("curl: {e}"))?;
    if !status.success() {
        return Err(format!("загрузка не удалась ({status})"));
    }
    let data = std::fs::read(&crx).map_err(|e| e.to_string())?;
    let zip = crx_zip(&data).ok_or("это не пакет расширения")?;
    let zip_path = temp.join("ext.zip");
    std::fs::write(&zip_path, zip).map_err(|e| e.to_string())?;
    let target = target.to_path_buf();
    // обновление: старую папку целиком заменяем
    let _ = std::fs::remove_dir_all(&target);
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    let status = Command::new("tar.exe")
        .arg("-xf")
        .arg(&zip_path)
        .arg("-C")
        .arg(&target)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("tar: {e}"))?;
    let _ = std::fs::remove_dir_all(&temp);
    if !status.success() || !target.join("manifest.json").is_file() {
        let _ = std::fs::remove_dir_all(&target);
        return Err("распаковка не удалась".into());
    }
    match store_key(&data, id) {
        Some(key) => {
            add_key(&target.join("manifest.json"), &key);
        }
        None => {
            eprintln!("[vervalivo] {id}: в пакете нет ключа этого номера, номер будет по папке");
            let _ = std::fs::write(target.join(NO_KEY), "");
        }
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_an_extension_asks_for() {
        // блокировщик MV3: все сайты, запросы, вкладки
        let p = permissions(&json!({
            "permissions": ["declarativeNetRequest", "storage", "tabs", "activeTab"],
            "host_permissions": ["<all_urls>"],
        }));
        assert!(p.all_sites && p.risky);
        assert_eq!(p.apis, ["tabs", "requests"]);
        // MV2: сайты прямо в permissions, скрипты на своих сайтах
        let p = permissions(&json!({
            "permissions": ["https://*.twitch.tv/*", "storage"],
            "content_scripts": [{ "matches": ["https://www.youtube.com/*", "https://*.twitch.tv/*"] }],
        }));
        assert!(!p.all_sites && !p.risky);
        assert_eq!(p.sites, ["twitch.tv", "www.youtube.com"]);
        assert!(p.apis.is_empty());
        // *://*/* — тоже все сайты; прокси и свои программы — риск
        let p = permissions(&json!({
            "permissions": ["proxy"],
            "content_scripts": [{ "matches": ["*://*/*"] }],
        }));
        assert!(p.all_sites && p.risky);
        assert_eq!(p.apis, ["proxy"]);
        assert!(permissions(&json!({ "permissions": ["nativeMessaging"] })).risky);
        // необязательные и мусор не считаем
        let p = permissions(&json!({
            "optional_host_permissions": ["<all_urls>"],
            "permissions": ["not a pattern", 5],
        }));
        assert_eq!(p, Perms::default());
    }

    #[test]
    fn pending_until_the_person_agrees() {
        let ext = std::env::temp_dir().join(format!("vervalivo-pending-{}", std::process::id()));
        let id = "a".repeat(32);
        let pending = ext.join(PENDING).join(&id);
        std::fs::create_dir_all(&pending).unwrap();
        std::fs::write(pending.join("manifest.json"), "{}").unwrap();
        // «Установить» — папка на месте, из `.pending` ушла
        let placed = commit(&ext, &id).unwrap();
        assert!(placed.join("manifest.json").is_file() && !pending.exists());
        // «Отмена» — скачанное стёрто, установленное не тронуто
        std::fs::create_dir_all(&pending).unwrap();
        discard(&ext, &id);
        assert!(!pending.exists() && placed.exists());
        // чужое имя папки не принимаем
        assert!(commit(&ext, "../x").is_err());
        let _ = std::fs::remove_dir_all(&ext);
    }

    #[test]
    fn extension_name_from_locales() {
        let dir = std::env::temp_dir().join(format!("vervalivo-perm-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("_locales").join("en"));
        std::fs::write(
            dir.join("manifest.json"),
            "\u{feff}{\"name\": \"__MSG_appName__\", \"default_locale\": \"en\", \"permissions\": [\"history\"]}",
        )
        .unwrap();
        std::fs::write(
            dir.join("_locales").join("en").join("messages.json"),
            r#"{"APPNAME": {"message": "Video Downloader"}}"#,
        )
        .unwrap();
        let p = describe_folder(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(p.name, "Video Downloader");
        assert_eq!(p.apis, ["history"]);
    }

    /// protobuf: поле с длиной.
    fn field(number: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![(number << 3) | 2, body.len() as u8];
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn store_key_from_crx3_header() {
        // CrxFileHeader: две подписи RSA (разработчик и магазин) и подписанные данные
        let dev = field(2, &[field(1, b"test-key-bytes"), field(2, b"sig")].concat());
        let store = field(2, &[field(1, b"other-key"), field(2, b"sig2")].concat());
        let header = [dev, store, vec![0x82, 0xf1, 0x04, 2, 1, 2]].concat();
        let mut crx = b"Cr24".to_vec();
        crx.extend_from_slice(&3u32.to_le_bytes());
        crx.extend_from_slice(&(header.len() as u32).to_le_bytes());
        crx.extend_from_slice(&header);
        crx.extend_from_slice(b"PK\x03\x04");
        assert_eq!(crx_keys(&crx).len(), 2);
        // номер считается как у Chromium: SHA-256 ключа, первые 16 байт, буквы a–p
        assert_eq!(
            id_of_key(b"test-key-bytes").as_deref(),
            Some("cecdlmbnoanhekjjcjknohhlagpfgjcj")
        );
        assert_eq!(
            store_key(&crx, "cecdlmbnoanhekjjcjknohhlagpfgjcj").as_deref(),
            Some(crate::extensions::base64(b"test-key-bytes").as_str())
        );
        assert!(store_key(&crx, "aaaabbbbccccddddeeeeffffgggghhhh").is_none());
        assert!(crx_keys(b"PK\x03\x04").is_empty());
    }

    #[test]
    fn key_goes_into_the_manifest_once() {
        let dir = std::env::temp_dir().join(format!("vervalivo-key-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let manifest = dir.join("manifest.json");
        std::fs::write(
            &manifest,
            "\u{feff}{\n  \"name\": \"x\",\n  \"version\": \"1\"\n}",
        )
        .unwrap();
        assert!(missing_key(&dir));
        assert!(add_key(&manifest, "QUJD"));
        assert!(has_key(&dir) && !missing_key(&dir));
        let m: serde_json::Value = serde_json::from_str(
            std::fs::read_to_string(&manifest)
                .unwrap()
                .trim_start_matches('\u{feff}'),
        )
        .unwrap();
        assert_eq!(m["key"], "QUJD");
        assert_eq!(m["name"], "x");
        assert!(!add_key(&manifest, "QUJD"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Настоящий пакет из магазина (сеть): ключ даёт ровно номер расширения.
    /// `cargo test -- --ignored real_store_package_has_its_key`
    #[test]
    #[ignore]
    fn real_store_package_has_its_key() {
        let id = "ddkjiahejlhfcafbddmgiahcphecmpfh";
        let file = std::env::temp_dir().join(format!("vervalivo-real-{}.crx", std::process::id()));
        let url = format!(
            "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=158.0\
             &acceptformat=crx2,crx3&x=id%3D{id}%26installsource%3Dondemand%26uc"
        );
        let ok = Command::new("curl.exe")
            .args(["-sSLf", "--max-time", "120", "-o"])
            .arg(&file)
            .arg(&url)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let data = std::fs::read(&file).unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(
            store_key(&data, id).is_some(),
            "ключа номера {id} в пакете нет"
        );
    }

    #[test]
    fn ids_and_headers() {
        let id = "ddkjiahejlhfcafbddmgiahcphecmpfh";
        assert_eq!(
            store_id(&format!(
                "https://chromewebstore.google.com/detail/ublock-origin-lite/{id}?hl=ru"
            ))
            .as_deref(),
            Some(id)
        );
        assert_eq!(
            store_id(&format!("https://chrome.google.com/webstore/detail/x/{id}")).as_deref(),
            Some(id)
        );
        assert_eq!(store_id("https://example.com/detail/x/abc"), None);
        assert!(!is_id("ddkjiahejlhfcafbddmgiahcphecmpfz"));

        let mut crx3 = b"Cr24".to_vec();
        crx3.extend(3u32.to_le_bytes());
        crx3.extend(2u32.to_le_bytes());
        crx3.extend([0, 0]);
        crx3.extend(b"PKzip");
        assert_eq!(crx_zip(&crx3), Some(&b"PKzip"[..]));
        assert_eq!(crx_zip(b"PK.."), None);
        assert_eq!(crx_zip(b"Cr24\x03\0\0\0\xff\xff\0\0"), None);

        assert!(newer("2026.1124.1", "2026.1124"));
        assert!(!newer("1.9", "1.10"));
        assert!(!newer("3.1.27", "3.1.27"));
        let ok = r#"<response><app appid="x"><updatecheck codebase="https://a/b.crx" status="ok" version="1.2.3"/></app></response>"#;
        assert_eq!(update_version(ok).as_deref(), Some("1.2.3"));
        let none = r#"<response><app appid="x"><updatecheck status="noupdate"/></app></response>"#;
        assert_eq!(update_version(none), None);
    }
}

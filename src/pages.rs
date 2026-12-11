//! Свои страницы `vervalivo://…`: вшиты в программу, отдаются из памяти.
//! Только они могут говорить с браузером: сообщения от остальных страниц не слушаем.

#[cfg(windows)]
use webview2_com::Microsoft::Web::WebView2::Win32::*;
#[cfg(windows)]
use windows::core::HSTRING;
#[cfg(windows)]
use windows::Win32::UI::Shell::SHCreateMemStream;

pub const SCHEME: &str = "vervalivo";
pub const PREFIX: &str = "vervalivo://";

/// Страница новой вкладки.
pub const NEW_TAB: &str = "vervalivo://newtab/";

/// Пустая вкладка: адресная строка пустая, фокус в неё, в сессию и закладки не идёт.
pub fn is_blank(url: &str) -> bool {
    url.is_empty() || url == "about:blank" || name(url) == Some("newtab")
}

pub fn is_internal(url: &str) -> bool {
    url.get(..PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(PREFIX))
}

/// Имя страницы по адресу: `vervalivo://history/?q=1` → `history`.
pub fn name(url: &str) -> Option<&str> {
    if !is_internal(url) {
        return None;
    }
    url[PREFIX.len()..].split(['/', '?', '#']).next()
}

pub fn body(name: &str) -> Option<&'static str> {
    Some(match name {
        "history" => include_str!("../ui/history.html"),
        "bookmarks" => include_str!("../ui/bookmarks.html"),
        "settings" => include_str!("../ui/settings.html"),
        "welcome" => include_str!("../ui/welcome.html"),
        "newtab" => include_str!("../ui/newtab.html"),
        "passwords" => include_str!("../ui/passwords.html"),
        "source" => include_str!("../ui/source.html"),
        "translate" => include_str!("../ui/translate.html"),
        "sleep" => include_str!("../ui/sleep.html"),
        _ => return None,
    })
}

/// Ответ на запрос к `vervalivo://`; чужое имя — 404.
#[cfg(windows)]
pub unsafe fn respond(
    env: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
) -> windows::core::Result<()> {
    let request = args.Request()?;
    let mut uri = windows::core::PWSTR::null();
    request.Uri(&mut uri)?;
    let uri = webview2_com::take_pwstr(uri);
    let (status, reason, text) = match name(&uri).and_then(body) {
        Some(text) => (200, "OK", text),
        None => (404, "Not Found", ""),
    };
    let stream = SHCreateMemStream(Some(text.as_bytes()));
    let headers = "Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store";
    let response = env.CreateWebResourceResponse(
        stream.as_ref(),
        status,
        &HSTRING::from(reason),
        &HSTRING::from(headers),
    )?;
    args.SetResponse(&response)
}

/// Какие команды браузеру может слать своя страница: каждой — только её.
/// Ошибка в одной странице (чужой текст как разметка) не откроет остальное: пароли отдаются
/// только `vervalivo://passwords`, настройки меняются только из `vervalivo://settings`.
pub fn allowed(page: &str, cmd: &str) -> bool {
    if cmd == "hello" {
        return true;
    }
    let list: &[&str] = match page {
        "newtab" => &[
            "tiles",
            "tileSave",
            "tileMove",
            "tileRemove",
            "tileOpen",
            "setClocks",
        ],
        "history" => &["history", "historyClear", "historyRemove"],
        "bookmarks" => &["bookmarks", "bookmarkRemove", "bookmarkRename"],
        "passwords" => &[
            "passwords",
            "passwordRemove",
            "passwordReveal",
            "passwordCopy",
            "passwordLock",
            "passwordUnlock",
            "passwordUnlockOwn",
            "passwordSetOwn",
            "passwordSkipOwn",
            "passwordClearOwn",
            "passwordsImport",
        ],
        "settings" => &[
            "settings",
            "setSettings",
            "clearData",
            "clearHistory",
            "extEnable",
            "extRemove",
            "extensions",
            "import",
            "makeDefault",
            "openExtensionsFolder",
            "openThemesFolder",
            "themeSave",
            "themeRemove",
            "permissionReset",
            "permissions",
            "pickDownloadDir",
            "sources",
            "spaceEdit",
            "themes",
            "themesReload",
            "profileRemove",
            "update",
            "updateCheck",
            "updateApply",
            "changes",
        ],
        "welcome" => &["settings", "setSettings", "closeTab"],
        "source" => &["source"],
        _ => &[],
    };
    list.contains(&cmd)
}

/// Что нового по версиям (Настройки → О Vervalivo): `docs/changes.json`, рус. и англ.
pub const CHANGES: &str = include_str!("../docs/changes.json");

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_start_with_this_version() {
        let v: serde_json::Value = serde_json::from_str(CHANGES).unwrap();
        let list = v.as_array().unwrap();
        // новая версия — запиши в docs/changes.json, что в ней нового
        assert_eq!(list[0]["version"], env!("CARGO_PKG_VERSION"));
        for version in list {
            for item in version["items"].as_array().unwrap() {
                assert!(matches!(
                    item["kind"].as_str(),
                    Some("new" | "improved" | "fixed")
                ));
                assert!(item["ru"].as_str().is_some_and(|t| !t.is_empty()));
                assert!(item["en"].as_str().is_some_and(|t| !t.is_empty()));
            }
        }
    }

    #[test]
    fn names() {
        assert_eq!(name("vervalivo://history"), Some("history"));
        assert_eq!(name("VERVALIVO://history/?q=1"), Some("history"));
        assert_eq!(name("https://vervalivo/history"), None);
        assert!(body("history").is_some());
        assert!(body("nope").is_none());
        assert!(is_blank(NEW_TAB) && is_blank("") && is_blank("about:blank"));
        assert!(!is_blank("vervalivo://history"));
        assert!(allowed("passwords", "passwordReveal"));
        assert!(!allowed("newtab", "passwordReveal"));
        assert!(!allowed("history", "setSettings"));
        assert!(allowed("translate", "hello") && !allowed("nope", "settings"));
    }
}

//! Скрипты в страницах на Linux и macOS: мост своих страниц и панели к браузеру и наши клавиши.
//!
//! У wry канал `window.ipc` есть на каждой странице вкладки, в том числе у сайтов. Поэтому всё,
//! что шлёт наш скрипт, подписано секретом этого запуска: скрипт держит его в замыкании, сайт его
//! не видит, а сообщения без секрета браузер выбрасывает. Сами свои страницы (`vervalivo://`)
//! получают `window.chrome.webview`, как в WebView2, — их код один на все системы.

use crate::keys::{self, Mods};

/// Секрет запуска: 16 байт из системного генератора.
pub fn token() -> String {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
    if read.is_err() {
        // генератора нет (так не бывает на Linux и macOS): время и номер процесса
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
            ^ u128::from(std::process::id()) << 64;
        bytes = seed.to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Сочетания, которые забирает браузер, как `ctrl,shift,alt,код` (код — `KeyboardEvent.keyCode`,
/// он совпадает с кодами клавиш Windows, по которым решает `keys::action`).
fn combos() -> String {
    let mut out = Vec::new();
    for mask in 0..8u8 {
        let m = Mods {
            ctrl: mask & 1 != 0,
            shift: mask & 2 != 0,
            alt: mask & 4 != 0,
        };
        for vk in 0..256u32 {
            if keys::action(vk, m).is_some() {
                out.push(format!(
                    "\"{},{},{},{vk}\"",
                    u8::from(m.ctrl),
                    u8::from(m.shift),
                    u8::from(m.alt)
                ));
            }
        }
    }
    // масштаб (Ctrl+= и Ctrl+−) решает сам браузер Linux и macOS, у WebView2 он свой
    for code in [187, 61, 107, 189, 173, 109] {
        out.push(format!("\"1,0,0,{code}\""));
    }
    format!("[{}]", out.join(","))
}

/// Общая часть: перехват клавиш. `send` — функция, которая отправит объект браузеру.
/// На macOS вместо Ctrl — Cmd (Ctrl+Tab остаётся Ctrl), «назад/вперёд» — Cmd+[ и Cmd+].
fn keys_js(mac: bool) -> String {
    format!(
        r#"
  const combos = new Set({combos});
  const mac = {mac};
  addEventListener("keydown", (e) => {{
    if (!e.isTrusted) return;
    let code = e.keyCode, ctrl = e.ctrlKey, alt = e.altKey;
    if (mac) {{
      ctrl = e.metaKey || (e.ctrlKey && code === 9);
      if (e.metaKey && code === 219) {{ ctrl = false; alt = true; code = 37; }}
      else if (e.metaKey && code === 221) {{ ctrl = false; alt = true; code = 39; }}
      else if (alt && (code === 37 || code === 39)) return;
    }}
    const key = (ctrl ? 1 : 0) + "," + (e.shiftKey ? 1 : 0) + "," + (alt ? 1 : 0) + "," + code;
    if (!combos.has(key)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    send({{ key: {{ code, ctrl, shift: e.shiftKey, alt, repeat: e.repeat }} }});
  }}, true);
"#,
        combos = combos(),
    )
}

/// Скрипт панели: панель — только наша страница, секрет ей не нужен.
pub fn panel(mac: bool) -> String {
    format!(
        r#"(() => {{
  if (!window.ipc) return;
  const post = window.ipc.postMessage.bind(window.ipc);
  const stringify = JSON.stringify.bind(JSON);
  const listeners = [];
  window.chrome = window.chrome || {{}};
  window.chrome.webview = {{
    postMessage: (m) => post(stringify(m)),
    addEventListener: (type, f) => {{ if (type === "message") listeners.push(f); }},
    removeEventListener: (type, f) => {{ const i = listeners.indexOf(f); if (i >= 0) listeners.splice(i, 1); }},
  }};
  window.__vzDeliver = (data) => {{ for (const f of listeners) f({{ data }}); }};
  const send = (m) => post(stringify({{ vz: m }}));
  {keys}
}})();"#,
        keys = keys_js(mac)
    )
}

/// Скрипт вкладки: клавиши, значок сайта, «во весь экран»; на своих страницах — мост.
pub fn tab(token: &str, mac: bool) -> String {
    format!(
        r#"(() => {{
  if (!window.ipc) return;
  const post = window.ipc.postMessage.bind(window.ipc);
  const stringify = JSON.stringify.bind(JSON);
  const T = "{token}";
  const send = (m) => post(stringify({{ t: T, vz: m }}));
  if (location.protocol === "vervalivo:") {{
    const listeners = [];
    window.chrome = window.chrome || {{}};
    window.chrome.webview = {{
      postMessage: (m) => send({{ page: m }}),
      addEventListener: (type, f) => {{ if (type === "message") listeners.push(f); }},
      removeEventListener: (type, f) => {{ const i = listeners.indexOf(f); if (i >= 0) listeners.splice(i, 1); }},
    }};
    window.__vzDeliver = (data) => {{ for (const f of listeners) f({{ data }}); }};
  }}
  {keys}
  // значок сайта: из <link rel=icon>, иначе /favicon.ico — панель показывает его сама
  const icon = () => {{
    const link = document.querySelector('link[rel~="icon"]');
    let href = "";
    try {{ href = link ? new URL(link.getAttribute("href"), location.href).href : (location.protocol.startsWith("http") ? location.origin + "/favicon.ico" : ""); }} catch (e) {{}}
    send({{ icon: href }});
  }};
  addEventListener("DOMContentLoaded", icon);
  document.addEventListener("fullscreenchange", () => send({{ fullscreen: !!document.fullscreenElement }}));
  document.addEventListener("webkitfullscreenchange", () => send({{ fullscreen: !!(document.fullscreenElement || document.webkitFullscreenElement) }}));
}})();"#,
        keys = keys_js(mac)
    )
}

/// Доставить сообщение странице: она приняла его как `message` от `window.chrome.webview`.
pub fn deliver(json: &str) -> String {
    format!("window.__vzDeliver && window.__vzDeliver({json});")
}

/// Панель на Linux и macOS: без колонки слева и без своих кнопок окна (рамка — системы),
/// фон под полосой прозрачный — меню и подсказки рисуются поверх страницы, страница видна.
/// Кнопок того, чего здесь нет (расширения, перевод, приватное окно, пространства), не видно.
pub fn panel_page(logo: &str) -> String {
    const CSS: &str = r#"
  html.unix { --rail-w: 0px; }
  html.unix, html.unix body { background: transparent; }
  html.unix .strip, html.unix .bar { background: var(--sky); }
  html.unix .strip { app-region: none; }
  html.unix #rail, html.unix .wbtns, html.unix #extBtn, html.unix #exts,
  html.unix #translatorBtn, html.unix #install, html.unix #private { display: none !important; }
</style>"#;
    include_str!("../../ui/chrome.html")
        .replacen(
            "<html>",
            if cfg!(target_os = "macos") {
                "<html class=\"unix\" data-os=\"macos\">"
            } else {
                "<html class=\"unix\">"
            },
            1,
        )
        .replacen("</style>", CSS, 1)
        .replace("{{LOGO}}", logo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_keys_are_listed_for_the_page() {
        let list = combos();
        // Ctrl+N, F5, Alt+Left
        assert!(list.contains("\"1,0,0,78\""));
        assert!(list.contains("\"0,0,0,116\""));
        assert!(list.contains("\"0,0,1,37\""));
        // Ctrl+C и Ctrl+T остаются странице
        assert!(!list.contains("\"1,0,0,67\""));
        assert!(!list.contains("\"1,0,0,84\""));
    }

    #[test]
    fn token_is_secret_enough() {
        let a = token();
        assert_eq!(a.len(), 32);
        assert_ne!(a, token());
    }

    #[test]
    fn panel_page_is_adapted() {
        let page = panel_page("data:,");
        // на macOS ещё `data-os="macos"`
        assert!(page.contains("<html class=\"unix\""));
        assert!(page.contains("html.unix #rail"));
        assert!(!page.contains("{{LOGO}}"));
    }
}

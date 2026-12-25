//! VPN: кнопка слева от адреса. Включает либо VPN-расширение (`Enable`: прокси расширения движок
//! помнит и возвращает сразу), либо свой прокси. Вместе нельзя: прокси у движка один.
//! Прокси на ходу у WebView2 меняет только расширение, поэтому есть своё служебное (`ui/vpn`),
//! в папке `VpnHelper`; оно же закрывает WebRTC и говорит, подключён ли VPN на самом деле.

use serde_json::{json, Value};

/// Свой прокси. Пароль — отдельно, в `proxy.dat` (DPAPI).
#[derive(Clone, Debug, PartialEq)]
pub struct Proxy {
    /// "http", "https" или "socks5".
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub user: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub on: bool,
    /// Работать через свой прокси, а не через расширение.
    pub use_proxy: bool,
    /// Расширение — по имени папки в `Extensions/` (номер WebView2 меняется, папка — нет).
    pub ext: String,
    pub proxy: Option<Proxy>,
    /// Пока VPN включён, SmartScreen молчит: он спрашивает о каждом сайте мимо прокси.
    /// Сам не включается: без SmartScreen нет предупреждений о поддельных сайтах (решение владельца
    /// 2026-12-25).
    pub quiet: bool,
}

impl Config {
    pub fn to_value(&self) -> Value {
        json!({
            "on": self.on,
            "useProxy": self.use_proxy,
            "ext": self.ext,
            "quiet": self.quiet,
            "proxy": self.proxy.as_ref().map(|p| json!({
                "scheme": p.scheme, "host": p.host, "port": p.port, "user": p.user,
            })),
        })
    }

    pub fn from_value(v: &Value) -> Self {
        let proxy = &v["proxy"];
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let address = format!("{}:{}", text(&proxy["host"]), proxy["port"]);
        let proxy = parse(&address, &text(&proxy["scheme"]), &text(&proxy["user"]))
            .ok()
            .map(|(p, _)| p);
        let ext = text(&v["ext"]);
        let mut me = Self {
            on: v["on"].as_bool() == Some(true),
            use_proxy: v["useProxy"].as_bool() == Some(true),
            ext: if ext.contains(['/', '\\', ':']) {
                String::new()
            } else {
                ext
            },
            proxy,
            quiet: v["quiet"].as_bool() == Some(true),
        };
        me.on &= me.is_set();
        me
    }

    /// Есть что включать.
    pub fn is_set(&self) -> bool {
        if self.use_proxy {
            self.proxy.is_some()
        } else {
            !self.ext.is_empty()
        }
    }
}

/// Адрес прокси, как его вставили: `адрес:порт`, `socks5://адрес:порт`,
/// `http://имя:пароль@адрес:порт`, `адрес:порт:имя:пароль`. Возвращает и пароль, если он там был.
/// Ошибка — ключ словаря панели.
pub fn parse(
    text: &str,
    scheme: &str,
    user: &str,
) -> Result<(Proxy, Option<String>), &'static str> {
    let text = text.trim();
    let (scheme, rest) = match text.split_once("://") {
        Some((s, rest)) => (s.to_ascii_lowercase(), rest),
        None => (scheme.to_ascii_lowercase(), text),
    };
    let scheme = match scheme.as_str() {
        "http" | "https" => scheme,
        "socks" | "socks5" | "socks5h" => "socks5".to_string(),
        _ => return Err("vpnBadAddress"),
    };
    let rest = rest.trim_end_matches('/');
    let mut user = user.trim().to_string();
    let mut password = None;
    let mut address = rest.to_string();
    // после «@» должен стоять адрес: в `адрес:порт:имя:пароль` «@» бывает в самом пароле
    let at = rest.rsplit_once('@').filter(|(_, host)| {
        host.rsplit_once(':')
            .is_some_and(|(h, port)| !h.is_empty() && port.parse::<u16>().is_ok())
    });
    if let Some((login, host)) = at {
        let (u, p) = login.split_once(':').unwrap_or((login, ""));
        user = decode(u);
        password = Some(decode(p)).filter(|p| !p.is_empty());
        address = host.to_string();
    } else if !rest.starts_with('[') {
        let parts: Vec<&str> = rest.splitn(4, ':').collect();
        if let [host, port, u, p] = parts[..] {
            user = u.to_string();
            password = Some(p.to_string()).filter(|p| !p.is_empty());
            address = format!("{host}:{port}");
        }
    }
    let (host, port) = address.rsplit_once(':').ok_or("vpnBadAddress")?;
    let port: u16 = port
        .parse()
        .ok()
        .filter(|p| *p > 0)
        .ok_or("vpnBadAddress")?;
    let ok = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(v6) => v6.parse::<std::net::Ipv6Addr>().is_ok(),
        None => {
            !host.is_empty()
                && host.len() < 254
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        }
    };
    if !ok || user.len() > 256 || user.chars().any(char::is_control) {
        return Err("vpnBadAddress");
    }
    // Chromium не умеет SOCKS5 с именем и паролем
    if scheme == "socks5" && !user.is_empty() {
        return Err("vpnSocksAuth");
    }
    let proxy = Proxy {
        scheme,
        host: host.to_ascii_lowercase(),
        port,
        user,
    };
    Ok((proxy, password))
}

/// `%40` → `@`: в адресе знаки имени и пароля закодированы. Не похоже на код — оставляем как есть.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use std::cell::Cell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{take_pwstr, BasicAuthenticationRequestedEventHandler};
    use windows::core::{Interface, HSTRING, PWSTR};

    use super::Proxy;
    use crate::browser::{Event, Queue};
    use crate::passwords::Secret;

    const FILES: [(&str, &str); 6] = [
        ("manifest.json", include_str!("../ui/vpn/manifest.json")),
        ("common.js", include_str!("../ui/vpn/common.js")),
        ("worker.js", include_str!("../ui/vpn/worker.js")),
        ("note.html", include_str!("../ui/vpn/note.html")),
        ("job.html", include_str!("../ui/vpn/job.html")),
        ("job.js", include_str!("../ui/vpn/job.js")),
    ];

    /// Что сейчас с VPN (в `Browser`).
    #[derive(Default)]
    pub struct State {
        /// Номер служебного расширения, когда оно встало.
        pub helper: Option<String>,
        /// Уже ставится.
        pub asked: bool,
        /// Номер последней проверки «отвечает ли прокси».
        pub check: u32,
        /// Идёт задание служебному расширению; `again` — пока шло, всё поменялось.
        pub busy: bool,
        pub again: bool,
        pub view: Option<ICoreWebView2Controller>,
        /// Последний ответ: режим прокси движка и наш ли он.
        pub mode: String,
        pub own: bool,
        /// Прокси не отвечает / не принял пароль.
        pub dead: bool,
        /// Проверка «отвечает ли» ещё идёт.
        pub checking: bool,
        /// Уже был подключён с тех пор, как включили: пропал — это беда, а не «ещё не подключён».
        pub was: bool,
        /// Первые переходы ждут подключения до этого времени.
        pub hold: Option<Instant>,
        pub refused: bool,
    }

    /// Файлы служебного расширения — на диск. `true` — новые или изменились (поставить заново).
    pub fn write_helper(dir: &Path) -> std::io::Result<bool> {
        let mut changed = false;
        std::fs::create_dir_all(dir)?;
        for (name, text) in FILES {
            let path = dir.join(name);
            if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
                std::fs::write(&path, text)?;
                changed = true;
            }
        }
        Ok(changed)
    }

    pub fn helper_dir(data: &Path) -> PathBuf {
        data.join("VpnHelper")
    }

    /// Адрес задания служебному расширению.
    pub fn job_url(id: &str, proxy: Option<&Proxy>) -> String {
        let job = serde_json::json!({ "proxy": proxy.map(|p| serde_json::json!({
            "scheme": p.scheme,
            "host": p.host.trim_matches(['[', ']']),
            "port": p.port,
        })) });
        let hash: String = job
            .to_string()
            .bytes()
            .map(|b| format!("%{b:02X}"))
            .collect();
        format!("chrome-extension://{id}/job.html#{hash}")
    }

    /// «режим.own» или «режим.other» из заголовка задания либо адреса записки.
    pub fn read_mode(text: &str) -> Option<(String, bool)> {
        let mut parts = text.split('.');
        let mode = parts.next().filter(|m| !m.is_empty())?;
        Some((mode.to_string(), parts.next() == Some("own")))
    }

    /// Записка служебного расширения среди целей протокола отладки: что в ней.
    pub fn note(json: &str) -> Option<String> {
        if !json.contains("/note.html#") {
            return None;
        }
        let v: serde_json::Value = serde_json::from_str(json).ok()?;
        let url = v["targetInfo"]["url"].as_str()?;
        let (id, rest) = url
            .strip_prefix("chrome-extension://")?
            .split_once("/note.html#")?;
        Some(format!("{id} {rest}"))
    }

    // ---------- имя и пароль прокси ----------

    fn password_file(data: &Path) -> PathBuf {
        data.join("proxy.dat")
    }

    pub fn save_password(data: &Path, password: &str) {
        let file = password_file(data);
        if password.is_empty() {
            let _ = std::fs::remove_file(file);
            return;
        }
        let saved = crate::passwords::seal(password.as_bytes())
            .is_some_and(|sealed| crate::files::write(&file, &sealed).is_ok());
        if !saved {
            eprintln!("[vervalivo] пароль прокси не сохранился");
        }
    }

    pub fn has_password(data: &Path) -> bool {
        password_file(data).is_file()
    }

    /// Свой прокси, пока он включён. Общий с потоками: они запускают `curl`.
    static ROUTE: Mutex<Option<(Proxy, Secret)>> = Mutex::new(None);

    fn route() -> MutexGuard<'static, Option<(Proxy, Secret)>> {
        ROUTE.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_route(data: &Path, proxy: Option<&Proxy>) {
        let new = proxy.map(|p| {
            let mut open = std::fs::read(password_file(data))
                .ok()
                .filter(|_| !p.user.is_empty())
                .and_then(|raw| crate::passwords::unseal(&raw))
                .unwrap_or_default();
            let password = Secret::new(std::str::from_utf8(&open).unwrap_or_default());
            crate::passwords::wipe_bytes(&mut open);
            (p.clone(), password)
        });
        *route() = new;
    }

    /// Запросы самого Vervalivo (`curl`) — тоже через свой прокси, если он включён. Адрес с паролем
    /// — в окружении: командную строку видят все программы.
    pub fn through(command: &mut std::process::Command) {
        if let Some((proxy, password)) = route().as_ref() {
            let url = curl_proxy(proxy, &password.reveal());
            command
                .env("https_proxy", &url)
                .env("http_proxy", &url)
                .env("ALL_PROXY", &url)
                .env("NO_PROXY", "")
                .env("no_proxy", "");
        }
    }

    fn curl_proxy(proxy: &Proxy, password: &str) -> String {
        let code = |text: &str| -> String { text.bytes().map(|b| format!("%{b:02X}")).collect() };
        // socks5h: имя сайта спрашивает прокси, а не этот компьютер
        let scheme = if proxy.scheme == "socks5" {
            "socks5h"
        } else {
            &proxy.scheme
        };
        let login = if proxy.user.is_empty() {
            String::new()
        } else {
            format!("{}:{}@", code(&proxy.user), code(password))
        };
        format!("{scheme}://{login}{}:{}", proxy.host, proxy.port)
    }

    /// Прокси спрашивает имя и пароль — отвечаем сами. Сайту с таким же вопросом — никогда:
    /// адрес вопроса у прокси — адрес самого прокси, и порт тоже должен сойтись.
    pub fn answer_proxy(view: &ICoreWebView2, queue: &Rc<Queue>) {
        let Ok(view) = view.cast::<ICoreWebView2_10>() else {
            return;
        };
        let queue = queue.clone();
        let tries = Cell::new((0u32, Instant::now()));
        let mut token = 0i64;
        let handler =
            BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args| unsafe {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                let route = route();
                {
                    let Some((proxy, password)) = route
                        .as_ref()
                        .filter(|(p, _)| !p.user.is_empty() && is_proxy(&uri, &p.host, p.port))
                    else {
                        return Ok(());
                    };
                    // неверный пароль прокси спрашивает снова и снова
                    let (n, since) = tries.get();
                    let n = if since.elapsed() > Duration::from_secs(10) {
                        0
                    } else {
                        n
                    };
                    tries.set((n + 1, if n == 0 { Instant::now() } else { since }));
                    if n >= 8 {
                        queue.push(Event::VpnRefused);
                        return args.SetCancel(true);
                    }
                    let response = args.Response()?;
                    response.SetUserName(&HSTRING::from(&proxy.user))?;
                    response.SetPassword(&HSTRING::from(&*password.reveal()))
                }
            }));
        unsafe {
            let _ = view.add_BasicAuthenticationRequested(&handler, &mut token);
        }
    }

    fn is_proxy(uri: &str, host: &str, port: u16) -> bool {
        let (scheme, rest) = uri.split_once("://").unwrap_or(("", uri));
        let address = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        // порт по умолчанию движок в адресе не пишет
        let usual = matches!((scheme, port), ("http", 80) | ("https", 443));
        address.eq_ignore_ascii_case(&format!("{host}:{port}"))
            || (usual && address.eq_ignore_ascii_case(host))
    }

    /// Отвечает ли прокси на своём порту. Ждёт до 5 с — звать из потока.
    pub fn alive(host: &str, port: u16) -> bool {
        use std::net::{TcpStream, ToSocketAddrs};
        (host.trim_matches(['[', ']']), port)
            .to_socket_addrs()
            .is_ok_and(|mut all| {
                all.any(|a| TcpStream::connect_timeout(&a, Duration::from_secs(5)).is_ok())
            })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_the_proxy_gets_the_password() {
            assert!(is_proxy("http://p.example:3128", "p.example", 3128));
            assert!(is_proxy("https://P.example:3128/", "p.example", 3128));
            assert!(!is_proxy("https://p.example/", "p.example", 3128));
            // порт по умолчанию движок в адресе не пишет
            assert!(is_proxy("http://p.example", "p.example", 80));
            assert!(is_proxy("https://p.example/", "p.example", 443));
            assert!(!is_proxy("http://p.example/", "p.example", 443));
            assert!(!is_proxy(
                "https://evil.example/p.example:3128",
                "p.example",
                3128
            ));
            assert!(!is_proxy(
                "https://p.example:3128.evil.example/",
                "p.example",
                3128
            ));
        }

        #[test]
        fn notes_and_modes() {
            let note_json =
                r#"{"targetInfo":{"url":"chrome-extension://abc/note.html#pac_script.other.3"}}"#;
            assert_eq!(note(note_json).as_deref(), Some("abc pac_script.other.3"));
            assert_eq!(
                note(r#"{"targetInfo":{"url":"https://a/note.html#x"}}"#),
                None
            );
            assert_eq!(
                read_mode("fixed_servers.own"),
                Some(("fixed_servers".into(), true))
            );
            assert_eq!(read_mode("system.other.2"), Some(("system".into(), false)));
            let (p, _) = crate::vpn::parse("socks5://h:1080", "", "").unwrap();
            assert_eq!(curl_proxy(&p, ""), "socks5h://h:1080");
            let (p, w) = crate::vpn::parse("https://m:p%40@h:443", "", "").unwrap();
            assert_eq!(curl_proxy(&p, &w.unwrap()), "https://%6D:%70%40@h:443");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Option<(String, Option<String>)> {
        parse(text, "http", "")
            .ok()
            .map(|(p, w)| (format!("{}|{}|{}|{}", p.scheme, p.host, p.port, p.user), w))
    }

    #[test]
    fn proxy_addresses() {
        assert_eq!(p("1.2.3.4:8080"), Some(("http|1.2.3.4|8080|".into(), None)));
        assert_eq!(
            p(" socks5://Host.example:1080/ "),
            Some(("socks5|host.example|1080|".into(), None))
        );
        assert_eq!(
            p("https://me:se:cret@h:443"),
            Some(("https|h|443|me".into(), Some("se:cret".into())))
        );
        assert_eq!(
            p("1.2.3.4:8080:me:secret"),
            Some(("http|1.2.3.4|8080|me".into(), Some("secret".into())))
        );
        // «%40» в адресе — это «@»; а «@» в пароле без адреса после него — просто знак
        assert_eq!(
            p("http://me:p%40ss%@h:1"),
            Some(("http|h|1|me".into(), Some("p@ss%".into())))
        );
        assert_eq!(
            p("1.2.3.4:8080:me:p@ss"),
            Some(("http|1.2.3.4|8080|me".into(), Some("p@ss".into())))
        );
        assert_eq!(p("[::1]:8080"), Some(("http|[::1]|8080|".into(), None)));
        for bad in [
            "",
            "host",
            "host:0",
            "host:99999",
            "a b:80",
            "ftp://h:21",
            "h/evil:80",
            "[zz]:80",
        ] {
            assert_eq!(p(bad), None, "{bad}");
        }
        assert_eq!(
            parse("socks5://me:x@h:1080", "http", "").unwrap_err(),
            "vpnSocksAuth"
        );
    }

    #[test]
    fn config_survives_the_file() {
        let c = Config {
            on: true,
            use_proxy: true,
            ext: "akcocjjpkmlniicdeemdceeajlmoabhg".into(),
            proxy: parse("h.example:3128", "https", "me").ok().map(|(p, _)| p),
            quiet: true,
        };
        assert_eq!(Config::from_value(&c.to_value()), c);
        // нечего включать — выключен
        assert_eq!(
            Config::from_value(&json!({ "on": true, "ext": "../x" })),
            Config::default()
        );
        assert_eq!(Config::from_value(&Value::Null), Config::default());
    }
}

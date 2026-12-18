//! Своя страница ошибки вместо страницы WebView2 (с надписью «Microsoft Edge»).
//! Встроенную выключаем (`IsBuiltInErrorPageEnabled`): остаётся пустой документ с тем же
//! адресом — «назад» и «обновить» работают, а в документ рисуем своё.

use webview2_com::Microsoft::Web::WebView2::Win32::*;

/// Заголовок и пояснение по коду ошибки WebView2. `{host}` подставляется.
fn words(status: COREWEBVIEW2_WEB_ERROR_STATUS, ru: bool) -> (&'static str, &'static str) {
    match (status.0, ru) {
        (13, true) => ("Сайт не найден", "Адрес {host} не найден. Проверьте, нет ли опечатки."),
        (13, false) => ("Site not found", "{host} could not be found. Check the address for typos."),
        (11, true) => ("Нет подключения к интернету", "Проверьте сеть, Wi-Fi или кабель."),
        (11, false) => ("No internet connection", "Check your network, Wi-Fi or cable."),
        (7, true) => ("Сайт слишком долго не отвечает", "{host} не ответил вовремя. Попробуйте ещё раз позже."),
        (7, false) => ("The site took too long to respond", "{host} did not respond in time. Try again later."),
        (6 | 9 | 10 | 12, true) => (
            "Сайт не отвечает",
            "{host} не принимает подключение: сайт недоступен или его блокирует сеть.",
        ),
        (6 | 9 | 10 | 12, false) => (
            "The site can't be reached",
            "{host} refused the connection: the site is down or blocked by the network.",
        ),
        (1..=5, true) => (
            "Подключение не защищено",
            "У {host} неправильный сертификат безопасности: кто-то может пытаться украсть ваши данные. Такие сайты Vervalivo не открывает.",
        ),
        (1..=5, false) => (
            "Your connection is not private",
            "{host} has an invalid security certificate: someone may be trying to steal your data. Vervalivo does not open such sites.",
        ),
        // сюда же попадает запрет расширения (`ERR_BLOCKED_BY_CLIENT`): WebView2 его не называет
        (_, true) => (
            "Страница не открылась",
            "Не удалось загрузить {host}. Если другие сайты открываются, этот могло заблокировать расширение, например блокировщик рекламы: проверьте его настройки.",
        ),
        (_, false) => (
            "This page didn't load",
            "{host} could not be loaded. If other sites open, an extension such as an ad blocker may have blocked this one: check its settings.",
        ),
    }
}

/// Адрес в этом компьютере или домашней сети: localhost, `*.localhost`, `*.test`, `*.local`,
/// `*.lan`, `*.home.arpa`, `*.internal`, 127/8, 10/8, 172.16/12, 192.168/16, 169.254/16, `::1`,
/// fc00::/7, fe80::/10 — свой сервер разработки, роутер, NAS. Для них пояснение спокойное, для
/// сайтов из интернета — предупреждение о подмене.
pub fn is_local(url: &str) -> bool {
    let Some(origin) = crate::passwords::origin(url) else {
        return false;
    };
    let rest = origin.split_once("://").map(|(_, r)| r).unwrap_or_default();
    let host = if let Some(v6) = rest.strip_prefix('[') {
        v6.split(']').next().unwrap_or_default()
    } else {
        rest.split(':').next().unwrap_or_default()
    };
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return ip.is_loopback() || ip.is_private() || ip.is_link_local();
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        let first = ip.segments()[0];
        return ip.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80;
    }
    host == "localhost"
        || [
            ".localhost",
            ".test",
            ".local",
            ".lan",
            ".home.arpa",
            ".internal",
        ]
        .iter()
        .any(|s| host.ends_with(s))
}

/// Ошибка сертификата, через которую человек может пройти своей кнопкой (просьба владельца
/// 2026-12-06: и к сайтам из интернета, которым он доверяет). «Отозван» (4) — нет: такой
/// сертификат отозвал сам выпустивший его центр, как и в Chrome.
pub fn can_proceed(status: COREWEBVIEW2_WEB_ERROR_STATUS, url: &str) -> bool {
    matches!(status.0, 1 | 2 | 3 | 5) && crate::passwords::origin(url).is_some()
}

/// Показывать ли свою страницу: отмена (ушли со страницы, «стоп») — не ошибка.
pub fn shown(status: COREWEBVIEW2_WEB_ERROR_STATUS) -> bool {
    status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED
}

/// Скрипт, который рисует страницу ошибки вместо служебной страницы сбоя Chromium. Только когда
/// сайт не ответил: у ответа с кодом (404, 401 с проверкой от ботов) своя страница сайта.
pub fn script(status: COREWEBVIEW2_WEB_ERROR_STATUS, url: &str, ru: bool) -> String {
    let host = url
        .split_once("://")
        .map(|(_, r)| r.split(['/', '?', '#']).next().unwrap_or(r))
        .unwrap_or(url);
    let (title, text) = words(status, ru);
    let can = can_proceed(status, url);
    let local = can && is_local(url);
    let text = match (local, can, ru) {
        (true, _, true) => "У {host} неправильный сертификат безопасности. Это адрес этого компьютера или домашней сети: если это ваш сервер (разработка, роутер, NAS), можно перейти.",
        (true, _, false) => "{host} has an invalid security certificate. It is an address on this computer or your home network: if it is your own server (development, router, NAS), you can go on.",
        (false, true, true) => "У {host} неправильный сертификат безопасности: кто-то может выдавать себя за этот сайт, чтобы украсть пароли, сообщения или данные карты. Переходите, только если точно знаете, почему так, и доверяете сайту. Пароли Vervalivo там не подставит.",
        (false, true, false) => "{host} has an invalid security certificate: someone may be pretending to be this site to steal passwords, messages or card details. Go on only if you know why this happens and trust the site. Vervalivo will not fill passwords there.",
        _ => text,
    };
    let proceed = match (can, local, ru) {
        (false, _, _) => "",
        (true, true, true) => "Всё равно перейти",
        (true, true, false) => "Go on anyway",
        (true, false, true) => "Всё равно перейти (небезопасно)",
        (true, false, false) => "Go on anyway (unsafe)",
    };
    let data = serde_json::json!({
        "proceed": proceed,
        "title": title,
        "text": text.replace("{host}", host),
        "url": url,
        "reload": if ru { "Обновить" } else { "Reload" },
        "code": format!("WebView2 {}", status.0),
        "status": status.0,
        "lang": if ru { "ru" } else { "en" },
    });
    format!("({})({data});", PAGE)
}

/// Сама страница: только текст через textContent, ничего из адреса не попадает в разметку.
/// Рисунок — «тарелка без сигнала» (выбран 2026-12-01 из 16 в `docs/error-screen.html`):
/// дуги мерцают одной прозрачностью, без нагрузки на процессор.
const PAGE: &str = r#"(d) => {
  const DISH = "<svg viewBox='0 0 220 140' aria-hidden='true'>" +
    "<g fill='#e6e9f2'><circle cx='14' cy='16' r='1' class='b'/><circle cx='196' cy='12' r='1.2' class='b b2'/>" +
    "<circle cx='60' cy='8' r='.9' class='b b3'/><circle cx='168' cy='40' r='.8' class='b'/></g>" +
    "<path d='M60 128 L84 92 L108 128' stroke='#46527e' stroke-width='5' fill='none' stroke-linecap='round'/>" +
    "<path d='M46 60 A46 46 0 0 0 112 112 Z' fill='#2b3557' stroke='#46527e' stroke-width='2'/>" +
    "<path d='M79 86 L108 58' stroke='#8a93ad' stroke-width='3'/><circle cx='110' cy='56' r='5' fill='#f2a65a'/>" +
    "<g fill='none' stroke='#8a93ad' stroke-width='3' stroke-linecap='round'>" +
    "<path d='M124 46 A18 18 0 0 1 124 70' class='b'/><path d='M136 36 A32 32 0 0 1 136 80' class='b b2' opacity='.6'/>" +
    "<path d='M148 26 A46 46 0 0 1 148 90' class='b b3' opacity='.3'/></g>" +
    "<path d='M176 40 l14 14 M190 40 l-14 14' stroke='#f2a65a' stroke-width='3' stroke-linecap='round'/></svg>";
  // рисуем только вместо служебной страницы сбоя Chromium: у неё непрозрачный источник ("null").
  // Иначе во вкладке живой сайт: переход оборвали, или пока скрипт дошёл, открылась уже следующая
  // страница — document.open() стёр бы её и оборвал начатые ею переходы (ggsel, 2026-12-18)
  if (self.origin !== "null") return;
  // уже нарисована: через секунду приходит второй сбой «связь оборвана». Он уточняет только
  // «неизвестно» (0), известную причину («сайт не найден») не подменяет
  const was = document.documentElement.dataset.vz;
  if (was && was !== "0") return;
  try { document.createElement("div").innerHTML = ""; } catch (e) { return; }
  document.open();
  document.write("<!doctype html><html><head><meta charset='utf-8'><title></title><style>" +
    "html,body{margin:0;height:100%;background:#0e1322;color:#e6e9f2;font:15px 'Segoe UI',sans-serif}" +
    "main{max-width:560px;margin:0 auto;padding:14vh 24px 0;text-align:center}" +
    "svg{width:220px;height:140px;margin:0 auto 22px;display:block;overflow:visible}" +
    ".b{animation:b 2.4s ease-in-out infinite}.b2{animation-delay:.8s}.b3{animation-delay:1.6s}" +
    "@keyframes b{0%,100%{opacity:.15}50%{opacity:1}}" +
    "h1{font:600 26px Bahnschrift,'Segoe UI',sans-serif;margin:0 0 12px}" +
    "p{color:#8a93ad;line-height:1.5;margin:0 0 8px}" +
    ".url{font:13px Consolas,monospace;color:#8a93ad;overflow-wrap:anywhere;margin:16px 0 24px}" +
    "button{height:36px;padding:0 18px;border-radius:8px;border:1px solid #f2a65a;background:transparent;color:#f2a65a;font:inherit;cursor:pointer}" +
    "button:hover{background:#222b47}.code{color:#26304d;font-size:12px;margin-top:40px}" +
    "</style></head><body><main>" + DISH + "<h1></h1><p class='text'></p><div class='url'></div><button></button> <button class='go' hidden></button><div class='code'></div></main></body></html>");
  document.close();
  document.documentElement.lang = d.lang;
  document.documentElement.dataset.vz = d.status;
  document.title = d.title;
  document.querySelector("h1").textContent = d.title;
  document.querySelector(".text").textContent = d.text;
  document.querySelector(".url").textContent = d.url;
  const b = document.querySelector("button");
  b.textContent = d.reload;
  b.onclick = () => location.reload();
  // своя кнопка браузера, только для адресов этого компьютера и домашней сети
  const go = document.querySelector(".go");
  if (d.proceed && window.chrome && window.chrome.webview) {
    go.textContent = d.proceed;
    go.hidden = false;
    go.onclick = () => window.chrome.webview.postMessage({ vzCertProceed: true });
  }
  document.querySelector(".code").textContent = d.code;
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        let s = script(
            COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED,
            "https://nope.invalid/a?b",
            true,
        );
        assert!(s.contains("nope.invalid не найден"));
        assert!(!shown(COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED));
        // адрес с кавычками и тегами попадает только в данные JSON
        let s = script(
            COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN,
            "https://x/\"</script><b>",
            false,
        );
        assert!(s.contains(r#"\"</script><b>"#));
        // живой сайт не затираем: рисуем только вместо страницы сбоя Chromium
        assert!(s.contains(r#"if (self.origin !== "null") return;"#));
    }

    #[test]
    fn only_local_addresses_may_skip_a_certificate_error() {
        for url in [
            "https://localhost:8443/",
            "https://app.localhost/",
            "https://127.0.0.1:3000/x",
            "https://192.168.1.1/",
            "https://10.0.0.5/",
            "https://172.20.0.1/",
            "https://[::1]:8443/",
            "https://nas.local/",
            "https://router.lan/",
        ] {
            assert!(is_local(url), "{url}");
        }
        for url in [
            "https://example.com/",
            "https://8.8.8.8/",
            "https://172.32.0.1/",
            "https://localhost.evil.com/",
            "https://[2001:db8::1]/",
            "http://localhost/",
            "file:///C:/x",
        ] {
            assert!(!is_local(url) || url.starts_with("http://"), "{url}");
        }
        // сертификат: «неверный» — можно везде, «отозван» — нет; у сайта из интернета —
        // предупреждение и «небезопасно» на кнопке
        let invalid = COREWEBVIEW2_WEB_ERROR_STATUS(5);
        assert!(can_proceed(invalid, "https://localhost:8443/"));
        assert!(can_proceed(invalid, "https://example.com/"));
        assert!(!can_proceed(
            COREWEBVIEW2_WEB_ERROR_STATUS(4),
            "https://localhost:8443/"
        ));
        assert!(!can_proceed(
            COREWEBVIEW2_WEB_ERROR_STATUS(13),
            "https://example.com/"
        ));
        let local = script(invalid, "https://localhost:8443/", true);
        assert!(local.contains("Всё равно перейти\"") && local.contains("домашней сети"));
        let public = script(invalid, "https://example.com/", true);
        assert!(public.contains("(небезопасно)") && public.contains("украсть"));
    }
}

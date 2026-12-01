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
        (_, true) => ("Страница не открылась", "Не удалось загрузить {host}."),
        (_, false) => ("This page didn't load", "{host} could not be loaded."),
    }
}

/// Показывать ли свою страницу: отмена (ушли со страницы, «стоп») — не ошибка.
pub fn shown(status: COREWEBVIEW2_WEB_ERROR_STATUS) -> bool {
    status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED
}

/// Скрипт, который рисует страницу ошибки в пустой документ.
pub fn script(status: COREWEBVIEW2_WEB_ERROR_STATUS, url: &str, ru: bool) -> String {
    let host = url
        .split_once("://")
        .map(|(_, r)| r.split(['/', '?', '#']).next().unwrap_or(r))
        .unwrap_or(url);
    let (title, text) = words(status, ru);
    let data = serde_json::json!({
        "title": title,
        "text": text.replace("{host}", host),
        "url": url,
        "reload": if ru { "Обновить" } else { "Reload" },
        "code": status.0,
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
    "</style></head><body><main>" + DISH + "<h1></h1><p class='text'></p><div class='url'></div><button></button><div class='code'></div></main></body></html>");
  document.close();
  document.documentElement.lang = d.lang;
  document.title = d.title;
  document.querySelector("h1").textContent = d.title;
  document.querySelector(".text").textContent = d.text;
  document.querySelector(".url").textContent = d.url;
  const b = document.querySelector("button");
  b.textContent = d.reload;
  b.onclick = () => location.reload();
  document.querySelector(".code").textContent = "WebView2 " + d.code;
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
    }
}

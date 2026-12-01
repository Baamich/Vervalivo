//! Что человек ввёл в адресную строку: адрес сайта или поисковый запрос.

/// Поиск по умолчанию, если на первом запуске ничего не выбрали.
#[cfg(test)]
const SEARCH: &str = "https://www.google.com/search?q=";

/// Схемы, которые открываем как есть. `javascript:` и прочие из строки не запускаем — это поиск.
const SCHEMES: [&str; 5] = ["http://", "https://", "file:///", "about:", "vervalivo://"];

/// Превращает ввод в адрес для перехода. `engine` — начало адреса поиска, запрос дописывается.
/// Пустой ввод — `None`.
pub fn resolve(input: &str, engine: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    Some(direct(text).unwrap_or_else(|| search(text, engine)))
}

/// Ввод уйдёт в поиск, а не откроется как адрес.
pub fn is_search(input: &str) -> bool {
    let text = input.trim();
    !text.is_empty() && direct(text).is_none()
}

/// Адрес, если ввод на него похож.
fn direct(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    if SCHEMES.iter().any(|s| lower.starts_with(s)) {
        return Some(text.to_string());
    }
    if text.contains(char::is_whitespace) {
        return None;
    }
    let host = lower
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit_once(':')
        .filter(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
        .map_or(
            lower.split(['/', '?', '#']).next().unwrap_or_default(),
            |(h, _)| h,
        );
    if host == "localhost" || is_ipv4(host) {
        return Some(format!("http://{text}"));
    }
    if is_domain(host) {
        return Some(format!("https://{text}"));
    }
    None
}

/// Перевод выделенного текста в Google Переводчике на язык `to` («ru», «en»).
pub fn translate_text(text: &str, to: &str) -> String {
    search(
        text,
        &format!("https://translate.google.com/?sl=auto&tl={to}&op=translate&text="),
    )
}

/// Адрес поиска: запрос — на место `%s` (свой поисковик) или в конец.
pub fn search(query: &str, engine: &str) -> String {
    let mut encoded = String::new();
    for b in query.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(b as char)
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    if engine.contains("%s") {
        engine.replacen("%s", &encoded, 1)
    } else {
        format!("{engine}{encoded}")
    }
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<_> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok())
}

/// Похоже на домен: есть точка, части не пустые, зона — хотя бы две буквы (в том числе «рф»).
fn is_domain(host: &str) -> bool {
    let Some((name, zone)) = host.rsplit_once('.') else {
        return false;
    };
    !name.is_empty()
        && name
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '-'))
        && zone.chars().count() >= 2
        && zone.chars().all(char::is_alphabetic)
}

#[cfg(test)]
mod tests {
    use super::{is_search, resolve, SEARCH};

    #[test]
    fn addresses() {
        assert_eq!(
            resolve("example.com", SEARCH).unwrap(),
            "https://example.com"
        );
        assert_eq!(
            resolve("  example.com/a?b=1  ", SEARCH).unwrap(),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            resolve("http://example.com", SEARCH).unwrap(),
            "http://example.com"
        );
        assert_eq!(
            resolve("sub.example.co.uk:8443/x", SEARCH).unwrap(),
            "https://sub.example.co.uk:8443/x"
        );
        assert_eq!(
            resolve("localhost:3000", SEARCH).unwrap(),
            "http://localhost:3000"
        );
        assert_eq!(
            resolve("192.168.0.1", SEARCH).unwrap(),
            "http://192.168.0.1"
        );
        assert_eq!(resolve("пример.рф", SEARCH).unwrap(), "https://пример.рф");
        assert_eq!(resolve("about:blank", SEARCH).unwrap(), "about:blank");
        assert_eq!(
            resolve("vervalivo://history", SEARCH).unwrap(),
            "vervalivo://history"
        );
    }

    #[test]
    fn kinds() {
        assert!(is_search("rust lang"));
        assert!(!is_search("example.com"));
        assert!(!is_search(""));
        assert_eq!(
            resolve("погода", "https://yandex.ru/search/?text=").unwrap(),
            "https://yandex.ru/search/?text=%D0%BF%D0%BE%D0%B3%D0%BE%D0%B4%D0%B0"
        );
    }

    #[test]
    fn searches() {
        assert_eq!(resolve("", SEARCH).as_deref(), None);
        assert_eq!(
            resolve("rust lang", SEARCH).unwrap(),
            "https://www.google.com/search?q=rust+lang"
        );
        assert_eq!(
            resolve("hello", SEARCH).unwrap(),
            "https://www.google.com/search?q=hello"
        );
        assert_eq!(
            resolve("1.5", SEARCH).unwrap(),
            "https://www.google.com/search?q=1.5"
        );
        assert_eq!(
            resolve("javascript:alert(1)", SEARCH).unwrap(),
            "https://www.google.com/search?q=javascript%3Aalert%281%29"
        );
        assert_eq!(
            resolve("погода", SEARCH).unwrap(),
            "https://www.google.com/search?q=%D0%BF%D0%BE%D0%B3%D0%BE%D0%B4%D0%B0"
        );
    }
}

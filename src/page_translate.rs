//! Перевод страницы на месте, как в Chrome: текст страницы уходит в Google Переводчик
//! (`translate.googleapis.com`, тот же, что у боковой панели перевода), перевод встаёт в ту же
//! страницу. Раньше страница открывалась через прокси Google (`*.translate.goog`): долго, сайт
//! грузился с чужого адреса, а на страницах с формами Google показывал своё окно-предупреждение.
//! Повторное «Перевести страницу» возвращает оригинал.

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Строк и знаков в одном запросе: больше Google не принимает.
const BATCH_ITEMS: usize = 100;
const BATCH_CHARS: usize = 4500;
/// Запросов сразу: большая страница (120 тысяч знаков) по одному переводилась 12 с.
const PARALLEL: usize = 4;

/// Собрать текст страницы. Если она уже переведена — вернуть оригинал и ответить `restored`.
/// Ответ: `{"texts": [...]}` (последняя строка — заголовок вкладки) или `{"restored": true}`.
pub const COLLECT: &str = r#"(() => {
  const st = window.__vzTr;
  if (st && st.on) {
    st.nodes.forEach((n, i) => { if (n.isConnected) n.nodeValue = st.orig[i]; });
    document.title = st.title;
    st.on = false;
    return { restored: true };
  }
  const skip = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "CODE", "PRE", "TEXTAREA", "SVG", "MATH", "KBD", "SAMP", "VAR", "TEMPLATE"]);
  const ok = (n) => {
    if (!/\p{L}/u.test(n.nodeValue || "")) return NodeFilter.FILTER_REJECT;
    for (let e = n.parentElement; e; e = e.parentElement) {
      if (skip.has(e.tagName) || e.isContentEditable || e.getAttribute("translate") === "no" || e.classList.contains("notranslate")) {
        return NodeFilter.FILTER_REJECT;
      }
    }
    return NodeFilter.FILTER_ACCEPT;
  };
  const root = document.body || document.documentElement;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, { acceptNode: ok });
  const nodes = [];
  let total = 0;
  for (let n; (n = walker.nextNode()) && nodes.length < 4000 && total < 200000;) {
    nodes.push(n);
    total += n.nodeValue.length;
  }
  window.__vzTr = { nodes, orig: nodes.map((n) => n.nodeValue), title: document.title, on: false };
  return { texts: [...nodes.map((n) => n.nodeValue.trim()), document.title] };
})()"#;

/// Поставить перевод на место текста; пробелы по краям — как были.
pub fn apply_script(translated: &[String]) -> String {
    let list = serde_json::to_string(translated).unwrap_or_else(|_| "[]".into());
    format!(
        r#"((tr) => {{
  const st = window.__vzTr;
  if (!st || st.on) return;
  st.nodes.forEach((n, i) => {{
    const t = tr[i];
    if (!t || !n.isConnected) return;
    const v = st.orig[i];
    n.nodeValue = v.match(/^\s*/)[0] + t + v.match(/\s*$/)[0];
  }});
  if (tr[st.nodes.length]) document.title = tr[st.nodes.length];
  st.on = true;
}})({list})"#
    )
}

/// Ответ `COLLECT`: строки для перевода или `None`, если страница вернулась к оригиналу.
pub fn texts_of(json: &str) -> Option<Vec<String>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v["texts"].as_array().map(|a| {
        a.iter()
            .map(|t| t.as_str().unwrap_or_default().to_string())
            .collect()
    })
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Ответ Google: `[["перевод","en"], …]`, при одной строке — `["перевод","en"]` или `"перевод"`.
pub fn parse(json: &str, count: usize) -> Option<Vec<String>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let text = |x: &serde_json::Value| {
        x.as_str()
            .or_else(|| x.get(0).and_then(|y| y.as_str()))
            .map(str::to_string)
    };
    let list: Vec<String> = match &v {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Array(a) if count == 1 && a.first().is_some_and(|x| x.is_string()) => {
            vec![text(&v)?]
        }
        serde_json::Value::Array(a) => a.iter().map(text).collect::<Option<_>>()?,
        _ => return None,
    };
    (list.len() == count).then_some(list)
}

fn ask(batch: &[&str], to: &str) -> Result<Vec<String>, String> {
    let body = batch
        .iter()
        .map(|t| format!("q={}", encode(t)))
        .collect::<Vec<_>>()
        .join("&");
    let url = format!("https://translate.googleapis.com/translate_a/t?client=gtx&sl=auto&tl={to}");
    let mut command = Command::new("curl.exe");
    crate::vpn::through(&mut command);
    let mut child = command
        .args([
            "-sSf",
            "--max-time",
            "30",
            "--proto",
            "=https",
            "-X",
            "POST",
        ])
        .args([
            "-H",
            "Content-Type: application/x-www-form-urlencoded;charset=UTF-8",
        ])
        .args(["--data-binary", "@-", "--", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body.as_bytes())
            .map_err(|e| format!("curl: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err("переводчик не ответил".into());
    }
    parse(&String::from_utf8_lossy(&out.stdout), batch.len())
        .ok_or_else(|| "переводчик ответил не так".into())
}

/// Перевести строки на `to` («ru», «en»). Одинаковые строки — один раз, пустые не отправляем.
/// Кусок не перевёлся и со второго раза — его строки пустые: на странице останется оригинал.
/// Долго (сеть): только в своём потоке.
pub fn translate(texts: &[String], to: &str) -> Result<Vec<String>, String> {
    translate_with(texts, |batch| ask(batch, to))
}

fn translate_with(
    texts: &[String],
    ask: impl Fn(&[&str]) -> Result<Vec<String>, String> + Sync,
) -> Result<Vec<String>, String> {
    let mut place = std::collections::HashMap::new();
    let mut unique: Vec<&str> = Vec::new();
    for t in texts.iter().filter(|t| !t.is_empty()) {
        place.entry(t.as_str()).or_insert_with(|| {
            unique.push(t);
            unique.len() - 1
        });
    }
    let batches = batches(&unique);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(vec![String::new(); unique.len()]);
    let failed = std::sync::Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..PARALLEL.min(batches.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(range) = batches.get(i) else { return };
                let batch = &unique[range.clone()];
                match ask(batch).or_else(|_| ask(batch)) {
                    Ok(list) => {
                        let mut done = done.lock().unwrap_or_else(|e| e.into_inner());
                        for (at, text) in range.clone().zip(list) {
                            done[at] = text;
                        }
                    }
                    Err(e) => *failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(e),
                }
            });
        }
    });
    let done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    // не перевелось совсем ничего — ошибка, а не «перевод готов»
    if let Some(e) = failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        if done.iter().all(String::is_empty) {
            return Err(e);
        }
        eprintln!("[vervalivo] перевод страницы: часть осталась как была: {e}");
    }
    Ok(texts
        .iter()
        .map(|t| {
            place
                .get(t.as_str())
                .map(|i| done[*i].clone())
                .unwrap_or_default()
        })
        .collect())
}

/// Строки кусками, какие принимает Google.
fn batches(unique: &[&str]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < unique.len() {
        let mut end = start;
        let mut chars = 0;
        while end < unique.len() && end - start < BATCH_ITEMS {
            let len = unique[end].chars().count();
            if end > start && chars + len > BATCH_CHARS {
                break;
            }
            chars += len;
            end += 1;
        }
        out.push(start..end);
        start = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bad_piece_does_not_cancel_the_page() {
        let texts: Vec<String> = (0..450)
            .map(|i| format!("text {}", i % 440))
            .chain([String::new()])
            .collect();
        let up = |b: &[&str]| Ok(b.iter().map(|t| t.to_uppercase()).collect::<Vec<_>>());
        // порядок и повторы на месте, пустая — пустая
        let all = translate_with(&texts, up).unwrap();
        assert!(all.iter().zip(&texts).all(|(a, b)| *a == b.to_uppercase()));
        // кусок с «text 150» не переводится никогда: пустой только он
        let some = translate_with(&texts, |b| {
            if b.contains(&"text 150") {
                return Err("нет".into());
            }
            up(b)
        })
        .unwrap();
        assert_eq!(some[0], "TEXT 0");
        assert_eq!(some[150], "");
        assert_eq!(some[439], "TEXT 439");
        assert!(translate_with(&texts, |_| Err("нет".into())).is_err());
    }

    #[test]
    fn answers_of_every_shape() {
        assert_eq!(
            parse(r#"[["Привет","en"],["Мир","en"]]"#, 2),
            Some(vec!["Привет".to_string(), "Мир".to_string()])
        );
        assert_eq!(parse(r#"["Привет","en"]"#, 1), Some(vec!["Привет".into()]));
        assert_eq!(parse(r#""Привет""#, 1), Some(vec!["Привет".into()]));
        assert_eq!(
            parse(r#"["Привет","Мир"]"#, 2),
            Some(vec!["Привет".into(), "Мир".into()])
        );
        // не столько, сколько спрашивали, — не наш ответ
        assert_eq!(parse(r#"[["Привет","en"]]"#, 2), None);
        assert_eq!(parse("<html>", 1), None);
    }

    #[test]
    fn collect_answer_and_apply() {
        assert_eq!(
            texts_of(r#"{"texts":["Hello","Title"]}"#),
            Some(vec!["Hello".into(), "Title".into()])
        );
        assert_eq!(texts_of(r#"{"restored":true}"#), None);
        let s = apply_script(&["Привет".into(), "</script>\"".into()]);
        assert!(s.contains(r#"["Привет","</script>\""]"#));
        assert_eq!(encode("a b/я"), "a%20b%2F%D1%8F");
    }

    /// Настоящий переводчик (сеть): `cargo test -- --ignored real_translation`
    #[test]
    #[ignore]
    fn real_translation() {
        let texts = vec![
            "What should I do next?".to_string(),
            String::new(),
            "Technical information".to_string(),
            "What should I do next?".to_string(),
        ];
        let out = translate(&texts, "ru").unwrap();
        assert_eq!(out.len(), 4);
        assert!(out[0].chars().any(|c| ('а'..='я').contains(&c)), "{out:?}");
        assert_eq!(out[1], "");
        assert_eq!(out[0], out[3]);
    }
}

//! Контекстное меню страницы: берём меню WebView2 (копировать, вставить, сохранить картинку
//! уже работают) и правим его под браузер со вкладками: свои пункты, без лишнего.

use std::cell::RefCell;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{take_pwstr, CustomItemSelectedEventHandler};
use windows::core::{Result as WinResult, BOOL, HSTRING, PWSTR};

use crate::browser::{Event, Queue};

/// Что выбрали в нашем пункте меню.
#[derive(Debug)]
pub enum Pick {
    /// Открыть адрес во вкладке рядом. `true` — сразу перейти на неё.
    Open(String, bool),
    /// Найти выделенное поисковиком из настроек.
    Search(String),
    /// Перевести выделенное (панель перевода справа).
    Translate(String),
    /// Перевести страницу целиком.
    TranslatePage,
    ViewSource,
    DevTools,
    ExitFullscreen,
}

/// Что нужно меню из настроек: язык подписей и имя поисковика.
#[derive(Default)]
pub struct Words {
    pub ru: bool,
    pub engine: String,
    /// Окно во весь экран: в меню «Выйти из полноэкранного режима».
    pub fullscreen: bool,
}

/// Пункты WebView2, которых в браузере со вкладками быть не должно:
/// «в новом окне» (у нас — во вкладке, свой пункт), «поделиться», веб-снимок Edge,
/// «Проверить» и «Другие инструменты» (у нас — «Инструменты разработчика»).
const REMOVE: [&str; 6] = [
    "openLinkInNewWindow",
    "share",
    "webCapture",
    "openLinkInProfile",
    "inspectElement",
    "moreTools",
];

fn word(ru: bool, key: &str) -> &'static str {
    match (key, ru) {
        ("openLink", true) => "Открыть ссылку в новой вкладке",
        ("openLink", false) => "Open link in new tab",
        ("openImage", true) => "Открыть картинку в новой вкладке",
        ("openImage", false) => "Open image in new tab",
        ("search", true) => "Найти «{q}» в {e}",
        ("translate", true) => "Перевести «{q}»",
        ("translate", false) => "Translate “{q}”",
        ("search", false) => "Search {e} for “{q}”",
        ("translatePage", true) => "Перевести страницу",
        ("translatePage", false) => "Translate page",
        ("source", true) => "Исходный код страницы (Ctrl+U)",
        ("source", false) => "View page source (Ctrl+U)",
        ("devtools", true) => "Инструменты разработчика (F12)",
        ("devtools", false) => "Developer tools (F12)",
        ("exitFull", true) => "Выйти из полноэкранного режима (Esc)",
        ("exitFull", false) => "Exit full screen (Esc)",
        _ => "",
    }
}

unsafe fn has_link_or_selection(target: &ICoreWebView2ContextMenuTarget) -> bool {
    flag(|b| target.HasLinkUri(b)) || flag(|b| target.HasSelection(b))
}

/// Выделенное для подписи пункта: одна строка, не длиннее 32 знаков.
pub fn short(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 32 {
        let cut: String = line.chars().take(31).collect();
        format!("{}…", cut.trim_end())
    } else {
        line
    }
}

unsafe fn text(get: impl FnOnce(*mut PWSTR) -> WinResult<()>) -> String {
    let mut p = PWSTR::null();
    if get(&mut p).is_err() {
        return String::new();
    }
    take_pwstr(p)
}

unsafe fn flag(get: impl FnOnce(*mut BOOL) -> WinResult<()>) -> bool {
    let mut b = BOOL(0);
    get(&mut b).is_ok() && b.as_bool()
}

unsafe fn names(items: &ICoreWebView2ContextMenuItemCollection) -> Vec<String> {
    let mut count = 0u32;
    let _ = items.Count(&mut count);
    (0..count)
        .map(|i| {
            items
                .GetValueAtIndex(i)
                .map(|item| text(|p| item.Name(p)))
                .unwrap_or_default()
        })
        .collect()
}

/// Свой пункт меню: по выбору кладёт `Pick` в очередь.
unsafe fn item(
    env: &ICoreWebView2Environment9,
    label: &str,
    tab: u32,
    queue: &Rc<Queue>,
    pick: impl Fn() -> Pick + 'static,
) -> WinResult<ICoreWebView2ContextMenuItem> {
    let item = env.CreateContextMenuItem(
        &HSTRING::from(label),
        None,
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
    )?;
    let q = queue.clone();
    let mut token = 0i64;
    item.add_CustomItemSelected(
        &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
            q.push(Event::Menu(tab, pick()));
            Ok(())
        })),
        &mut token,
    )?;
    Ok(item)
}

/// Поправить меню перед показом.
pub unsafe fn adjust(
    tab: u32,
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    env: &ICoreWebView2Environment9,
    queue: &Rc<Queue>,
    words: &Rc<RefCell<Words>>,
) -> WinResult<()> {
    let target = args.ContextMenuTarget()?;
    let items = args.MenuItems()?;
    let words = words.borrow();
    let ru = words.ru;
    #[cfg(debug_assertions)]
    eprintln!("[vervalivo] меню: {:?}", names(&items));

    let link = flag(|b| target.HasLinkUri(b))
        .then(|| text(|p| target.LinkUri(p)))
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
    let mut kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
    let _ = target.Kind(&mut kind);
    let image = (kind == COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE)
        .then(|| text(|p| target.SourceUri(p)))
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
    let selection = flag(|b| target.HasSelection(b))
        .then(|| text(|p| target.SelectionText(p)))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    // «в новом окне» меняем на «в новой вкладке» на том же месте
    let current = names(&items);
    let link_at = current.iter().position(|n| n == "openLinkInNewWindow");
    for (i, name) in current.iter().enumerate().rev() {
        if REMOVE.contains(&name.as_str()) {
            let _ = items.RemoveValueAtIndex(i as u32);
        }
    }
    if let Some(url) = link {
        let at = link_at.unwrap_or(0) as u32;
        let open = item(env, word(ru, "openLink"), tab, queue, move || {
            Pick::Open(url.clone(), false)
        })?;
        items.InsertValueAtIndex(at, &open)?;
    }
    if let Some(url) = image {
        let current = names(&items);
        let at = current
            .iter()
            .position(|n| n == "copyImageLocation")
            .or_else(|| current.iter().position(|n| n == "saveImageAs"))
            .map_or(current.len(), |i| i + 1);
        let open = item(env, word(ru, "openImage"), tab, queue, move || {
            Pick::Open(url.clone(), false)
        })?;
        items.InsertValueAtIndex(at as u32, &open)?;
    }
    if let Some(query) = selection {
        let label = word(ru, "search")
            .replace("{q}", &short(&query))
            .replace("{e}", &words.engine);
        let current = names(&items);
        let at = current
            .iter()
            .position(|n| n == "copy")
            .map_or(0, |i| i + 1);
        let text = query.clone();
        let search = item(env, &label, tab, queue, move || Pick::Search(query.clone()))?;
        items.InsertValueAtIndex(at as u32, &search)?;
        let label = word(ru, "translate").replace("{q}", &short(&text));
        let translate = item(env, &label, tab, queue, move || {
            Pick::Translate(text.clone())
        })?;
        items.InsertValueAtIndex(at as u32 + 1, &translate)?;
    }
    // во весь экран — выход первым пунктом
    if words.fullscreen {
        let exit = item(env, word(ru, "exitFull"), tab, queue, || {
            Pick::ExitFullscreen
        })?;
        items.InsertValueAtIndex(0, &exit)?;
    }
    // пустое место страницы: перевести, исходный код; везде — инструменты разработчика
    let page =
        kind == COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_PAGE && !has_link_or_selection(&target);
    let mut count = 0u32;
    let _ = items.Count(&mut count);
    let sep = env.CreateContextMenuItem(
        &HSTRING::new(),
        None,
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR,
    )?;
    items.InsertValueAtIndex(count, &sep)?;
    let mut at = count + 1;
    if page {
        let translate = item(env, word(ru, "translatePage"), tab, queue, || {
            Pick::TranslatePage
        })?;
        items.InsertValueAtIndex(at, &translate)?;
        let source = item(env, word(ru, "source"), tab, queue, || Pick::ViewSource)?;
        items.InsertValueAtIndex(at + 1, &source)?;
        at += 2;
    }
    let devtools = item(env, word(ru, "devtools"), tab, queue, || Pick::DevTools)?;
    items.InsertValueAtIndex(at, &devtools)?;
    #[cfg(debug_assertions)]
    eprintln!("[vervalivo] меню после правки: {:?}", names(&items));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_labels() {
        assert_eq!(short("  два\n слова "), "два слова");
        let long = "а".repeat(40);
        assert_eq!(short(&long).chars().count(), 32);
        assert!(short(&long).ends_with('…'));
    }
}

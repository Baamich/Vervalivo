//! Linux и macOS. WebView2 там нет: страницы показывает движок системы — WebKitGTK и WKWebView —
//! через wry, окно — tao. Устроено как на Windows: панель `ui/chrome.html` сверху, под ней
//! вкладки, по своему веб-виду на каждую. Панель — полоса над страницей; меню и подсказки
//! растягивают её на всё окно с прозрачным фоном (страница видна под ними), потом обратно.
//! Всё через очередь событий tao: обработчики wry только шлют `Msg`.

mod bridge;
mod single;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Fullscreen, Theme, Window, WindowBuilder};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::http::{Request, Response};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

use crate::bookmarks::{self, Bookmarks};
use crate::history::{self, History};
use crate::keys::{self, Action, Mods};
use crate::settings::{Settings, ENGINES};
use crate::{address, pages, profiles, session, themes};

/// Высота панели: полоса вкладок и строка адреса (как `BAR_HEIGHT` на Windows), и панель закладок.
const BAR_HEIGHT: f64 = 64.0;
const MARKS_HEIGHT: f64 = 26.0;
/// Вкладка без звука, невидимая столько минут, выгружается (настройка `discard_minutes`).
const TICK: Duration = Duration::from_secs(30);
/// Больше закрытых вкладок для Ctrl+Shift+T не храним.
const CLOSED_LIMIT: usize = 25;

const MAC: bool = cfg!(target_os = "macos");

/// События для цикла tao: от веб-видов, потоков и второго запуска.
pub enum Msg {
    /// Сообщение панели (JSON).
    Panel(String),
    /// Вкладка: адрес страницы, тело сообщения нашего скрипта (секрет ещё не проверен).
    Page(u32, String, String),
    /// Загрузка началась (`true`) или кончилась, адрес.
    Load(u32, bool, String),
    Title(u32, String),
    /// Ссылка в новое окно, которую открываем вкладкой (macOS).
    OpenTab(u32, String),
    /// Веб-вид для `window.open` уже создан (Linux): забрать его вкладкой.
    Adopt(u32),
    DownloadStarted(String, PathBuf),
    DownloadDone(String, Option<PathBuf>, bool),
    /// Второй запуск или ссылка от системы.
    Open(Vec<String>),
    Tick,
    /// Пункт строки меню macOS (его id).
    Menu(String),
    /// Значок плитки скачан: плитка, адрес, `data:`.
    TileIcon(u32, String, Option<String>),
}

/// Что разделяют обработчики веб-видов и браузер.
struct Ctx {
    proxy: EventLoopProxy<Msg>,
    token: String,
    tab_js: String,
    next_id: Cell<u32>,
    context: RefCell<WebContext>,
    panel_html: Arc<String>,
    /// Веб-виды `window.open`, ещё не ставшие вкладками.
    adopted: RefCell<Vec<(u32, WebView, Rc<Nav>)>>,
    downloads_dir: RefCell<PathBuf>,
    /// Linux: страницы — в `pages`, панель — в своём слое `GtkOverlay` над ними (`panel_layer`):
    /// панель всегда сверху, переставлять виджеты не нужно (перестановка сбрасывала фокус).
    #[cfg(target_os = "linux")]
    pages: gtk::Fixed,
    #[cfg(target_os = "linux")]
    panel_layer: gtk::Fixed,
}

/// Куда вкладке можно: на свои страницы — только нашим переходом или с нашей же страницы.
#[derive(Default)]
struct Nav {
    allow: Cell<bool>,
    at: RefCell<String>,
}

struct Tab {
    id: u32,
    view: Option<WebView>,
    nav: Rc<Nav>,
    url: String,
    title: String,
    favicon: String,
    loading: bool,
    pinned: bool,
    /// С какого времени не видна (для выгрузки).
    hidden_since: Option<Instant>,
    opener: Option<u32>,
    /// Масштаб страницы (1.0 — 100 %); Cmd/Ctrl+= и −, сброс — к настройке по умолчанию.
    zoom: f64,
}

/// Ступени масштаба, как у Chrome.
const ZOOM_STEPS: [f64; 13] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
];

/// Следующая ступень масштаба вверх (`up`) или вниз.
fn zoom_step(now: f64, up: bool) -> f64 {
    if up {
        ZOOM_STEPS
            .iter()
            .copied()
            .find(|z| *z > now + 0.001)
            .unwrap_or(3.0)
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|z| *z < now - 0.001)
            .unwrap_or(0.5)
    }
}

struct Download {
    id: u32,
    url: String,
    path: PathBuf,
    state: &'static str,
}

struct App {
    window: Window,
    ctx: Rc<Ctx>,
    panel: WebView,
    tabs: Vec<Tab>,
    active: u32,
    closed: Vec<String>,
    root: PathBuf,
    profile: Option<String>,
    settings: Settings,
    history: Option<History>,
    bookmarks: Option<Bookmarks>,
    tiles: crate::tiles::Tiles,
    themes: Vec<themes::Theme>,
    spaces: crate::spaces::Spaces,
    downloads: Vec<Download>,
    next_download: u32,
    /// Панель растянута на всё окно (меню, подсказки).
    panel_open: bool,
    marks: bool,
    key_fullscreen: bool,
    page_fullscreen: bool,
    panel_dirty: bool,
    session_dirty: bool,
    /// Фокус в адресную строку — после состояния вкладок: панель, увидев смену вкладки,
    /// снимает фокус с адреса, и набранное сразу после Ctrl+N пропадало.
    want_address: bool,
    ru: bool,
}

pub fn main() {
    if let Err(e) = run() {
        eprintln!("[vervalivo] Vervalivo не запустилась / Vervalivo failed to start: {e}");
        std::process::exit(1);
    }
}

/// Папка данных: `VERVALIVO_HOME`, иначе как принято в системе.
fn data_base() -> Result<PathBuf, String> {
    if let Ok(home) = std::env::var("VERVALIVO_HOME") {
        return Ok(PathBuf::from(home));
    }
    let home = std::env::var("HOME").map_err(|_| "нет HOME".to_string())?;
    if MAC {
        return Ok(Path::new(&home).join("Library/Application Support/Vervalivo"));
    }
    let data = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|d| d.starts_with('/'))
        .map_or_else(|| Path::new(&home).join(".local/share"), PathBuf::from);
    Ok(data.join("vervalivo"))
}

/// Папка загрузок системы: `xdg-user-dir DOWNLOAD` на Linux, `~/Downloads` на macOS.
fn system_downloads() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()));
    if !MAC {
        if let Ok(out) = std::process::Command::new("xdg-user-dir")
            .arg("DOWNLOAD")
            .output()
        {
            let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if dir.starts_with('/') && Path::new(&dir) != home {
                return PathBuf::from(dir);
            }
        }
    }
    home.join("Downloads")
}

/// Язык интерфейса: из настроек, «auto» — по языку системы.
fn is_ru(lang: &str) -> bool {
    match lang {
        "ru" => true,
        "en" => false,
        _ => ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .find(|v| !v.is_empty())
            .is_some_and(|v| v.starts_with("ru")),
    }
}

fn theme_of(name: &str) -> Option<Theme> {
    match name {
        "light" => Some(Theme::Light),
        "auto" => None,
        _ => Some(Theme::Dark),
    }
}

fn run() -> Result<(), String> {
    let base = data_base()?;
    let profile = profiles::from_args(std::env::args().skip(1));
    let root = profiles::root(&base, profile.as_deref());
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    // адреса из командной строки (ссылка из другой программы); ключи вида `--…` — не адреса
    let targets: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("--") && !a.starts_with("-psn_"))
        .collect();
    if single::forward(&root, &targets) {
        return Ok(());
    }
    let settings = Settings::load(&root);
    let restore = session::load(&root).unwrap_or_default();
    session::backup(&root, &restore);

    #[cfg(target_os = "linux")]
    gtk::init().map_err(|e| format!("GTK: {e}"))?;
    let event_loop = EventLoopBuilder::<Msg>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    #[cfg(target_os = "macos")]
    mac_menu(is_ru(&settings.lang), proxy.clone());
    {
        let proxy = proxy.clone();
        single::listen(&root, move |urls| {
            let _ = proxy.send_event(Msg::Open(urls));
        });
    }
    {
        let proxy = proxy.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(TICK);
            if proxy.send_event(Msg::Tick).is_err() {
                break;
            }
        });
    }

    let saved = restore.windows.first().and_then(|w| w.window);
    let mut builder = WindowBuilder::new()
        .with_title("Vervalivo")
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 800.0))
        .with_min_inner_size(tao::dpi::LogicalSize::new(480.0, 320.0))
        .with_theme(theme_of(&settings.theme));
    if let Some(w) = saved {
        let (width, height) = (w.right - w.left, w.bottom - w.top);
        if width >= 480 && height >= 320 {
            builder = builder
                .with_inner_size(tao::dpi::PhysicalSize::new(width as u32, height as u32))
                .with_position(tao::dpi::PhysicalPosition::new(w.left, w.top));
        }
        builder = builder.with_maximized(w.maximized);
    }
    let window = builder.build(&event_loop).map_err(|e| e.to_string())?;

    #[cfg(target_os = "linux")]
    let (pages_box, panel_layer) = {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        let overlay = gtk::Overlay::new();
        let pages_box = gtk::Fixed::new();
        let panel_layer = gtk::Fixed::new();
        // слой панели — по ширине окна, высотой с саму панель (её размер задаёт `set_bounds`)
        panel_layer.set_halign(gtk::Align::Fill);
        panel_layer.set_valign(gtk::Align::Start);
        overlay.add(&pages_box);
        overlay.add_overlay(&panel_layer);
        let vbox = window.default_vbox().ok_or("нет места под страницы")?;
        vbox.pack_start(&overlay, true, true, 0);
        overlay.show_all();
        (pages_box, panel_layer)
    };

    let logo = format!(
        "data:image/png;base64,{}",
        pages::base64(include_bytes!("../../icons/logo64.png"))
    );
    let token = bridge::token();
    let downloads_dir = if settings.download_dir.starts_with('/') {
        PathBuf::from(&settings.download_dir)
    } else {
        system_downloads()
    };
    let ctx = Rc::new(Ctx {
        proxy: proxy.clone(),
        tab_js: bridge::tab(&token, MAC),
        token,
        next_id: Cell::new(1),
        context: RefCell::new(WebContext::new(Some(root.join("Profile")))),
        panel_html: Arc::new(bridge::panel_page(&logo)),
        adopted: RefCell::default(),
        downloads_dir: RefCell::new(downloads_dir),
        #[cfg(target_os = "linux")]
        pages: pages_box,
        #[cfg(target_os = "linux")]
        panel_layer,
    });
    let panel = make_panel(&ctx, &window).map_err(|e| format!("панель: {e}"))?;
    let ru = is_ru(&settings.lang);
    let mut app = App {
        themes: themes::load(&root, ru),
        tiles: crate::tiles::Tiles::load(&root),
        spaces: crate::spaces::Spaces::load(&root),
        history: History::open(&root.join("history.db"))
            .map_err(|e| eprintln!("[vervalivo] история не открылась: {e}"))
            .ok(),
        bookmarks: Bookmarks::open(&root.join("bookmarks.db"))
            .map_err(|e| eprintln!("[vervalivo] закладки не открылись: {e}"))
            .ok(),
        window,
        ctx,
        panel,
        tabs: Vec::new(),
        active: 0,
        closed: Vec::new(),
        root,
        profile,
        settings,
        downloads: Vec::new(),
        next_download: 1,
        panel_open: false,
        marks: false,
        key_fullscreen: false,
        page_fullscreen: false,
        panel_dirty: true,
        session_dirty: false,
        want_address: false,
        ru,
    };
    app.start(restore, &targets);

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(msg) => app.handle(msg),
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                    app.layout();
                    app.panel_dirty = true;
                    app.session_dirty = true;
                }
                WindowEvent::Moved(_) => app.session_dirty = true,
                WindowEvent::CloseRequested => {
                    app.save_session();
                    *flow = ControlFlow::Exit;
                }
                _ => {}
            },
            // macOS: ссылка из другой программы (браузер по умолчанию) — Apple Event
            Event::Opened { urls } => {
                app.open_links(urls.into_iter().map(|u| u.to_string()).collect());
            }
            Event::LoopDestroyed => app.save_session(),
            _ => {}
        }
        app.flush();
    });
}

/// Строка меню macOS: «Vervalivo», «Файл», «Правка», «Вид», «История», «Окно» — с сочетаниями
/// Mac. Cmd-сочетания AppKit отдаёт меню раньше страницы: так клавиши браузера работают везде
/// (в адресной строке, на сайте), а без пунктов правки WKWebView не понимал бы Cmd+C/V/X/A.
/// Пункт меню приходит браузеру событием `Msg::Menu`. Меню живёт до выхода.
#[cfg(target_os = "macos")]
fn mac_menu(ru: bool, proxy: EventLoopProxy<Msg>) {
    use muda::accelerator::{Accelerator, Code, Modifiers};
    use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    let s = |r: &'static str, e: &'static str| if ru { r } else { e };
    let cmd = Modifiers::META;
    let item = |id: &str, text: &str, mods: Modifiers, key: Code| {
        MenuItem::with_id(id, text, true, Some(Accelerator::new(mods, key)))
    };
    let app = Submenu::with_items(
        "Vervalivo",
        true,
        &[
            &PredefinedMenuItem::about(Some(s("О Vervalivo", "About Vervalivo")), None),
            &PredefinedMenuItem::separator(),
            &item("settings", s("Настройки…", "Settings…"), cmd, Code::Comma),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(Some(s("Скрыть Vervalivo", "Hide Vervalivo"))),
            &PredefinedMenuItem::hide_others(Some(s("Скрыть остальные", "Hide Others"))),
            &PredefinedMenuItem::show_all(Some(s("Показать все", "Show All"))),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::quit(Some(s("Завершить Vervalivo", "Quit Vervalivo"))),
        ],
    );
    let file = Submenu::with_items(
        s("Файл", "File"),
        true,
        &[
            &item("newTab", s("Новая вкладка", "New Tab"), cmd, Code::KeyT),
            &item("newTab2", s("Новая вкладка", "New Tab"), cmd, Code::KeyN),
            &item(
                "reopen",
                s("Открыть закрытую вкладку", "Reopen Closed Tab"),
                cmd | Modifiers::SHIFT,
                Code::KeyT,
            ),
            &item(
                "address",
                s("Открыть адрес…", "Open Location…"),
                cmd,
                Code::KeyL,
            ),
            &PredefinedMenuItem::separator(),
            &item(
                "closeTab",
                s("Закрыть вкладку", "Close Tab"),
                cmd,
                Code::KeyW,
            ),
            &PredefinedMenuItem::separator(),
            &item("print", s("Напечатать…", "Print…"), cmd, Code::KeyP),
        ],
    );
    let edit = Submenu::with_items(
        s("Правка", "Edit"),
        true,
        &[
            &PredefinedMenuItem::undo(Some(s("Отменить", "Undo"))),
            &PredefinedMenuItem::redo(Some(s("Повторить", "Redo"))),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(Some(s("Вырезать", "Cut"))),
            &PredefinedMenuItem::copy(Some(s("Копировать", "Copy"))),
            &PredefinedMenuItem::paste(Some(s("Вставить", "Paste"))),
            &PredefinedMenuItem::select_all(Some(s("Выбрать все", "Select All"))),
            &PredefinedMenuItem::separator(),
            &item("find", s("Найти на странице…", "Find…"), cmd, Code::KeyF),
        ],
    );
    let view = Submenu::with_items(
        s("Вид", "View"),
        true,
        &[
            &item(
                "reload",
                s("Обновить страницу", "Reload Page"),
                cmd,
                Code::KeyR,
            ),
            &PredefinedMenuItem::separator(),
            &item(
                "zoomReset",
                s("Исходный размер", "Actual Size"),
                cmd,
                Code::Digit0,
            ),
            &item("zoomIn", s("Увеличить", "Zoom In"), cmd, Code::Equal),
            &item("zoomOut", s("Уменьшить", "Zoom Out"), cmd, Code::Minus),
            &PredefinedMenuItem::separator(),
            &item(
                "fullscreen",
                s("Во весь экран", "Enter Full Screen"),
                cmd | Modifiers::CONTROL,
                Code::KeyF,
            ),
            &PredefinedMenuItem::separator(),
            &item(
                "devtools",
                s("Инструменты разработчика", "Developer Tools"),
                cmd | Modifiers::ALT,
                Code::KeyI,
            ),
        ],
    );
    let history = Submenu::with_items(
        s("История", "History"),
        true,
        &[
            &item("back", s("Назад", "Back"), cmd, Code::BracketLeft),
            &item("forward", s("Вперёд", "Forward"), cmd, Code::BracketRight),
            &PredefinedMenuItem::separator(),
            &item(
                "history",
                s("Вся история", "Show All History"),
                cmd,
                Code::KeyY,
            ),
            &item(
                "bookmark",
                s("Добавить в закладки", "Bookmark This Page"),
                cmd,
                Code::KeyD,
            ),
            &item(
                "bookmarks",
                s("Закладки", "Bookmarks"),
                cmd | Modifiers::SHIFT,
                Code::KeyO,
            ),
        ],
    );
    let digits = [
        Code::Digit1,
        Code::Digit2,
        Code::Digit3,
        Code::Digit4,
        Code::Digit5,
        Code::Digit6,
        Code::Digit7,
        Code::Digit8,
    ];
    let tabs: Vec<MenuItem> = digits
        .iter()
        .enumerate()
        .map(|(i, code)| {
            let text = format!("{} {}", s("Вкладка", "Tab"), i + 1);
            item(&format!("tab{i}"), &text, cmd, *code)
        })
        .collect();
    let next = item(
        "nextTab",
        s("Следующая вкладка", "Show Next Tab"),
        cmd | Modifiers::SHIFT,
        Code::BracketRight,
    );
    let prev = item(
        "prevTab",
        s("Предыдущая вкладка", "Show Previous Tab"),
        cmd | Modifiers::SHIFT,
        Code::BracketLeft,
    );
    // те же переходы сочетаниями Chrome на Mac: Ctrl+Tab сам AppKit странице не отдаёт
    let next_ctrl = item(
        "nextTab2",
        s("Следующая вкладка", "Show Next Tab"),
        Modifiers::CONTROL,
        Code::Tab,
    );
    let prev_ctrl = item(
        "prevTab2",
        s("Предыдущая вкладка", "Show Previous Tab"),
        Modifiers::CONTROL | Modifiers::SHIFT,
        Code::Tab,
    );
    let next_arrow = item(
        "nextTab3",
        s("Следующая вкладка", "Show Next Tab"),
        cmd | Modifiers::ALT,
        Code::ArrowRight,
    );
    let prev_arrow = item(
        "prevTab3",
        s("Предыдущая вкладка", "Show Previous Tab"),
        cmd | Modifiers::ALT,
        Code::ArrowLeft,
    );
    let last = item(
        "lastTab",
        s("Последняя вкладка", "Last Tab"),
        cmd,
        Code::Digit9,
    );
    let separator = PredefinedMenuItem::separator();
    let minimize = PredefinedMenuItem::minimize(Some(s("Свернуть", "Minimize")));
    let mut window_items: Vec<&dyn muda::IsMenuItem> = vec![
        &minimize,
        &next,
        &prev,
        &next_ctrl,
        &prev_ctrl,
        &next_arrow,
        &prev_arrow,
        &separator,
    ];
    for tab in &tabs {
        window_items.push(tab);
    }
    window_items.push(&last);
    let window = Submenu::with_items(s("Окно", "Window"), true, &window_items);
    let (Ok(app), Ok(file), Ok(edit), Ok(view), Ok(history), Ok(window)) =
        (app, file, edit, view, history, window)
    else {
        eprintln!("[vervalivo] меню macOS не собралось");
        return;
    };
    let menu = Menu::new();
    if menu
        .append_items(&[&app, &file, &edit, &view, &history, &window])
        .is_ok()
    {
        menu.init_for_nsapp();
        // меню нужно до выхода: AppKit держит только слабые ссылки на наши объекты
        std::mem::forget(menu);
    }
    let proxy = std::sync::Mutex::new(proxy);
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        if let Ok(proxy) = proxy.lock() {
            let _ = proxy.send_event(Msg::Menu(event.id.0));
        }
    })));
}

/// Пункт строки меню macOS → действие браузера.
fn menu_action(id: &str) -> Option<Action> {
    if let Some(n) = id.strip_prefix("tab").and_then(|n| n.parse::<usize>().ok()) {
        return Some(Action::Tab(n));
    }
    Some(match id {
        "newTab" | "newTab2" => Action::NewTab,
        "reopen" => Action::ReopenTab,
        "address" => Action::FocusAddress,
        "closeTab" => Action::CloseTab,
        "print" => Action::Print,
        "find" => Action::Find,
        "reload" => Action::Reload,
        "fullscreen" => Action::Fullscreen,
        "devtools" => Action::DevTools,
        "back" => Action::Back,
        "forward" => Action::Forward,
        "history" => Action::History,
        "bookmark" => Action::Bookmark,
        "bookmarks" => Action::BookmarkPage,
        "settings" => Action::Settings,
        "zoomReset" => Action::ZoomReset,
        "nextTab" | "nextTab2" | "nextTab3" => Action::NextTab,
        "prevTab" | "prevTab2" | "prevTab3" => Action::PrevTab,
        "lastTab" => Action::LastTab,
        _ => return None,
    })
}

/// Ответ на `vervalivo://имя/`: свои страницы и панель из памяти; чужое имя — 404.
fn protocol(panel: &Arc<String>, request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let uri = request.uri().to_string();
    let body: Option<Cow<'static, [u8]>> = match pages::name(&uri) {
        Some("panel") => Some(Cow::Owned(panel.as_bytes().to_vec())),
        Some(name) => pages::body(name).map(|t| Cow::Borrowed(t.as_bytes())),
        None => None,
    };
    let status = if body.is_some() { 200 } else { 404 };
    Response::builder()
        .status(status)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Cache-Control", "no-store")
        .body(body.unwrap_or(Cow::Borrowed(b"")))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"")))
}

/// Границы веб-вида. GTK: новый размер виджет получает только при следующей раскладке — просим её
/// сразу, иначе страница и панель остаются прежнего размера (проверено в Xvfb 2026-12-11).
fn set_bounds(view: &WebView, bounds: Rect) {
    let _ = view.set_bounds(bounds);
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::*;
        use wry::WebViewExtUnix;
        view.webview().queue_resize();
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(x, y).into(),
        size: LogicalSize::new(w.max(0.0), h.max(0.0)).into(),
    }
}

/// Вставить панель в окно: на Linux — в её слой над страницами (так работает и Wayland),
/// на macOS — дочерним видом окна.
fn place(ctx: &Ctx, builder: WebViewBuilder, window: &Window) -> wry::Result<WebView> {
    #[cfg(target_os = "linux")]
    {
        let _ = window;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(&ctx.panel_layer)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ctx;
        builder.build_as_child(window)
    }
}

fn make_panel(ctx: &Rc<Ctx>, window: &Window) -> wry::Result<WebView> {
    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    let proxy = ctx.proxy.clone();
    let html = ctx.panel_html.clone();
    let mut context = ctx.context.borrow_mut();
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_bounds(rect(0.0, 0.0, size.width, BAR_HEIGHT))
        // под полосой панель прозрачна: раскрытая (меню, подсказки) — страница видна под ней
        .with_transparent(true)
        .with_background_color((0, 0, 0, 0))
        .with_devtools(cfg!(debug_assertions))
        .with_clipboard(true)
        .with_initialization_script(bridge::panel(MAC))
        // на Linux схема регистрируется на весь `WebContext` один раз — здесь, и ею же
        // отдаются свои страницы во вкладках
        .with_custom_protocol(pages::SCHEME.into(), move |_, request| {
            protocol(&html, &request)
        })
        .with_navigation_handler(|url| url.starts_with("vervalivo://panel"))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler(move |request: Request<String>| {
            if request.uri().to_string().starts_with("vervalivo://panel") {
                let _ = proxy.send_event(Msg::Panel(request.into_body()));
            }
        })
        .with_url("vervalivo://panel/");
    // Linux: все веб-виды делят `WebContext`, и загрузку решает обработчик, вставший первым, —
    // панели (у вкладок wry ставит свой «качать в текущую папку», до него очередь не доходит)
    #[cfg(target_os = "linux")]
    let builder = with_downloads(builder, ctx);
    place(ctx, builder, window)
}

/// Веб-вид вкладки со всеми обработчиками. `opener` — для `window.open` (Linux): новый вид
/// связан с открывшим, у страницы живой `window.opener`.
/// Какую вкладку создать.
struct TabSpec<'a> {
    id: u32,
    nav: &'a Rc<Nav>,
    url: Option<&'a str>,
    bounds: Rect,
    visible: bool,
    #[cfg(target_os = "linux")]
    opener: Option<wry::NewWindowOpener>,
}

fn make_tab(ctx: &Rc<Ctx>, window: Option<&Window>, spec: TabSpec) -> wry::Result<WebView> {
    let TabSpec {
        id,
        nav,
        url,
        bounds,
        visible,
        #[cfg(target_os = "linux")]
        opener,
    } = spec;
    let mut context = ctx.context.borrow_mut();
    let mut builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_bounds(bounds)
        .with_visible(visible)
        // фокус ставит браузер (`focus_active`): новая страница сама его не забирает —
        // иначе адрес, набранный сразу после Ctrl+N, уходил в страницу
        .with_focused(false)
        .with_devtools(true)
        .with_clipboard(true)
        .with_autoplay(true)
        .with_back_forward_navigation_gestures(true)
        .with_initialization_script_for_main_only(ctx.tab_js.clone(), true);
    if let Some(url) = url {
        builder = builder.with_url(url);
    }
    // macOS: у каждого веб-вида своя конфигурация — схема регистрируется на каждой вкладке
    #[cfg(not(target_os = "linux"))]
    {
        let html = ctx.panel_html.clone();
        builder = builder.with_custom_protocol(pages::SCHEME.into(), move |_, request| {
            protocol(&html, &request)
        });
    }
    let proxy = ctx.proxy.clone();
    builder = builder.with_ipc_handler(move |request: Request<String>| {
        let uri = request.uri().to_string();
        let _ = proxy.send_event(Msg::Page(id, uri, request.into_body()));
    });
    let proxy = ctx.proxy.clone();
    builder = builder.with_on_page_load_handler(move |event, url| {
        let started = matches!(event, PageLoadEvent::Started);
        let _ = proxy.send_event(Msg::Load(id, started, url));
    });
    let proxy = ctx.proxy.clone();
    builder = builder.with_document_title_changed_handler(move |title| {
        let _ = proxy.send_event(Msg::Title(id, title));
    });
    // на свои страницы сайт сам не уходит: только наш переход или со своей же страницы
    let guard = nav.clone();
    builder = builder.with_navigation_handler(move |url| {
        if !pages::is_internal(&url) {
            return true;
        }
        guard.allow.replace(false) || pages::is_internal(&guard.at.borrow())
    });
    let weak = Rc::downgrade(ctx);
    let from = nav.clone();
    builder = builder.with_new_window_req_handler(move |url, features| {
        let Some(ctx) = weak.upgrade() else {
            return NewWindowResponse::Deny;
        };
        // сайт не открывает свои страницы браузера и в новом окне
        if pages::is_internal(&url) && !pages::is_internal(&from.at.borrow()) {
            return NewWindowResponse::Deny;
        }
        #[cfg(target_os = "linux")]
        {
            let _ = &url;
            use wry::WebViewExtUnix;
            let new_id = ctx.next_id.get();
            ctx.next_id.set(new_id + 1);
            let nav = Rc::new(Nav::default());
            let spec = TabSpec {
                id: new_id,
                nav: &nav,
                url: None,
                bounds: rect(0.0, 0.0, 0.0, 0.0),
                visible: false,
                opener: Some(features.opener),
            };
            let Ok(view) = make_tab(&ctx, None, spec) else {
                return NewWindowResponse::Deny;
            };
            let gtk_view = view.webview();
            ctx.adopted.borrow_mut().push((new_id, view, nav));
            let _ = ctx.proxy.send_event(Msg::Adopt(new_id));
            NewWindowResponse::Create { webview: gtk_view }
        }
        #[cfg(not(target_os = "linux"))]
        {
            // WKWebView: новая вкладка без связи с открывшей (вход через всплывающее окно
            // откроется вкладкой, сайт обычно продолжает переходом)
            let _ = features;
            let _ = ctx.proxy.send_event(Msg::OpenTab(id, url));
            NewWindowResponse::Deny
        }
    });
    // загрузки: на Linux обработчик один на весь `WebContext` — первый, панели (`make_panel`)
    #[cfg(not(target_os = "linux"))]
    {
        builder = with_downloads(builder, ctx);
    }
    #[cfg(target_os = "linux")]
    if let Some(opener) = opener {
        use wry::WebViewBuilderExtUnix;
        builder = builder.with_related_view(opener.webview);
    }
    #[cfg(target_os = "linux")]
    {
        let _ = window;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(&ctx.pages)
    }
    #[cfg(not(target_os = "linux"))]
    {
        match window {
            Some(window) => builder.build_as_child(window),
            None => Err(wry::Error::MessageSender),
        }
    }
}

/// Свои обработчики загрузок: в папку загрузок, под свободным именем, список — в панель.
fn with_downloads<'a>(mut builder: WebViewBuilder<'a>, ctx: &Rc<Ctx>) -> WebViewBuilder<'a> {
    let dir = Rc::downgrade(ctx);
    let proxy = ctx.proxy.clone();
    builder = builder.with_download_started_handler(move |url, path| {
        let Some(ctx) = dir.upgrade() else {
            return false;
        };
        let folder = ctx.downloads_dir.borrow().clone();
        let _ = std::fs::create_dir_all(&folder);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| file_name_of(&url));
        *path = free_name(&folder, &safe_file_name(&name));
        let _ = proxy.send_event(Msg::DownloadStarted(url, path.clone()));
        true
    });
    let proxy = ctx.proxy.clone();
    builder.with_download_completed_handler(move |url, path, ok| {
        let _ = proxy.send_event(Msg::DownloadDone(url, path, ok));
    })
}

/// Имя файла из адреса загрузки.
fn file_name_of(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.rsplit('/')
        .find(|s| !s.is_empty() && !s.contains(':'))
        .unwrap_or("download")
        .to_string()
}

/// Без путей и служебных знаков: файл ляжет только в папку загрузок.
fn safe_file_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim_start_matches('.').trim().to_string();
    if clean.is_empty() {
        "download".into()
    } else {
        clean.chars().take(200).collect()
    }
}

/// `name`, а если занято — `name (1)`, `name (2)`…
fn free_name(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..1000)
        .map(|n| folder.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Открыть файл или папку программой системы.
fn open_path(path: &Path) {
    let opener = if MAC { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(opener).arg(path).spawn();
}

impl App {
    // ---------- запуск ----------

    fn start(&mut self, restore: session::Session, targets: &[String]) {
        if self.settings.startup == "restore" {
            // одно окно: вкладки всех окон прошлого раза — сюда, ничего не теряем
            let mut active = None;
            for saved in restore.windows {
                for (i, t) in saved.tabs.into_iter().enumerate() {
                    if t.url.is_empty() {
                        continue;
                    }
                    let id = self.add_tab(t.url, t.title, false);
                    if let Some(tab) = self.tab_mut(id) {
                        tab.pinned = t.pinned;
                        tab.favicon = t.favicon;
                    }
                    if i == saved.active && active.is_none() {
                        active = Some(id);
                    }
                }
            }
            if let Some(id) = active.or_else(|| self.tabs.first().map(|t| t.id)) {
                self.activate(id);
            }
        }
        let urls: Vec<String> = targets
            .iter()
            .filter_map(|t| address::resolve(t, self.settings.engine()))
            .collect();
        let linked = !urls.is_empty();
        for url in urls {
            self.open_tab(Some(url), true, None);
        }
        if self.tabs.is_empty() {
            let start = (self.settings.startup == "page")
                .then(|| address::resolve(&self.settings.start_page, self.settings.engine()))
                .flatten();
            self.open_tab(start, true, None);
        }
        // первый запуск: выбор поисковика
        if self.settings.search.is_empty() {
            self.open_tab(Some(format!("{}welcome", pages::PREFIX)), !linked, None);
        }
        self.push_bookmarks();
        self.layout();
    }

    /// Ссылки от второго запуска или от системы.
    fn open_links(&mut self, targets: Vec<String>) {
        self.window.set_minimized(false);
        self.window.set_visible(true);
        self.window.set_focus();
        if targets.is_empty() {
            self.open_tab(None, true, None);
        }
        for t in targets {
            if let Some(url) = address::resolve(&t, self.settings.engine()) {
                self.open_tab(Some(url), true, None);
            }
        }
    }

    // ---------- вкладки ----------

    fn tab(&self, id: u32) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn tab_mut(&mut self, id: u32) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// Вкладка без страницы: грузится, когда её откроют (вкладки прошлого раза).
    fn add_tab(&mut self, url: String, title: String, loading: bool) -> u32 {
        let id = self.ctx.next_id.get();
        self.ctx.next_id.set(id + 1);
        self.tabs.push(Tab {
            id,
            view: None,
            nav: Rc::default(),
            url,
            title,
            favicon: String::new(),
            loading,
            pinned: false,
            hidden_since: None,
            opener: None,
            zoom: self.settings.zoom_factor(),
        });
        self.panel_dirty = true;
        self.session_dirty = true;
        id
    }

    fn open_tab(&mut self, url: Option<String>, foreground: bool, after: Option<usize>) -> u32 {
        let url = url.unwrap_or_else(|| pages::NEW_TAB.to_string());
        let id = self.add_tab(url, String::new(), true);
        // новая — рядом с открывшей
        if let Some(i) = after {
            let tab = self.tabs.pop().expect("только что добавили");
            let at = (i + 1).min(self.tabs.len());
            self.tabs.insert(at, tab);
        }
        self.create_view(id);
        if foreground || self.tabs.len() == 1 {
            self.activate(id);
        } else if let Some(tab) = self.tab_mut(id) {
            tab.hidden_since = Some(Instant::now());
        }
        id
    }

    fn page_rect(&self) -> Rect {
        let size = self
            .window
            .inner_size()
            .to_logical::<f64>(self.window.scale_factor());
        if self.key_fullscreen || self.page_fullscreen {
            return rect(0.0, 0.0, size.width, size.height);
        }
        let top = self.bar_height();
        rect(0.0, top, size.width, size.height - top)
    }

    fn bar_height(&self) -> f64 {
        BAR_HEIGHT + if self.marks { MARKS_HEIGHT } else { 0.0 }
    }

    fn create_view(&mut self, id: u32) {
        let bounds = self.page_rect();
        let visible = id == self.active;
        let Some(tab) = self.tab(id) else { return };
        if tab.view.is_some() {
            return;
        }
        let url = tab.url.clone();
        let nav = tab.nav.clone();
        nav.allow.set(pages::is_internal(&url));
        let spec = TabSpec {
            id,
            nav: &nav,
            url: Some(&url),
            bounds,
            visible,
            #[cfg(target_os = "linux")]
            opener: None,
        };
        let made = make_tab(&self.ctx, Some(&self.window), spec);
        match made {
            Ok(view) => {
                if let Some(tab) = self.tab_mut(id) {
                    if (tab.zoom - 1.0).abs() > 0.001 {
                        let _ = view.zoom(tab.zoom);
                    }
                    tab.view = Some(view);
                    tab.loading = true;
                }
                self.raise_panel();
            }
            Err(e) => eprintln!("[vervalivo] вкладка {id} не создалась: {e}"),
        }
    }

    fn activate(&mut self, id: u32) {
        if self.index(id).is_none() {
            return;
        }
        let previous = self.active;
        self.active = id;
        if previous != id {
            if let Some(tab) = self.tab_mut(previous) {
                tab.hidden_since = Some(Instant::now());
                if let Some(view) = &tab.view {
                    let _ = view.set_visible(false);
                }
            }
        }
        if self.tab(id).is_some_and(|t| t.view.is_none()) {
            self.create_view(id);
        }
        let bounds = self.page_rect();
        if let Some(tab) = self.tab_mut(id) {
            tab.hidden_since = None;
            if let Some(view) = &tab.view {
                set_bounds(view, bounds);
                let _ = view.set_visible(true);
            }
        }
        self.focus_active();
        self.panel_dirty = true;
        self.session_dirty = true;
    }

    fn close_tab(&mut self, id: u32) {
        let Some(index) = self.index(id) else { return };
        let tab = self.tabs.remove(index);
        if !pages::is_blank(&tab.url) {
            self.closed.push(tab.url.clone());
            if self.closed.len() > CLOSED_LIMIT {
                self.closed.remove(0);
            }
        }
        drop(tab.view);
        self.panel_dirty = true;
        self.session_dirty = true;
        if self.tabs.is_empty() {
            // последняя вкладка — новая пустая, окно остаётся (закрыть окно — крестик системы)
            self.active = 0;
            self.open_tab(None, true, None);
            return;
        }
        if self.active == id {
            let next = tab
                .opener
                .filter(|o| self.tab(*o).is_some())
                .unwrap_or_else(|| self.tabs[index.min(self.tabs.len() - 1)].id);
            self.active = 0;
            self.activate(next);
        }
    }

    /// Куда ждут ввода: на пустой вкладке — в адресную строку, иначе в страницу.
    fn focus_active(&mut self) {
        let blank = self
            .tab(self.active)
            .is_some_and(|t| pages::is_blank(&t.url));
        if blank {
            self.focus_address();
        } else if let Some(view) = self.tab(self.active).and_then(|t| t.view.as_ref()) {
            let _ = view.focus();
        }
    }

    fn focus_address(&mut self) {
        let _ = self.panel.focus();
        self.want_address = true;
    }

    fn view(&self) -> Option<&WebView> {
        self.tab(self.active).and_then(|t| t.view.as_ref())
    }

    fn navigate(&mut self, url: String) {
        let id = self.active;
        let Some(tab) = self.tab_mut(id) else { return };
        tab.url = url.clone();
        tab.nav.allow.set(pages::is_internal(&url));
        match &tab.view {
            Some(view) => {
                let _ = view.load_url(&url);
                let _ = view.focus();
            }
            None => self.create_view(id),
        }
        self.panel_dirty = true;
    }

    // ---------- раскладка ----------

    fn layout(&mut self) {
        let size = self
            .window
            .inner_size()
            .to_logical::<f64>(self.window.scale_factor());
        let full = self.key_fullscreen || self.page_fullscreen;
        let height = if self.panel_open {
            size.height
        } else {
            self.bar_height()
        };
        set_bounds(&self.panel, rect(0.0, 0.0, size.width, height));
        let _ = self.panel.set_visible(!full);
        let bounds = self.page_rect();
        if let Some(view) = self.view() {
            set_bounds(view, bounds);
        }
    }

    /// Панель — поверх страниц. Linux: она в своём слое над ними всегда. macOS: сверху лежит
    /// вид, добавленный последним, — после каждой новой страницы панель переставляется наверх
    /// (пока она узкая: перестановка сбрасывает фокус, при открытом меню её не делаем).
    fn raise_panel(&mut self) {
        // окно GDK новой страницы ложится выше окна слоя панели: поднять слой (фокус не трогает)
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::*;
            if let Some(w) = self.ctx.panel_layer.parent_window() {
                w.raise();
            }
        }
        #[cfg(target_os = "macos")]
        {
            use tao::platform::macos::WindowExtMacOS;
            use wry::WebViewExtMacOS;
            let _ = self.panel.reparent(self.window.ns_window() as *mut _);
            self.focus_active();
        }
    }

    // ---------- события ----------

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Panel(json) => self.panel_message(&json),
            Msg::Page(id, uri, body) => self.page_message(id, &uri, &body),
            Msg::Load(id, started, url) => self.loaded(id, started, url),
            Msg::Title(id, title) => {
                if let Some(tab) = self.tab_mut(id) {
                    if tab.title != title {
                        tab.title = title.clone();
                        let url = tab.url.clone();
                        if let Some(h) = &self.history {
                            h.set_title(&url, &title);
                        }
                        self.panel_dirty = true;
                        self.session_dirty = true;
                    }
                }
            }
            Msg::OpenTab(opener, url) => {
                let after = self.index(opener);
                let id = self.open_tab(Some(url), true, after);
                if let Some(tab) = self.tab_mut(id) {
                    tab.opener = Some(opener);
                }
            }
            Msg::Adopt(id) => self.adopt(id),
            Msg::DownloadStarted(url, path) => {
                let id = self.next_download;
                self.next_download += 1;
                self.downloads.insert(
                    0,
                    Download {
                        id,
                        url,
                        path,
                        state: "progress",
                    },
                );
                self.downloads.truncate(30);
                self.post_panel(&json!({ "openDownloads": true }));
                self.close_download_tab();
                self.panel_dirty = true;
            }
            Msg::DownloadDone(url, path, ok) => {
                let d = self.downloads.iter_mut().find(|d| {
                    d.state == "progress"
                        && (path.as_ref() == Some(&d.path) || (path.is_none() && d.url == url))
                });
                if let Some(d) = d {
                    d.state = if ok { "done" } else { "failed" };
                }
                self.panel_dirty = true;
            }
            Msg::Open(targets) => self.open_links(targets),
            Msg::Tick => self.tick(),
            Msg::Menu(id) => match id.as_str() {
                "zoomIn" => self.zoom_by(true),
                "zoomOut" => self.zoom_by(false),
                _ => {
                    if let Some(action) = menu_action(&id) {
                        self.key(action);
                    }
                }
            },
            Msg::TileIcon(id, url, icon) => {
                if let Some(icon) = icon {
                    if self.tiles.set_icon(id, &url, &icon) {
                        self.tiles.save();
                        self.push_tiles();
                    }
                }
            }
        }
    }

    /// Веб-вид, созданный для `window.open`, — вкладкой за открывшей.
    fn adopt(&mut self, id: u32) {
        let found = {
            let mut list = self.ctx.adopted.borrow_mut();
            list.iter()
                .position(|(i, _, _)| *i == id)
                .map(|i| list.remove(i))
        };
        let Some((id, view, nav)) = found else { return };
        // откуда открыли — та вкладка видна сейчас
        let opener = self.active;
        let after = self.index(opener);
        self.tabs.insert(
            after.map_or(self.tabs.len(), |i| i + 1),
            Tab {
                id,
                view: Some(view),
                nav,
                url: String::new(),
                title: String::new(),
                favicon: String::new(),
                loading: true,
                pinned: false,
                hidden_since: None,
                opener: Some(opener),
                zoom: self.settings.zoom_factor(),
            },
        );
        self.raise_panel();
        self.activate(id);
    }

    /// Вкладка, открытая только ради загрузки (пустая, назад некуда): закрыть.
    fn close_download_tab(&mut self) {
        let id = self.active;
        let unused = self.tab(id).is_some_and(|t| {
            t.url.is_empty()
                || t.url == "about:blank"
                || t.view
                    .as_ref()
                    .is_some_and(|v| v.url().is_ok_and(|u| u.is_empty() || u == "about:blank"))
        }) && self.tab(id).is_some_and(|t| t.opener.is_some());
        if unused && self.tabs.len() > 1 {
            self.close_tab(id);
        }
    }

    fn loaded(&mut self, id: u32, started: bool, url: String) {
        let Some(tab) = self.tab_mut(id) else { return };
        if !url.is_empty() && url != "about:blank" {
            tab.url = url.clone();
        }
        *tab.nav.at.borrow_mut() = url.clone();
        if !pages::is_internal(&url) {
            tab.nav.allow.set(false);
        }
        tab.loading = started;
        if started {
            tab.favicon.clear();
        }
        let title = tab.title.clone();
        self.panel_dirty = true;
        self.session_dirty = true;
        if !started {
            if let Some(h) = &self.history {
                if history::recordable(&url) {
                    h.visit(&url, &title);
                }
            }
        }
    }

    fn page_message(&mut self, id: u32, uri: &str, body: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(body) else {
            return;
        };
        // только наш скрипт знает секрет этого запуска
        if msg["t"].as_str() != Some(self.ctx.token.as_str()) {
            return;
        }
        let vz = &msg["vz"];
        if let Some(key) = vz.get("key") {
            self.key_message(key);
            return;
        }
        if let Some(icon) = vz["icon"].as_str() {
            let ok = icon.starts_with("https://") || icon.starts_with("http://") || icon.is_empty();
            if let (true, Some(tab)) = (ok && icon.len() < 2048, self.tab_mut(id)) {
                tab.favicon = icon.to_string();
                self.panel_dirty = true;
            }
            return;
        }
        if let Some(on) = vz["fullscreen"].as_bool() {
            if id == self.active {
                self.page_fullscreen = on;
                self.apply_fullscreen();
            }
            return;
        }
        if let Some(page) = vz.get("page") {
            // говорить с браузером могут только свои страницы, каждая — своими командами
            if pages::is_internal(uri) {
                self.internal_message(id, uri, page);
            }
        }
    }

    fn key_message(&mut self, key: &Value) {
        let code = key["code"].as_u64().unwrap_or(0) as u32;
        let mods = Mods {
            ctrl: key["ctrl"].as_bool().unwrap_or(false),
            shift: key["shift"].as_bool().unwrap_or(false),
            alt: key["alt"].as_bool().unwrap_or(false),
        };
        // повторы при удержании — только для Ctrl+Tab
        if key["repeat"].as_bool() == Some(true) && code != 9 {
            return;
        }
        // масштаб: Ctrl/Cmd и «=» или «−» (коды клавиш у WebKit — 187/61 и 189/173)
        if mods.ctrl && !mods.alt {
            match code {
                187 | 61 | 107 => return self.zoom_by(true),
                189 | 173 | 109 => return self.zoom_by(false),
                _ => {}
            }
        }
        if let Some(action) = keys::action(code, mods) {
            self.key(action);
        }
    }

    fn key(&mut self, action: Action) {
        let index = self.index(self.active).unwrap_or(0);
        let count = self.tabs.len();
        match action {
            Action::NewTab | Action::NewWindow | Action::PrivateWindow => {
                self.open_tab(None, true, None);
            }
            Action::CloseTab => self.close_tab(self.active),
            Action::ReopenTab => {
                if let Some(url) = self.closed.pop() {
                    self.open_tab(Some(url), true, Some(index));
                }
            }
            Action::NextTab | Action::RecentTab if count > 0 => {
                self.activate(self.tabs[(index + 1) % count].id)
            }
            Action::PrevTab | Action::RecentTabBack if count > 0 => {
                self.activate(self.tabs[(index + count - 1) % count].id)
            }
            Action::Tab(n) if n < count => self.activate(self.tabs[n].id),
            Action::LastTab if count > 0 => self.activate(self.tabs[count - 1].id),
            Action::FocusAddress => self.focus_address(),
            Action::Reload => self.reload(),
            Action::Back => {
                if let Some(tab) = self.tab(self.active) {
                    tab.nav.allow.set(true);
                }
                if let Some(view) = self.view() {
                    let _ = view.go_back();
                }
            }
            Action::Forward => {
                if let Some(tab) = self.tab(self.active) {
                    tab.nav.allow.set(true);
                }
                if let Some(view) = self.view() {
                    let _ = view.go_forward();
                }
            }
            Action::Fullscreen => {
                self.key_fullscreen = !self.key_fullscreen;
                self.apply_fullscreen();
            }
            Action::ExitFullscreen => {
                self.key_fullscreen = false;
                self.apply_fullscreen();
            }
            Action::DevTools => {
                if let Some(view) = self.view() {
                    view.open_devtools();
                }
            }
            Action::History => self.open_internal("history"),
            Action::BookmarkPage => self.open_internal("bookmarks"),
            Action::Settings => self.open_internal("settings"),
            Action::Bookmark => self.toggle_bookmark(),
            Action::Downloads => self.post_panel(&json!({ "openDownloads": true })),
            Action::Print => {
                if let Some(view) = self.view() {
                    let _ = view.print();
                }
            }
            Action::Find => self.post_panel(&json!({ "openFind": true })),
            Action::ZoomReset => {
                let factor = self.settings.zoom_factor();
                self.set_zoom(factor);
            }
            _ => {}
        }
    }

    /// Масштаб открытой вкладки.
    fn set_zoom(&mut self, factor: f64) {
        let Some(tab) = self.tab_mut(self.active) else {
            return;
        };
        tab.zoom = factor;
        if let Some(view) = &tab.view {
            let _ = view.zoom(factor);
        }
    }

    fn zoom_by(&mut self, up: bool) {
        let now = self.tab(self.active).map_or(1.0, |t| t.zoom);
        self.set_zoom(zoom_step(now, up));
    }

    /// Обновить. Страница ещё ничего не открыла (адрес есть, документа нет) — открыть адрес:
    /// Reload повторил бы пустую страницу и стёр бы адрес.
    fn reload(&mut self) {
        let id = self.active;
        let Some(tab) = self.tab(id) else { return };
        match &tab.view {
            None => self.create_view(id),
            Some(view) => {
                let shown = view.url().unwrap_or_default();
                tab.nav.allow.set(true);
                if (shown.is_empty() || shown == "about:blank") && !pages::is_blank(&tab.url) {
                    let _ = view.load_url(&tab.url);
                } else {
                    let _ = view.reload();
                }
            }
        }
    }

    fn apply_fullscreen(&mut self) {
        let full = self.key_fullscreen || self.page_fullscreen;
        self.window
            .set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
        self.layout();
    }

    fn open_internal(&mut self, name: &str) {
        let open = self
            .tabs
            .iter()
            .find(|t| pages::name(&t.url) == Some(name))
            .map(|t| t.id);
        match open {
            Some(id) => self.activate(id),
            None => {
                let after = self.index(self.active);
                self.open_tab(Some(format!("{}{name}", pages::PREFIX)), true, after);
            }
        }
    }

    // ---------- панель ----------

    fn post_panel(&self, value: &Value) {
        let _ = self
            .panel
            .evaluate_script(&bridge::deliver(&value.to_string()));
    }

    fn panel_message(&mut self, json: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(json) else {
            return;
        };
        if let Some(key) = msg["vz"].get("key") {
            self.key_message(key);
            return;
        }
        let id = msg["id"].as_u64().map(|v| v as u32);
        if let Some(text) = msg["go"].as_str() {
            if let Some(url) = address::resolve(text, self.settings.engine()) {
                self.navigate(url);
            }
            return;
        }
        match msg["cmd"].as_str() {
            Some("ready") => {
                self.push_lang();
                self.push_bookmarks();
                self.panel_dirty = true;
            }
            Some("back") => self.key(Action::Back),
            Some("forward") => self.key(Action::Forward),
            Some("reload") => self.key(Action::Reload),
            Some("stop") => {
                if let Some(view) = self.view() {
                    let _ = view.evaluate_script("window.stop()");
                }
                if let Some(tab) = self.tab_mut(self.active) {
                    tab.loading = false;
                }
                self.panel_dirty = true;
            }
            Some("focusPage") | Some("focusActive") => self.focus_active(),
            Some("focusPanel") => {
                let _ = self.panel.focus();
            }
            Some("newTab") | Some("newWindow") | Some("privateWindow") => self.key(Action::NewTab),
            Some("menu") => {
                let action = match msg["item"].as_str() {
                    Some("history") => Some(Action::History),
                    Some("bookmarks") => Some(Action::BookmarkPage),
                    Some("downloads") => Some(Action::Downloads),
                    Some("settings") => Some(Action::Settings),
                    Some("print") => Some(Action::Print),
                    Some("devtools") => Some(Action::DevTools),
                    Some("fullscreen") => Some(Action::Fullscreen),
                    _ => None,
                };
                if let Some(action) = action {
                    self.key(action);
                }
            }
            Some("activate") | Some("switchTab") => {
                if let Some(id) = id {
                    self.activate(id);
                }
            }
            Some("history") => self.open_internal("history"),
            Some("settings") => self.open_internal("settings"),
            Some("close") => {
                if let Some(id) = id {
                    self.close_tab(id);
                }
            }
            Some("move") => {
                if let (Some(id), Some(to)) = (id, msg["index"].as_u64()) {
                    if let Some(from) = self.index(id) {
                        let tab = self.tabs.remove(from);
                        let to = (to as usize).min(self.tabs.len());
                        self.tabs.insert(to, tab);
                        self.panel_dirty = true;
                        self.session_dirty = true;
                    }
                }
            }
            Some("tabAction") => {
                if let (Some(id), Some(action)) = (id, msg["action"].as_str()) {
                    self.tab_action(id, action);
                }
            }
            Some("openTab") => {
                if let Some(url) = msg["url"].as_str() {
                    let background = msg["background"].as_bool().unwrap_or(false);
                    let after = self.index(self.active);
                    self.open_tab(Some(url.to_string()), !background, after);
                }
            }
            Some("suggest") => {
                let text = msg["text"].as_str().unwrap_or_default().to_string();
                self.suggest(&text);
            }
            Some("panelExtra") => {
                let open = msg["px"].as_i64().unwrap_or(0) > 0;
                if open != self.panel_open {
                    self.panel_open = open;
                    self.layout();
                    // меню и подсказки ждут клавиш: фокус — панели
                    if open {
                        let _ = self.panel.focus();
                    }
                }
            }
            Some("bookmark") => self.toggle_bookmark(),
            Some("bookmarkSave") => {
                if let (Some(b), Some(url)) = (&self.bookmarks, msg["url"].as_str()) {
                    if let Some(title) = msg["title"].as_str() {
                        b.rename(url, title.trim());
                    }
                    if let Some(folder) = msg["folder"].as_str() {
                        b.set_folder(url, folder);
                    }
                    self.push_bookmarks();
                }
            }
            Some("bookmarkRemove") => {
                if let (Some(b), Some(url)) = (&self.bookmarks, msg["url"].as_str()) {
                    b.remove(url);
                    self.push_bookmarks();
                }
            }
            Some("bookmarkMove") => {
                let urls: Vec<&str> = msg["urls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|u| u.as_str())
                    .collect();
                if let Some(b) = &self.bookmarks {
                    b.place(&urls, msg["before"].as_str(), msg["folder"].as_str());
                }
                self.push_bookmarks();
            }
            Some("find") => {
                let text = msg["text"].as_str().unwrap_or_default().to_string();
                self.find(&text, false);
            }
            Some("findNext") => self.find("", false),
            Some("findPrev") => self.find("", true),
            Some("findStop") => self.focus_active(),
            Some("zoomReset") => self.key(Action::ZoomReset),
            Some("dl") => {
                if let (Some(id), Some(action)) = (id, msg["action"].as_str()) {
                    self.download_action(id, action);
                }
            }
            Some("dlClear") => {
                self.downloads.retain(|d| d.state == "progress");
                self.panel_dirty = true;
            }
            Some("winMin") => self.window.set_minimized(true),
            Some("winMax") => self.window.set_maximized(!self.window.is_maximized()),
            Some("winClose") => {
                self.save_session();
                std::process::exit(0);
            }
            _ => {}
        }
    }

    fn tab_action(&mut self, id: u32, action: &str) {
        match action {
            "pin" | "unpin" => {
                let pin = action == "pin";
                if let Some(tab) = self.tab_mut(id) {
                    tab.pinned = pin;
                }
                // закреплённые — в начале
                self.tabs.sort_by_key(|t| !t.pinned);
            }
            "duplicate" => {
                if let Some(url) = self.tab(id).map(|t| t.url.clone()) {
                    let after = self.index(id);
                    self.open_tab(Some(url), true, after);
                }
            }
            "reload" => {
                self.activate(id);
                self.reload();
            }
            "close" => self.close_tab(id),
            "closeOthers" => {
                let others: Vec<u32> = self
                    .tabs
                    .iter()
                    .filter(|t| t.id != id && !t.pinned)
                    .map(|t| t.id)
                    .collect();
                for o in others {
                    self.close_tab(o);
                }
            }
            "closeRight" => {
                if let Some(i) = self.index(id) {
                    let right: Vec<u32> = self.tabs[i + 1..]
                        .iter()
                        .filter(|t| !t.pinned)
                        .map(|t| t.id)
                        .collect();
                    for o in right {
                        self.close_tab(o);
                    }
                }
            }
            _ => {}
        }
        self.panel_dirty = true;
        self.session_dirty = true;
    }

    /// Поиск по странице: `window.find` движка (своего окна поиска у wry нет).
    fn find(&mut self, text: &str, back: bool) {
        let Some(view) = self.view() else { return };
        let script = if text.is_empty() {
            format!("window.__vzFind && window.find(window.__vzFind, false, {back}, true)")
        } else {
            let q = serde_json::to_string(text).unwrap_or_default();
            format!("window.__vzFind = {q}; getSelection().removeAllRanges(); window.find({q}, false, false, true)")
        };
        let _ = view.evaluate_script(&script);
    }

    fn download_action(&mut self, id: u32, action: &str) {
        let Some(i) = self.downloads.iter().position(|d| d.id == id) else {
            return;
        };
        match action {
            "open" => open_path(&self.downloads[i].path),
            "folder" | "show" => {
                if let Some(dir) = self.downloads[i].path.parent() {
                    open_path(dir);
                }
            }
            "remove" | "forget" => {
                self.downloads.remove(i);
            }
            _ => {}
        }
        self.panel_dirty = true;
    }

    fn toggle_bookmark(&mut self) {
        let Some(tab) = self.tab(self.active) else {
            return;
        };
        let (url, title) = (tab.url.clone(), tab.title.clone());
        if pages::is_blank(&url) {
            return;
        }
        let Some(b) = &self.bookmarks else { return };
        let added = !b.contains(&url);
        if added && !b.toggle(&url, &title) {
            return;
        }
        let all = b.all();
        let Some(mark) = all.iter().find(|m| m.url == url) else {
            return;
        };
        let mut folders: Vec<&str> = Vec::new();
        for m in &all {
            if !m.folder.is_empty() && !folders.contains(&m.folder.as_str()) {
                folders.push(&m.folder);
            }
        }
        let card = json!({ "bookmarkCard": {
            "url": mark.url, "title": mark.title, "folder": mark.folder,
            "folders": folders, "added": added,
        }});
        self.post_panel(&card);
        self.push_bookmarks();
    }

    fn push_bookmarks(&mut self) {
        let list: Vec<Value> = self
            .bookmarks
            .as_ref()
            .map(|store| {
                store
                    .all()
                    .into_iter()
                    .take(200)
                    .map(|b| {
                        let icon = bookmarks::host_of(&b.url)
                            .and_then(|h| store.icon_of(&h))
                            .unwrap_or_default();
                        json!({ "url": b.url, "title": b.title, "folder": b.folder, "icon": icon })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let marks = !list.is_empty();
        self.post_panel(&json!({ "bookmarks": list }));
        if marks != self.marks {
            self.marks = marks;
            self.layout();
        }
        self.panel_dirty = true;
    }

    fn suggest(&self, text: &str) {
        let found = self
            .history
            .as_ref()
            .map(|h| h.suggest(text, 8))
            .unwrap_or_default();
        let fill = found
            .first()
            .and_then(|e| history::complete(text, &e.url).map(|f| (f, e.url.clone())));
        let first = match &fill {
            Some((f, url)) => Some(json!({ "url": url, "search": false, "fill": f })),
            None => address::resolve(text, self.settings.engine())
                .map(|url| json!({ "url": url, "search": address::is_search(text) })),
        };
        let q = text.trim().to_lowercase();
        let open: Vec<Value> = self
            .tabs
            .iter()
            .filter(|t| t.id != self.active && !pages::is_blank(&t.url) && !q.is_empty())
            .filter(|t| t.url.to_lowercase().contains(&q) || t.title.to_lowercase().contains(&q))
            .take(3)
            .map(|t| json!({ "url": t.url, "title": t.title, "tab": t.id }))
            .collect();
        let marks = self
            .bookmarks
            .as_ref()
            .map(|b| b.search(text, 3))
            .unwrap_or_default();
        let items: Vec<Value> = open
            .into_iter()
            .chain(
                marks
                    .into_iter()
                    .map(|b| json!({ "url": b.url, "title": b.title, "star": true })),
            )
            .chain(
                found
                    .into_iter()
                    .map(|e| json!({ "url": e.url, "title": e.title })),
            )
            .collect();
        self.post_panel(&json!({
            "suggest": { "for": text, "first": first, "items": items, "fill": fill.map(|(f, _)| f) }
        }));
    }

    fn panel_state(&self) -> Value {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| {
                json!({
                    "id": t.id, "title": t.title, "url": t.url, "favicon": t.favicon,
                    "loading": t.loading, "audio": false, "muted": false,
                    "asleep": t.view.is_none(), "pinned": t.pinned, "group": null,
                })
            })
            .collect();
        let (mut back, mut forward, mut url, mut loading, mut bookmarked) =
            (false, false, String::new(), false, false);
        if let Some(tab) = self.tab(self.active) {
            url = tab.url.clone();
            loading = tab.loading;
            bookmarked = self
                .bookmarks
                .as_ref()
                .is_some_and(|b| b.contains(&tab.url));
            if let Some(view) = &tab.view {
                back = view.can_go_back().unwrap_or(false);
                forward = view.can_go_forward().unwrap_or(false);
            }
        }
        let downloads: Vec<Value> = self
            .downloads
            .iter()
            .map(|d| {
                let name = d
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| d.url.clone());
                let size = std::fs::metadata(&d.path).map_or(0, |m| m.len());
                let exists = d.state != "done" || d.path.is_file();
                // ход загрузки wry не сообщает: сколько уже на диске
                let total = if d.state == "done" { size as i64 } else { -1 };
                json!({
                    "id": d.id, "name": name, "url": d.url, "total": total, "received": size,
                    "state": d.state, "exists": exists,
                })
            })
            .collect();
        let active = self
            .downloads
            .iter()
            .filter(|d| d.state == "progress")
            .count();
        json!({
            "tabs": tabs, "active": self.active, "url": url, "back": back, "forward": forward,
            "loading": loading, "bookmarked": bookmarked, "store": null, "storeInstalled": false,
            "ask": null, "capAsk": null, "private": false,
            "maximized": self.window.is_maximized(), "profile": self.profile,
            "groups": [], "spaces": self.spaces.to_value(), "space": self.spaces.first(),
            "downloads": downloads, "dlActive": active, "dlShare": 0.0, "foreground": true,
            "pwOffer": null, "extAsk": null,
        })
    }

    /// После каждого события: состояние — панели, заголовок окна.
    fn flush(&mut self) {
        if self.panel_dirty {
            self.panel_dirty = false;
            self.post_state();
        }
        if std::mem::take(&mut self.want_address) {
            let _ = self.panel.focus();
            self.post_panel(&json!({ "focusAddress": true }));
        }
    }

    fn post_state(&mut self) {
        self.post_panel(&self.panel_state());
        let title = self
            .tab(self.active)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        let app = match &self.profile {
            Some(name) => format!("Vervalivo · {name}"),
            None => "Vervalivo".to_string(),
        };
        self.window.set_title(&if title.is_empty() {
            app
        } else {
            format!("{title} — {app}")
        });
    }

    fn lang_json(&self) -> Value {
        let light = themes::pick(&self.themes, &self.settings.theme_light, false);
        let dark = themes::pick(&self.themes, &self.settings.theme_dark, true);
        json!({
            "lang": self.settings.lang,
            "timezone": self.settings.timezone,
            "clocks": self.settings.clocks,
            "themeVars": { "light": light.vars, "dark": dark.vars },
        })
    }

    fn push_lang(&self) {
        let value = self.lang_json();
        self.post_panel(&value);
        for tab in &self.tabs {
            self.post_page(tab, &value);
        }
    }

    /// Ответ своей странице — только пока вкладка на своей странице.
    fn post_page(&self, tab: &Tab, value: &Value) {
        let Some(view) = &tab.view else { return };
        if view.url().is_ok_and(|u| pages::is_internal(&u)) {
            let _ = view.evaluate_script(&bridge::deliver(&value.to_string()));
        }
    }

    fn push_tiles(&self) {
        let value = json!({ "tiles": self.tiles.to_value() });
        for tab in self
            .tabs
            .iter()
            .filter(|t| pages::name(&t.url) == Some("newtab"))
        {
            self.post_page(tab, &value);
        }
    }

    fn fetch_missing_icons(&self) {
        for tile in self
            .tiles
            .list
            .iter()
            .filter(|t| t.icon.is_empty() && !t.custom)
        {
            let (id, url) = (tile.id, tile.url.clone());
            let proxy = self.ctx.proxy.clone();
            std::thread::spawn(move || {
                let icon = crate::tiles::fetch_icon(&url);
                let _ = proxy.send_event(Msg::TileIcon(id, url, icon));
            });
        }
    }

    fn internal_message(&mut self, id: u32, uri: &str, msg: &Value) {
        let cmd = msg["cmd"].as_str().unwrap_or_default();
        let page = pages::name(uri).unwrap_or_default();
        if !pages::allowed(page, cmd) {
            eprintln!("[vervalivo] {uri}: команда «{cmd}» не для этой страницы");
            return;
        }
        let reply = |app: &App, value: Value| {
            if let Some(tab) = app.tab(id) {
                app.post_page(tab, &value);
            }
        };
        match cmd {
            "hello" => reply(self, self.lang_json()),
            "tiles" => {
                self.fetch_missing_icons();
                reply(self, json!({ "tiles": self.tiles.to_value() }));
            }
            "tileSave" => {
                if self.tiles.upsert(&msg["tile"]).is_ok() {
                    self.tiles.save();
                    self.fetch_missing_icons();
                    self.push_tiles();
                }
            }
            "tileMove" => {
                if let (Some(tile), Some(to)) = (msg["id"].as_u64(), msg["to"].as_u64()) {
                    self.tiles.move_to(tile as u32, to as usize);
                    self.tiles.save();
                    self.push_tiles();
                }
            }
            "tileRemove" => {
                if let Some(tile) = msg["id"].as_u64() {
                    self.tiles.remove(tile as u32);
                    self.tiles.save();
                    self.push_tiles();
                }
            }
            "setClocks" => {
                self.settings.apply(&json!({ "clocks": msg["clocks"] }));
                self.settings.save(&self.root);
                self.push_lang();
            }
            "changes" => {
                let list: Value = serde_json::from_str(pages::CHANGES).unwrap_or_default();
                reply(
                    self,
                    json!({ "changes": list, "current": env!("CARGO_PKG_VERSION") }),
                );
            }
            "settings" => {
                let engines: Vec<Value> = ENGINES
                    .iter()
                    .map(|e| json!({ "key": e.0, "name": e.1 }))
                    .collect();
                reply(
                    self,
                    json!({
                        "settings": self.settings.to_value(),
                        "engines": engines,
                        "spaces": self.spaces.to_value(),
                        "platform": if MAC { "macos" } else { "linux" },
                        "version": env!("CARGO_PKG_VERSION"),
                    }),
                );
            }
            "setSettings" => {
                self.settings.apply(&msg["values"]);
                self.settings.save(&self.root);
                self.ru = is_ru(&self.settings.lang);
                self.window.set_theme(theme_of(&self.settings.theme));
                if self.settings.download_dir.starts_with('/') {
                    *self.ctx.downloads_dir.borrow_mut() =
                        PathBuf::from(&self.settings.download_dir);
                }
                self.push_lang();
                reply(self, json!({ "settings": self.settings.to_value() }));
            }
            "clearHistory" => {
                if let Some(h) = &self.history {
                    h.clear();
                }
            }
            "makeDefault" => {
                make_default();
                reply(self, json!({ "madeDefault": true }));
            }
            // выбор поисковика на первой странице: выбрали — страница больше не нужна
            "closeTab" => self.close_tab(id),
            // у WebKit одна кнопка на всё: cookie, хранилища сайтов и кэш (общие на все вкладки)
            "clearData" => {
                let kind = if msg["kind"] == "cache" {
                    "cache"
                } else {
                    "site"
                };
                let ok = self
                    .tab(id)
                    .and_then(|t| t.view.as_ref())
                    .is_some_and(|v| v.clear_all_browsing_data().is_ok());
                reply(self, json!({ "cleared": kind, "ok": ok }));
            }
            "themes" => reply(self, json!({ "themes": themes::to_value(&self.themes) })),
            "bookmarks" => {
                let list: Vec<Value> = self
                    .bookmarks
                    .as_ref()
                    .map(|b| {
                        b.all()
                            .into_iter()
                            .map(|b| json!({ "url": b.url, "title": b.title, "folder": b.folder }))
                            .collect()
                    })
                    .unwrap_or_default();
                reply(self, json!({ "bookmarks": list }));
            }
            "bookmarkRemove" => {
                if let (Some(b), Some(url)) = (&self.bookmarks, msg["url"].as_str()) {
                    b.remove(url);
                    self.push_bookmarks();
                }
            }
            "bookmarkRename" => {
                if let Some(b) = &self.bookmarks {
                    if let (Some(url), Some(title)) = (msg["url"].as_str(), msg["title"].as_str()) {
                        b.rename(url, title);
                    }
                    if let (Some(url), Some(folder)) = (msg["url"].as_str(), msg["folder"].as_str())
                    {
                        b.set_folder(url, folder);
                    }
                    self.push_bookmarks();
                }
            }
            "history" => {
                let q = msg["q"].as_str().unwrap_or_default();
                let offset = msg["offset"].as_u64().unwrap_or(0) as usize;
                let limit = msg["limit"].as_u64().unwrap_or(100).min(500) as usize;
                let items: Vec<Value> = self
                    .history
                    .as_ref()
                    .map(|h| {
                        h.recent(q, offset, limit)
                            .into_iter()
                            .map(|e| json!({ "url": e.url, "title": e.title, "last": e.last }))
                            .collect()
                    })
                    .unwrap_or_default();
                reply(self, json!({ "history": { "q": q, "items": items } }));
            }
            "historyRemove" => {
                if let (Some(h), Some(url)) = (&self.history, msg["url"].as_str()) {
                    h.remove(url);
                }
            }
            "historyClear" => {
                if let Some(h) = &self.history {
                    h.clear();
                }
            }
            _ => {}
        }
    }

    // ---------- раз в 30 секунд ----------

    fn tick(&mut self) {
        if std::mem::take(&mut self.session_dirty) {
            self.save_session();
        }
        // долго невидимая вкладка выгружается: память отдаёт только закрытый веб-вид
        let minutes = u64::from(self.settings.discard_minutes);
        if minutes == 0 {
            return;
        }
        let limit = Duration::from_secs(minutes * 60);
        let mut changed = false;
        let never: Vec<String> = self.settings.never_sleep.clone();
        for tab in self.tabs.iter_mut().filter(|t| t.id != self.active) {
            let host = bookmarks::host_of(&tab.url).unwrap_or_default();
            let stale = tab.hidden_since.is_some_and(|t| t.elapsed() >= limit);
            if stale && tab.view.is_some() && !never.contains(&host) {
                tab.view = None;
                tab.loading = false;
                changed = true;
            }
        }
        if changed {
            self.panel_dirty = true;
        }
    }

    fn save_session(&mut self) {
        let tabs: Vec<session::SavedTab> = self
            .tabs
            .iter()
            .filter(|t| !t.url.is_empty())
            .map(|t| session::SavedTab {
                url: t.url.clone(),
                title: t.title.clone(),
                favicon: t.favicon.clone(),
                pinned: t.pinned,
                current: t.id == self.active,
                ..Default::default()
            })
            .collect();
        let active = tabs.iter().position(|t| t.current).unwrap_or(0);
        let size = self.window.inner_size();
        let position = self.window.outer_position().unwrap_or_default();
        let window =
            (!self.window.is_maximized() && !self.key_fullscreen).then(|| session::SavedWindow {
                left: position.x,
                top: position.y,
                right: position.x + size.width as i32,
                bottom: position.y + size.height as i32,
                maximized: false,
            });
        let window = window.or_else(|| {
            Some(session::SavedWindow {
                maximized: true,
                ..Default::default()
            })
        });
        let saved = session::Session {
            windows: vec![session::SavedWin {
                window,
                tabs,
                active,
                ..Default::default()
            }],
        };
        session::save(&self.root, &saved);
        // настройки и плитки пишутся в фоне: перед выходом — на диск
        crate::files::flush();
    }
}

/// Браузер по умолчанию. Linux: `xdg-settings` и файл `vervalivo.desktop` (его ставит
/// `scripts/linux-install.sh`). macOS спрашивает человека сам — в «Системных настройках».
fn make_default() {
    if MAC {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.Desktop-Settings.extension")
            .spawn();
        return;
    }
    for args in [
        &["set", "default-web-browser", "vervalivo.desktop"][..],
        &[
            "set",
            "default-url-scheme-handler",
            "http",
            "vervalivo.desktop",
        ][..],
        &[
            "set",
            "default-url-scheme-handler",
            "https",
            "vervalivo.desktop",
        ][..],
    ] {
        let _ = std::process::Command::new("xdg-settings")
            .args(args)
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_names_stay_in_the_folder() {
        assert_eq!(safe_file_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_file_name(".bashrc"), "bashrc");
        assert_eq!(safe_file_name(""), "download");
        assert_eq!(file_name_of("https://a.b/x/report.pdf?y=1"), "report.pdf");
        assert_eq!(file_name_of("https://a.b/"), "a.b");
    }

    #[test]
    fn taken_names_get_a_number() {
        let dir = std::env::temp_dir().join(format!("vz-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "").unwrap();
        assert_eq!(free_name(&dir, "a.txt"), dir.join("a (1).txt"));
        assert_eq!(free_name(&dir, "b"), dir.join("b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn panel_and_pages_are_served_from_memory() {
        let panel = Arc::new("<p>panel</p>".to_string());
        let get = |uri: &str| {
            let request = Request::builder().uri(uri).body(Vec::new()).unwrap();
            protocol(&panel, &request)
        };
        assert_eq!(get("vervalivo://panel/").body().as_ref(), b"<p>panel</p>");
        assert_eq!(get("vervalivo://newtab/").status(), 200);
        assert_eq!(get("vervalivo://nope/").status(), 404);
    }
}

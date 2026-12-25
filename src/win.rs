//! Запуск на Windows: окно Win32, цикл сообщений, WM_COPYDATA от второго запуска.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::browser::{self, Browser, Event, Queue, WM_DRAIN};
use crate::{
    cover, efirra, journal, mixer, profiles, rename, session, settings, single, update, winauth,
};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2Controller, ICoreWebView2Environment,
};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, MonitorFromRect, MONITOR_DEFAULTTONULL};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Таймер сна вкладок.
const TICK: usize = 1;

thread_local! {
    static APP: RefCell<Option<Browser>> = const { RefCell::new(None) };
    static QUEUE: RefCell<Option<Rc<Queue>>> = const { RefCell::new(None) };
    /// Имя класса окон этого профиля: по нему второй запуск находит первый.
    static CLASS: RefCell<HSTRING> = const { RefCell::new(HSTRING::new()) };
}

pub fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if let Err(e) = run() {
        eprintln!("[vervalivo] {e}");
        journal::line(&format!("не запустилась: {e}"));
        // пустое окно под сообщением не нужно
        destroy_windows();
        let text = format!("Vervalivo не запустилась / Vervalivo failed to start\n\n{e}");
        unsafe {
            MessageBoxW(None, &HSTRING::from(text), w!("Vervalivo"), MB_ICONERROR);
        }
    }
}

fn run() -> Result<(), String> {
    // VERVALIVO_HOME — своя папка данных (переносная сборка, тесты)
    let base = std::env::var("VERVALIVO_HOME")
        .map(PathBuf::from)
        // до 2026-11-30 браузер назывался Vzorra: его папка переезжает под новое имя
        .or_else(|_| std::env::var("LOCALAPPDATA").map(|d| rename::data_dir(Path::new(&d))))
        .map_err(|_| "нет LOCALAPPDATA".to_string())?;
    // профиль — своя папка данных и свой экземпляр
    let profile = profiles::from_args(std::env::args().skip(1));
    let root = profiles::root(&base, profile.as_deref());
    let targets = single::targets(std::env::args().skip(1));
    let _ = std::fs::create_dir_all(&root);
    journal::init(&root);
    journal::log_panics();
    let restarted = std::env::args().any(|a| a == "--restarted");
    journal::line(&format!(
        "запуск {}{}",
        env!("CARGO_PKG_VERSION"),
        if restarted {
            ", перезапуск"
        } else {
            ""
        }
    ));
    let settings = settings::Settings::load(&root);
    let ru = browser::russian(&settings.lang);
    if restarted {
        single::wait_free(&root);
    }
    match single::forward(&root, &targets) {
        single::Forward::Sent => {
            journal::line("адреса отданы открытой копии");
            return Ok(());
        }
        single::Forward::Alone => {}
        single::Forward::Hung(pid) => {
            journal::line(&format!("открытая копия (процесс {pid}) не отвечает"));
            let text = if ru {
                format!(
                    "Vervalivo уже открыта (процесс {pid}), но не отвечает.\n\n\
                     Завершить её и открыть Vervalivo заново?"
                )
            } else {
                format!(
                    "Vervalivo is already open (process {pid}) but is not responding.\n\n\
                     End it and open Vervalivo again?"
                )
            };
            if !ask(&text) {
                return Ok(());
            }
            let gone = single::end(pid);
            journal::line(&format!("копия {pid} завершена по просьбе: {gone}"));
            single::take(&root);
        }
    }
    // мы единственный экземпляр, но WebView2 прошлого запуска может ещё закрываться
    let profile_dir = root.join("Profile");
    let free = single::wait_webview(&profile_dir);
    if !free {
        journal::line("папку профиля 9 с держит другой процесс WebView2");
    }
    single::reap_crashpad(&profile_dir, free);
    let main_profile = profile.is_none() && std::env::var("VERVALIVO_HOME").is_err();
    let restore = session::load(&root).unwrap_or_default();
    session::backup(&root, &restore);
    let class = single::class_name(&root);
    register_class(&class)?;
    // Efirra находит основной профиль Vervalivo по реестру
    efirra::set_root(&root);
    update::cleanup(&root);
    if main_profile {
        rename::registration();
    }
    CLASS.with(|c| *c.borrow_mut() = class.clone());
    // невидимое окно приложения: очередь и таймеры живут, пока открыто хоть одно окно
    let host = create_window(&class, true)?;
    let window = create_window(&class, false)?;
    refresh_frame(window);
    // очередь — до движка: пока он запускается (вложенный цикл сообщений), окно уже принимает
    // адреса от следующих запусков
    let queue = Queue::new(host);
    QUEUE.with(|q| *q.borrow_mut() = Some(queue.clone()));
    // окно показываем до WebView2: созданный в скрытом окне WebView2 считает страницу скрытой
    show_window(window, restore.windows.first().and_then(|w| w.window));
    let (env, panel, args) = engine(
        &profile_dir,
        window,
        browser::browser_arguments(&settings),
        main_profile,
        ru,
    )?;
    if main_profile {
        // параметры, с которыми движок на самом деле запущен: с ними Efirra и войдёт в папку
        efirra::register(&root, &class.to_string(), &args);
    }
    let mut browser = Browser::new(window, host, queue, (env, panel), root, restore, targets)?;
    let engine = browser.engine_pid();
    // Vervalivo в микшере громкости с самого запуска, как у других браузеров
    mixer::start(engine, browser.mixer_volumes());
    browser.set_profile(base, profile);
    APP.with(|a| *a.borrow_mut() = Some(browser));
    push(Event::Layout(window));
    wake();
    unsafe {
        SetTimer(Some(host), TICK, 30_000, None);
        // расширения запуска не ответили за 4 с — вкладки грузятся без них
        SetTimer(Some(host), browser::EXT_READY_TIMER, 4_000, None);
        cover::watch();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let quitting = std::time::Instant::now();
    exit_deadline();
    // ниже ждём без цикла сообщений: оставшееся окно (перезапуск после падения движка) Windows
    // пометила бы «Не отвечает», а следующий запуск отдал бы адреса ему — закрываем все окна
    destroy_windows();
    // движок закрывается дольше `quit_after_browser` (много вкладок и расширений) — дождаться:
    // его сторож падений переживает его и остался бы висеть. Следующий запуск всё равно ждёт
    // ухода движка (`wait_webview`)
    let gone = single::wait_exit(engine, std::time::Duration::from_secs(8));
    single::reap_crashpad(&profile_dir, gone);
    journal::line(&format!(
        "выход за {} мс, движок {}",
        quitting.elapsed().as_millis(),
        if gone {
            "закрылся"
        } else {
            "ещё жив"
        }
    ));
    // настройки, плитки и прочее, что писалось в фоне, — на диск
    crate::files::flush();
    // сессия уже на диске, история и закладки — SQLite (WAL): выходим сразу, без уборки при
    // выгрузке библиотек. В ней WebView2, звук и COM отпускают свои объекты, и там процесс может
    // зависнуть насовсем, держа мьютекс одного экземпляра (обновление 0.2.2 → 0.2.3, 2026-12-12)
    terminate_self();
}

/// Выход больше не ждёт: всё нужное уже записано.
fn terminate_self() -> ! {
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(
            windows::Win32::System::Threading::GetCurrentProcess(),
            0,
        );
    }
    std::process::exit(0)
}

/// Выход начался: если через 20 с процесс ещё жив (обычно выход — до 13 с: 4 с ждём движок в
/// `quit_after_browser`, 8 с — в `run`), завершаем его сами. Иначе зависшая на выходе копия
/// держит мьютекс одного экземпляра и папку профиля, и новые запуски в неё упираются.
pub(crate) fn exit_deadline() {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("exit-deadline".into())
        .spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(20));
            journal::line("выход завис дольше 20 с: завершаемся сами");
            terminate_self();
        });
}

fn destroy_windows() {
    unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> windows::core::BOOL {
        (*(list.0 as *mut Vec<HWND>)).push(window);
        true.into()
    }
    let mut list: Vec<HWND> = Vec::new();
    unsafe {
        let thread = windows::Win32::System::Threading::GetCurrentThreadId();
        let _ = EnumThreadWindows(thread, Some(collect), LPARAM(&mut list as *mut _ as isize));
        for window in list {
            let _ = DestroyWindow(window);
        }
    }
}

/// Вопрос «да или нет» до окон браузера (своих страниц ещё нет). `true` — «Да».
fn ask(text: &str) -> bool {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            w!("Vervalivo"),
            MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND,
        ) == IDYES
    }
}

/// Окружение WebView2 и первая страница (панель окна). Папку профиля уже держит движок с другими
/// параметрами (старая копия, застрявшая на выходе, или Efirra, вошедшая с параметрами прошлой
/// версии из реестра) — WebView2 не создаёт окружение или первую страницу (`folder_busy`). Тогда
/// понятное сообщение и причина в журнале, а не молчаливый выход. Возвращает и параметры, с
/// которыми движок запущен на самом деле.
fn engine(
    profile_dir: &Path,
    window: HWND,
    args: String,
    main_profile: bool,
    ru: bool,
) -> Result<(ICoreWebView2Environment, ICoreWebView2Controller, String), String> {
    let data_dir = profile_dir.to_string_lossy().into_owned();
    let start = |args: &str| -> windows::core::Result<_> {
        let env = browser::create_environment(&data_dir, args)?;
        let panel = browser::create_controller(&env, window)?;
        Ok((env, panel))
    };
    let failed = |e: windows::core::Error| format!("WebView2 не запустился: {e}");
    match start(&args) {
        Ok((env, panel)) => return Ok((env, panel, args)),
        Err(e) if !browser::folder_busy(&e) => return Err(failed(e)),
        Err(_) => {}
    }
    let engines = single::profile_engines(profile_dir);
    journal::line(&format!(
        "папку профиля держит движок с другими параметрами: {engines:?}; наши: {args}"
    ));
    let holder = busy_holder(&engines);
    match &holder {
        // Efirra вошла в папку с параметрами из реестра (их записала прошлая версия): входим с
        // теми же, новые заработают, когда закроются обе программы
        Holder::Efirra if main_profile => {
            if let Some(old) = efirra::registered_arguments().filter(|old| *old != args) {
                match start(&old) {
                    Ok((env, panel)) => {
                        journal::line(&format!("вошли с параметрами Efirra: {old}"));
                        return Ok((env, panel, old));
                    }
                    Err(e) => journal::line(&format!("и с параметрами Efirra нет: {e}")),
                }
            }
        }
        // прошлая копия не закрылась (так было при обновлении 0.2.2 → 0.2.3)
        Holder::OldCopy(engine) => {
            let text = if ru {
                format!(
                    "Прошлая копия Vervalivo (процесс {}) не закрылась и держит папку профиля.\n\n\
                     Завершить её и открыть Vervalivo?",
                    engine.parent
                )
            } else {
                format!(
                    "A previous copy of Vervalivo (process {}) did not close and holds the \
                     profile folder.\n\nEnd it and open Vervalivo?",
                    engine.parent
                )
            };
            if !ask(&text) {
                return Err(busy_text(ru, &holder));
            }
            let gone = single::end(engine.parent) & single::end(engine.pid);
            single::wait_webview(profile_dir);
            journal::line(&format!("прошлая копия завершена по просьбе: {gone}"));
            return start(&args)
                .map(|(env, panel)| (env, panel, args))
                .map_err(failed);
        }
        _ => {}
    }
    Err(busy_text(ru, &holder))
}

/// Кто держит папку профиля движком с другими параметрами.
#[derive(Debug, PartialEq)]
enum Holder {
    Efirra,
    OldCopy(single::Engine),
    Other(String),
    Unknown,
}

fn busy_holder(engines: &[single::Engine]) -> Holder {
    let Some(engine) = engines.first() else {
        return Holder::Unknown;
    };
    let name = engine.parent_name.as_str();
    if name == crate::tab_audio::APP_EXE {
        Holder::Efirra
    } else if name.starts_with("vervalivo") && engine.parent != std::process::id() {
        Holder::OldCopy(engine.clone())
    } else if name.is_empty() {
        Holder::Unknown
    } else {
        Holder::Other(name.to_string())
    }
}

/// Сообщение «папка профиля занята» на языке Vervalivo.
fn busy_text(ru: bool, holder: &Holder) -> String {
    let who = match (holder, ru) {
        (Holder::Efirra, _) => "Efirra".to_string(),
        (Holder::OldCopy(e), true) => format!("прошлая копия Vervalivo, процесс {}", e.parent),
        (Holder::OldCopy(e), false) => {
            format!("a previous copy of Vervalivo, process {}", e.parent)
        }
        (Holder::Other(name), _) => name.clone(),
        (Holder::Unknown, true) => "другая программа".to_string(),
        (Holder::Unknown, false) => "another program".to_string(),
    };
    if ru {
        format!(
            "Папку профиля Vervalivo занимает движок WebView2 с другими настройками ({who}).\n\n\
             Закройте эту программу и откройте Vervalivo снова. Подробности — в vervalivo.log \
             в папке данных Vervalivo."
        )
    } else {
        format!(
            "The Vervalivo profile folder is in use by a WebView2 engine with other settings \
             ({who}).\n\nClose that program and open Vervalivo again. Details are in \
             vervalivo.log in the Vervalivo data folder."
        )
    }
}

fn wake() {
    QUEUE.with(|q| {
        if let Some(q) = q.borrow().as_ref() {
            q.wake();
        }
    });
}

pub(crate) fn push(event: Event) {
    QUEUE.with(|q| {
        if let Some(q) = q.borrow().as_ref() {
            q.push(event);
        }
    });
}

/// Новое окно браузера (Ctrl+N, вкладку вынесли, окна прошлого раза). Показано сразу.
pub(crate) fn new_window(place: Option<session::SavedWindow>) -> Option<HWND> {
    let class = CLASS.with(|c| c.borrow().clone());
    let window = create_window(&class, false).ok()?;
    refresh_frame(window);
    show_window(window, place);
    Some(window)
}

/// Сколько точек развёрнутое окно оставляет автоскрытой панели задач, чтобы она выдвигалась.
const AUTOHIDE_GAP: i32 = 2;

/// У каких краёв монитора окна спрятана панель задач: слева, сверху, справа, снизу.
fn autohide_taskbar_edges(window: HWND) -> [bool; 4] {
    use windows::Win32::Graphics::Gdi::MonitorFromRect;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, APPBARDATA};
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return [false; 4];
    }
    // ABM_GETAUTOHIDEBAREX на Windows 10 01.12 ответил «нет» у всех краёв при включённом
    // автоскрытии. Берём состояние (ABS_AUTOHIDE) и край по окну самой панели на этом мониторе
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    const ABS_AUTOHIDE: usize = 1;
    if unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) } & ABS_AUTOHIDE == 0 {
        return [false; 4];
    }
    let mon = info.rcMonitor;
    let mut edges = [false; 4];
    let mut bars = Vec::new();
    unsafe {
        if let Ok(main) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            bars.push(main);
        }
        let mut prev = None;
        while let Ok(bar) = FindWindowExW(None, prev, w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        {
            bars.push(bar);
            prev = Some(bar);
            if bars.len() > 8 {
                break;
            }
        }
    }
    for bar in bars {
        let mut r = RECT::default();
        if unsafe { GetWindowRect(bar, &mut r) }.is_err()
            || unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST) } != monitor
        {
            continue;
        }
        let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let (mx, my) = ((mon.left + mon.right) / 2, (mon.top + mon.bottom) / 2);
        if r.right - r.left >= r.bottom - r.top {
            edges[if cy > my { 3 } else { 1 }] = true;
        } else {
            edges[if cx > mx { 2 } else { 0 }] = true;
        }
    }
    edges
}

/// Рабочая область монитора окна (без закреплённой панели задач; с автоскрытой — весь монитор).
fn work_rect(window: HWND) -> Option<RECT> {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info.rcWork)
}

/// Пересчитать рамку окна: без системного заголовка (`WM_NCCALCSIZE`).
fn refresh_frame(window: HWND) {
    unsafe {
        let _ = SetWindowPos(
            window,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

fn register_class(class_name: &HSTRING) -> Result<(), String> {
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| format!("модуль: {e}"))?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            // значок из ресурсов exe (build.rs, номер 1)
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hbrBackground: CreateSolidBrush(COLORREF(0x0022_130e)),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err("класс окна не зарегистрировался".into());
        }
        Ok(())
    }
}

/// `host` — невидимое окно только для сообщений (его не находит второй запуск).
fn create_window(class_name: &HSTRING, host: bool) -> Result<HWND, String> {
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| format!("модуль: {e}"))?;
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            w!("Vervalivo"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1280,
            800,
            host.then_some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| format!("окно не создалось: {e}"))
        .inspect(|&window| {
            if !host {
                set_window_icons(window, instance.into());
            }
        })
    }
}

/// Значки окна явно, большой и маленький нужного размера: одного значка класса панели задач
/// бывает мало — 01.12 кнопка запущенного Vervalivo на панели была пустой.
fn set_window_icons(window: HWND, instance: windows::Win32::Foundation::HINSTANCE) {
    unsafe {
        for (kind, w, h) in [
            (ICON_BIG, SM_CXICON, SM_CYICON),
            (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
        ] {
            let icon = LoadImageW(
                Some(instance),
                PCWSTR(1 as _),
                IMAGE_ICON,
                GetSystemMetrics(w),
                GetSystemMetrics(h),
                LR_DEFAULTCOLOR,
            );
            if let Ok(icon) = icon {
                SendMessageW(
                    window,
                    WM_SETICON,
                    Some(WPARAM(kind as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
            }
        }
    }
}

/// Окно там, где его закрыли, если тот монитор ещё на месте.
fn show_window(window: HWND, saved: Option<session::SavedWindow>) {
    unsafe {
        let Some(w) = saved else {
            let _ = ShowWindow(window, SW_SHOWNORMAL);
            return;
        };
        let rect = RECT {
            left: w.left,
            top: w.top,
            right: w.right,
            bottom: w.bottom,
        };
        if MonitorFromRect(&rect, MONITOR_DEFAULTTONULL).is_invalid() {
            let _ = ShowWindow(window, SW_SHOWNORMAL);
            return;
        }
        let placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            showCmd: if w.maximized {
                SW_SHOWMAXIMIZED.0 as u32
            } else {
                SW_SHOWNORMAL.0 as u32
            },
            rcNormalPosition: rect,
            ..Default::default()
        };
        let _ = SetWindowPlacement(window, &placement);
    }
}

/// Разбор очереди. Окно может прийти сюда повторно (например, из SetWindowPos),
/// тогда приложение уже занято и события подождут следующего круга.
fn drain() {
    let Some(queue) = QUEUE.with(|q| q.borrow().clone()) else {
        return;
    };
    APP.with(|a| {
        let Ok(mut app) = a.try_borrow_mut() else {
            return;
        };
        let Some(app) = app.as_mut() else { return };
        while let Some(event) = queue.pop() {
            guarded(|| app.handle(event));
        }
        guarded(|| app.flush());
    });
}

/// Ошибка в коде на одном событии — не повод терять все окна: место уже в журнале
/// (`journal::log_panics`), остальные события идут дальше. Без этого паника доходит до оконной
/// процедуры, и Windows завершает процесс.
fn guarded(f: impl FnOnce()) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
}

fn with_app(f: impl FnOnce(&mut Browser)) -> bool {
    let done = APP.with(|a| match a.try_borrow_mut() {
        Ok(mut app) => match app.as_mut() {
            Some(app) => {
                guarded(|| f(app));
                true
            }
            None => false,
        },
        Err(_) => false,
    });
    wake();
    done
}

extern "system" fn window_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_DRAIN => {
            drain();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TICK => {
            push(Event::Tick);
            LRESULT(0)
        }
        browser::WM_UPDATE => {
            // поток обновления отдал результат
            let boxed = unsafe { Box::from_raw(lparam.0 as *mut browser::UpdateFound) };
            push(Event::Update(*boxed));
            LRESULT(0)
        }
        winauth::WM_AUTH => {
            // окно Windows «это вы?» ответило (`winauth`)
            push(Event::Auth(wparam.0));
            LRESULT(0)
        }
        browser::WM_TRANSLATED => {
            // поток перевода страницы отдал результат
            let boxed = unsafe { Box::from_raw(lparam.0 as *mut browser::PageTranslated) };
            push(Event::PageTranslated(*boxed));
            LRESULT(0)
        }
        browser::WM_ICON => {
            // поток значка отдал результат
            let boxed = unsafe { Box::from_raw(lparam.0 as *mut browser::TileIcon) };
            push(Event::TileIcon(*boxed));
            LRESULT(0)
        }
        browser::WM_INSTALLED => {
            // поток установки отдал результат: забираем коробку, которую он отдал
            let boxed = unsafe { Box::from_raw(lparam.0 as *mut browser::Installed) };
            push(Event::Installed(*boxed));
            LRESULT(0)
        }
        browser::WM_VPN => {
            // поток спросил прокси, отвечает ли он
            push(Event::VpnAlive(lparam.0 as u32, wparam.0 != 0));
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::VPN_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), browser::VPN_TIMER);
            }
            push(Event::VpnLate);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::POPUP_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), browser::POPUP_TIMER);
            }
            push(Event::PopupLoaded);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::CYCLE_TIMER => {
            push(Event::CycleCheck);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::SIDE_TIMER => {
            push(Event::SideStep);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::COVER_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), browser::COVER_TIMER);
            }
            push(Event::CoverCheck);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::CAPTURE_TIMER => {
            push(Event::CaptureCheck);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::DOWNLOAD_TIMER => {
            push(Event::DownloadTick);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::PIP_TIMER => {
            push(Event::PipStep);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::STUCK_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), browser::STUCK_TIMER);
            }
            push(Event::StuckCheck);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::EXT_READY_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), browser::EXT_READY_TIMER);
            }
            push(Event::ExtensionsReady);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::CLIP_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), browser::CLIP_TIMER);
            }
            push(Event::ClearClipboard);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == browser::ADOPT_TIMER => {
            unsafe {
                let _ = KillTimer(Some(window), browser::ADOPT_TIMER);
            }
            push(Event::Adopt);
            LRESULT(0)
        }
        WM_NCCALCSIZE if wparam.0 != 0 => unsafe {
            // свой заголовок: системный убираем, рамки по бокам и снизу оставляем
            let style = GetWindowLongW(window, GWL_STYLE) as u32;
            if style & WS_CAPTION.0 != WS_CAPTION.0 {
                return DefWindowProcW(window, msg, wparam, lparam);
            }
            let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
            let whole = params.rgrc[0];
            let top = whole.top;
            let result = DefWindowProcW(window, msg, wparam, lparam);
            params.rgrc[0].top = top;
            if IsZoomed(window).as_bool() {
                // развёрнутое окно Windows выносит за край экрана на толщину рамки: страница —
                // это всё окно в пределах рабочей области
                if let Some(mon) = work_rect(window) {
                    params.rgrc[0] = RECT {
                        left: whole.left.max(mon.left),
                        top: whole.top.max(mon.top),
                        right: whole.right.min(mon.right),
                        bottom: whole.bottom.min(mon.bottom),
                    };
                }
                // автоскрытая панель задач: окно, чья страница во весь монитор, Windows считает
                // полноэкранным и панель не выдвигает. Оставляем ей 2 точки у её края, как
                // Chrome (размер самого развёрнутого окна Windows менять не даёт — 01.12)
                let edges = autohide_taskbar_edges(window);
                let rect = &mut params.rgrc[0];
                if edges[0] {
                    rect.left += AUTOHIDE_GAP;
                }
                if edges[1] {
                    rect.top += AUTOHIDE_GAP;
                }
                if edges[2] {
                    rect.right -= AUTOHIDE_GAP;
                }
                if edges[3] {
                    rect.bottom -= AUTOHIDE_GAP;
                }
            }
            result
        },
        WM_NCHITTEST => unsafe {
            let hit = DefWindowProcW(window, msg, wparam, lparam);
            if hit.0 as u32 != HTCLIENT {
                return hit;
            }
            let mut p = windows::Win32::Foundation::POINT {
                x: (lparam.0 & 0xffff) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xffff) as i16 as i32,
            };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(window, &mut p);
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(window).max(96) as i32;
            let band = browser::FRAME_TOP * dpi / 96;
            let mut client = RECT::default();
            let _ = GetClientRect(window, &mut client);
            // полоса сверху над панелью — тянуть окно за верхний край
            if p.y < band && !IsZoomed(window).as_bool() {
                return LRESULT(if p.x < band * 2 {
                    HTTOPLEFT
                } else if p.x >= client.right - band * 2 {
                    HTTOPRIGHT
                } else {
                    HTTOP
                } as isize);
            }
            // свободное место полосы вкладок (WebView2 отдаёт его окну) — заголовок
            if p.y < band + browser::STRIP_HEIGHT * dpi / 96 {
                return LRESULT(HTCAPTION as isize);
            }
            hit
        },
        WM_SIZE => {
            let minimized = wparam.0 as u32 == SIZE_MINIMIZED;
            let done = with_app(|app| app.window_resized(window, minimized));
            if !done && !minimized {
                push(Event::Layout(window));
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if wparam.0 & 0xffff != WA_INACTIVE as usize {
                push(Event::Activated(window));
            }
            unsafe { DefWindowProcW(window, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            // окно закрывает браузер: последнее — с сохранением сессии и выходом
            push(Event::CloseWindow(window));
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // Windows подсказывает новый размер окна для нового масштаба
            let r = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    window,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            push(Event::Layout(window));
            LRESULT(0)
        }
        WM_COPYDATA => {
            // второй запуск прислал адреса, или команда Efirra
            let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            if cds.lpData.is_null() {
                return LRESULT(0);
            }
            if cds.dwData == efirra::MAGIC && cds.cbData <= 64 * 1024 {
                let data = unsafe {
                    std::slice::from_raw_parts(cds.lpData as *const u16, cds.cbData as usize / 2)
                };
                let (answer, ask) = efirra::handle(&String::from_utf16_lossy(data));
                match ask {
                    Some(efirra::Ask::Open(open)) => push(Event::EfirraOpen(open)),
                    Some(efirra::Ask::TabAudio(audio)) => push(Event::EfirraAudio(audio)),
                    Some(efirra::Ask::Capture(window, seconds)) => {
                        push(Event::EfirraCapture(window, seconds))
                    }
                    None => {}
                }
                return LRESULT(answer);
            }
            if cds.dwData != single::MAGIC {
                return LRESULT(0);
            }
            let data = unsafe {
                std::slice::from_raw_parts(cds.lpData as *const u16, cds.cbData as usize / 2)
            };
            push(Event::Open(single::decode(data)));
            LRESULT(1)
        }
        WM_SETFOCUS => {
            with_app(|app| {
                if app.focus_window(window) {
                    app.focus_page();
                }
            });
            LRESULT(0)
        }
        WM_ENDSESSION if wparam.0 != 0 => {
            // выход из Windows: окна не закроются по-хорошему, сессию пишем сейчас
            with_app(|app| app.save_now());
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(parent_name: &str, parent: u32) -> single::Engine {
        single::Engine {
            pid: 1,
            parent,
            parent_name: parent_name.into(),
        }
    }

    #[test]
    fn who_holds_the_profile() {
        assert_eq!(busy_holder(&[]), Holder::Unknown);
        assert_eq!(busy_holder(&[engine("efirra.exe", 5)]), Holder::Efirra);
        let old = engine("vervalivo.exe", 5);
        assert_eq!(
            busy_holder(std::slice::from_ref(&old)),
            Holder::OldCopy(old)
        );
        // движок запустили мы сами — не «прошлая копия»
        assert_eq!(
            busy_holder(&[engine("vervalivo.exe", std::process::id())]),
            Holder::Other("vervalivo.exe".into())
        );
        assert_eq!(busy_holder(&[engine("", 5)]), Holder::Unknown);
        assert!(busy_text(true, &Holder::Efirra).contains("(Efirra)"));
        assert!(busy_text(false, &Holder::Unknown).contains("another program"));
    }
}

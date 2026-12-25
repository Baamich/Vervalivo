//! Браузер: панель сверху (своя страница) и вкладки (по WebView2 на каждую) под ней.
//!
//! Обработчики WebView2 ничего не меняют сами: кладут событие в очередь и будят окно.
//! Очередь разбирается в цикле сообщений, поэтому ни вложенных циклов, ни двойных заимствований.

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    take_pwstr, AcceleratorKeyPressedEventHandler,
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, BrowserProcessExitedEventHandler,
    CallDevToolsProtocolMethodCompletedHandler, ClearBrowsingDataCompletedHandler,
    ContainsFullScreenElementChangedEventHandler, ContextMenuRequestedEventHandler,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DevToolsProtocolEventReceivedEventHandler, DocumentTitleChangedEventHandler,
    DownloadStartingEventHandler, ExecuteScriptCompletedHandler, FaviconChangedEventHandler,
    FindActiveMatchIndexChangedEventHandler, FindMatchCountChangedEventHandler,
    FindStartCompletedHandler, FrameChildFrameCreatedEventHandler, FrameCreatedEventHandler,
    FrameWebMessageReceivedEventHandler, HistoryChangedEventHandler,
    IsDocumentPlayingAudioChangedEventHandler, IsMutedChangedEventHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, ProcessFailedEventHandler,
    ScreenCaptureStartingEventHandler, ServerCertificateErrorDetectedEventHandler,
    ShowSaveAsUICompletedHandler, SourceChangedEventHandler, TrySuspendCompletedHandler,
    WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
    WindowCloseRequestedEventHandler, ZoomFactorChangedEventHandler,
};
use windows::core::{Interface, Result as WinResult, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::POINT;
use windows::Win32::Foundation::{E_FAIL, E_POINTER, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, ScreenToClient,
    SetWindowRgn, RGN_OR,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetActiveWindow, GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GetAncestor, GetClientRect, GetWindow, GetWindowPlacement, GetWindowRect,
    IsIconic, IsWindowVisible, IsZoomed, KillTimer, PostMessageW, PostQuitMessage,
    SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, WindowFromPoint,
    GA_ROOT, GW_CHILD, GW_HWNDNEXT, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED, WINDOWPLACEMENT, WM_APP, WM_CLOSE,
};

use crate::address;
use crate::bookmarks::Bookmarks;
use crate::history::{self, History};
use crate::keys::{self, Action, Mods};
use crate::pages;
use crate::session::{self, SavedTab, SavedWin, SavedWindow, Session};
use crate::settings::{Settings, ENGINES};

/// Сообщение окну: в очереди есть события.
pub const WM_DRAIN: u32 = WM_APP + 1;

/// Сообщение окну от потока установки расширения; в LPARAM — `Box<Installed>`.
pub const WM_INSTALLED: u32 = WM_APP + 2;

/// Итог установки из магазина: id в магазине и папка или ошибка.
pub type Installed = (String, Result<PathBuf, String>);

/// Сообщение окну от потока обновления; в LPARAM — `Box<UpdateFound>`.
pub const WM_UPDATE: u32 = WM_APP + 4;

/// Итог проверки обновления: `Ok(None)` — новее нет, `Ok(Some)` — скачано и сверено.
pub type UpdateFound = Result<Option<(crate::update::Release, PathBuf)>, String>;

/// Сообщение окну от потока значка плитки; в LPARAM — `Box<TileIcon>`.
pub const WM_ICON: u32 = WM_APP + 3;
/// Сообщение окну от потока перевода страницы; в LPARAM — `Box<PageTranslated>`.
pub const WM_TRANSLATED: u32 = WM_APP + 5;
/// Сообщение окну от потока, который проверял прокси: в WPARAM — отвечает ли, в LPARAM — номер.
pub const WM_VPN: u32 = WM_APP + 9;
/// Вкладка и перевод её текста (или почему не вышло).
pub type PageTranslated = (u32, Result<Vec<String>, String>);

/// Значок с сайта: id плитки новой вкладки и её адрес или 0 и сайт закладки;
/// значок (`None` — не нашёлся).
pub type TileIcon = (u32, String, Option<String>);

/// Таймер повторного замера окна кнопки: приложения в нём дорисовываются после загрузки.
pub const POPUP_TIMER: usize = 3;

/// Когда мерить окно кнопки ещё раз после загрузки, мс.
const POPUP_REMEASURE: [u32; 3] = [400, 1200, 3000];

/// Таймер перебора Ctrl+Tab: отпустили Ctrl — выбор сделан.
pub const CYCLE_TIMER: usize = 5;

/// Таймер выезда боковой панели перевода.
pub const SIDE_TIMER: usize = 4;

/// Таймер «усыновления»: через полсекунды после появления чужой страницы смотрим, наша ли она.
pub const ADOPT_TIMER: usize = 2;
/// Повторить проверку перекрытого окна (`cover.rs`) после смены активного окна.
pub const COVER_TIMER: usize = 7;
/// Раз в секунду, пока Efirra снимает окно: не кончился ли срок, который она назвала.
pub const CAPTURE_TIMER: usize = 12;
/// Пока что-то качается, раз в секунду спрашиваем WebView2 сами: о ходе и о конце он иногда молчит
/// (файл уже на месте, а в списке «качается»; поймано стендом 2026-12-22).
pub const DOWNLOAD_TIMER: usize = 13;
/// Слежение за мини-окном видео, пока оно открыто (`pip.rs`).
pub const PIP_TIMER: usize = 14;
/// VPN-расширение включили, а оно само не подключилось: показать его окно.
pub const VPN_TIMER: usize = 15;
/// Сколько процентов памяти Windows занято, когда уснувшие вкладки выгружаются сразу.
const TIGHT_MEMORY: u32 = 85;

/// Занятая память Windows, проценты.
fn memory_load() -> Option<u32> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut status) }
        .ok()
        .map(|_| status.dwMemoryLoad)
}

/// Проверка повисшей первой загрузки новой страницы.
pub const STUCK_TIMER: usize = 8;
/// Не ждать расширения запуска дольше этого: первые переходы вкладок идут сами.
pub const EXT_READY_TIMER: usize = 11;
/// Стереть скопированный пароль из буфера обмена.
pub const CLIP_TIMER: usize = 10;
/// Через сколько смотреть, не повисла ли первая загрузка (сайт так и не ответил).
const STUCK_AFTER: Duration = Duration::from_secs(12);
/// Через сколько смотреть, началась ли она вообще.
const UNSTARTED_AFTER: Duration = Duration::from_secs(3);

/// Окно во весь экран по F11: Esc его выключает (страницам Esc в остальное время не трогаем).
static KEY_FULLSCREEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Ширина боковой панели слева (логотип, пространства, история, настройки), точки.
pub const RAIL_WIDTH: i32 = 40;

/// Экран уснувшей вкладки.
const SLEEP_URL: &str = "vervalivo://sleep/";

/// Высота панели (вкладки + адресная строка) в точках при масштабе 100 %.
pub const BAR_HEIGHT: i32 = 64;

/// Панель закладок под адресной строкой, когда есть хоть одна закладка.
const MARKS_HEIGHT: i32 = 26;

/// Когда невидимая вкладка засыпает (TrySuspend: процессор ноль, память в файл подкачки)
/// и когда выгружается совсем (процесс страницы закрыт, остаются адрес и заголовок;
/// история «назад» теряется). `VERVALIVO_SLEEP_SECS` — своё время сна для проверок, выгрузка — ×6.
fn sleep_times(space: &crate::spaces::Space) -> (Duration, Option<Duration>) {
    if let Some(secs) = std::env::var("VERVALIVO_SLEEP_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    {
        return (
            Duration::from_secs(secs),
            Some(Duration::from_secs(secs * 6)),
        );
    }
    space.times()
}

/// Сайт для экрана сна: обычные страницы, не свои и не пустые.
fn dozes(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Сайт в списке «не усыплять» (по сайту, не по адресу).
fn sleeps_never(never: &[String], url: &str) -> bool {
    crate::bookmarks::host_of(url).is_some_and(|h| never.contains(&h))
}

/// Полоса над панелью для изменения размера окна за верхний край (своя рамка без заголовка).
pub const FRAME_TOP: i32 = 4;
/// Высота полосы вкладок: её свободное место — заголовок окна.
pub const STRIP_HEIGHT: i32 = 30;

/// Сколько закрытых вкладок помним для Ctrl+Shift+T.
const CLOSED_LIMIT: usize = 25;

const CHROME_PAGE: &str = include_str!("../ui/chrome.html");

/// Страница панели с логотипом внутри: панель грузится строкой и файлов не читает.
fn chrome_page() -> String {
    const LOGO: &[u8] = include_bytes!("../icons/logo64.png");
    CHROME_PAGE.replace(
        "{{LOGO}}",
        &format!("data:image/png;base64,{}", crate::extensions::base64(LOGO)),
    )
}

pub enum Event {
    Created(u32, Option<ICoreWebView2Controller>),
    Changed(u32),
    Loading(u32, bool),
    /// Загрузка закончилась: успешно или нет.
    Loaded(u32, bool),
    /// Страница не открылась: код ошибки WebView2 — рисуем свою страницу ошибки.
    /// Переход не удался: код и адрес, куда шли (пусто — не знаем).
    /// Последнее — код ответа сайта (0 — не ответил).
    Failed(u32, COREWEBVIEW2_WEB_ERROR_STATUS, String, i32),
    Fullscreen(u32),
    CloseRequested(u32),
    /// Скрипт видео (`pip.rs`): вкладка, рамка внутри неё (`None` — сама страница), сообщение.
    Pip(u32, Option<ICoreWebView2Frame>, String),
    /// Ползунок громкости мини-окна: новая громкость.
    PipSlide(f64),
    PipStep,
    /// Страница давно не отвечает (занята скриптом), но процесс жив.
    Hung(u32),
    Crashed(u32),
    Suspended(u32, bool),
    NewWindow {
        opener: u32,
        args: ICoreWebView2NewWindowRequestedEventArgs,
        deferral: ICoreWebView2Deferral,
        background: bool,
    },
    /// Сообщение панели окна.
    Panel(HWND, String),
    /// Процесс страницы панели упал: загрузить панель заново.
    PanelCrashed(HWND),
    /// Процесс браузера WebView2 завершился (обновление, сбой): все страницы мертвы.
    BrowserGone,
    /// Сообщение от своей страницы `vervalivo://` во вкладке.
    Internal(u32, String),
    Key(Action),
    /// Размер или масштаб окна поменялся.
    Layout(HWND),
    /// Окно стало активным: туда откроются ссылки из других программ.
    Activated(HWND),
    /// Крестик окна (или закрыли последнюю вкладку).
    CloseWindow(HWND),
    Tick,
    /// Адреса от второго запуска; пусто — просто новая вкладка.
    Open(Vec<String>),
    /// Сайт просит разрешение (камера, микрофон…): спросим в панели.
    Permission(crate::permissions::Ask),
    /// Страница начала загрузку: окно WebView2 не показываем, своё.
    /// Загрузка началась во вкладке.
    Download(
        u32,
        ICoreWebView2DownloadStartingEventArgs,
        ICoreWebView2Deferral,
    ),
    /// Загрузка продвинулась (`false`) или сменила состояние (`true`).
    DownloadChanged(u32, bool),
    /// Пора спросить, как идут загрузки (`DOWNLOAD_TIMER`).
    DownloadTick,
    /// Сообщение скрипта паролей из его изолированного мира: адрес страницы (от WebView2), JSON
    /// и номер контекста этого мира (туда же потом подстановка).
    Password(u32, String, String, i64),
    /// Исходный код страницы получен (адрес, ответ протокола отладки).
    Source(String, String),
    /// Выбрали наш пункт в контекстном меню вкладки.
    Menu(u32, crate::menu::Pick),
    /// Расширение встало: кнопка на панель.
    Extension(crate::extensions::Ext),
    /// Окно кнопки расширения: WebView2 создан, страница загружена, размер содержимого, закрыть.
    PopupCreated(Option<ICoreWebView2Controller>),
    PopupLoaded,
    PopupSize(i32, i32),
    ClosePopup,
    /// Служебное расширение VPN встало (номер) или нет; страница задания создана; её ответ.
    VpnHelper(Option<String>),
    VpnView(Option<ICoreWebView2Controller>),
    VpnAnswer(String),
    /// Прокси движка поменялся: «номер расширения режим.чей» (`vpn::note`).
    VpnNote(String),
    /// Прокси не принял имя и пароль.
    VpnRefused,
    /// Отвечает ли прокси (номер проверки, ответ).
    VpnAlive(u32, bool),
    /// Прошло время, за которое VPN-расширение подключается само.
    VpnLate,
    /// Расширение из окна своей кнопки открывает вкладку.
    PopupTab(String),
    /// История вкладки у движка (ответ `Page.getNavigationHistory`).
    Trail(u32, String),
    /// Поиск по странице: изменились номер или число совпадений.
    FindChanged(u32),
    /// Протокол отладки: id страницы-«цели» одного из наших WebView2.
    OwnTarget(String),
    Installed(Installed),
    /// Расширение открыло своё окно (цель протокола отладки без хозяина-WebView2): забрать вкладкой.
    TargetCreated(String),
    /// Пора проверить новые страницы: не повисла ли первая загрузка.
    StuckCheck,
    /// Пора стереть скопированный пароль из буфера обмена.
    ClearClipboard,
    /// Расширения запуска встали (или не дождались — по таймеру): первые переходы вкладок можно.
    ExtensionsReady,
    /// Ответ окна Windows «это вы?» (`winauth`).
    Auth(usize),
    /// У цели появился адрес (`Target.targetInfoChanged`).
    TargetUrl(String),
    Adopt,
    /// Ответ `Target.getTargets`.
    Targets(String),
    /// Боковая панель перевода: WebView2 создан, сообщение её страницы, шаг выезда, процесс упал.
    SideCreated(Option<ICoreWebView2Controller>),
    SideMessage(String),
    SideStep,
    SideGone,
    TileIcon(TileIcon),
    /// Масштаб страницы вкладки поменялся (Ctrl+колесо, Ctrl+±).
    Zoom(u32),
    /// Проверить, держат ли ещё Ctrl во время перебора Ctrl+Tab.
    CycleCheck,
    /// Сменилось активное окно Windows: не закрыто ли наше целиком (`cover.rs`).
    Foreground,
    /// На странице магазина нажали его кнопку «Установить».
    StoreInstall(u32),
    /// На странице встали в поле входа: пора включить канал скрипта паролей.
    PwHint(u32),
    /// Появился изолированный мир скрипта паролей (номер контекста).
    PwWorld(u32, i64),
    /// «Всё равно перейти» на своей странице ошибки сертификата: вкладка и адрес документа.
    CertProceed(u32, String),
    /// Текст страницы для перевода собран (ответ `page_translate::COLLECT`).
    PageText(u32, String),
    /// Перевод пришёл из потока.
    PageTranslated(PageTranslated),
    /// Повторная проверка: игра разворачивается на весь экран уже после того, как стала активной.
    CoverCheck,
    /// Efirra просит открыть адрес: вкладка не засыпает никогда.
    EfirraOpen(crate::efirra::Open),
    /// Efirra снимает окно (номер окна) ещё столько секунд; 0 — перестала.
    EfirraCapture(isize, u32),
    /// Проверить, не кончился ли срок съёмки окон.
    CaptureCheck,
    /// Efirra просит звук вкладки в свой канал (`tab_audio`): канал уже открыт и проверен.
    EfirraAudio(crate::efirra::TabAudio),
    /// Страница вкладки просит снимать экран или вкладку (`getDisplayMedia`).
    Capture(crate::permissions::Capture),
    /// Скрипт звука вкладки прислал блок или весть: вкладка, сообщение, контекст его мира.
    TabAudio(u32, String, i64),
    Update(UpdateFound),
    /// Экран сна окна: WebView2 создан, сообщение его страницы, процесс упал.
    SleepCreated(HWND, Option<ICoreWebView2Controller>),
    SleepMessage(HWND, String),
    SleepGone(HWND),
}

/// Очередь событий. Окно будим, только когда она была пуста.
pub struct Queue {
    items: RefCell<VecDeque<Event>>,
    window: HWND,
}

impl Queue {
    pub fn new(window: HWND) -> Rc<Self> {
        Rc::new(Self {
            items: RefCell::new(VecDeque::new()),
            window,
        })
    }

    pub fn push(&self, event: Event) {
        let mut items = self.items.borrow_mut();
        // адрес, история, заголовок и значок меняются пачкой: одного обновления вкладки хватит
        if let (Event::Changed(id), Some(Event::Changed(last))) = (&event, items.back()) {
            if id == last {
                return;
            }
        }
        let wake = items.is_empty();
        items.push_back(event);
        if wake {
            unsafe {
                let _ = PostMessageW(Some(self.window), WM_DRAIN, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Разбудить окно, если в очереди что-то есть: сигнал мог потеряться, пока приложение
    /// было занято или ещё не создано (вложенные циклы ожидания WebView2).
    pub fn wake(&self) {
        if !self.items.borrow().is_empty() {
            unsafe {
                let _ = PostMessageW(Some(self.window), WM_DRAIN, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn pop(&self) -> Option<Event> {
        self.items.borrow_mut().pop_front()
    }
}

struct Page {
    controller: ICoreWebView2Controller,
    view: ICoreWebView2,
    /// Первый адрес вкладки, пока ждём расширения запуска (`ExtensionsReady`).
    first_url: Rc<RefCell<Option<String>>>,
    /// `Runtime.enable` у вкладки уже включён (ради канала скрипта паролей): включаем только
    /// там, где встали в поле входа, — иначе каждая страница слала бы браузеру свой console.log.
    pw_runtime: Cell<bool>,
    /// Первый переход страницы уже отдан (из ответа на скрипт паролей или проверкой
    /// `check_stuck`, если ответ так и не пришёл).
    navigated: Rc<Cell<bool>>,
}

struct Tab {
    id: u32,
    page: Option<Page>,
    /// WebView2 для вкладки уже создаётся.
    creating: bool,
    /// Куда перейти, когда страница появится.
    pending: Option<String>,
    /// Открыта из `window.open`: странице отдадим новое окно.
    new_window: Option<(
        ICoreWebView2NewWindowRequestedEventArgs,
        ICoreWebView2Deferral,
    )>,
    /// Вкладка, из которой открыли эту: при закрытии возвращаемся к ней.
    opener: Option<u32>,
    /// Адрес ссылки, которую щёлкнул человек, пока её страница не загрузилась: закроется раньше —
    /// скажем, что вкладку закрыло расширение.
    clicked: Option<String>,
    /// Следующий переход на `vervalivo://` — наш (адресная строка, новая вкладка), его не режем.
    allow_internal: Rc<Cell<bool>>,
    url: String,
    title: String,
    favicon: String,
    loading: bool,
    audio: bool,
    muted: bool,
    hidden_since: Option<Instant>,
    asleep: bool,
    /// Спит: при открытии вместо страницы — экран сна, пока не разбудят.
    dozing: bool,
    /// Открыта из Efirra: не засыпает и не выгружается никогда.
    keep_awake: bool,
    crashed: bool,
    /// Когда страница падала в последнюю минуту: третье падение подряд — больше не
    /// перезагружаем сами, только по «Обновить».
    crashes: Vec<Instant>,
    /// Закреплена: слева, только значок, «закрыть другие» её не трогает.
    pinned: bool,
    group: Option<u32>,
    /// Последняя ошибка загрузки: адрес и код (для повтора с тем же текстом).
    last_error: Option<(String, COREWEBVIEW2_WEB_ERROR_STATUS)>,
    /// «Назад» и «Вперёд» за пределами страницы движка: до сна и выгрузки.
    trail: crate::trail::Trail,
    /// Контекст изолированного мира скрипта паролей в открытом документе: подстановка — туда.
    pw_context: Option<i64>,
    /// Звук вкладки идёт в Efirra: вкладка не засыпает, пока он идёт.
    efirra_audio: Option<AudioLink>,
    /// Звук этой вкладки разрешили отдавать (без «всегда»): сайт и программа. До закрытия вкладки.
    audio_ok: Option<(String, String)>,
}

/// Звук вкладки для Efirra (`tab_audio`).
struct AudioLink {
    writer: crate::tab_audio::Writer,
    /// Кто держит канал.
    app: crate::tab_audio::App,
    /// Сайт, для которого спросили или разрешили.
    origin: String,
    /// Человек разрешил этому сайту (или разрешение запомнено): звук можно слать.
    granted: bool,
    /// Заголовок уже в канале (один раз на канал).
    header: bool,
    /// Ждёт ответа в своём окне разрешения.
    asking: bool,
    /// Захват в этом документе уже идёт или его спросили: второй раз не спрашиваем.
    running: bool,
    /// Скрипт звука только что запущен: его `ScreenCaptureStarting` пропускаем без окна.
    own_capture: Option<Instant>,
    /// Мир скрипта звука: туда — остановка.
    context: Option<i64>,
}

/// Сколько падений страницы за это время считаем «падает сразу после загрузки».
const CRASH_LIMIT: usize = 3;
const CRASH_WINDOW: Duration = Duration::from_secs(60);

/// Сколько ждём `ScreenCaptureStarting` своего скрипта звука после запуска.
const OWN_CAPTURE_WINDOW: Duration = Duration::from_secs(15);

/// Группа вкладок: вкладки группы стоят подряд, группу можно свернуть.
struct Group {
    id: u32,
    name: String,
    color: String,
    collapsed: bool,
    /// Закреплена: стоит слева, сразу за закреплёнными вкладками.
    pinned: bool,
}

/// Цвета групп — ключи; сами цвета в панели.
const GROUP_COLORS: [&str; 9] = [
    "dawn", "red", "yellow", "green", "cyan", "blue", "purple", "pink", "grey",
];

pub struct Browser {
    window: HWND,
    env: ICoreWebView2Environment,
    queue: Rc<Queue>,
    chrome: ICoreWebView2Controller,
    chrome_view: ICoreWebView2,
    tabs: Vec<Tab>,
    active: u32,
    next_id: u32,
    closed: Vec<String>,
    client: RECT,
    dpi: u32,
    page_fullscreen: bool,
    key_fullscreen: bool,
    panel_dirty: bool,
    session_dir: PathBuf,
    session_dirty: bool,
    history: Option<History>,
    bookmarks: Option<Bookmarks>,
    /// Есть ли закладки: видна ли их панель.
    marks: bool,
    settings: Settings,
    /// Насколько панель сейчас выше обычного (подсказки адресной строки), в точках.
    panel_extra: i32,
    /// Меню и карточки поверх страницы: окно панели видно и в них.
    panel_rects: Vec<(f64, f64, f64, f64)>,
    exts: Vec<crate::extensions::Ext>,
    vpn: crate::vpn::State,
    /// Цели протокола отладки, которые наши (панель, вкладки, окно кнопки).
    own_targets: std::collections::HashSet<String>,
    /// Окна, которые открыли расширения: только их забираем вкладками (`is_extension_window`).
    extension_targets: std::collections::HashSet<String>,
    /// Сколько раз уже ждали, пока у чужого окна появится адрес.
    adopt_tries: u32,
    /// Новые страницы на проверку «не повисла ли первая загрузка»: вкладка и когда смотреть.
    stuck: Vec<(u32, Instant)>,
    /// Сайты, которым уже дали играть со звуком сразу (`permissions::allow_autoplay`).
    autoplay: std::collections::HashSet<String>,
    /// Ctrl+Shift+T уже вернул прошлую сессию в этот запуск.
    restored_previous: bool,
    popup: Option<Popup>,
    /// Какое окно кнопки только что закрылось: повторный щелчок по кнопке его не открывает снова.
    popup_closed: Option<(String, Instant)>,
    /// Язык и поисковик для контекстного меню: его правят обработчики страниц.
    menu_words: Rc<RefCell<crate::menu::Words>>,
    /// Вопросы сайтов о разрешениях, на которые ещё не ответили.
    asks: Vec<crate::permissions::Ask>,
    /// Сайты, которые хотят снимать экран или вкладку: ждут своего окна.
    captures: Vec<crate::permissions::Capture>,
    /// Невидимое окно приложения: очередь, таймеры, ответы потоков. Живёт, пока живёт программа.
    host: HWND,
    /// Остальные окна. Окно, с которым сейчас работаем, лежит прямо в полях (`window`, `tabs`…).
    parked: Vec<WinState>,
    /// Окна, целиком закрытые чужим активным окном: их страницы не рисуются, как в свёрнутых.
    covered: Vec<isize>,
    /// Окна, которых давно не видно (свёрнуты или закрыты чужим): их панель и страница отдали память.
    lean: Vec<isize>,
    /// Окна, которые снимает Efirra, и до какого времени: их страницы рисуются и закрытыми, и
    /// свёрнутыми — иначе в эфире серый или чёрный экран.
    captured: Vec<(isize, Instant)>,
    /// Последнее активное окно: туда ссылки из других программ.
    last_active: HWND,
    /// Открыть вкладку, не трогая фокус.
    hold_focus: bool,
    /// Окно, с которым работаем, приватное: без истории, сессии и следов на диске.
    private: bool,
    /// Общая папка всех профилей и имя этого (`None` — основной).
    profile_base: PathBuf,
    profile: Option<String>,
    groups: Vec<Group>,
    next_group: u32,
    downloads: crate::downloads::Downloads,
    passwords: crate::passwords::Passwords,
    /// Плитка без значка, которую только что открыли: вкладка и номер плитки. Значок возьмём у
    /// вкладки, когда сайт догрузится: сам сайт без входа может показать чужую страницу.
    tile_open: Option<(u32, u32)>,
    /// Имя, которое последним ввели на сайте: вкладка, сайт, имя. Для входа в два шага.
    pw_user: Option<(u32, String, String)>,
    /// Предложение сохранить пароль: вкладка, сайт, имя, пароль.
    pw_offer: Option<(u32, String, String, crate::passwords::Secret)>,
    /// Когда подставили пароль: фокус, который вернётся странице, список снова не открывает.
    pw_filled: Option<Instant>,
    /// Пароль в буфере обмена: номер содержимого буфера, когда его положили (стереть через 30 с).
    clip_seq: Option<u32>,
    /// Расширения запуска встали: первые переходы вкладок больше не ждут.
    ext_ready: Rc<Cell<bool>>,
    /// Вкладки, открытые только ради загрузки: закрыть, когда она кончится.
    close_after_download: Vec<u32>,
    /// Показ паролей открыт до (5 минут после подтверждения Windows или своего пароля).
    pw_unlocked: Option<Instant>,
    /// Страница паролей, которая ждёт ответа окна Windows.
    pw_auth_tab: Option<u32>,
    /// Windows сказала, что у учётной записи нет пароля (в этот запуск): можно свой.
    pw_no_windows: bool,
    /// Расширение скачано и ждёт «Установить»: окно, где спросили, id и что оно просит.
    ext_ask: Option<(HWND, String, crate::store::Perms)>,
    /// Сайты этого компьютера и домашней сети, где человек решил пройти мимо ошибки сертификата
    /// (`origin`). Только до выхода; читает обработчик WebView2.
    cert_allowed: Rc<RefCell<HashSet<String>>>,
    /// Исходный код для вкладок `vervalivo://source`: id вкладки, адрес, текст (`None` — не вышло).
    sources: Vec<(u32, String, Option<String>)>,
    /// Обновления расширений за этот запуск уже проверяли.
    ext_checked: bool,
    /// Когда запустились и не перезапускаемся ли уже после падения WebView2.
    started: Instant,
    restarting: bool,
    /// Боковая панель перевода: одна на все окна.
    side: Option<crate::side::Side>,
    /// Пространства (общие на все окна); открытое в окне — `space`, остальные вкладки — `stash`.
    spaces: crate::spaces::Spaces,
    space: u32,
    stash: Vec<Stashed>,
    /// Экран сна окна, с которым работаем.
    sleep_view: Option<SleepView>,
    /// Видео в мини-окне: движок держит одно на все вкладки.
    pip: Option<crate::pip::Pip>,
    /// Последнее обычное окно, закрытое, пока открыто приватное: в сессию, а откроют новое
    /// обычное — его вкладки вернутся туда (как в Chrome).
    last_normal: Option<SavedWin>,
    /// Вкладки окна от недавно открытой к давней (для Ctrl+Tab).
    recent: Vec<u32>,
    /// Что панель окна уже знает: то же самое второй раз не шлём и сессию не пишем.
    panel_sent: String,
    /// Идёт перебор Ctrl+Tab: окно, порядок на его начало, где сейчас.
    cycle: Option<(HWND, Vec<u32>, usize)>,
    /// Обновление Vervalivo: что с ним сейчас (для настроек) и скачанный exe.
    update_state: serde_json::Value,
    update_ready: Option<PathBuf>,
    /// Темы оформления: встроенные и свои из `Themes/`.
    themes: Vec<crate::themes::Theme>,
    /// Плитки новой вкладки и за какими значками уже ходили в этот запуск.
    tiles: crate::tiles::Tiles,
    icon_tried: std::collections::HashSet<String>,
    /// Сайт и значок, которые уже сверили с закладками; закладки изменились — заново.
    icons_seen: HashSet<(String, String)>,
}

/// Своё у каждого окна. Поля те же, что у `Browser`: окна меняются местами (`swap_with`).
/// Вкладки пространства, которое сейчас не открыто в окне.
struct Stashed {
    space: u32,
    tabs: Vec<Tab>,
    active: u32,
}

/// Экран сна окна: своя страница поверх места страницы.
struct SleepView {
    controller: Option<ICoreWebView2Controller>,
    view: Option<ICoreWebView2>,
    ready: bool,
}

struct WinState {
    window: HWND,
    chrome: ICoreWebView2Controller,
    chrome_view: ICoreWebView2,
    tabs: Vec<Tab>,
    active: u32,
    client: RECT,
    dpi: u32,
    page_fullscreen: bool,
    key_fullscreen: bool,
    panel_dirty: bool,
    panel_extra: i32,
    panel_rects: Vec<(f64, f64, f64, f64)>,
    private: bool,
    space: u32,
    stash: Vec<Stashed>,
    sleep_view: Option<SleepView>,
    recent: Vec<u32>,
    panel_sent: String,
}

/// Прослойка в окне кнопки расширения: `chrome.tabs.query({active, currentWindow})` → открытая страница.
const POPUP_SHIM: &str = r#"(() => {
  if (!location.protocol.startsWith("chrome-extension")) return;
  const tabs = globalThis.chrome && chrome.tabs;
  if (!tabs || !tabs.query) return;
  const target = TARGET;
  const original = tabs.query.bind(tabs);
  const pick = (all) => {
    const same = all.filter((t) => t.url === target.url);
    const titled = same.filter((t) => t.title === target.title);
    return (titled.length ? titled : same).slice(-1);
  };
  tabs.query = function (q, callback) {
    if (q && q.active && (q.currentWindow || q.lastFocusedWindow)) {
      const rest = Object.assign({}, q);
      for (const k of ["active", "currentWindow", "lastFocusedWindow", "windowId"]) delete rest[k];
      const found = new Promise((ok) => original(rest, (all) => ok(pick(all || []))));
      if (typeof callback === "function") { found.then(callback); return; }
      return found;
    }
    return original.apply(this, arguments);
  };
})();"#;

/// Кнопка «Установить» самого магазина Chrome Web Store запускает установку Edge: WebView2 показывает
/// «Добавить в Microsoft Edge?», а поставить не может. На странице расширения в магазине её нажатие
/// уходит нам — та же установка, что и по своей кнопке на панели.
const STORE_SCRIPT: &str = r#"(() => {
  if (window.top !== window || location.hostname !== "chromewebstore.google.com") return;
  const wv = window.chrome && window.chrome.webview;
  if (!wv) return;
  const words = /^(установить|добавить в chrome|add to chrome|install|get|получить)$/i;
  addEventListener("click", (e) => {
    if (!location.pathname.startsWith("/detail/")) return;
    const b = e.target.closest && e.target.closest("button");
    if (!b || !words.test((b.textContent || "").trim())) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    try { wv.postMessage({ vzStore: "install" }); } catch {}
  }, true);
})();"#;

/// Окно «Создать клип» на Twitch с открытым чатом (театр, полный экран) наполовину под ним: у окна
/// слой 3000, у чата 3001, а место Twitch считает без ширины чата. Так и в Chrome. Поднимаем окно.
const TWITCH_CLIP_SCRIPT: &str = r#"(() => {
  if (window.top !== window || location.hostname !== "www.twitch.tv") return;
  const css = new CSSStyleSheet();
  css.replaceSync(".clip-editor-popup { z-index: 3002 !important; }");
  document.adoptedStyleSheets.push(css);
})();"#;

/// Подсказка на странице: встали в поле входа — браузер включает канал скрипта паролей
/// (`Runtime.enable` этой вкладки). Подделать её сайт может, но это лишь включит канал у него же.
const PW_HINT_SCRIPT: &str = r#"(() => {
  if (window.top !== window || !/^https?:$/.test(location.protocol)) return;
  const wv = window.chrome && window.chrome.webview;
  if (!wv) return;
  const login = (el) => el instanceof HTMLInputElement && (el.type === "password"
    || (/^(text|email|tel)$/.test(el.type) && (/username|email/.test(el.autocomplete || "")
      || el.type === "email" || /user|login|email|mail|phone|identifier|account/i.test((el.name || "") + " " + (el.id || "")))));
  const hint = (e) => {
    if (!login(e.target)) return;
    removeEventListener("focusin", hint, true);
    try { wv.postMessage({ vzPwHint: true }); } catch {}
  };
  addEventListener("focusin", hint, true);
})();"#;

/// Изолированный мир скрипта паролей: свой глобальный объект, сайт его не видит и туда не пишет.
const PW_WORLD: &str = "vervalivo-pw";
/// Канал скрипта паролей к браузеру (`Runtime.addBinding`): есть только в мире `PW_WORLD`.
const PW_BINDING: &str = "__vervalivoPw";

/// Скрипт паролей на страницах сайтов (только верхний документ, только http/https): замечает
/// вход, просит список у поля входа, заполняет по выбору в панели. Живёт в изолированном мире
/// (`Page.addScriptToEvaluateOnNewDocument` с `worldName`): DOM общий, а переменные, канал к
/// браузеру и функция подстановки — только его. Сайт не может ни прислать браузеру «вход» от
/// имени скрипта, ни подсмотреть подстановку (раньше скрипт жил на странице и говорил с
/// браузером через `chrome.webview`, общий с сайтом).
const PASSWORD_SCRIPT: &str = r#"(() => {
  if (window.top !== window || !/^https?:$/.test(location.protocol)) return;
  const post = (m) => { try { globalThis.__vervalivoPw(JSON.stringify(m)); } catch {} };
  const shown = (e) => e && e.isConnected && e.getClientRects().length > 0 && !e.disabled && !e.readOnly;
  const passwordOf = (root) => [...(root || document).querySelectorAll("input[type=password]")].find(shown);
  const userBefore = (pw) => {
    const all = [...(pw.form || document).querySelectorAll("input")].filter(shown);
    for (let j = all.indexOf(pw) - 1; j >= 0; j--) if (/^(text|email|tel|)$/.test(all[j].type)) return all[j];
    return null;
  };
  // имя часто вводят не рядом с паролем: у Google — на шаге раньше, у Twitch — в другом блоке
  const userLike = (el) => el instanceof HTMLInputElement && /^(text|email|tel)$/.test(el.type)
    && (/username|email/.test(el.autocomplete || "") || el.type === "email"
      || /user|login|email|mail|phone|identifier|account/i.test((el.name || "") + " " + (el.id || "")));
  let lastUser = "";
  const remember = (el) => {
    const v = el.value.trim();
    if (!v || v === lastUser || v.length > 500) return;
    lastUser = v;
    post({ kind: "user", username: v });
  };
  addEventListener("change", (e) => { if (userLike(e.target)) remember(e.target); }, true);
  addEventListener("keydown", (e) => { if (e.key === "Enter" && userLike(e.target)) remember(e.target); }, true);
  // поле с именем может быть уже спрятано (шаг пароля у Google), но значение в нём осталось
  const filledUser = () => {
    const el = [...document.querySelectorAll("input")].find((i) => userLike(i) && i.value.trim());
    return el ? el.value.trim() : "";
  };
  // одно нажатие «Войти» шлёт и click, и submit: второй раз то же самое ничего не меняет
  // (карточка уже стоит). Закрыли её крестиком и сразу нажали «Войти» снова — карточка снова
  const grab = (pw) => {
    if (!pw || !pw.value) return;
    const u = userBefore(pw);
    const name = (u && u.value.trim()) || filledUser() || lastUser;
    post({ kind: "seen", username: name, password: pw.value });
  };
  addEventListener("submit", (e) => grab(passwordOf(e.target)), true);
  addEventListener("keydown", (e) => { if (e.key === "Enter" && e.target.type === "password") grab(e.target); }, true);
  addEventListener("click", (e) => {
    const b = e.target.closest && e.target.closest("button,input[type=submit],[role=button]");
    if (b) grab(passwordOf(b.form) || passwordOf());
  }, true);
  let target = null, open = false, skip = false;
  const close = () => { if (open) { open = false; post({ kind: "blur" }); } };
  // встали в поле входа — список учётных записей у поля (рисует панель, страница его не видит)
  const offer = (el) => {
    if (!(el instanceof HTMLInputElement) || !shown(el)) { close(); return; }
    let pw = el.type === "password" ? el : null;
    if (!pw) { const p = passwordOf(el.form); if (p && userBefore(p) === el) pw = p; }
    if (!pw) { close(); return; }
    target = { user: el.type === "password" ? userBefore(pw) : el, pw };
    const r = el.getBoundingClientRect();
    open = true;
    post({ kind: "focus", rect: [r.left, r.top, r.width, r.height] });
  };
  addEventListener("focusin", (e) => {
    // фокус после нашей же подстановки — список снова не показываем
    if (skip) { skip = false; return; }
    offer(e.target);
  }, true);
  // человек печатает сам — список прочь; щелчок по полю — снова
  addEventListener("input", (e) => {
    if (open && e.isTrusted && target && (e.target === target.user || e.target === target.pw)) close();
  }, true);
  addEventListener("click", (e) => {
    if (!open && e.isTrusted && e.target === document.activeElement) offer(e.target);
  }, true);
  addEventListener("pointerdown", (e) => { if (!target || (e.target !== target.user && e.target !== target.pw)) close(); }, true);
  addEventListener("scroll", close, true);
  addEventListener("keydown", (e) => { if (e.key === "Escape") close(); }, true);
  const set = (el, v) => {
    if (!el) return;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(el, v);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  // канал включился, когда человек уже стоял в поле: показать список сейчас
  globalThis.__vzReady = () => { const el = document.activeElement; if (el && el !== document.body) offer(el); };
  // подстановку зовёт браузер (`Runtime.evaluate` в этом мире), только после щелчка в панели
  globalThis.__vzFill = (f) => {
    if (!f || !target) return;
    set(target.user, f.username);
    set(target.pw, f.password);
    if (f.username) lastUser = f.username;
    open = false;
    skip = document.activeElement !== target.pw;
    target.pw.focus();
  };
})();"#;

/// Окно кнопки расширения: правый край под кнопкой, верх — низ панели (экранные точки).
struct Popup {
    ext: String,
    /// Адрес и заголовок открытой страницы: для расширения это «текущая вкладка».
    page_url: String,
    page_title: String,
    window: HWND,
    controller: Option<ICoreWebView2Controller>,
    right: i32,
    top: i32,
    /// Сколько замеров уже сделано.
    measures: usize,
}

impl Browser {
    /// Процесс браузера WebView2 (движок), 0 — не узнали.
    pub fn engine_pid(&self) -> u32 {
        let mut pid = 0u32;
        unsafe {
            let _ = self.chrome_view.BrowserProcessId(&mut pid);
        }
        pid
    }

    pub fn new(
        window: HWND,
        host: HWND,
        queue: Rc<Queue>,
        // окружение и страница панели (их создаёт запуск, `win.rs`)
        (env, panel): (ICoreWebView2Environment, ICoreWebView2Controller),
        session_dir: PathBuf,
        restore: Session,
        start: Vec<String>,
    ) -> Result<Self, String> {
        let (chrome, chrome_view) = setup_panel(panel, window, &queue)?;
        // скачанные в прошлый раз обновления — на место, потом ставим
        let updated = crate::store::apply_updates(&session_dir.join("Extensions"));
        crate::extensions::load(
            &chrome_view,
            &session_dir.join("Extensions"),
            &queue,
            &updated,
        );
        unsafe {
            remember_target(&chrome_view, &queue);
            watch_targets(&chrome_view, &queue);
            let mut pid = 0u32;
            if chrome_view.BrowserProcessId(&mut pid).is_ok() {
                crate::extwin::watch(pid);
            }
        }
        let (client, dpi) = client_and_dpi(window);
        let downloads = crate::downloads::Downloads::load(&session_dir);
        let passwords = crate::passwords::Passwords::load(&session_dir);
        let tiles = crate::tiles::Tiles::load(&session_dir);
        let spaces = crate::spaces::Spaces::load(&session_dir);
        let space = spaces.first();
        let mut browser = Self {
            window,
            env,
            queue,
            chrome,
            chrome_view,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            closed: Vec::new(),
            client,
            dpi,
            page_fullscreen: false,
            key_fullscreen: false,
            panel_dirty: true,
            session_dir,
            session_dirty: false,
            history: None,
            bookmarks: None,
            marks: false,
            settings: Settings::default(),
            panel_extra: 0,
            panel_rects: Vec::new(),
            exts: Vec::new(),
            vpn: crate::vpn::State::default(),
            own_targets: std::collections::HashSet::new(),
            extension_targets: std::collections::HashSet::new(),
            adopt_tries: 0,
            stuck: Vec::new(),
            autoplay: std::collections::HashSet::new(),
            restored_previous: false,
            popup: None,
            popup_closed: None,
            menu_words: Rc::default(),
            asks: Vec::new(),
            captures: Vec::new(),
            host,
            parked: Vec::new(),
            covered: Vec::new(),
            lean: Vec::new(),
            captured: Vec::new(),
            last_active: window,
            hold_focus: false,
            private: false,
            profile_base: PathBuf::new(),
            profile: None,
            groups: Vec::new(),
            next_group: 1,
            downloads,
            passwords,
            tile_open: None,
            pw_user: None,
            pw_offer: None,
            pw_filled: None,
            clip_seq: None,
            ext_ready: Rc::default(),
            close_after_download: Vec::new(),
            pw_unlocked: None,
            pw_auth_tab: None,
            pw_no_windows: false,
            ext_ask: None,
            cert_allowed: Rc::default(),
            sources: Vec::new(),
            ext_checked: false,
            started: Instant::now(),
            restarting: false,
            side: None,
            spaces,
            space,
            stash: Vec::new(),
            sleep_view: None,
            pip: None,
            last_normal: None,
            recent: Vec::new(),
            panel_sent: String::new(),
            cycle: None,
            themes: Vec::new(),
            update_state: serde_json::json!({ "state": "idle" }),
            update_ready: None,
            tiles,
            icon_tried: std::collections::HashSet::new(),
            icons_seen: HashSet::new(),
        };
        browser.settings = Settings::load(&browser.session_dir);
        browser.vpn_login();
        browser.apply_smart_screen();
        unsafe {
            set_theme(&browser.chrome_view, &browser.settings.theme);
        }
        browser.update_menu_words();
        browser.themes = crate::themes::load(&browser.session_dir, browser.menu_words.borrow().ru);
        unsafe {
            crate::downloads::set_folder(&browser.chrome_view, &browser.settings.download_dir);
        }
        match Bookmarks::open(&browser.session_dir.join("bookmarks.db")) {
            Ok(b) => browser.bookmarks = Some(b),
            Err(e) => eprintln!("[vervalivo] закладки не открылись: {e}"),
        }
        match History::open(&browser.session_dir.join("history.db")) {
            Ok(h) => browser.history = Some(h),
            Err(e) => eprintln!("[vervalivo] история не открылась: {e}"),
        }
        // вкладки прошлого раза не грузим, пока их не откроют: запуск быстрый и лёгкий;
        // первое окно уже есть, остальные создаём
        if browser.settings.startup == "restore" {
            let mut windows = restore.windows.into_iter();
            if let Some(first) = windows.next() {
                browser.restore_tabs(first);
            }
            for saved in windows {
                if browser.add_window(saved.window) {
                    browser.restore_tabs(saved);
                }
            }
            browser.focus_window(window);
        }
        let urls: Vec<_> = start
            .iter()
            .filter_map(|s| address::resolve(s, browser.settings.engine()))
            .collect();
        let linked = !urls.is_empty();
        for url in urls {
            browser.open_tab(Some(url), true, None, None);
        }
        if browser.tabs.is_empty() {
            let start = (browser.settings.startup == "page")
                .then(|| address::resolve(&browser.settings.start_page, browser.settings.engine()))
                .flatten();
            browser.open_tab(start, true, None, None);
        }
        // первый запуск: свой выбор поисковика, как экран выбора в ЕС;
        // открыли ссылкой — выбор рядом, но ссылку не заслоняет
        if browser.settings.search.is_empty() {
            let welcome = format!("{}welcome", pages::PREFIX);
            let open = browser
                .tabs
                .iter()
                .any(|t| pages::name(&t.url) == Some("welcome"));
            if !open {
                browser.open_tab(Some(welcome), !linked, None, None);
            }
        }
        Ok(browser)
    }

    // ---------- окна ----------

    /// Поменять местами окно в полях и `w`.
    fn swap_with(&mut self, w: &mut WinState) {
        use std::mem::swap;
        swap(&mut self.window, &mut w.window);
        swap(&mut self.chrome, &mut w.chrome);
        swap(&mut self.chrome_view, &mut w.chrome_view);
        swap(&mut self.tabs, &mut w.tabs);
        swap(&mut self.active, &mut w.active);
        swap(&mut self.client, &mut w.client);
        swap(&mut self.dpi, &mut w.dpi);
        swap(&mut self.page_fullscreen, &mut w.page_fullscreen);
        swap(&mut self.key_fullscreen, &mut w.key_fullscreen);
        swap(&mut self.panel_dirty, &mut w.panel_dirty);
        swap(&mut self.panel_extra, &mut w.panel_extra);
        swap(&mut self.panel_rects, &mut w.panel_rects);
        swap(&mut self.private, &mut w.private);
        swap(&mut self.space, &mut w.space);
        swap(&mut self.stash, &mut w.stash);
        swap(&mut self.sleep_view, &mut w.sleep_view);
        swap(&mut self.recent, &mut w.recent);
        swap(&mut self.panel_sent, &mut w.panel_sent);
    }

    /// Работать с окном `window`. `false` — такого окна у нас нет.
    pub fn focus_window(&mut self, window: HWND) -> bool {
        if self.window == window {
            return true;
        }
        let Some(i) = self.parked.iter().position(|w| w.window == window) else {
            return false;
        };
        let mut w = self.parked.swap_remove(i);
        self.swap_with(&mut w);
        self.parked.push(w);
        true
    }

    fn has_window(&self, window: HWND) -> bool {
        self.window == window || self.parked.iter().any(|w| w.window == window)
    }

    /// Каждое окно по очереди; потом то, с которого начали.
    fn each_window(&mut self, mut f: impl FnMut(&mut Self)) {
        let start = self.window;
        f(self);
        let others: Vec<HWND> = self.parked.iter().map(|w| w.window).collect();
        for window in others {
            if self.focus_window(window) {
                f(self);
            }
        }
        self.focus_window(start);
    }

    /// Приватное ли окно `window`; `None` — не наше.
    fn window_private(&self, window: HWND) -> Option<bool> {
        if self.window == window {
            return Some(self.private);
        }
        self.parked
            .iter()
            .find(|w| w.window == window)
            .map(|w| w.private)
    }

    fn window_of_tab(&self, id: u32) -> Option<HWND> {
        if self.tab(id).is_some() {
            return Some(self.window);
        }
        self.parked
            .iter()
            .find(|w| {
                w.tabs
                    .iter()
                    .chain(w.stash.iter().flat_map(|s| s.tabs.iter()))
                    .any(|t| t.id == id)
            })
            .map(|w| w.window)
    }

    /// К какому окну относится событие.
    fn route(&self, event: &Event) -> Option<HWND> {
        match event {
            Event::Created(id, _)
            | Event::Changed(id)
            | Event::Loading(id, _)
            | Event::Loaded(id, _)
            | Event::Failed(id, _, _, _)
            | Event::Fullscreen(id)
            | Event::CloseRequested(id)
            | Event::Crashed(id)
            | Event::Suspended(id, _)
            | Event::Internal(id, _)
            | Event::Menu(id, _)
            | Event::Password(id, _, _, _)
            | Event::FindChanged(id)
            | Event::StoreInstall(id)
            | Event::PwHint(id)
            | Event::PwWorld(id, _)
            | Event::TabAudio(id, _, _)
            | Event::CertProceed(id, _)
            | Event::PageText(id, _)
            | Event::PageTranslated((id, _))
            | Event::Download(id, _, _)
            | Event::Hung(id)
            | Event::Pip(id, _, _)
            | Event::Trail(id, _)
            | Event::Zoom(id) => self.window_of_tab(*id),
            Event::NewWindow { opener, .. } => self.window_of_tab(*opener),
            Event::Permission(ask) => self.window_of_tab(ask.tab),
            Event::Capture(ask) => self.window_of_tab(ask.tab),
            Event::EfirraAudio(audio) => self.window_of_tab(audio.tab),
            Event::Panel(window, _)
            | Event::Layout(window)
            | Event::Activated(window)
            | Event::PanelCrashed(window)
            | Event::CloseWindow(window) => Some(*window),
            // клавиши приходят из окна, которое сейчас впереди
            Event::Key(_) => {
                let active = unsafe { GetActiveWindow() };
                self.has_window(active).then_some(active)
            }
            Event::Open(_) | Event::Targets(_) | Event::EfirraOpen(_) | Event::PopupTab(_) => {
                Some(self.last_active)
            }
            Event::SleepCreated(window, _)
            | Event::SleepMessage(window, _)
            | Event::SleepGone(window) => Some(*window),
            Event::SideCreated(_) | Event::SideMessage(_) | Event::SideStep | Event::SideGone => {
                self.side.as_ref().map(|s| s.window)
            }
            _ => None,
        }
    }

    /// Новое окно; с ним и работаем дальше. `place` — где поставить (иначе как решит Windows).
    fn add_window(&mut self, place: Option<SavedWindow>) -> bool {
        self.add_window_as(place, false)
    }

    fn add_window_as(&mut self, place: Option<SavedWindow>, private: bool) -> bool {
        let Some(window) = crate::new_window(place) else {
            return false;
        };
        let (chrome, chrome_view) = match make_panel(&self.env, window, &self.queue) {
            Ok(panel) => panel,
            Err(e) => {
                eprintln!("[vervalivo] окно: {e}");
                unsafe {
                    let _ = DestroyWindow(window);
                }
                return false;
            }
        };
        unsafe {
            remember_target(&chrome_view, &self.queue);
        }
        let (client, dpi) = client_and_dpi(window);
        let mut w = WinState {
            window,
            chrome,
            chrome_view,
            tabs: Vec::new(),
            active: 0,
            client,
            dpi,
            page_fullscreen: false,
            key_fullscreen: false,
            panel_dirty: true,
            panel_extra: 0,
            panel_rects: Vec::new(),
            private,
            // новое окно — в том же пространстве, что и окно, из которого его открыли
            space: self.space,
            stash: Vec::new(),
            sleep_view: None,
            recent: Vec::new(),
            panel_sent: String::new(),
        };
        self.swap_with(&mut w);
        self.parked.push(w);
        self.last_active = window;
        self.layout();
        self.apply_smart_screen();
        if !private {
            if let Some(saved) = self.last_normal.take() {
                self.restore_tabs(saved);
            }
        }
        true
    }

    /// Ссылка пришла из другой программы, а последним было приватное окно: такие ссылки — в
    /// обычное, его нет — в новое. `false` — окно не создалось.
    fn leave_private(&mut self) -> bool {
        if !self.private {
            return true;
        }
        let normal = self.parked.iter().find(|w| !w.private).map(|w| w.window);
        match normal {
            Some(w) => self.focus_window(w),
            None => self.add_window(None),
        }
    }

    /// Вкладки окна из сессии — в окно, с которым работаем.
    fn restore_tabs(&mut self, saved: SavedWin) {
        let ids: Vec<u32> = saved
            .groups
            .into_iter()
            .map(|g| {
                let id = self.add_group(g.name, g.color, g.collapsed);
                if let Some(new) = self.groups.last_mut() {
                    new.pinned = g.pinned;
                }
                id
            })
            .collect();
        let known = |id: u32, spaces: &crate::spaces::Spaces| {
            if spaces.has(id) {
                id
            } else {
                spaces.first()
            }
        };
        let open = known(saved.space, &self.spaces);
        let mut active = None;
        for (i, saved_tab) in saved.tabs.into_iter().enumerate() {
            let group = saved_tab.group.and_then(|g| ids.get(g).copied());
            let space = known(saved_tab.space, &self.spaces);
            let current = saved_tab.current;
            let mut tab = self.saved_tab(saved_tab);
            tab.group = group.filter(|_| !tab.pinned);
            if space == open {
                if i == saved.active {
                    active = Some(tab.id);
                }
                self.tabs.push(tab);
                continue;
            }
            let id = tab.id;
            match self.stash.iter_mut().find(|s| s.space == space) {
                Some(stashed) => {
                    if current {
                        stashed.active = id;
                    }
                    stashed.tabs.push(tab);
                }
                None => self.stash.push(Stashed {
                    space,
                    tabs: vec![tab],
                    active: id,
                }),
            }
        }
        self.space = open;
        if self.tabs.is_empty() {
            // открытое пространство пустое (его вкладки закрыли): первое с вкладками
            if let Some(i) = (!self.stash.is_empty()).then_some(0) {
                let s = self.stash.remove(i);
                self.space = s.space;
                self.tabs = s.tabs;
                active = Some(s.active);
            }
        }
        self.normalize();
        if let Some(id) = active.or_else(|| self.tabs.first().map(|t| t.id)) {
            self.activate(id);
        }
        self.panel_dirty = true;
    }

    /// Ctrl+Shift+T, когда закрытых вкладок нет, а в окне пусто (вкладки пропали после сбоя):
    /// вернуть сессию последнего запуска с вкладками — окна, пространства, группы; пустые
    /// вкладки, из которых позвали, закрыть. Один раз за запуск.
    fn restore_previous(&mut self) {
        if self.private || self.restored_previous {
            return;
        }
        let blank: Vec<u32> = self
            .tabs
            .iter()
            .filter(|t| pages::is_blank(&t.url) || pages::is_internal(&t.url))
            .map(|t| t.id)
            .collect();
        let empty = blank.len() == self.tabs.len() && self.stash.is_empty();
        if !empty {
            return;
        }
        let Some(saved) = session::load_backup(&self.session_dir) else {
            return;
        };
        self.restored_previous = true;
        let mut windows = saved.windows.into_iter();
        if let Some(first) = windows.next() {
            self.restore_tabs(first);
        }
        for id in blank {
            self.close_tab(id);
        }
        let here = self.window;
        for saved in windows {
            if self.add_window(saved.window) {
                self.restore_tabs(saved);
            }
        }
        self.focus_window(here);
        self.session_dirty = true;
        self.panel_dirty = true;
    }

    /// Крестик окна. Последнее окно — выход, вкладки остаются в сессии.
    fn close_window(&mut self, window: HWND) {
        if !self.focus_window(window) {
            return;
        }
        self.close_popup();
        if self.side.as_ref().is_some_and(|s| s.window == window) {
            self.side_drop();
        }
        if self.parked.is_empty() {
            self.save_session();
            self.close_contents();
            unsafe {
                let _ = DestroyWindow(window);
            }
            self.quit_after_browser();
            return;
        }
        if !self.private && self.parked.iter().all(|w| w.private) {
            self.last_normal = Some(self.saved_window());
        } else {
            for tab in self.tabs.iter().filter(|_| !self.private) {
                if !pages::is_blank(&tab.url) {
                    self.closed.push(tab.url.clone());
                }
            }
        }
        let extra = self.closed.len().saturating_sub(CLOSED_LIMIT);
        self.closed.drain(..extra);
        self.close_contents();
        let mut w = self.parked.pop().expect("есть другое окно");
        self.swap_with(&mut w);
        drop(w);
        if self.last_active == window {
            self.last_active = self.window;
        }
        unsafe {
            let _ = DestroyWindow(window);
        }
        self.session_dirty = true;
    }

    /// Вынуть вкладку из окна, с которым работаем: она уйдёт в другое.
    fn take_tab(&mut self, id: u32) -> Option<Tab> {
        let index = self.index(id)?;
        if self.active == id {
            self.leave_page_fullscreen();
        }
        let tab = self.tabs.remove(index);
        if let Some(page) = &tab.page {
            unsafe {
                let _ = page.controller.SetIsVisible(false);
            }
        }
        if self.tabs.is_empty() && self.stash.iter().any(|s| !s.tabs.is_empty()) {
            self.active = 0;
            self.open_tab(None, true, None, None);
        } else if self.tabs.is_empty() {
            // окно опустело — закрываем после разбора очереди
            unsafe {
                let _ = PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        } else if self.active == id {
            self.activate_neighbour(index);
        }
        self.panel_dirty = true;
        Some(tab)
    }

    /// Положить вкладку в окно, с которым работаем, и открыть её.
    fn put_tab(&mut self, mut tab: Tab) {
        if let Some(page) = &tab.page {
            unsafe {
                let _ = page.controller.SetParentWindow(self.window);
            }
        }
        tab.opener = None;
        tab.group = None;
        let id = tab.id;
        let at = if tab.pinned {
            self.tabs.iter().take_while(|t| t.pinned).count()
        } else {
            self.tabs.len()
        };
        self.tabs.insert(at, tab);
        self.activate(id);
        self.layout();
        self.panel_dirty = true;
        unsafe {
            let _ = SetForegroundWindow(self.window);
        }
        self.last_active = self.window;
    }

    /// Вкладку утащили за пределы полосы вкладок: в другое окно Vervalivo под курсором
    /// или в новое окно там, где отпустили. `x`, `y` — экранные точки.
    fn detach(&mut self, id: u32, x: f64, y: f64) {
        let k = self.dpi as f64 / 96.0;
        let point = POINT {
            x: (x * k).round() as i32,
            y: (y * k).round() as i32,
        };
        let under = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
        let source = self.window;
        // над другим окном — туда; над своим (панель шлёт это, только когда вкладку утащили ниже
        // полосы) или мимо окон — в новое. Раньше над своим окном не делали ничего, и из
        // развёрнутого окна вкладку было не вынести
        let other = under != source && self.window_private(under) == Some(self.private);
        if other {
            if let Some(tab) = self.take_tab(id) {
                self.focus_window(under);
                self.put_tab(tab);
            }
            return;
        }
        // одна вкладка — переносить нечего, окно и так её
        if self.tabs.len() < 2 {
            return;
        }
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(source, &mut r);
        }
        // размер как у окна, откуда вынесли, но целиком на мониторе, где отпустили
        let mut work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        unsafe {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                work = info.rcWork;
            }
        }
        let w = (r.right - r.left).clamp(640, work.right - work.left);
        let h = (r.bottom - r.top).clamp(480, work.bottom - work.top);
        let left = (point.x - w / 3).clamp(work.left, work.right - w);
        let top = (point.y - (20.0 * k) as i32).clamp(work.top, work.bottom - h);
        let place = SavedWindow {
            left,
            top,
            right: left + w,
            bottom: top + h,
            maximized: false,
        };
        let Some(tab) = self.take_tab(id) else { return };
        let private = self.private;
        if self.add_window_as(Some(place), private) {
            self.put_tab(tab);
        } else {
            self.focus_window(source);
            self.put_tab(tab);
        }
    }

    /// Efirra просит звук вкладки в свой канал (канал открыт, держит его `efirra.exe`). Канал уже
    /// был — только новый канал (Efirra переподключилась), захват идёт дальше. Новый — решаем:
    /// разрешено — молча, отказано — закрыть канал, иначе — своё окно разрешения.
    fn efirra_audio(&mut self, audio: crate::efirra::TabAudio) {
        let crate::efirra::TabAudio {
            tab: id,
            pipe,
            app,
            ask,
        } = audio;
        let writer = match crate::tab_audio::Writer::new(pipe) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("[vervalivo] звук вкладки для Efirra: {e}");
                return;
            }
        };
        let Some(tab) = self.tab_mut(id) else { return };
        if let Some(link) = &mut tab.efirra_audio {
            if link.header && !writer.header() {
                return;
            }
            link.writer = writer;
            link.app = app;
            if ask && !link.granted && !link.asking {
                self.tab_audio_decide(id, true);
            }
            return;
        }
        tab.efirra_audio = Some(AudioLink {
            writer,
            app,
            origin: String::new(),
            granted: false,
            header: false,
            asking: false,
            running: false,
            own_capture: None,
            context: None,
        });
        self.tab_audio_decide(id, ask);
    }

    /// Можно ли отдавать звук вкладки с её нынешнего сайта: запомненное разрешение или разрешение
    /// этой вкладке — молча; запомненный отказ — конец связи (если не просили спросить снова);
    /// иначе — своё окно, и только ради него вкладка выходит вперёд.
    fn tab_audio_decide(&mut self, id: u32, ask: bool) {
        let Some(tab) = self.tab(id) else { return };
        let Some(link) = &tab.efirra_audio else {
            return;
        };
        let origin = crate::permissions::origin(&tab.url);
        if !(origin.starts_with("https://") || origin.starts_with("http://")) {
            // своя страница или пусто: решим, когда загрузится сайт
            return;
        }
        let pair = (origin.clone(), link.app.exe.clone());
        let rule = self
            .settings
            .tab_audio
            .iter()
            .find(|r| r.origin == pair.0 && r.exe == pair.1)
            .map(|r| r.allow);
        let session = tab.audio_ok.as_ref() == Some(&pair);
        if link.granted && link.origin == origin {
            self.start_tab_audio(id);
            return;
        }
        if link.asking && link.origin == origin && !ask {
            // окно уже ждёт ответа
            return;
        }
        let Some(link) = self.tab_mut(id).and_then(|t| t.efirra_audio.as_mut()) else {
            return;
        };
        link.origin = origin;
        link.granted = false;
        link.running = false;
        if rule == Some(true) || (session && rule.is_none()) {
            self.grant_tab_audio(id);
        } else if rule == Some(false) && !ask {
            eprintln!("[vervalivo] звук вкладки для Efirra: сайту отказано");
            self.stop_tab_audio(id);
        } else {
            link.asking = true;
            self.activate(id);
            unsafe {
                if IsIconic(self.window).as_bool() {
                    let _ = ShowWindow(self.window, SW_RESTORE);
                }
                let _ = SetForegroundWindow(self.window);
            }
            self.panel_dirty = true;
        }
    }

    /// Разрешено: заголовок в канал (один раз), спящая или выгруженная вкладка просыпается без
    /// показа, захват — в открытом документе.
    fn grant_tab_audio(&mut self, id: u32) {
        let Some(tab) = self.tab_mut(id) else { return };
        let Some(link) = &mut tab.efirra_audio else {
            return;
        };
        link.granted = true;
        link.asking = false;
        if !link.header {
            link.header = true;
            if !link.writer.header() {
                self.stop_tab_audio(id);
                return;
            }
        }
        if tab.asleep {
            tab.asleep = false;
            if let Some(page) = &tab.page {
                unsafe {
                    if let Ok(v3) = page.view.cast::<ICoreWebView2_3>() {
                        let _ = v3.Resume();
                    }
                }
            }
        }
        if tab.page.is_none() {
            tab.dozing = false;
            tab.hidden_since = tab.hidden_since.or(Some(Instant::now()));
            // документ откроется — захват начнёт `Loaded`
            self.create_page(id);
            return;
        }
        self.start_tab_audio(id);
    }

    /// Ответ в своём окне разрешения звука вкладки. «Разрешить» — вкладке до её закрытия, с галочкой —
    /// сайту навсегда; «Отмена» — отказ сайту запоминается (Efirra получает 2, пока не попросит снова).
    fn answer_tab_audio(&mut self, allow: bool, always: bool) {
        let id = self.active;
        let Some(tab) = self.tab_mut(id) else { return };
        let Some(link) = tab.efirra_audio.as_mut().filter(|l| l.asking) else {
            return;
        };
        link.asking = false;
        let rule = crate::settings::AudioRule {
            origin: link.origin.clone(),
            exe: link.app.exe.clone(),
            name: link.app.name.clone(),
            allow,
        };
        if allow {
            tab.audio_ok = Some((rule.origin.clone(), rule.exe.clone()));
            if always {
                self.settings.set_audio_rule(rule);
            } else {
                self.settings
                    .forget_audio_rule(&rule.origin, Some(&rule.exe));
            }
        } else {
            tab.audio_ok = None;
            self.settings.set_audio_rule(rule);
        }
        self.settings.save(&self.session_dir);
        self.panel_dirty = true;
        if allow {
            self.tab_audio_decide(id, false);
        } else {
            self.stop_tab_audio(id);
        }
    }

    /// Сайт хочет снимать экран или вкладку. Свой скрипт звука (только что запущен в своём мире
    /// разрешённой вкладки, тот же сайт) — без окна: «эту вкладку» флаг выдаёт сразу. Остальные —
    /// своё окно: флаг выдал бы сайту его вкладку молча.
    fn capture_starting(&mut self, ask: crate::permissions::Capture) {
        let Some(tab) = self.tab_mut(ask.tab) else {
            ask.answer(false);
            return;
        };
        let own = tab.efirra_audio.as_mut().is_some_and(|l| {
            l.granted
                && l.origin == ask.origin
                && l.own_capture
                    .take()
                    .is_some_and(|at| at.elapsed() < OWN_CAPTURE_WINDOW)
        });
        if own {
            ask.answer(true);
            return;
        }
        if self.captures.len() >= 16 {
            ask.answer(false);
            return;
        }
        self.captures.push(ask);
        self.panel_dirty = true;
    }

    /// Ответ в окне «Сайт хочет показать экран или вкладку»: на все такие вопросы сайта в открытой вкладке.
    fn answer_capture(&mut self, allow: bool) {
        let tab = self.active;
        let Some(origin) = self
            .captures
            .iter()
            .find(|c| c.tab == tab)
            .map(|c| c.origin.clone())
        else {
            return;
        };
        let (now, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.captures)
            .into_iter()
            .partition(|c| c.tab == tab && c.origin == origin);
        self.captures = keep;
        for c in now {
            c.answer(allow);
        }
        self.panel_dirty = true;
    }

    /// Запускает захват звука в открытом документе вкладки: свой изолированный мир, канал к браузеру
    /// только в нём, скрипт — туда же. Документа нет или захват уже идёт — ничего.
    fn start_tab_audio(&mut self, id: u32) {
        let Some(tab) = self.tab_mut(id) else { return };
        let origin = crate::permissions::origin(&tab.url);
        let (Some(page), Some(link)) = (&tab.page, &mut tab.efirra_audio) else {
            return;
        };
        if link.running || !link.granted || link.origin != origin {
            return;
        }
        link.running = true;
        link.own_capture = Some(Instant::now());
        let view = page.view.clone();
        // канал из мира приходит событием `Runtime.bindingCalled` — оно живёт с `Runtime.enable`
        page.pw_runtime.set(true);
        let call =
            |view: &ICoreWebView2,
             method: &str,
             params: serde_json::Value,
             done: Box<dyn FnMut(WinResult<()>, String) -> WinResult<()>>| unsafe {
                let _ = view.CallDevToolsProtocolMethod(
                    &HSTRING::from(method),
                    &HSTRING::from(params.to_string()),
                    &CallDevToolsProtocolMethodCompletedHandler::create(done),
                );
            };
        call(
            &view,
            "Page.enable",
            serde_json::json!({}),
            Box::new(|_, _| Ok(())),
        );
        call(
            &view,
            "Runtime.enable",
            serde_json::json!({}),
            Box::new(|_, _| Ok(())),
        );
        let v = view.clone();
        call(
            &view,
            "Page.getFrameTree",
            serde_json::json!({}),
            Box::new(move |r, json| {
                let frame = r
                    .ok()
                    .and_then(|()| serde_json::from_str::<serde_json::Value>(&json).ok())
                    .and_then(|t| t["frameTree"]["frame"]["id"].as_str().map(str::to_string));
                let Some(frame) = frame else { return Ok(()) };
                let w = v.clone();
                call(
                    &v,
                    "Page.createIsolatedWorld",
                    serde_json::json!({ "frameId": frame, "worldName": crate::tab_audio::WORLD }),
                    Box::new(move |r, json| {
                        let context = r
                            .ok()
                            .and_then(|()| serde_json::from_str::<serde_json::Value>(&json).ok())
                            .and_then(|c| c["executionContextId"].as_i64());
                        let Some(context) = context else {
                            return Ok(());
                        };
                        let bind = serde_json::json!({
                            "name": crate::tab_audio::BINDING, "executionContextId": context,
                        });
                        call(&w, "Runtime.addBinding", bind, Box::new(|_, _| Ok(())));
                        let run = serde_json::json!({
                            "expression": crate::tab_audio::SCRIPT, "contextId": context,
                        });
                        call(&w, "Runtime.evaluate", run, Box::new(|_, _| Ok(())));
                        Ok(())
                    }),
                );
                Ok(())
            }),
        );
    }

    /// Что прислал скрипт звука: блок — в канал Efirra; ошибка — конец связи; «Прекратить показ»
    /// (захват остановили) — ещё и отказ сайту, как «Отмена».
    fn tab_audio_message(&mut self, id: u32, payload: &str, context: i64) {
        use crate::tab_audio::{parse, Message};
        let Some(message) = parse(payload) else {
            return;
        };
        let Some(link) = self.tab_mut(id).and_then(|t| t.efirra_audio.as_mut()) else {
            return;
        };
        link.context = Some(context);
        match message {
            Message::Started => eprintln!("[vervalivo] звук вкладки идёт в Efirra"),
            Message::Samples(block) => {
                if !link.writer.send(block) {
                    self.stop_tab_audio(id);
                }
            }
            Message::Failed(reason) => {
                eprintln!("[vervalivo] звук вкладки для Efirra остановлен: {reason}");
                if reason == "stopped" {
                    let rule = crate::settings::AudioRule {
                        origin: link.origin.clone(),
                        exe: link.app.exe.clone(),
                        name: link.app.name.clone(),
                        allow: false,
                    };
                    if let Some(tab) = self.tab_mut(id) {
                        tab.audio_ok = None;
                    }
                    self.settings.set_audio_rule(rule);
                    self.settings.save(&self.session_dir);
                }
                self.stop_tab_audio(id);
            }
        }
    }

    /// Конец связи: захват в странице останавливается, канал Efirra закрывается, вкладка снова может спать.
    fn stop_tab_audio(&mut self, id: u32) {
        let Some(tab) = self.tab_mut(id) else { return };
        let Some(link) = tab.efirra_audio.take() else {
            return;
        };
        if let (Some(page), Some(context)) = (&tab.page, link.context) {
            let stop = serde_json::json!({
                "expression": "globalThis.__vzAudioStop && globalThis.__vzAudioStop()",
                "contextId": context,
            });
            unsafe {
                let _ = page.view.CallDevToolsProtocolMethod(
                    &HSTRING::from("Runtime.evaluate"),
                    &HSTRING::from(stop.to_string()),
                    &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
                );
            }
        }
    }

    fn password_message(&mut self, tab: u32, url: &str, mut json: String, context: i64) {
        // в сообщении «вошёл» — пароль: исходный текст и разобранную копию затираем
        let parsed = serde_json::from_str::<serde_json::Value>(&json);
        crate::passwords::wipe(&mut json);
        let Some(origin) = crate::passwords::origin(url) else {
            return;
        };
        let Ok(mut msg) = parsed else {
            return;
        };
        // сайт из интернета, открытый мимо ошибки сертификата: может быть подменой — пароли там
        // не сохраняем и не подставляем
        if self.untrusted(&origin) {
            return;
        }
        if let Some(t) = self.tab_mut(tab) {
            t.pw_context = Some(context);
        }
        match msg["kind"].as_str() {
            Some("user") => {
                let username: String = msg["username"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .chars()
                    .take(500)
                    .collect();
                if !username.is_empty() {
                    self.pw_user = Some((tab, origin, username));
                }
            }
            Some("seen") => {
                let mut username: String = msg["username"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(500)
                    .collect();
                // вход в два шага с переходом между страницами: имя пришло раньше
                if username.is_empty() {
                    if let Some((t, o, u)) = &self.pw_user {
                        if *t == tab && *o == origin {
                            username = u.clone();
                        }
                    }
                }
                let password = match msg.get_mut("password") {
                    Some(serde_json::Value::String(p)) => {
                        let mut cut: String = p.chars().take(1000).collect();
                        let secret = crate::passwords::Secret::new(&cut);
                        crate::passwords::wipe(&mut cut);
                        crate::passwords::wipe(p);
                        secret
                    }
                    _ => crate::passwords::Secret::new(""),
                };
                if !password.is_empty()
                    && self
                        .passwords
                        .should_offer(&origin, &username, &password.reveal())
                {
                    self.pw_offer = Some((tab, origin, username, password));
                    self.panel_dirty = true;
                }
            }
            Some("focus")
                if tab == self.active
                    && self
                        .pw_filled
                        .is_none_or(|t| t.elapsed() > Duration::from_millis(700)) =>
            {
                let accounts: Vec<_> = self
                    .passwords
                    .for_origin(&origin)
                    .into_iter()
                    .map(|l| serde_json::json!({ "id": l.id, "username": l.username }))
                    .collect();
                if accounts.is_empty() {
                    return;
                }
                // поле — в точках страницы; панель над страницей, страница может быть в масштабе
                let rect = |i: usize| msg["rect"][i].as_f64().unwrap_or(0.0);
                let mut zoom = 1.0;
                if let Some(page) = self.tab(tab).and_then(|t| t.page.as_ref()) {
                    unsafe {
                        let _ = page.controller.ZoomFactor(&mut zoom);
                    }
                }
                // страница начинается под строкой адреса и правее левой колонки
                let marks = if self.marks { MARKS_HEIGHT } else { 0 };
                let top = (BAR_HEIGHT + marks) as f64;
                let left = RAIL_WIDTH as f64;
                let pick = serde_json::json!({ "pwPick": {
                    "tab": tab,
                    "x": left + rect(0) * zoom,
                    "pageTop": top,
                    "top": top + rect(1) * zoom,
                    "bottom": top + (rect(1) + rect(3)) * zoom,
                    "w": rect(2) * zoom,
                    "host": crate::bookmarks::host_of(&origin).unwrap_or_default(),
                    "accounts": accounts,
                }});
                unsafe {
                    let _ = self
                        .chrome_view
                        .PostWebMessageAsJson(&HSTRING::from(pick.to_string()));
                }
            }
            Some("blur") => unsafe {
                let _ = self
                    .chrome_view
                    .PostWebMessageAsJson(&HSTRING::from(r#"{"pwPick":null}"#));
            },
            _ => {}
        }
    }

    /// Открыт ли показ паролей: замок снят (5 минут после подтверждения) или его нет.
    fn pw_open(&self) -> bool {
        matches!(self.passwords.lock(), crate::passwords::Lock::Open)
            || self
                .pw_unlocked
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5 * 60))
    }

    /// Замок для страницы паролей: `windows` (и ещё не спрашивали), `own`, `open`, `setup`
    /// (у Windows пароля нет — задать свой или пропустить).
    fn lock_kind(&self) -> &'static str {
        use crate::passwords::Lock;
        match self.passwords.lock() {
            Lock::Own { .. } => "own",
            Lock::Open => "open",
            Lock::Unknown if self.pw_no_windows => "setup",
            Lock::Windows | Lock::Unknown => "windows",
        }
    }

    /// Ответ окна Windows «это вы?» — странице паролей, которая спрашивала.
    fn auth_done(&mut self, code: usize) {
        use crate::passwords::Lock;
        use crate::winauth::{CANCELLED, NO_WINDOWS_PASSWORD, VERIFIED};
        let answer = match code {
            VERIFIED => {
                self.pw_unlocked = Some(Instant::now());
                if matches!(self.passwords.lock(), Lock::Unknown) {
                    self.passwords.set_lock(Lock::Windows);
                }
                serde_json::json!({ "unlocked": true })
            }
            NO_WINDOWS_PASSWORD if !matches!(self.passwords.lock(), Lock::Windows) => {
                self.pw_no_windows = true;
                serde_json::json!({ "locked": "setup" })
            }
            CANCELLED => serde_json::json!({ "authCancelled": true }),
            _ => serde_json::json!({ "authFailed": true }),
        };
        let Some(tab) = self.pw_auth_tab.take() else {
            return;
        };
        let Some(page) = self.tab(tab).and_then(|t| t.page.as_ref()) else {
            return;
        };
        unsafe {
            if pages::name(&source(&page.view)) == Some("passwords") {
                let _ = page
                    .view
                    .PostWebMessageAsJson(&HSTRING::from(answer.to_string()));
            }
        }
    }

    /// Сайт из интернета, куда прошли мимо ошибки сертификата («Всё равно перейти»).
    fn untrusted(&self, origin: &str) -> bool {
        self.cert_allowed.borrow().contains(origin) && !crate::errors::is_local(origin)
    }

    /// Выбрали учётную запись в списке под полем: отдать её странице, только если вкладка
    /// всё ещё на том же сайте.
    fn fill_password(&mut self, tab: u32, login: u32) {
        self.pw_filled = Some(Instant::now());
        let Some(login) = self.passwords.get(login) else {
            return;
        };
        let Some(page) = self.tab(tab).and_then(|t| t.page.as_ref()) else {
            return;
        };
        unsafe {
            let here = crate::passwords::origin(&source(&page.view));
            if here.as_deref() != Some(login.origin.as_str()) || self.untrusted(&login.origin) {
                return;
            }
            // подстановка — в изолированный мир скрипта паролей этого документа, не через
            // общий со страницей `chrome.webview`
            let Some(context) = self.tab(tab).and_then(|t| t.pw_context) else {
                return;
            };
            // строки с паролем, что собираем сами, затираем после отправки
            let wipe = crate::passwords::wipe;
            let user = serde_json::to_string(&login.username).unwrap_or_default();
            let mut pass = serde_json::to_string(&*login.password.reveal()).unwrap_or_default();
            let mut expression = format!(
                "globalThis.__vzFill && globalThis.__vzFill({{\"username\":{user},\"password\":{pass}}})"
            );
            wipe(&mut pass);
            let mut quoted = serde_json::to_string(&expression).unwrap_or_default();
            wipe(&mut expression);
            let mut call = format!(
                "{{\"expression\":{quoted},\"contextId\":{context},\"returnByValue\":true}}"
            );
            wipe(&mut quoted);
            let _ = page.view.CallDevToolsProtocolMethod(
                &HSTRING::from("Runtime.evaluate"),
                &HSTRING::from(call.as_str()),
                &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
            );
            wipe(&mut call);
            let _ = page
                .controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }

    pub fn set_profile(&mut self, base: PathBuf, name: Option<String>) {
        self.profile_base = base;
        self.profile = name;
        self.each_window(|b| b.panel_dirty = true);
    }

    /// Список профилей для меню панели.
    fn push_profiles(&self) {
        let json = serde_json::json!({ "profiles": {
            "current": self.profile,
            "list": crate::profiles::list(&self.profile_base),
        }});
        unsafe {
            let _ = self
                .chrome_view
                .PostWebMessageAsJson(&HSTRING::from(json.to_string()));
        }
    }

    /// WebView2 умер целиком: сессию — на диск, запустить себя заново и выйти. Второй раз
    /// подряд сразу после перезапуска — не крутиться, просто выйти.
    fn restart_after_crash(&mut self) {
        if self.restarting {
            return;
        }
        self.restarting = true;
        crate::journal::line("движок WebView2 упал целиком: перезапуск");
        crate::win::exit_deadline();
        self.save_session();
        let again = std::env::args().any(|a| a == "--restarted")
            && self.started.elapsed() < Duration::from_secs(60);
        if !again {
            if let Ok(exe) = std::env::current_exe() {
                let mut cmd = std::process::Command::new(exe);
                cmd.arg("--restarted");
                if let Some(name) = &self.profile {
                    cmd.arg(format!("--profile={name}"));
                }
                // новый экземпляр ждёт, пока этот освободит мьютекс одного экземпляра
                let _ = cmd.spawn();
            }
        }
        unsafe {
            PostQuitMessage(0);
        }
    }

    /// Записать сессию сейчас (выход из Windows).
    pub fn save_now(&mut self) {
        self.save_session();
        crate::files::flush();
    }

    /// Какие окна закрыты чужим активным окном целиком; закрытые не рисуют страницу, открытые — снова.
    /// `hide` — можно ли прятать; без него только возвращаем видимость.
    fn check_covered(&mut self, hide: bool) {
        let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let alive: Vec<isize> = std::iter::once(self.window)
            .chain(self.parked.iter().map(|w| w.window))
            .map(|w| w.0 as isize)
            .collect();
        self.covered.retain(|w| alive.contains(w));
        self.each_window(|b| {
            let key = b.window.0 as isize;
            // окно снимают (Efirra): страница нужна и под чужим окном
            let covered = crate::cover::covers(front, b.window) && !b.is_captured(b.window);
            if covered == b.covered.contains(&key) || (covered && !hide) {
                return;
            }
            if covered {
                b.covered.push(key);
            } else {
                b.covered.retain(|w| *w != key);
            }
            if !unsafe { IsIconic(b.window).as_bool() } {
                b.set_visible(!covered);
                if !covered {
                    b.repaint();
                }
            }
        });
    }

    /// Снимает ли Efirra окно `window` сейчас.
    fn is_captured(&self, window: HWND) -> bool {
        let now = Instant::now();
        self.captured
            .iter()
            .any(|(w, until)| *w == window.0 as isize && *until > now)
    }

    /// Efirra снимает окно ещё `seconds` секунд (повторяет, пока снимает) или перестала (0).
    /// Пока снимает, страница окна рисуется и закрытой чужим окном, и свёрнутой.
    fn efirra_capture(&mut self, window: isize, seconds: u32) {
        let was = self.is_captured(HWND(window as *mut _));
        self.captured.retain(|(w, _)| *w != window);
        if seconds == 0 {
            self.captured.push((window, Instant::now()));
            self.capture_check();
            return;
        }
        let until = Instant::now() + Duration::from_secs(u64::from(seconds.min(60)));
        self.captured.push((window, until));
        unsafe {
            let _ = SetTimer(Some(self.host), CAPTURE_TIMER, 1000, None);
        }
        if was {
            return;
        }
        crate::journal::line(&format!("Efirra снимает окно {window:#x}"));
        // окно уже спрятано (закрыто или свёрнуто): показать страницу снова
        self.covered.retain(|w| *w != window);
        self.each_window(|b| {
            if b.window.0 as isize == window {
                b.set_visible(true);
                b.repaint();
            }
        });
    }

    /// Срок съёмки кончился (Efirra перестала или закрылась): окно снова прячется, если оно
    /// закрыто чужим окном или свёрнуто.
    fn capture_check(&mut self) {
        let now = Instant::now();
        let ended: Vec<isize> = self
            .captured
            .iter()
            .filter(|(_, until)| *until <= now)
            .map(|(w, _)| *w)
            .collect();
        self.captured.retain(|(_, until)| *until > now);
        if self.captured.is_empty() {
            unsafe {
                let _ = KillTimer(Some(self.host), CAPTURE_TIMER);
            }
        }
        if ended.is_empty() {
            return;
        }
        crate::journal::line(&format!("Efirra больше не снимает окна {ended:x?}"));
        self.each_window(|b| {
            if ended.contains(&(b.window.0 as isize)) && unsafe { IsIconic(b.window).as_bool() } {
                b.set_visible(false);
            }
        });
        self.check_covered(true);
    }

    /// Окно поменяло размер или свернулось.
    pub fn window_resized(&mut self, window: HWND, minimized: bool) {
        if !self.focus_window(window) {
            return;
        }
        let covered = self.covered.contains(&(window.0 as isize));
        self.set_visible((!minimized && !covered) || self.is_captured(window));
        if !minimized {
            let (client, dpi) = client_and_dpi(window);
            self.resize(client, dpi);
            // кнопка «развернуть/восстановить» на панели
            self.panel_dirty = true;
        }
    }

    // ---------- события ----------

    pub fn handle(&mut self, event: Event) {
        if let Some(window) = self.route(&event) {
            if !self.focus_window(window) {
                // окно уже закрыто: его события не нужны, созданное для него WebView2 — закрыть
                if let Event::SleepCreated(_, Some(c)) = &event {
                    unsafe {
                        let _ = c.Close();
                    }
                }
                return;
            }
        }
        match event {
            Event::Created(id, controller) => self.created(id, controller),
            Event::Changed(id) => self.refresh(id),
            Event::Trail(id, json) => {
                let Some(tab) = self.tab_mut(id) else { return };
                if let (Some(page), Some((list, at))) = (&tab.page, crate::trail::parse(&json)) {
                    if tab.trail.seen(list, at) {
                        unsafe {
                            let _ = page.view.CallDevToolsProtocolMethod(
                                &HSTRING::from("Page.resetNavigationHistory"),
                                &HSTRING::from("{}"),
                                &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                                    |_, _| Ok(()),
                                )),
                            );
                        }
                    }
                    self.panel_dirty = true;
                }
            }
            Event::Permission(ask) => {
                let entry = format!("{} {}", ask.kind, crate::permissions::site_of(&ask.origin));
                if self.settings.blocked.contains(&entry) {
                    // сайт запрещён «навсегда» целиком — молча отказать
                    ask.answer(false, false);
                } else if self.tab(ask.tab).is_some() {
                    self.asks.push(ask);
                    self.panel_dirty = true;
                } else {
                    ask.answer(false, false);
                }
            }
            Event::Loading(id, loading) => {
                // ушли со страницы — её вопросы больше не нужны
                if loading {
                    self.drop_asks(id);
                }
                if let Some(tab) = self.tab_mut(id) {
                    tab.loading = loading;
                    if loading {
                        tab.crashed = false;
                        // новый документ: захват прежнего кончился вместе с ним
                        if let Some(link) = &mut tab.efirra_audio {
                            link.running = false;
                            link.context = None;
                        }
                    }
                }
                self.refresh(id);
            }
            Event::Loaded(id, ok) => {
                let queue = self.queue.clone();
                if let Some(tab) = self.tab_mut(id) {
                    tab.loading = false;
                    tab.clicked = None;
                    if let Some(page) = &tab.page {
                        unsafe {
                            remember_target(&page.view, &queue);
                        }
                    }
                }
                self.refresh(id);
                if ok && !self.private {
                    if let (Some(h), Some(tab)) = (&self.history, self.tab(id)) {
                        h.visit(&tab.url, &tab.title);
                    }
                }
                if ok && self.tab(id).is_some_and(|t| t.efirra_audio.is_some()) {
                    // тот же сайт с разрешением — захват; другой — решаем заново
                    self.tab_audio_decide(id, false);
                }
            }
            Event::Failed(id, status, target, http) => {
                // не открылось: не прокси ли пропал
                self.vpn_check(false);
                let ru = self.menu_words.borrow().ru;
                if let Some(tab) = self.tab_mut(id) {
                    let Some(page) = &tab.page else { return };
                    unsafe {
                        let url = source(&page.view);
                        // переход, ставший загрузкой (или отменённый), не сменил документ: во
                        // вкладке всё ещё сайт — рисовать в него ошибку нельзя (так «Нет сети»
                        // закрывала страницу, с которой качали). Пустой документ ошибки стоит
                        // на том адресе, куда шли
                        if !target.is_empty() && target != url {
                            return;
                        }
                        // при повторе WebView2 отдаёт «неизвестно»: причина та же, что была
                        let status = match &tab.last_error {
                            Some((u, s))
                                if *u == url && status == COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN =>
                            {
                                *s
                            }
                            _ => status,
                        };
                        tab.last_error = Some((url.clone(), status));
                        // сайт ответил — во вкладке его страница, пусть и пустая на вид
                        if http > 0 {
                            return;
                        }
                        let script = crate::errors::script(status, &url, ru);
                        let _ = page.view.ExecuteScript(
                            &HSTRING::from(script),
                            &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))),
                        );
                    }
                }
            }
            Event::Fullscreen(id) if id == self.active => {
                if let Some(page) = self.tab(id).and_then(|t| t.page.as_ref()) {
                    let mut on = BOOL(0);
                    unsafe {
                        let _ = page.view.ContainsFullScreenElement(&mut on);
                    }
                    self.page_fullscreen = on.as_bool();
                    self.apply_fullscreen();
                }
            }
            // вкладка не на экране: её полный экран окна не касается
            Event::Fullscreen(_) => {}
            Event::CloseRequested(id) => {
                // блокировщик рекламы закрывает вкладку по щелчку до загрузки страницы
                // (`chrome.tabs.remove`, правила `$popup`) — молча это выглядит поломкой браузера
                let shut = self
                    .tab_mut(id)
                    .and_then(|t| t.clicked.take())
                    .filter(|_| !self.exts.is_empty());
                self.close_tab(id);
                if let Some(url) = shut {
                    let host = crate::bookmarks::host_of(&url).unwrap_or_default();
                    let json = serde_json::json!({ "shut": { "url": url, "host": host } });
                    unsafe {
                        let _ = self
                            .chrome_view
                            .PostWebMessageAsJson(&HSTRING::from(json.to_string()));
                    }
                }
            }
            Event::Crashed(id) => {
                let active = self.active;
                if id == active && self.page_fullscreen {
                    self.page_fullscreen = false;
                    self.apply_fullscreen();
                }
                if let Some(tab) = self.tab_mut(id) {
                    tab.crashed = true;
                    tab.loading = false;
                    tab.crashes.retain(|t| t.elapsed() < CRASH_WINDOW);
                    tab.crashes.push(Instant::now());
                    if id == active && tab.crashes.len() < CRASH_LIMIT {
                        tab.crashed = false;
                        if let Some(page) = &tab.page {
                            unsafe {
                                let _ = page.view.Reload();
                            }
                        }
                    }
                }
                self.panel_dirty = true;
            }
            Event::Hung(id) if id == self.active => unsafe {
                // занята надолго (тяжёлый скрипт, загрузка игры): сама обычно оживает, а
                // перезагрузка потеряла бы введённое — решает человек
                let _ = self
                    .chrome_view
                    .PostWebMessageAsJson(&HSTRING::from(r#"{"hung":true}"#));
            },
            Event::Hung(_) => {}
            Event::Pip(id, frame, json) => self.pip_message(id, frame, &json),
            Event::PipSlide(volume) => {
                if let Some(pip) = &mut self.pip {
                    pip.slide(volume);
                }
            }
            Event::PipStep => {
                if !self.pip.as_mut().is_some_and(|p| p.step()) {
                    self.pip = None;
                    unsafe {
                        let _ = KillTimer(Some(self.host), PIP_TIMER);
                    }
                }
            }
            Event::Suspended(id, ok) => {
                let active = self.active;
                if let Some(tab) = self.tab_mut(id) {
                    // пока засыпала, её могли открыть
                    tab.asleep = ok && id != active;
                    tab.dozing = tab.asleep && dozes(&tab.url);
                    if tab.asleep {
                        if let Some(page) = &tab.page {
                            // спящей вкладке буфер кадра размером с окно не нужен
                            unsafe {
                                let _ = page.controller.SetBounds(RECT::default());
                            }
                        }
                    }
                }
                self.panel_dirty = true;
            }
            Event::NewWindow {
                opener,
                args,
                deferral,
                background,
            } => {
                let after = self.index(opener);
                let mut uri = PWSTR::null();
                let url = unsafe { args.Uri(&mut uri) }
                    .ok()
                    .map(|_| take_pwstr(uri))
                    .filter(|u| !u.is_empty());
                // сайт не открывает свои страницы браузера и в новом окне: window.open вернёт null
                let from_site = self
                    .tab(opener)
                    .is_some_and(|t| !pages::is_internal(&t.url));
                // `chrome.tabs.create` расширения тоже приходит сюда, от последней активной страницы
                if from_site && url.as_deref().is_some_and(pages::is_internal)
                    || url.as_deref().is_some_and(extension_ad)
                {
                    unsafe {
                        let _ = args.SetHandled(true);
                        let _ = deferral.Complete();
                    }
                    return;
                }
                let clicked = url
                    .clone()
                    .filter(|u| u.starts_with("http") && unsafe { link_click(&args) });
                let id = self.open_tab(url, !background, Some((args, deferral)), after);
                if let Some(tab) = self.tab_mut(id) {
                    tab.opener = Some(opener);
                    tab.clicked = clicked;
                }
            }
            Event::Panel(_, json) => self.panel_message(&json),
            Event::Internal(id, json) => self.internal_message(id, &json),
            Event::Key(action) => self.key(action),
            Event::Layout(_) => {
                let (client, dpi) = client_and_dpi(self.window);
                self.resize(client, dpi);
            }
            Event::Download(tab, args, deferral) => {
                unsafe {
                    if let Err(e) = self.downloads.start(&args, &self.queue, self.private, tab) {
                        eprintln!("[vervalivo] загрузка: {e}");
                    }
                    let _ = deferral.Complete();
                    let _ = SetTimer(Some(self.host), DOWNLOAD_TIMER, 1000, None);
                }
                // вкладку открыли только ради загрузки (пустая, назад некуда): сразу закрыть её
                // нельзя — WebView2 отменяет загрузку вместе с вкладкой (проверено 2026-12-06).
                // Пока качается — новая вкладка, кончилась — закрывается сама, если ею не
                // воспользовались (просьба 2026-12-01: пустые вкладки копились)
                let mut later = false;
                if let Some(page) = self.tab(tab).and_then(|t| t.page.as_ref().map(|p| (t, p))) {
                    unsafe {
                        let mut back = BOOL(0);
                        let _ = page.1.view.CanGoBack(&mut back);
                        if source(&page.1.view) == "about:blank" && !back.as_bool() {
                            page.0.allow_internal.set(true);
                            let _ = page.1.view.Navigate(&HSTRING::from(pages::NEW_TAB));
                            later = self.tabs.len() > 1;
                        }
                    }
                }
                if later && !self.close_after_download.contains(&tab) {
                    self.close_after_download.push(tab);
                }
                self.each_window(|b| b.panel_dirty = true);
            }
            Event::Password(tab, url, json, context) => {
                self.password_message(tab, &url, json, context)
            }
            Event::EfirraAudio(audio) => self.efirra_audio(audio),
            Event::Capture(ask) => self.capture_starting(ask),
            Event::TabAudio(id, payload, context) => self.tab_audio_message(id, &payload, context),
            Event::Source(url, json) => {
                let text = serde_json::from_str::<serde_json::Value>(&json)
                    .ok()
                    .and_then(|v| v["result"]["value"].as_str().map(str::to_string))
                    .filter(|t| t.len() <= 20 * 1024 * 1024);
                let at = self.index(self.active);
                let id = self.open_tab(Some(format!("{}source", pages::PREFIX)), true, None, at);
                // закрытые вкладки исходного кода не держим
                let open: Vec<u32> = self.every_tab().map(|t| t.id).collect();
                self.sources.retain(|s| open.contains(&s.0));
                self.sources.push((id, url, text));
            }
            Event::DownloadChanged(id, state) => {
                if self.downloads.changed(id, state) {
                    self.each_window(|b| b.panel_dirty = true);
                }
                self.close_download_tabs();
            }
            Event::DownloadTick => {
                if self.downloads.refresh() {
                    self.each_window(|b| b.panel_dirty = true);
                }
                self.close_download_tabs();
                if self.downloads.busy_tabs().is_empty() {
                    unsafe {
                        let _ = KillTimer(Some(self.host), DOWNLOAD_TIMER);
                    }
                }
            }
            Event::Activated(window) => {
                if self.window == window {
                    self.last_active = window;
                    KEY_FULLSCREEN.store(self.key_fullscreen, std::sync::atomic::Ordering::Relaxed);
                }
                // окно стало активным — его точно видно. Чужое окно поверх закрылось, а
                // смена активного окна пришла раньше, чем оно ушло с экрана: страница и
                // панель оставались спрятанными, окно — тёмным, пока его не потащишь
                let key = window.0 as isize;
                if self.window == window && self.covered.contains(&key) {
                    self.covered.retain(|w| *w != key);
                    if !unsafe { IsIconic(window).as_bool() } {
                        self.set_visible(true);
                    }
                }
                self.repaint();
            }
            Event::CloseWindow(window) => self.close_window(window),
            Event::PanelCrashed(_) => unsafe {
                let _ = self
                    .chrome_view
                    .NavigateToString(&HSTRING::from(chrome_page()));
            },
            Event::BrowserGone => self.restart_after_crash(),
            Event::Tick => self.tick(),
            Event::Extension(ext) => {
                self.exts.retain(|e| e.id != ext.id);
                self.exts.push(ext);
                self.push_extensions();
                self.vpn_guard();
                // открытые настройки могли спросить список раньше, чем расширение встало
                let list =
                    HSTRING::from(serde_json::json!({ "extensions": self.ext_list() }).to_string());
                for tab in self
                    .every_tab()
                    .filter(|t| pages::name(&t.url) == Some("settings"))
                {
                    if let Some(page) = &tab.page {
                        unsafe {
                            if pages::is_internal(&source(&page.view)) {
                                let _ = page.view.PostWebMessageAsJson(&list);
                            }
                        }
                    }
                }
            }
            Event::VpnHelper(id) => self.vpn_helper(id),
            Event::VpnView(controller) => self.vpn_view(controller),
            Event::VpnAnswer(text) => self.vpn_answer(&text),
            Event::VpnNote(text) => {
                if let Some((id, mode)) = text.split_once(' ') {
                    if self.vpn.helper.as_deref() == Some(id) {
                        self.vpn_mode(mode);
                    }
                }
            }
            Event::VpnRefused => {
                self.vpn.refused = true;
                self.each_window(|b| b.panel_dirty = true);
            }
            Event::VpnAlive(check, ok) => {
                if check == self.vpn.check {
                    self.vpn.checking = false;
                    self.vpn.dead = !ok;
                    self.each_window(|b| b.panel_dirty = true);
                }
            }
            Event::VpnLate => self.vpn_late(),
            Event::PopupCreated(controller) => self.popup_created(controller),
            Event::PopupLoaded => self.popup_measure(),
            Event::PopupSize(w, h) => self.popup_resize(w, h),
            Event::ClosePopup => self.close_popup(),
            Event::PopupTab(url) => {
                if !extension_ad(&url) {
                    self.open_tab(Some(url), true, None, None);
                }
            }
            Event::SideCreated(controller) => self.side_created(controller),
            Event::SideMessage(json) => self.side_message(&json),
            Event::SideStep => self.side_step(),
            Event::SideGone => self.side_drop(),
            Event::Zoom(id) => self.zoom_changed(id),
            Event::CycleCheck => self.cycle_check(),
            // открывается сразу, а прячется, только если закрыто и через 2 с: мгновенные
            // переключения (Alt+Tab, уведомления) и игра, что разворачивается не сразу
            Event::Foreground => {
                self.check_covered(false);
                unsafe {
                    let _ = SetTimer(Some(self.host), COVER_TIMER, 2000, None);
                }
            }
            Event::CoverCheck => self.check_covered(true),
            Event::EfirraCapture(window, seconds) => self.efirra_capture(window, seconds),
            Event::CaptureCheck => self.capture_check(),
            Event::PageText(tab, json) => self.translate_texts(tab, &json),
            Event::PageTranslated((tab, result)) => match result {
                Ok(list) => {
                    if let Some(page) = self.tab(tab).and_then(|t| t.page.as_ref()) {
                        let script = crate::page_translate::apply_script(&list);
                        unsafe {
                            let _ = page.view.ExecuteScript(
                                &HSTRING::from(script),
                                &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))),
                            );
                        }
                    }
                }
                Err(e) => eprintln!("[vervalivo] перевод страницы: {e}"),
            },
            Event::PwHint(tab) => {
                if let Some(page) = self.tab(tab).and_then(|t| t.page.as_ref()) {
                    if !page.pw_runtime.replace(true) {
                        unsafe {
                            let _ = page.view.CallDevToolsProtocolMethod(
                                &HSTRING::from("Runtime.enable"),
                                &HSTRING::from("{}"),
                                &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                                    |_, _| Ok(()),
                                )),
                            );
                        }
                    }
                }
            }
            Event::PwWorld(tab, context) => {
                // мир скрипта паролей объявился (после `Runtime.enable` — и уже открытый): канал
                // по имени мира ставится только в новые миры, в этот — по номеру; затем, если
                // человек уже стоит в поле входа, — список сейчас
                if let Some(page) = self.tab(tab).and_then(|t| t.page.as_ref()) {
                    let bind = serde_json::json!({
                        "name": PW_BINDING, "executionContextId": context,
                    });
                    let call = serde_json::json!({
                        "expression": "globalThis.__vzReady && globalThis.__vzReady()",
                        "contextId": context,
                    });
                    unsafe {
                        let _ = page.view.CallDevToolsProtocolMethod(
                            &HSTRING::from("Runtime.addBinding"),
                            &HSTRING::from(bind.to_string()),
                            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                                |_, _| Ok(()),
                            )),
                        );
                        let _ = page.view.CallDevToolsProtocolMethod(
                            &HSTRING::from("Runtime.evaluate"),
                            &HSTRING::from(call.to_string()),
                            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                                |_, _| Ok(()),
                            )),
                        );
                    }
                }
            }
            Event::CertProceed(tab, url) => {
                // только с нашей страницы ошибки сертификата этого же адреса и только для
                // адресов этого компьютера и домашней сети
                let Some(t) = self.tab(tab) else { return };
                let ok = t
                    .last_error
                    .as_ref()
                    .is_some_and(|(u, s)| *u == url && crate::errors::can_proceed(*s, u));
                let Some(origin) = crate::passwords::origin(&url).filter(|_| ok) else {
                    return;
                };
                self.cert_allowed.borrow_mut().insert(origin);
                if let Some(page) = self.tab(tab).and_then(|t| t.page.as_ref()) {
                    unsafe {
                        let _ = page.view.Navigate(&HSTRING::from(url));
                    }
                }
            }
            Event::StoreInstall(tab) => {
                if tab == self.active {
                    // кнопка на панели — тоже «Установка…», как после нажатия на неё
                    unsafe {
                        let _ = self
                            .chrome_view
                            .PostWebMessageAsJson(&HSTRING::from(r#"{"installing":true}"#));
                    }
                    self.install_from_store();
                }
            }
            Event::Update(found) => {
                self.update_state = match found {
                    Ok(Some((release, path))) => {
                        self.update_ready = Some(path);
                        serde_json::json!({
                            "state": "ready", "version": release.version, "notes": release.notes,
                        })
                    }
                    Ok(None) => serde_json::json!({ "state": "latest" }),
                    Err(e) => serde_json::json!({ "state": "error", "error": e }),
                };
                self.push_update();
            }
            Event::EfirraOpen(open) => {
                if !self.leave_private() {
                    return;
                }
                if open.never_sleep {
                    if let Some(host) = crate::bookmarks::host_of(&open.url) {
                        if !self.settings.never_sleep.contains(&host) {
                            self.settings.never_sleep.push(host);
                            self.settings.save(&self.session_dir);
                        }
                    }
                }
                if !open.background {
                    unsafe {
                        if IsIconic(self.window).as_bool() {
                            let _ = ShowWindow(self.window, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(self.window);
                    }
                }
                let id = self.open_tab(Some(open.url), !open.background, None, None);
                if let Some(tab) = self.tab_mut(id) {
                    tab.keep_awake = true;
                }
                self.session_dirty = true;
            }
            Event::SleepCreated(_, controller) => self.sleep_created(controller),
            Event::SleepMessage(_, json) => self.sleep_message(&json),
            Event::SleepGone(_) => {
                if let Some(c) = self.sleep_view.take().and_then(|v| v.controller) {
                    unsafe {
                        let _ = c.Close();
                    }
                }
            }
            Event::TileIcon((0, host, icon)) => {
                if let (Some(icon), Some(b)) = (icon, &self.bookmarks) {
                    b.set_icon(&host, &icon);
                    self.push_bookmarks();
                }
            }
            Event::TileIcon((id, url, icon)) => {
                if let Some(icon) = icon {
                    if self.tiles.set_icon(id, &url, &icon) {
                        self.tiles.save();
                        self.push_tiles();
                    }
                }
            }
            Event::Installed((id, result)) => {
                // скачано и распаковано в `.pending`: ставим только после «Установить» в
                // карточке с разрешениями (страница магазина сама поставить не может)
                let asked = result
                    .map_err(|e| eprintln!("[vervalivo] установка {id}: {e}"))
                    .ok()
                    .and_then(|dir| crate::store::describe_folder(&dir));
                match asked {
                    Some(perms) => {
                        if let Some((_, old, _)) = self.ext_ask.take() {
                            if old != id {
                                let dir = self.session_dir.join("Extensions");
                                crate::store::discard(&dir, &old);
                                self.installed_message(&old, false, true);
                            }
                        }
                        self.ext_ask = Some((self.window, id, perms));
                        self.each_window(|b| b.panel_dirty = true);
                    }
                    None => {
                        crate::store::discard(&self.session_dir.join("Extensions"), &id);
                        self.installed_message(&id, false, false);
                    }
                }
            }
            Event::OwnTarget(id) => {
                self.own_targets.insert(id);
            }
            Event::TargetCreated(id) => unsafe {
                // предел: окна, которые так и не получили адрес, не копятся
                if self.extension_targets.len() >= 64 {
                    self.extension_targets.clear();
                }
                self.extension_targets.insert(id);
                // адрес бывает сразу — забрать сейчас; нет — по смене адреса или через полсекунды
                self.adopt_request();
                let _ = SetTimer(Some(self.host), ADOPT_TIMER, 500, None);
            },
            Event::TargetUrl(id) => {
                if self.extension_targets.contains(&id) {
                    self.adopt_request();
                }
            }
            Event::Adopt => self.adopt_request(),
            Event::StuckCheck => self.check_stuck(),
            Event::ExtensionsReady => self.extensions_ready(),
            Event::Auth(code) => self.auth_done(code),
            Event::ClearClipboard => {
                if let Some(seq) = self.clip_seq.take() {
                    crate::clip::clear_if_unchanged(self.host, seq);
                }
            }
            Event::Targets(json) => self.adopt(&json),
            Event::FindChanged(id) => {
                if id == self.active {
                    self.push_find();
                }
            }
            Event::Menu(tab, pick) => {
                let after = self.index(tab);
                match pick {
                    crate::menu::Pick::Open(url, foreground) => {
                        self.open_tab(Some(url), foreground, None, after);
                    }
                    crate::menu::Pick::Translate(text) => self.side_translate(Some(text)),
                    crate::menu::Pick::TranslatePage => self.translate_page(),
                    crate::menu::Pick::ViewSource => self.key(Action::ViewSource),
                    crate::menu::Pick::DevTools => self.key(Action::DevTools),
                    crate::menu::Pick::ExitFullscreen => self.key(Action::ExitFullscreen),
                    crate::menu::Pick::Search(query) => {
                        let url = address::search(&query, self.settings.engine());
                        self.open_tab(Some(url), true, None, after);
                    }
                }
            }
            Event::Open(targets) => {
                if !self.leave_private() {
                    return;
                }
                unsafe {
                    if IsIconic(self.window).as_bool() {
                        let _ = ShowWindow(self.window, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(self.window);
                }
                if targets.is_empty() {
                    self.open_tab(None, true, None, None);
                }
                for t in targets {
                    let url = address::resolve(&t, self.settings.engine());
                    if url.is_some() {
                        self.open_tab(url, true, None, None);
                    }
                }
            }
        }
    }

    /// После разбора очереди: одно сообщение панели на пачку событий, в каждом окне.
    pub fn flush(&mut self) {
        self.forget_empty_groups();
        let changed = self.panel_dirty || self.parked.iter().any(|w| w.panel_dirty);
        self.each_window(|b| b.flush_window());
        if changed {
            crate::efirra::cache_tabs(self.tabs_for_efirra());
        }
    }

    fn flush_window(&mut self) {
        if !self.panel_dirty {
            return;
        }
        self.panel_dirty = false;
        let json = self.panel_state();
        if json == self.panel_sent {
            return;
        }
        self.session_dirty = true;
        unsafe {
            let _ = self
                .chrome_view
                .PostWebMessageAsJson(&HSTRING::from(json.as_str()));
        }
        self.panel_sent = json;
        let title = self
            .tab(self.active)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        let app = match (self.private, self.menu_words.borrow().ru) {
            (false, _) => "Vervalivo".to_string(),
            (true, true) => "Vervalivo (приватное окно)".to_string(),
            (true, false) => "Vervalivo (private window)".to_string(),
        };
        let app = match &self.profile {
            Some(name) => format!("{app} · {name}"),
            None => app,
        };
        let text = if title.is_empty() {
            app.to_string()
        } else {
            format!("{title} — {app}")
        };
        unsafe {
            let _ = SetWindowTextW(self.window, &HSTRING::from(text));
        }
    }

    // ---------- вкладки ----------

    fn saved_tab(&mut self, saved: SavedTab) -> Tab {
        let dozing = self.should_doze(&saved.url);
        let id = self.next_id;
        self.next_id += 1;
        Tab {
            id,
            page: None,
            creating: false,
            pending: Some(saved.url.clone()),
            new_window: None,
            opener: None,
            clicked: None,
            allow_internal: Rc::default(),
            url: saved.url,
            title: saved.title,
            favicon: saved.favicon,
            loading: false,
            audio: false,
            muted: false,
            hidden_since: None,
            asleep: false,
            // вкладки прошлого раза не грузятся сами: при открытии — экран сна
            dozing: dozing && !saved.keep_awake,
            keep_awake: saved.keep_awake,
            crashed: false,
            crashes: Vec::new(),
            pinned: saved.pinned,
            group: None,
            last_error: None,
            trail: Default::default(),
            pw_context: None,
            efirra_audio: None,
            audio_ok: None,
        }
    }

    /// Вкладка окна: открытого пространства или отложенного.
    fn tab(&self, id: u32) -> Option<&Tab> {
        self.tabs
            .iter()
            .chain(self.stash.iter().flat_map(|s| s.tabs.iter()))
            .find(|t| t.id == id)
    }

    fn tab_mut(&mut self, id: u32) -> Option<&mut Tab> {
        self.tabs
            .iter_mut()
            .chain(self.stash.iter_mut().flat_map(|s| s.tabs.iter_mut()))
            .find(|t| t.id == id)
    }

    /// Все вкладки всех окон, вместе с отложенными пространствами.
    fn every_tab(&self) -> impl Iterator<Item = &Tab> {
        self.tabs
            .iter()
            .chain(self.stash.iter().flat_map(|s| s.tabs.iter()))
            .chain(self.parked.iter().flat_map(|w| {
                w.tabs
                    .iter()
                    .chain(w.stash.iter().flat_map(|s| s.tabs.iter()))
            }))
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn open_tab(
        &mut self,
        url: Option<String>,
        foreground: bool,
        new_window: Option<(
            ICoreWebView2NewWindowRequestedEventArgs,
            ICoreWebView2Deferral,
        )>,
        after: Option<usize>,
    ) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let tab = Tab {
            id,
            page: None,
            creating: false,
            // для window.open адрес только для показа: переходит сама страница
            pending: if new_window.is_some() {
                None
            } else {
                url.clone()
            },
            new_window,
            opener: None,
            clicked: None,
            allow_internal: Rc::default(),
            url: url.unwrap_or_default(),
            title: String::new(),
            favicon: String::new(),
            loading: true,
            audio: false,
            muted: false,
            hidden_since: Some(Instant::now()),
            asleep: false,
            dozing: false,
            keep_awake: false,
            crashed: false,
            crashes: Vec::new(),
            pinned: false,
            group: None,
            last_error: None,
            trail: Default::default(),
            pw_context: None,
            efirra_audio: None,
            audio_ok: None,
        };
        let at = after.map_or(self.tabs.len(), |i| self.place_after(i));
        self.tabs.insert(at, tab);
        self.create_page(id);
        if foreground || self.tabs.len() == 1 {
            self.activate(id);
        }
        self.panel_dirty = true;
        id
    }

    fn create_page(&mut self, id: u32) {
        let Some(tab) = self.tab_mut(id) else { return };
        if tab.page.is_some() || tab.creating {
            return;
        }
        tab.creating = true;
        let queue = self.queue.clone();
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                queue.push(Event::Created(id, result.ok().and(controller)));
                Ok(())
            },
        ));
        unsafe {
            let made = if self.private {
                // приватная вкладка: свой временный профиль WebView2, исчезает с последней
                self.env
                    .cast::<ICoreWebView2Environment10>()
                    .and_then(|env| {
                        let options = env.CreateCoreWebView2ControllerOptions()?;
                        options.SetIsInPrivateModeEnabled(true)?;
                        env.CreateCoreWebView2ControllerWithOptions(self.window, &options, &handler)
                    })
            } else {
                self.env.CreateCoreWebView2Controller(self.window, &handler)
            };
            if let Err(e) = made {
                eprintln!("[vervalivo] вкладка не создалась: {e}");
                if let Some(tab) = self.tab_mut(id) {
                    tab.creating = false;
                }
            }
        }
    }

    fn created(&mut self, id: u32, controller: Option<ICoreWebView2Controller>) {
        let theme = self.settings.theme.clone();
        let smart_screen = self.smart_screen_on();
        let background = self.background();
        let active = self.active;
        let zoom = self.settings.zoom_factor();
        let queue = self.queue.clone();
        let env = self.env.clone();
        let words = self.menu_words.clone();
        let cert_allowed = self.cert_allowed.clone();
        let ext_ready = self.ext_ready.clone();
        let video = crate::pip::script(self.menu_words.borrow().ru, self.settings.video_button);
        let Some(tab) = self.tab_mut(id) else {
            // вкладку закрыли, пока она создавалась
            if let Some(c) = controller {
                unsafe {
                    let _ = c.Close();
                }
            }
            return;
        };
        tab.creating = false;
        let Some(controller) = controller else {
            eprintln!("[vervalivo] вкладка {id} не создалась");
            if let Some((_, deferral)) = tab.new_window.take() {
                unsafe {
                    let _ = deferral.Complete();
                }
            }
            return;
        };
        let result = unsafe {
            (|| -> WinResult<Page> {
                let view = controller.CoreWebView2()?;
                setup_page(&view, smart_screen)?;
                set_theme(&view, &theme);
                if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                    c2.SetDefaultBackgroundColor(background)?;
                }
                wire_page(
                    id,
                    &view,
                    &queue,
                    &env,
                    tab.allow_internal.clone(),
                    cert_allowed.clone(),
                )?;
                wire_menu(id, &view, &queue, &env, words)?;
                remember_target(&view, &queue);
                listen_keys(&controller, &queue)?;
                let q = queue.clone();
                let mut zoom_token = 0i64;
                controller.add_ZoomFactorChanged(
                    &ZoomFactorChangedEventHandler::create(Box::new(move |_, _| {
                        q.push(Event::Zoom(id));
                        Ok(())
                    })),
                    &mut zoom_token,
                )?;
                controller.SetIsVisible(id == active)?;
                if zoom != 1.0 {
                    controller.SetZoomFactor(zoom)?;
                }
                // обычную страницу открываем, когда скрипт паролей уже встал: иначе первая
                // загрузка (быстрая, из кэша или с локального сервера) пройдёт без него.
                // window.open — сразу: окно, отданное странице, ждёт ответа синхронно
                let v = view.clone();
                let url = if tab.new_window.is_none() {
                    let url = tab
                        .pending
                        .take()
                        .unwrap_or_else(|| pages::NEW_TAB.to_string());
                    tab.allow_internal.set(pages::is_internal(&url));
                    Some(url)
                } else {
                    None
                };
                if let Some((args, deferral)) = tab.new_window.take() {
                    args.SetNewWindow(&view)?;
                    args.SetHandled(true)?;
                    deferral.Complete()?;
                    // у отданного странице окна своя цель отладки, не та, что была до него:
                    // без этого «усыновление» сочтёт её чужой и порвёт связь с открывшей
                    remember_target(&view, &queue);
                }
                let mut url = url;
                // без адреса (window.open) переходит сама страница — отдавать нечего
                let navigated = Rc::new(Cell::new(url.is_none()));
                let done = navigated.clone();
                // расширения запуска ещё встают — адрес ждёт их (`ExtensionsReady`)
                let first_url: Rc<RefCell<Option<String>>> = Rc::default();
                let waiting = first_url.clone();
                let ready = ext_ready.clone();
                let handler =
                    CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, _| {
                        if let Some(url) = url.take().filter(|_| !done.get()) {
                            if ready.get() {
                                done.set(true);
                                v.Navigate(&HSTRING::from(url))?;
                            } else {
                                *waiting.borrow_mut() = Some(url);
                            }
                        }
                        Ok(())
                    }));
                view.AddScriptToExecuteOnDocumentCreated(
                    &HSTRING::from(STORE_SCRIPT),
                    &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                        |_, _| Ok(()),
                    )),
                )?;
                view.AddScriptToExecuteOnDocumentCreated(
                    &HSTRING::from(TWITCH_CLIP_SCRIPT),
                    &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                        |_, _| Ok(()),
                    )),
                )?;
                view.AddScriptToExecuteOnDocumentCreated(
                    &HSTRING::from(video),
                    &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                        |_, _| Ok(()),
                    )),
                )?;
                view.AddScriptToExecuteOnDocumentCreated(
                    &HSTRING::from(PW_HINT_SCRIPT),
                    &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                        |_, _| Ok(()),
                    )),
                )?;
                // скрипт паролей — в своём мире и со своим каналом; переход — когда он встал
                // (команды CDP одной вкладки выполняются по порядку). Без `Page.enable` мир
                // не создаётся (проверено 2026-12-06)
                let nothing =
                    || CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                view.CallDevToolsProtocolMethod(
                    &HSTRING::from("Page.enable"),
                    &HSTRING::from("{}"),
                    &nothing(),
                )?;
                let binding = serde_json::json!({
                    "name": PW_BINDING, "executionContextName": PW_WORLD,
                });
                view.CallDevToolsProtocolMethod(
                    &HSTRING::from("Runtime.addBinding"),
                    &HSTRING::from(binding.to_string()),
                    &nothing(),
                )?;
                let script = serde_json::json!({
                    "source": PASSWORD_SCRIPT, "worldName": PW_WORLD,
                });
                view.CallDevToolsProtocolMethod(
                    &HSTRING::from("Page.addScriptToEvaluateOnNewDocument"),
                    &HSTRING::from(script.to_string()),
                    &handler,
                )?;
                Ok(Page {
                    controller,
                    view,
                    first_url,
                    navigated,
                    pw_runtime: Cell::new(false),
                })
            })()
        };
        match result {
            Ok(page) => {
                tab.page = Some(page);
                if let Some(link) = &mut tab.efirra_audio {
                    link.running = false;
                }
                if self.stuck.len() < 64 {
                    let now = Instant::now();
                    self.stuck.push((id, now + UNSTARTED_AFTER));
                    self.stuck.push((id, now + STUCK_AFTER));
                    unsafe {
                        let _ = SetTimer(
                            Some(self.host),
                            STUCK_TIMER,
                            UNSTARTED_AFTER.as_millis() as u32,
                            None,
                        );
                    }
                }
            }
            Err(e) => eprintln!("[vervalivo] вкладка {id}: {e}"),
        }
        self.layout();
        if id == active {
            self.show_active();
        }
        self.panel_dirty = true;
    }

    fn activate(&mut self, id: u32) {
        if self.index(id).is_none() {
            // вкладка другого пространства окна (подсказка «открытые вкладки» и т. п.):
            // сначала открыть её пространство
            if let Some(stashed) = self
                .stash
                .iter_mut()
                .find(|s| s.tabs.iter().any(|t| t.id == id))
            {
                stashed.active = id;
                let space = stashed.space;
                self.switch_space(space);
            }
            return;
        }
        let previous = self.active;
        if previous != id {
            self.leave_page_fullscreen();
        }
        self.active = id;
        if self.cycle.is_none() {
            self.recent.retain(|r| *r != id);
            self.recent.insert(0, id);
            self.recent.truncate(100);
        }
        if previous != id {
            if let Some(tab) = self.tab_mut(previous) {
                tab.hidden_since = Some(Instant::now());
                if let Some(page) = &tab.page {
                    unsafe {
                        let _ = page.controller.SetIsVisible(false);
                        set_memory_low(&page.view, true);
                    }
                }
            }
        }
        if let Some(g) = self.tab(id).and_then(|t| t.group) {
            self.set_collapsed(g, false);
        }
        if self.tab(id).is_some_and(|t| t.page.is_none() && !t.dozing) {
            self.create_page(id);
        }
        self.show_active();
        self.panel_dirty = true;
    }

    /// Разбудить открытую вкладку: экран сна прочь, страница — как была или заново.
    fn wake_active(&mut self) {
        let id = self.active;
        let Some(tab) = self.tab_mut(id) else { return };
        if !tab.dozing {
            return;
        }
        tab.dozing = false;
        let empty = tab.page.is_none();
        if empty {
            self.create_page(id);
        }
        self.show_active();
        self.panel_dirty = true;
    }

    fn show_active(&mut self) {
        let id = self.active;
        let Some(tab) = self.tab_mut(id) else { return };
        if tab.dozing {
            // спит: страницу не показываем (показ разбудил бы её), поверх — экран сна
            let minutes = tab.hidden_since.map_or(0, |t| t.elapsed().as_secs() / 60);
            let info = serde_json::json!({
                "sleep": {
                    "title": tab.title, "url": tab.url, "favicon": tab.favicon,
                    "host": crate::bookmarks::host_of(&tab.url).unwrap_or_default(),
                    "minutes": minutes,
                    "restored": tab.page.is_none() && tab.hidden_since.is_none(),
                }
            });
            self.show_sleep(Some(info));
            self.layout();
            return;
        }
        self.show_sleep(None);
        let page_fullscreen = self.page_fullscreen;
        let Some(tab) = self.tab_mut(id) else { return };
        tab.hidden_since = None;
        tab.asleep = false;
        let crashed = std::mem::take(&mut tab.crashed);
        let Some(page) = &tab.page else { return };
        unsafe {
            set_memory_low(&page.view, false);
            let _ = page.controller.SetIsVisible(true);
            if crashed {
                let _ = page.view.Reload();
            }
            // уходя с вкладки, полный экран закрыли (`leave_page_fullscreen`), но спрятанная страница
            // могла этого не успеть
            let mut full = BOOL(0);
            let _ = page.view.ContainsFullScreenElement(&mut full);
            if full.as_bool() && !page_fullscreen {
                let _ = page.view.ExecuteScript(
                    &HSTRING::from("document.exitFullscreen && document.exitFullscreen()"),
                    None,
                );
            }
        }
        self.layout();
        if self.hold_focus {
            return;
        }
        self.focus_active();
    }

    /// Фокус туда, где ждут ввода: в адресную строку на пустой вкладке, иначе в страницу.
    fn focus_active(&mut self) {
        if self
            .tab(self.active)
            .is_some_and(|t| pages::is_blank(&t.url))
        {
            self.focus_address();
        } else {
            self.focus_page();
        }
    }

    /// Отказать на все вопросы вкладки, не запоминая.
    fn drop_asks(&mut self, tab: u32) {
        if self.captures.iter().any(|c| c.tab == tab) {
            let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.captures)
                .into_iter()
                .partition(|c| c.tab == tab);
            self.captures = keep;
            for c in gone {
                c.answer(false);
            }
            self.panel_dirty = true;
        }
        if !self.asks.iter().any(|a| a.tab == tab) {
            return;
        }
        let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.asks)
            .into_iter()
            .partition(|a| a.tab == tab);
        self.asks = keep;
        for ask in gone {
            ask.answer(false, false);
        }
        self.panel_dirty = true;
    }

    /// Ответ из панели: на все вопросы того же сайта в открытой вкладке.
    fn answer_asks(&mut self, allow: bool, remember: bool) {
        let tab = self.active;
        let Some(origin) = self
            .asks
            .iter()
            .find(|a| a.tab == tab)
            .map(|a| a.origin.clone())
        else {
            return;
        };
        let (now, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.asks)
            .into_iter()
            .partition(|a| a.tab == tab && a.origin == origin);
        self.asks = keep;
        let view = self
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .and_then(|t| t.page.as_ref())
            .map(|p| p.view.clone());
        let mut blocked = false;
        for ask in now {
            if !allow && remember {
                if let Some(view) = &view {
                    unsafe { crate::permissions::block(view, &ask.origin, ask.kind) };
                }
                // и на весь сайт: следующий вопрос со случайного поддомена не покажем
                let entry = format!("{} {}", ask.kind, crate::permissions::site_of(&ask.origin));
                if !self.settings.blocked.contains(&entry) && self.settings.blocked.len() < 500 {
                    self.settings.blocked.push(entry);
                    blocked = true;
                }
            }
            ask.answer(allow, remember);
        }
        if blocked {
            self.settings.save(&self.session_dir);
        }
        self.panel_dirty = true;
    }

    fn close_tab(&mut self, id: u32) {
        self.drop_asks(id);
        let Some(index) = self.index(id) else { return };
        if self.pw_offer.as_ref().is_some_and(|o| o.0 == id) {
            self.pw_offer = None;
        }
        let tab = self.tabs.remove(index);
        if !pages::is_blank(&tab.url) && !self.private {
            self.closed.push(tab.url.clone());
            if self.closed.len() > CLOSED_LIMIT {
                self.closed.remove(0);
            }
        }
        if let Some((_, deferral)) = tab.new_window {
            unsafe {
                let _ = deferral.Complete();
            }
        }
        if let Some(page) = tab.page {
            unsafe {
                let _ = page.controller.Close();
            }
        }
        if self.tabs.is_empty() {
            if self.stash.iter().any(|s| !s.tabs.is_empty()) {
                // в других пространствах окна есть вкладки: это пространство не закрываем
                self.active = 0;
                self.open_tab(None, true, None, None);
                return;
            }
            // закрываем окно после разбора очереди, не изнутри него
            unsafe {
                let _ = PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return;
        }
        if self.active == id {
            // как в Chrome: к открывшей вкладке, иначе соседняя справа, иначе слева
            match tab
                .opener
                .filter(|o| self.tab(*o).is_some_and(|t| self.on_strip(t)))
            {
                Some(opener) => {
                    self.active = 0;
                    self.activate(opener);
                }
                None => self.activate_neighbour(index),
            }
        }
        self.panel_dirty = true;
    }

    /// `group`: `Some(Some(g))` — бросили на вкладку или ярлык группы `g` (в неё, даже если в
    /// группе одна вкладка), `Some(None)` — на вкладку без группы, `None` — решаем по соседям.
    fn move_tab(&mut self, id: u32, to: usize, group: Option<Option<u32>>) {
        let Some(from) = self.index(id) else { return };
        let tab = self.tabs.remove(from);
        let to = to.min(self.tabs.len());
        self.tabs.insert(to, tab);
        // группа — по соседям: между двумя вкладками группы — в неё, ушла от своих — из неё
        let left = to.checked_sub(1).and_then(|i| self.tabs[i].group);
        let right = self.tabs.get(to + 1).and_then(|t| t.group);
        let known = |g: u32| self.groups.iter().any(|x| x.id == g);
        let wanted = group.map(|g| g.filter(|g| known(*g)));
        let tab = &mut self.tabs[to];
        if !tab.pinned {
            tab.group = match (wanted, left, right) {
                (Some(g), _, _) => g,
                (None, Some(l), Some(r)) if l == r => Some(l),
                _ if tab.group.is_some() && (left == tab.group || right == tab.group) => tab.group,
                _ => None,
            };
        }
        self.normalize();
        self.panel_dirty = true;
    }

    // ---------- мини-окно видео ----------

    /// Скрипт видео сказал, что мини-окно открылось, громкость сменилась или оно закрылось.
    /// Страница может и соврать: ползунок без настоящего мини-окна не появится (`Pip::step`).
    fn pip_message(&mut self, id: u32, frame: Option<ICoreWebView2Frame>, json: &str) {
        use crate::pip::{Message, Pip, Target};
        match crate::pip::parse(json) {
            Some(Message::Open(volume, button)) => {
                let Some(view) = self
                    .tab(id)
                    .and_then(|t| t.page.as_ref())
                    .map(|p| p.view.clone())
                else {
                    return;
                };
                let target = frame.map_or(Target::Page(view), Target::Frame);
                match &mut self.pip {
                    Some(pip) if pip.tab == id => pip.reopened(target, volume),
                    _ => {
                        self.pip = Some(Pip::new(id, target, self.engine_pid(), volume));
                        unsafe {
                            let _ = SetTimer(Some(self.host), PIP_TIMER, crate::pip::STEP_MS, None);
                        }
                    }
                }
                if let Some(pip) = self.pip.as_mut().filter(|_| button) {
                    pip.under_mouse();
                    // окно уже есть — переставить сразу, пока глаз не заметил угол экрана
                    pip.step();
                }
            }
            Some(Message::Closed(back)) => {
                let Some(pip) = self.pip.as_mut().filter(|p| p.tab == id) else {
                    return;
                };
                pip.closing();
                // «Вернуться во вкладку» нажал человек: показать её. Сайт сам себя вперёд не выведет
                if !(back && pip.returned()) {
                    return;
                }
                if self.active != id {
                    self.activate(id);
                }
                unsafe {
                    if IsIconic(self.window).as_bool() {
                        let _ = ShowWindow(self.window, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(self.window);
                }
                self.last_active = self.window;
            }
            None => {}
        }
    }

    // ---------- закреплённые и группы ----------

    fn add_group(&mut self, name: String, color: String, collapsed: bool) -> u32 {
        let id = self.next_group;
        self.next_group += 1;
        let color = if GROUP_COLORS.contains(&color.as_str()) {
            color
        } else {
            // цвета по кругу, как у Chrome
            GROUP_COLORS[(id as usize - 1) % GROUP_COLORS.len()].to_string()
        };
        self.groups.push(Group {
            id,
            name,
            color,
            collapsed,
            pinned: false,
        });
        id
    }

    /// Группы вкладок окна, с которым работаем, по порядку.
    fn window_groups(&self) -> Vec<&Group> {
        let mut out: Vec<&Group> = Vec::new();
        let all = self
            .tabs
            .iter()
            .chain(self.stash.iter().flat_map(|s| s.tabs.iter()));
        for g in all.filter_map(|t| t.group) {
            if !out.iter().any(|x| x.id == g) {
                if let Some(group) = self.groups.iter().find(|x| x.id == g) {
                    out.push(group);
                }
            }
        }
        out
    }

    /// Порядок: закреплённые вкладки, закреплённые группы, остальное; вкладки группы подряд (с места
    /// первой из них).
    fn normalize(&mut self) {
        let tabs = std::mem::take(&mut self.tabs);
        let (mut pinned, rest): (Vec<Tab>, Vec<Tab>) = tabs.into_iter().partition(|t| t.pinned);
        for t in &mut pinned {
            t.group = None;
        }
        let mut out = pinned;
        let (held, rest): (Vec<Tab>, Vec<Tab>) =
            rest.into_iter().partition(|t| self.in_pinned_group(t));
        let mut rest: Vec<Option<Tab>> = held.into_iter().chain(rest).map(Some).collect();
        for i in 0..rest.len() {
            let Some(tab) = rest[i].take() else { continue };
            let group = tab.group;
            out.push(tab);
            if let Some(g) = group {
                for slot in rest.iter_mut().skip(i + 1) {
                    if slot.as_ref().is_some_and(|t| t.group == Some(g)) {
                        out.extend(slot.take());
                    }
                }
            }
        }
        self.tabs = out;
    }

    fn in_pinned_group(&self, tab: &Tab) -> bool {
        tab.group
            .is_some_and(|g| self.groups.iter().any(|x| x.id == g && x.pinned))
    }

    /// Куда встаёт вкладка, открытая из вкладки `from`: сразу за ней, но не внутрь её группы и не
    /// между закреплёнными — за всеми закреплёнными вкладками и группами, чтобы те не съезжали.
    fn place_after(&self, from: usize) -> usize {
        let end = self
            .tabs
            .get(from)
            .and_then(|t| t.group)
            .and_then(|g| self.tabs.iter().rposition(|t| t.group == Some(g)))
            .unwrap_or(from);
        let held = self
            .tabs
            .iter()
            .take_while(|t| t.pinned || self.in_pinned_group(t))
            .count();
        (end + 1).max(held).min(self.tabs.len())
    }

    /// Вкладка видна на полосе: не спрятана в свёрнутой группе.
    fn on_strip(&self, tab: &Tab) -> bool {
        !tab.group.is_some_and(|g| self.collapsed(g))
    }

    /// Соседняя с местом `index` видимая вкладка: справа, иначе слева. Свёрнутые группы пропускаем —
    /// открыть вкладку в них значило бы их развернуть. `skip` — эту группу тоже.
    fn neighbour(&self, index: usize, skip: Option<u32>) -> Option<u32> {
        let index = index.min(self.tabs.len());
        let fits = |t: &&Tab| self.on_strip(t) && (skip.is_none() || t.group != skip);
        self.tabs[index..]
            .iter()
            .find(fits)
            .or_else(|| self.tabs[..index].iter().rev().find(fits))
            .map(|t| t.id)
    }

    /// Открытой вкладки больше нет (стояла на месте `index`): открыть соседнюю, а если остались одни
    /// свёрнутые группы — новую.
    fn activate_neighbour(&mut self, index: usize) {
        self.active = 0;
        match self.neighbour(index, None) {
            Some(next) => self.activate(next),
            None => {
                self.open_tab(None, true, None, None);
            }
        }
    }

    /// Группу перетащили за ярлык: `to` — место среди вкладок без неё.
    fn move_group(&mut self, group: u32, to: usize) {
        let tabs = std::mem::take(&mut self.tabs);
        let (own, mut rest): (Vec<Tab>, Vec<Tab>) =
            tabs.into_iter().partition(|t| t.group == Some(group));
        let to = to.min(rest.len());
        rest.splice(to..to, own);
        self.tabs = rest;
        self.normalize();
    }

    /// Группы без вкладок ни в одном окне больше не нужны.
    fn forget_empty_groups(&mut self) {
        if self.groups.is_empty() {
            return;
        }
        let used: HashSet<u32> = self.every_tab().filter_map(|t| t.group).collect();
        self.groups.retain(|g| used.contains(&g.id));
    }

    /// Пункт меню вкладки (правый щелчок по ней).
    fn tab_action(&mut self, id: u32, action: &str) {
        let Some(index) = self.index(id) else { return };
        // «В группу …»: в конец существующей группы
        if let Some(g) = action
            .strip_prefix("toGroup:")
            .and_then(|g| g.parse::<u32>().ok())
            .filter(|g| self.groups.iter().any(|x| x.id == *g))
        {
            let mut tab = self.tabs.remove(index);
            tab.pinned = false;
            tab.group = Some(g);
            let end = self
                .tabs
                .iter()
                .rposition(|t| t.group == Some(g))
                .map_or(self.tabs.len(), |i| i + 1);
            self.tabs.insert(end, tab);
            self.normalize();
            self.panel_dirty = true;
            self.session_dirty = true;
            return;
        }
        match action {
            "pin" | "unpin" => {
                let tab = &mut self.tabs[index];
                tab.pinned = action == "pin";
                tab.group = None;
                // закреплённая — в конец закреплённых, открепленная — сразу за ними
                let tab = self.tabs.remove(index);
                let at = self.tabs.iter().take_while(|t| t.pinned).count();
                self.tabs.insert(at, tab);
                self.normalize();
            }
            "newGroup" => {
                let group = self.add_group(String::new(), String::new(), false);
                let tab = &mut self.tabs[index];
                tab.pinned = false;
                tab.group = Some(group);
                self.normalize();
            }
            "ungroup" => {
                // из середины группы — на её край, чтобы группа осталась целой
                if let Some(g) = self.tabs[index].group {
                    let tab = self.tabs.remove(index);
                    let end = self
                        .tabs
                        .iter()
                        .rposition(|t| t.group == Some(g))
                        .map_or(index, |i| i + 1);
                    self.tabs.insert(end, tab);
                    let at = self.index(id).unwrap_or(0);
                    self.tabs[at].group = None;
                    self.normalize();
                }
            }
            "duplicate" => {
                let (url, group) = (self.tabs[index].url.clone(), self.tabs[index].group);
                if !url.is_empty() {
                    let new = self.open_tab(Some(url), true, None, Some(index));
                    if let Some(tab) = self.tab_mut(new) {
                        tab.group = group;
                    }
                    self.normalize();
                }
            }
            "closeOthers" | "closeRight" => {
                let doomed: Vec<u32> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(i, t)| {
                        !t.pinned && t.id != id && (action == "closeOthers" || *i > index)
                    })
                    .map(|(_, t)| t.id)
                    .collect();
                if self.tabs[index].group.is_some_and(|g| self.collapsed(g)) {
                    self.set_collapsed(self.tabs[index].group.unwrap_or(0), false);
                }
                self.activate(id);
                for t in doomed {
                    self.close_tab(t);
                }
            }
            "newWindow" if self.tabs.len() > 1 => {
                if let Some(tab) = self.take_tab(id) {
                    let source = self.window;
                    let private = self.private;
                    if !self.add_window_as(None, private) {
                        self.focus_window(source);
                    }
                    self.put_tab(tab);
                }
            }
            _ => {}
        }
        self.panel_dirty = true;
    }

    fn collapsed(&self, group: u32) -> bool {
        self.groups.iter().any(|g| g.id == group && g.collapsed)
    }

    fn set_collapsed(&mut self, group: u32, on: bool) {
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == group) {
            g.collapsed = on;
        }
    }

    /// Меню группы: название, цвет, свернуть, разгруппировать, закрыть.
    fn group_action(&mut self, group: u32, msg: &serde_json::Value) {
        if let Some(name) = msg["name"].as_str() {
            if let Some(g) = self.groups.iter_mut().find(|g| g.id == group) {
                g.name = name.trim().chars().take(100).collect();
            }
        }
        if let Some(color) = msg["color"].as_str() {
            if let Some(g) = self.groups.iter_mut().find(|g| g.id == group) {
                if GROUP_COLORS.contains(&color) {
                    g.color = color.to_string();
                }
            }
        }
        match msg["action"].as_str() {
            Some("toggle") => {
                let on = !self.collapsed(group);
                if on
                    && self
                        .tab(self.active)
                        .is_some_and(|t| t.group == Some(group))
                {
                    // открытую вкладку не прячем: переходим на ближайшую вне группы
                    let index = self.index(self.active).unwrap_or(0);
                    match self.neighbour(index, Some(group)) {
                        Some(next) => self.activate(next),
                        // больше ничего не видно: новая вкладка, как в Chrome
                        None => {
                            self.open_tab(None, true, None, None);
                        }
                    }
                }
                self.set_collapsed(group, on);
            }
            Some(pin @ ("pin" | "unpin")) => {
                if let Some(g) = self.groups.iter_mut().find(|g| g.id == group) {
                    g.pinned = pin == "pin";
                }
                self.normalize();
            }
            Some("move") => {
                if let Some(to) = msg["index"].as_u64() {
                    self.move_group(group, to as usize);
                }
            }
            Some("ungroup") => {
                for t in self.tabs.iter_mut().filter(|t| t.group == Some(group)) {
                    t.group = None;
                }
            }
            Some("close") => {
                let doomed: Vec<u32> = self
                    .tabs
                    .iter()
                    .filter(|t| t.group == Some(group))
                    .map(|t| t.id)
                    .collect();
                // сразу на вкладку вне группы: иначе каждая следующая в ней успела бы открыться
                if doomed.contains(&self.active) {
                    let index = self.index(self.active).unwrap_or(0);
                    if let Some(next) = self.neighbour(index, Some(group)) {
                        self.activate(next);
                    }
                }
                for id in doomed {
                    self.close_tab(id);
                }
            }
            _ => {}
        }
        self.panel_dirty = true;
        self.session_dirty = true;
    }

    fn refresh(&mut self, id: u32) {
        let mut learned = None;
        let mut tile_learned: Option<String> = None;
        // поля по отдельности: вкладка меняется, история читается. Вкладки отложенных пространств —
        // тоже: по их звуку решаем, можно ли усыпить, а адрес и заголовок уходят в сессию
        let Some(tab) = self
            .tabs
            .iter_mut()
            .chain(self.stash.iter_mut().flat_map(|s| s.tabs.iter_mut()))
            .find(|t| t.id == id)
        else {
            return;
        };
        if let Some(page) = &tab.page {
            unsafe {
                // пока первая загрузка не закрепилась, источник ещё about:blank: адрес вкладки
                // не затираем, даже когда «загрузка» пустой страницы кончилась (обновили, пока
                // сайт молчал, — адрес пропадал, вкладка становилась пустой, 2026-12-11).
                // Сам сайт ушёл на about:blank — у него есть история «назад»
                let url = source(&page.view);
                let mut back = BOOL(0);
                let _ = page.view.CanGoBack(&mut back);
                if !(url == "about:blank" && !pages::is_blank(&tab.url) && !back.as_bool()) {
                    self.session_dirty |= tab.url != url;
                    tab.url = url;
                }
                let mut title = PWSTR::null();
                if page.view.DocumentTitle(&mut title).is_ok() {
                    let title = take_pwstr(title);
                    if title != tab.title {
                        if let Some(h) = &self.history {
                            h.set_title(&tab.url, &title);
                        }
                        tab.title = title;
                        self.session_dirty = true;
                    }
                }
                if let Ok(v15) = page.view.cast::<ICoreWebView2_15>() {
                    let mut icon = PWSTR::null();
                    if v15.FaviconUri(&mut icon).is_ok() {
                        tab.favicon = take_pwstr(icon);
                    }
                }
                learned = Some((tab.url.clone(), tab.favicon.clone()));
                tile_learned = (!tab.loading).then(|| tab.favicon.clone());
                if let Ok(v8) = page.view.cast::<ICoreWebView2_8>() {
                    let (mut audio, mut muted) = (BOOL(0), BOOL(0));
                    let _ = v8.IsDocumentPlayingAudio(&mut audio);
                    let _ = v8.IsMuted(&mut muted);
                    tab.audio = audio.as_bool();
                    tab.muted = muted.as_bool();
                }
                // сайт играл со звуком в открытой вкладке — дальше ему можно звучать сразу:
                // иначе Twitch после перезапуска начинает без звука (правило автозапуска
                // Chromium, а меру вовлечённости, как у Chrome, WebView2 не ведёт)
                if tab.audio && !tab.muted && id == self.active && !self.private {
                    let origin = crate::permissions::origin(&tab.url);
                    if origin.starts_with("http") && self.autoplay.insert(origin.clone()) {
                        crate::permissions::allow_autoplay(&page.view, &origin);
                    }
                }
            }
        }
        self.panel_dirty = true;
        if let Some((url, icon)) = learned {
            self.learn_icon(&url, &icon);
        }
        if let Some(icon) = tile_learned {
            self.learn_tile_icon(id, &icon);
        }
    }

    /// Открытая с плитки вкладка догрузилась: её значок — плитке, если своего у плитки нет.
    fn learn_tile_icon(&mut self, tab: u32, icon: &str) {
        let Some((t, tile)) = self.tile_open else {
            return;
        };
        let lower = icon.to_ascii_lowercase();
        if t != tab
            || self.private
            // качает `curl`, мимо VPN: сайт увидел бы настоящий адрес
            || self.settings.vpn.on
            || !(lower.starts_with("https://") || lower.starts_with("http://"))
        {
            return;
        }
        self.tile_open = None;
        let Some(url) = self
            .tiles
            .list
            .iter()
            .find(|x| x.id == tile && x.icon.is_empty() && !x.custom)
            .map(|x| x.url.clone())
        else {
            return;
        };
        let icon = icon.to_string();
        let window = self.host.0 as isize;
        std::thread::spawn(move || {
            let image = crate::tiles::fetch_image(&icon);
            let boxed = Box::into_raw(Box::new((tile, url, image)));
            let sent = unsafe {
                PostMessageW(
                    Some(HWND(window as *mut _)),
                    WM_ICON,
                    WPARAM(0),
                    LPARAM(boxed as isize),
                )
            };
            if sent.is_err() {
                drop(unsafe { Box::from_raw(boxed) });
            }
        });
    }

    /// Сайт из закладок открыт: его значок — на панель закладок (не в приватном окне).
    fn learn_icon(&mut self, url: &str, icon: &str) {
        let lower = icon.to_ascii_lowercase();
        if self.private || !(lower.starts_with("https://") || lower.starts_with("http://")) {
            return;
        }
        let Some(host) = crate::bookmarks::host_of(url) else {
            return;
        };
        // то же самое уже смотрели: событий у вкладки много, а поиск идёт по всем закладкам
        if self.icons_seen.len() > 2000 {
            self.icons_seen.clear();
        }
        if !self.icons_seen.insert((host.clone(), icon.to_string())) {
            return;
        }
        let Some(b) = &self.bookmarks else { return };
        if b.icon_of(&host).as_deref() != Some(icon) && b.has_host(&host) {
            b.set_icon(&host, icon);
            self.push_bookmarks();
        }
    }

    /// Вкладки, открытые только ради загрузки: загрузка кончилась, а вкладка так и осталась
    /// новой — закрыть.
    fn close_download_tabs(&mut self) {
        if self.close_after_download.is_empty() {
            return;
        }
        let busy = self.downloads.busy_tabs();
        let (done, waiting): (Vec<u32>, Vec<u32>) = std::mem::take(&mut self.close_after_download)
            .into_iter()
            .partition(|id| !busy.contains(id));
        self.close_after_download = waiting;
        let here = self.window;
        for id in done {
            let Some(window) = self.window_of_tab(id) else {
                continue;
            };
            self.focus_window(window);
            let unused = self.tab(id).is_some_and(|t| pages::is_blank(&t.url));
            if unused && self.tabs.len() > 1 {
                self.close_tab(id);
            }
        }
        self.focus_window(here);
    }

    /// Расширения запуска встали: отдать вкладкам их первые адреса.
    fn extensions_ready(&mut self) {
        if self.ext_ready.get() {
            return;
        }
        match self.vpn.hold {
            // ждём VPN: сигнал о расширениях мог прийти второй раз
            Some(until) if Instant::now() < until => return,
            Some(_) => {}
            None => {
                let on = self.settings.vpn.on;
                if on || self.settings.vpn.use_proxy {
                    // свой прокси убрать, если в прошлый раз вышли раньше ответа
                    self.vpn_run();
                    self.vpn_check(false);
                }
                if on {
                    // прокси движок помнит сам, но после обновления расширение ставится заново, и
                    // первые страницы ушли бы напрямую: ждём подключения, не дольше 5 с
                    self.vpn.hold = Some(Instant::now() + Duration::from_millis(4900));
                    unsafe {
                        let _ = SetTimer(Some(self.host), EXT_READY_TIMER, 5000, None);
                    }
                    return;
                }
            }
        }
        self.release_first_pages();
    }

    fn release_first_pages(&mut self) {
        if self.ext_ready.replace(true) {
            return;
        }
        self.vpn_guard();
        unsafe {
            let _ = KillTimer(Some(self.host), EXT_READY_TIMER);
        }
        self.each_window(|b| {
            let pages = b
                .tabs
                .iter()
                .chain(b.stash.iter().flat_map(|s| s.tabs.iter()))
                .filter_map(|t| t.page.as_ref());
            for page in pages {
                if let Some(url) = page.first_url.borrow_mut().take() {
                    if !page.navigated.replace(true) {
                        unsafe {
                            let _ = page.view.Navigate(&HSTRING::from(url));
                        }
                    }
                }
            }
        });
    }

    /// Громкость Vervalivo в микшере на каждом устройстве, как человек ставил в прошлый раз.
    pub fn mixer_volumes(&self) -> std::collections::BTreeMap<String, f32> {
        self.settings.mixer_volumes.clone()
    }

    /// Раз в 30 секунд: долго невидимые вкладки без звука засыпают, сессия пишется на диск.
    fn tick(&mut self) {
        if std::mem::take(&mut self.session_dirty) {
            let session = self.session();
            session::save_later(&self.session_dir, &session);
        }
        self.save_mixer_volumes();
        if self.vpn.dead {
            self.vpn_check(false);
        }
        // загрузки, о конце которых WebView2 не сообщил (вкладку закрыли, усыпили)
        if self.downloads.refresh() {
            self.each_window(|b| b.panel_dirty = true);
        }
        self.close_download_tabs();
        // памяти мало (занято 85 % и больше) — уснувшие вкладки выгружаем сразу, не ждём срока
        let limit = std::env::var("VERVALIVO_TIGHT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(TIGHT_MEMORY);
        let tight = memory_load().is_some_and(|load| load >= limit);
        self.each_window(|b| {
            b.tick_window(tight);
            let hidden = b.covered.contains(&(b.window.0 as isize))
                || unsafe { IsIconic(b.window).as_bool() };
            if hidden && !b.is_captured(b.window) {
                b.set_lean(true);
            }
        });
    }

    fn tick_window(&mut self, tight: bool) {
        let queue = self.queue.clone();
        let downloading = self.downloads.busy_tabs();
        let never = self.settings.never_sleep.clone();
        let in_pip = self.pip.as_ref().map(|p| p.tab);
        let spaces = std::iter::once(self.space).chain(self.stash.iter().map(|s| s.space));
        let times: Vec<_> = spaces.map(|id| sleep_times(self.spaces.get(id))).collect();
        let lists =
            std::iter::once(&mut self.tabs).chain(self.stash.iter_mut().map(|s| &mut s.tabs));
        let mut changed = false;
        for (list, (sleep, discard)) in lists.zip(times) {
            for tab in list.iter_mut() {
                if tab.keep_awake || tab.efirra_audio.is_some() || sleeps_never(&never, &tab.url) {
                    continue;
                }
                let hidden = tab.hidden_since.map(|t| t.elapsed());
                let busy = tab.audio
                    || tab.loading
                    || tab.new_window.is_some()
                    // видео из неё смотрят в мини-окне, пусть и без звука
                    || in_pip == Some(tab.id)
                    || downloading.contains(&tab.id);
                let expired = hidden.is_some_and(|h| discard.is_some_and(|d| h >= d));
                if (expired || (tight && tab.asleep)) && !busy {
                    if let Some(page) = tab.page.take() {
                        tab.trail.stow();
                        tab.pending = Some(tab.url.clone()).filter(|u| !u.is_empty());
                        tab.asleep = false;
                        tab.dozing = dozes(&tab.url);
                        unsafe {
                            let _ = page.controller.Close();
                        }
                        changed = true;
                    }
                    continue;
                }
                let Some(page) = &tab.page else { continue };
                let due = hidden.is_some_and(|h| h >= sleep);
                if !due || tab.asleep || busy {
                    continue;
                }
                let id = tab.id;
                let queue = queue.clone();
                unsafe {
                    if let Ok(v3) = page.view.cast::<ICoreWebView2_3>() {
                        let _ = v3.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(
                            move |result, ok| {
                                queue.push(Event::Suspended(id, result.is_ok() && ok));
                                Ok(())
                            },
                        )));
                    }
                }
            }
        }
        if changed {
            self.panel_dirty = true;
        }
    }

    /// Показывать ли экран сна вместо страницы: обычные сайты, не из исключений.
    fn should_doze(&self, url: &str) -> bool {
        dozes(url) && !sleeps_never(&self.settings.never_sleep, url)
    }

    // ---------- панель ----------

    fn panel_state(&self) -> String {
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .map(|t| {
                serde_json::json!({
                    "id": t.id,
                    "title": t.title,
                    "url": t.url,
                    "favicon": t.favicon,
                    "loading": t.loading,
                    "audio": t.audio,
                    "muted": t.muted,
                    "asleep": t.asleep || (t.page.is_none() && !t.creating),
                    "pinned": t.pinned,
                    "group": t.group,
                })
            })
            .collect();
        let (mut back, mut forward) = (BOOL(0), BOOL(0));
        let mut url = String::new();
        let mut loading = false;
        let mut bookmarked = false;
        let store = self
            .tab(self.active)
            .and_then(|t| crate::store::store_id(&t.url));
        let groups: Vec<_> = self
            .window_groups()
            .iter()
            .map(|g| {
                serde_json::json!({
                    "id": g.id, "name": g.name, "color": g.color, "collapsed": g.collapsed,
                    "pinned": g.pinned,
                })
            })
            .collect();
        let ask = self
            .asks
            .iter()
            .find(|a| a.tab == self.active)
            .map(|first| {
                let mut kinds: Vec<&str> = Vec::new();
                for a in self
                    .asks
                    .iter()
                    .filter(|a| a.tab == self.active && a.origin == first.origin)
                {
                    if !kinds.contains(&a.kind) {
                        kinds.push(a.kind);
                    }
                }
                serde_json::json!({ "origin": first.origin, "kinds": kinds })
            });
        // своё окно разрешения: звук вкладки для программы, потом показ экрана сайтом
        let cap_ask = self
            .tab(self.active)
            .and_then(|t| t.efirra_audio.as_ref())
            .filter(|l| l.asking)
            .map(|l| {
                serde_json::json!({ "kind": "tabAudio", "origin": l.origin, "app": l.app.name })
            })
            .or_else(|| {
                self.captures
                    .iter()
                    .find(|c| c.tab == self.active)
                    .map(|c| serde_json::json!({ "kind": "capture", "origin": c.origin }))
            });
        let store_installed = store.as_ref().is_some_and(|id| {
            self.exts
                .iter()
                .any(|e| e.dir.file_name().is_some_and(|n| n == id.as_str()))
        });
        if let Some(tab) = self.tab(self.active) {
            bookmarked = self
                .bookmarks
                .as_ref()
                .is_some_and(|b| b.contains(&tab.url));
            url = tab.url.clone();
            loading = tab.loading;
            if let Some(page) = &tab.page {
                unsafe {
                    let _ = page.view.CanGoBack(&mut back);
                    let _ = page.view.CanGoForward(&mut forward);
                }
            }
            back = tab.trail.can(true, back.as_bool()).into();
            forward = tab.trail.can(false, forward.as_bool()).into();
        }
        serde_json::json!({
            "tabs": tabs,
            "active": self.active,
            "url": url,
            "back": back.as_bool(),
            "forward": forward.as_bool(),
            "loading": loading,
            "bookmarked": bookmarked,
            "store": store,
            "storeInstalled": store_installed,
            "ask": ask,
            "capAsk": cap_ask,
            "private": self.private,
            "vpn": self.vpn_value(),
            "maximized": unsafe { IsZoomed(self.window).as_bool() },
            "profile": self.profile,
            "groups": groups,
            "spaces": self.spaces.to_value(),
            "space": self.space,
            "downloads": self.downloads.to_value(),
            "dlActive": self.downloads.progress().0,
            "dlShare": self.downloads.progress().1,
            // окно, где работают сейчас: только в нём новая загрузка сама открывает список
            "foreground": self.window == self.last_active,
            "pwOffer": self.pw_offer.as_ref().filter(|o| o.0 == self.active).map(|o| {
                serde_json::json!({ "origin": o.1, "username": o.2 })
            }),
            "extAsk": self.ext_ask.as_ref().filter(|a| a.0 == self.window).map(|(_, id, p)| {
                serde_json::json!({
                    "id": id, "name": p.name, "allSites": p.all_sites,
                    "sites": p.sites.iter().take(5).collect::<Vec<_>>(),
                    "more": p.sites.len().saturating_sub(5),
                    "apis": p.apis, "risky": p.risky,
                })
            }),
        })
        .to_string()
    }

    /// Панель закладок целиком: при запуске и после каждого изменения.
    fn push_bookmarks(&mut self) {
        self.icons_seen.clear();
        let mut missing = Vec::new();
        let list: Vec<_> = self
            .bookmarks
            .as_ref()
            .map(|store| {
                store
                    .all()
                    .into_iter()
                    .take(200)
                    .map(|b| {
                        let host = crate::bookmarks::host_of(&b.url);
                        let icon = host.as_deref().and_then(|h| store.icon_of(h));
                        if let (Some(h), None) = (&host, &icon) {
                            missing.push(h.clone());
                        }
                        serde_json::json!({
                            "url": b.url, "title": b.title, "folder": b.folder,
                            "icon": icon.unwrap_or_default(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        for host in missing {
            self.fetch_icon(0, format!("https://{host}/"), host);
        }
        self.marks = !list.is_empty();
        let json = HSTRING::from(serde_json::json!({ "bookmarks": list }).to_string());
        self.each_window(|b| {
            unsafe {
                let _ = b.chrome_view.PostWebMessageAsJson(&json);
            }
            b.panel_dirty = true;
            b.layout();
        });
    }

    /// Звезда и Ctrl+D, как в Chrome: нет закладки — добавить; потом карточка с названием,
    /// папкой и «Удалить».
    fn toggle_bookmark(&mut self) {
        let Some(tab) = self.tab(self.active) else {
            return;
        };
        let (url, title) = (tab.url.clone(), tab.title.clone());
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
        let card = serde_json::json!({ "bookmarkCard": {
            "url": mark.url, "title": mark.title, "folder": mark.folder,
            "folders": folders, "added": added,
        }});
        unsafe {
            let _ = self
                .chrome
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            let _ = self
                .chrome_view
                .PostWebMessageAsJson(&HSTRING::from(card.to_string()));
        }
        if added {
            self.push_bookmarks();
        }
    }

    fn panel_message(&mut self, json: &str) {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(json) else {
            return;
        };
        let id = msg["id"].as_u64().map(|v| v as u32);
        if let Some(text) = msg["go"].as_str() {
            if let Some(url) = address::resolve(text, self.settings.engine()) {
                self.navigate(url);
            }
            return;
        }
        match msg["cmd"].as_str() {
            Some("back") => self.key(Action::Back),
            Some("forward") => self.key(Action::Forward),
            Some("reload") => self.key(Action::Reload),
            Some("stop") => self.stop_active(),
            Some("focusPage") => self.focus_page(),
            Some("newTab") => self.key(Action::NewTab),
            Some("newWindow") => self.key(Action::NewWindow),
            Some("privateWindow") => self.key(Action::PrivateWindow),
            Some("profiles") => self.push_profiles(),
            Some("profileOpen") => {
                // null — основной; имя проверяем ещё раз: это путь к папке
                let asked = msg["name"].as_str();
                let name = asked.and_then(crate::profiles::safe);
                if asked.is_some() && name.is_none() {
                    return;
                }
                if name != self.profile {
                    crate::profiles::launch(&self.profile_base, name.as_deref());
                } else {
                    self.key(Action::NewWindow);
                }
            }
            Some("detach") => {
                if let (Some(id), Some(x), Some(y)) = (id, msg["x"].as_f64(), msg["y"].as_f64()) {
                    self.detach(id, x, y);
                }
            }
            Some("menu") => {
                let action = match msg["item"].as_str() {
                    Some("history") => Some(Action::History),
                    Some("bookmarks") => Some(Action::BookmarkPage),
                    Some("downloads") => Some(Action::Downloads),
                    Some("settings") => Some(Action::Settings),
                    Some("passwords") => Some(Action::Passwords),
                    Some("print") => Some(Action::Print),
                    Some("save") => Some(Action::SavePage),
                    Some("source") => Some(Action::ViewSource),
                    Some("devtools") => Some(Action::DevTools),
                    Some("fullscreen") => Some(Action::Fullscreen),
                    _ => None,
                };
                if let Some(action) = action {
                    self.key(action);
                }
            }
            Some("activate") => {
                if let Some(id) = id {
                    // вкладку держат мышью: фокус не уводим из панели, иначе она отпустит мышь
                    self.hold_focus = msg["hold"].as_bool().unwrap_or(false);
                    self.activate(id);
                    self.hold_focus = false;
                }
            }
            Some("focusActive") => self.focus_active(),
            // список, открытый сам (загрузка началась), закрывается щелчком мимо, только если
            // фокус в панели: страница его не отдаёт
            Some("focusPanel") => unsafe {
                let _ = self
                    .chrome
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            },
            Some("translator") => self.side_translate(None),
            Some("zoomReset") => self.set_zoom(100),
            Some("space") => {
                if let Some(id) = msg["id"].as_u64() {
                    self.switch_space(id as u32);
                }
            }
            Some("spaceAdd") => {
                let name = msg["name"].as_str().unwrap_or_default();
                if let Some(id) = self.spaces.add(name) {
                    // значок, цвет и сон — из окна создания
                    self.spaces.edit(id, &msg);
                    self.spaces.save();
                    self.switch_space(id);
                    self.each_window(|b| b.panel_dirty = true);
                }
            }
            Some("spaceEdit") => {
                if let Some(id) = msg["id"].as_u64() {
                    self.spaces.edit(id as u32, &msg);
                    self.spaces.save();
                    self.each_window(|b| b.panel_dirty = true);
                }
            }
            Some("spaceRemove") => {
                if let Some(id) = msg["id"].as_u64() {
                    self.remove_space(id as u32);
                }
            }
            Some("history") => self.open_internal("history"),
            Some("settings") => self.open_internal("settings"),
            Some("translatePage") => self.translate_page(),
            Some("switchTab") => {
                if let Some(id) = id {
                    if let Some(window) = self.window_of_tab(id) {
                        self.focus_window(window);
                        self.activate(id);
                        unsafe {
                            if IsIconic(window).as_bool() {
                                let _ = ShowWindow(window, SW_RESTORE);
                            }
                            let _ = SetForegroundWindow(window);
                        }
                        self.last_active = window;
                    }
                }
            }
            Some("winMin") => unsafe {
                let _ = ShowWindow(self.window, SW_MINIMIZE);
            },
            Some("winMax") => unsafe {
                let zoomed = IsZoomed(self.window).as_bool();
                let _ = ShowWindow(self.window, if zoomed { SW_RESTORE } else { SW_MAXIMIZE });
            },
            Some("winClose") => unsafe {
                let _ = PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Some("dlRefresh") => {
                if self.downloads.refresh() | self.downloads.check_files() {
                    self.each_window(|b| b.panel_dirty = true);
                }
                self.close_download_tabs();
            }
            Some("dl") => {
                if let (Some(id), Some(action)) = (id, msg["action"].as_str()) {
                    if self.downloads.action(id, action) {
                        self.each_window(|b| b.panel_dirty = true);
                    }
                }
            }
            Some("extAsk") => {
                if let Some((_, id, _)) = self.ext_ask.take() {
                    let dir = self.session_dir.join("Extensions");
                    let install = msg["install"].as_bool() == Some(true);
                    let placed = if install {
                        crate::store::commit(&dir, &id)
                            .map_err(|e| eprintln!("[vervalivo] установка {id}: {e}"))
                            .ok()
                    } else {
                        crate::store::discard(&dir, &id);
                        None
                    };
                    if let Some(path) = &placed {
                        crate::extensions::add_folder(&self.chrome_view, path.clone(), &self.queue);
                    }
                    self.installed_message(&id, placed.is_some(), !install);
                }
                self.each_window(|b| b.panel_dirty = true);
            }
            Some("pwSave") => {
                if let Some((_, origin, username, password)) = self.pw_offer.take() {
                    match msg["action"].as_str() {
                        Some("save") => {
                            self.passwords.store(&origin, &username, &password.reveal())
                        }
                        Some("never") => self.passwords.never(&origin),
                        _ => {}
                    }
                }
                self.panel_dirty = true;
            }
            Some("pwFill") => {
                if let (Some(tab), Some(login)) = (msg["tab"].as_u64(), msg["login"].as_u64()) {
                    self.fill_password(tab as u32, login as u32);
                }
            }
            Some("dlClear") => {
                self.downloads.clear();
                self.each_window(|b| b.panel_dirty = true);
            }
            Some("tabAction") => {
                if let (Some(id), Some(action)) = (id, msg["action"].as_str()) {
                    self.tab_action(id, action);
                }
            }
            Some("group") => {
                if let Some(group) = msg["group"].as_u64() {
                    self.group_action(group as u32, &msg);
                }
            }
            Some("close") => {
                if let Some(id) = id {
                    self.close_tab(id);
                }
            }
            Some("move") => {
                if let (Some(id), Some(to)) = (id, msg["index"].as_u64()) {
                    // куда бросили: на вкладку группы — в неё (0 — на вкладку без группы)
                    let group = msg["group"].as_u64().map(|g| (g > 0).then_some(g as u32));
                    self.move_tab(id, to as usize, group);
                }
            }
            Some("mute") => {
                if let Some(page) = id.and_then(|id| self.tab(id)).and_then(|t| t.page.as_ref()) {
                    unsafe {
                        if let Ok(v8) = page.view.cast::<ICoreWebView2_8>() {
                            let mut muted = BOOL(0);
                            let _ = v8.IsMuted(&mut muted);
                            let _ = v8.SetIsMuted(!muted.as_bool());
                        }
                    }
                }
            }
            Some("suggest") => {
                let text = msg["text"].as_str().unwrap_or_default();
                self.suggest(text);
            }
            Some("panelExtra") => {
                self.panel_extra = msg["px"].as_i64().unwrap_or(0).clamp(0, 600) as i32;
                // меню, поиск, вопрос сайта: панель видна полосой сверху и их прямоугольниками
                let rects: Vec<_> = msg["rects"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.as_array())
                    .map(|r| {
                        let v = |i: usize| r.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
                        (v(0), v(1), v(2), v(3))
                    })
                    .collect();
                self.panel_rects = if self.panel_extra == 0 {
                    Vec::new()
                } else if rects.is_empty() {
                    // подсказки адресной строки: панель вниз на всю ширину
                    let marks = if self.marks { MARKS_HEIGHT } else { 0 };
                    let h = f64::from(BAR_HEIGHT + marks + self.panel_extra);
                    vec![(0.0, 0.0, 100_000.0, h)]
                } else {
                    rects
                };
                let rects = self.panel_rects.clone();
                self.raise_panel(&rects);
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
            Some("capAsk") => {
                // своё окно разрешения: звук вкладки для программы или показ экрана сайтом
                let allow = msg["allow"].as_bool() == Some(true);
                if msg["kind"] == "tabAudio" {
                    self.answer_tab_audio(allow, allow && msg["always"].as_bool() == Some(true));
                } else {
                    self.answer_capture(allow);
                }
            }
            Some("permission") => {
                // «Разрешить» запоминается; «Запретить» и крестик — отказ на этот раз;
                // «Запретить навсегда» — запрет сайту в профиль, больше не спросит
                let allow = msg["allow"].as_bool().unwrap_or(false);
                let forever = msg["forever"].as_bool().unwrap_or(false);
                self.answer_asks(allow, allow || forever);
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
            Some("openTab") => {
                if let Some(url) = msg["url"].as_str() {
                    let background = msg["background"].as_bool().unwrap_or(false);
                    let index = self.index(self.active);
                    self.open_tab(Some(url.to_string()), !background, None, index);
                }
            }
            Some("install") => self.install_from_store(),
            Some("find") => {
                let text = msg["text"].as_str().unwrap_or_default().to_string();
                self.find(&text);
            }
            Some("findNext") => self.with_find(|f| unsafe { f.FindNext() }),
            Some("findPrev") => self.with_find(|f| unsafe { f.FindPrevious() }),
            Some("findStop") => {
                self.with_find(|f| unsafe { f.Stop() });
                self.focus_page();
            }
            Some("extPin") => {
                if let Some(id) = msg["id"]
                    .as_str()
                    .filter(|i| i.chars().all(|c| c.is_ascii_alphanumeric()))
                {
                    let id = id.to_string();
                    self.settings.ext_pinned.retain(|p| *p != id);
                    if msg["on"].as_bool().unwrap_or(false) {
                        self.settings.ext_pinned.push(id);
                    }
                    self.settings.save(&self.session_dir);
                    self.push_extensions();
                }
            }
            // меню расширения по правой кнопке на панели
            Some(cmd @ ("extOptions" | "extStore" | "extOff" | "extRemove")) => {
                let id = msg["id"].as_str().unwrap_or_default();
                let Some(i) = self.exts.iter().position(|e| e.id == id) else {
                    return;
                };
                match cmd {
                    "extOptions" => {
                        if let Some(page) = self.exts[i].options.clone() {
                            let url = format!("chrome-extension://{id}/{page}");
                            self.open_tab(Some(url), true, None, None);
                        }
                    }
                    "extStore" => {
                        let folder = self.exts[i]
                            .dir
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .filter(|n| crate::store::is_id(n));
                        if let Some(folder) = folder {
                            let url = format!("https://chromewebstore.google.com/detail/{folder}");
                            self.open_tab(Some(url), true, None, None);
                        }
                    }
                    "extOff" => {
                        let ext = &mut self.exts[i];
                        ext.enabled = false;
                        crate::extensions::set_enabled(&self.chrome_view, ext, false);
                        let folder = ext.folder();
                        self.vpn_follow(&folder, false);
                    }
                    _ => {
                        let ext = self.exts.remove(i);
                        crate::extensions::remove(&self.chrome_view, &ext);
                        self.vpn_forget(&ext.folder());
                    }
                }
                self.push_extensions();
            }
            Some("vpnToggle") => {
                // что нужно, говорит панель: двойной щелчок не переключит туда-обратно
                self.vpn_switch(msg["on"].as_bool() == Some(true));
            }
            Some("vpnCard") => self.vpn_card(None),
            Some("vpnSave") => self.vpn_save(&msg),
            Some("vpnPopup") => {
                let id = self.vpn_ext().map(|e| e.id.clone());
                if let (Some(id), Some(right), Some(bottom)) =
                    (id, msg["right"].as_f64(), msg["bottom"].as_f64())
                {
                    self.open_popup(id, right, bottom);
                }
            }
            Some("extPopup") => {
                let (Some(id), Some(right), Some(bottom)) = (
                    msg["ext"].as_str(),
                    msg["right"].as_f64(),
                    msg["bottom"].as_f64(),
                ) else {
                    return;
                };
                self.open_popup(id.to_string(), right, bottom);
                // открытое — в недавние: два последних видны на панели
                let id = id.to_string();
                self.settings.ext_recent.retain(|r| *r != id);
                self.settings.ext_recent.insert(0, id);
                self.settings.ext_recent.truncate(10);
                self.settings.save(&self.session_dir);
                self.push_extensions();
            }
            Some("ready") => {
                // первая панель за запуск — повод проверить обновления расширений
                if !self.ext_checked {
                    self.ext_checked = true;
                    // сами в сеть — только если не выключено в «Куда ходит Vervalivo»
                    if self.settings.ext_updates {
                        self.check_extension_updates();
                    }
                    if self.settings.auto_update {
                        self.check_update();
                    }
                }
                self.push_extensions();
                self.push_lang();
                self.push_bookmarks();
                // панель загрузилась (или заново после падения): ей нужно всё
                self.panel_sent.clear();
                self.panel_dirty = true;
                if self
                    .tab(self.active)
                    .is_some_and(|t| pages::is_blank(&t.url))
                {
                    self.focus_address();
                }
            }
            _ => {}
        }
    }

    /// Подсказки: что будет по Enter, затем история. Ответ сразу, без очереди.
    fn suggest(&self, text: &str) {
        let found = self
            .history
            .as_ref()
            .map(|h| h.suggest(text, 8))
            .unwrap_or_default();
        // дописали адрес из истории — Enter откроет именно эту страницу
        let fill = found
            .first()
            .and_then(|e| history::complete(text, &e.url).map(|f| (f, e.url.clone())));
        let first = match &fill {
            Some((f, url)) => Some(serde_json::json!({ "url": url, "search": false, "fill": f })),
            None => address::resolve(text, self.settings.engine())
                .map(|url| serde_json::json!({ "url": url, "search": !looks_like_address(text) })),
        };
        // открытые вкладки (того же вида окна: приватные с обычными не смешиваем)
        let q = text.trim().to_lowercase();
        let own = std::iter::once((self.private, &self.tabs, &self.stash))
            .chain(self.parked.iter().map(|w| (w.private, &w.tabs, &w.stash)));
        let open: Vec<_> = own
            .filter(|(private, _, _)| *private == self.private)
            .flat_map(|(_, tabs, stash)| {
                tabs.iter().chain(stash.iter().flat_map(|s| s.tabs.iter()))
            })
            .filter(|t| t.id != self.active && !pages::is_blank(&t.url) && !q.is_empty())
            .filter(|t| t.url.to_lowercase().contains(&q) || t.title.to_lowercase().contains(&q))
            .take(3)
            .map(|t| serde_json::json!({ "url": t.url, "title": t.title, "tab": t.id }))
            .collect();
        // потом закладки, потом история
        let marks = self
            .bookmarks
            .as_ref()
            .map(|b| b.search(text, 3))
            .unwrap_or_default();
        let items: Vec<_> = open
            .into_iter()
            .chain(
                marks
                    .into_iter()
                    .map(|b| serde_json::json!({ "url": b.url, "title": b.title, "star": true })),
            )
            .chain(
                found
                    .into_iter()
                    .map(|e| serde_json::json!({ "url": e.url, "title": e.title })),
            )
            .collect();
        let json = serde_json::json!({
            "suggest": {
                "for": text,
                "first": first,
                "items": items,
                "fill": fill.map(|(f, _)| f),
            }
        });
        unsafe {
            let _ = self
                .chrome_view
                .PostWebMessageAsJson(&HSTRING::from(json.to_string()));
        }
    }

    /// Окно WebView2 панели — поверх страницы, иначе подсказки уйдут под неё.
    /// `shape` — прямоугольник меню в точках панели (x, y, ширина, высота): вне его и полосы
    /// панели страница видна. `None` — панель целиком.
    fn raise_panel(&self, shape: &[(f64, f64, f64, f64)]) {
        // панель начинается под полосой рамки (`frame_top`), страница — ниже
        let top = self.client.top + self.frame_top();
        if self.page_fullscreen || self.key_fullscreen {
            return;
        }
        unsafe {
            let mut child = GetWindow(self.window, GW_CHILD).ok();
            while let Some(h) = child {
                let mut r = RECT::default();
                if GetWindowRect(h, &mut r).is_ok() {
                    let mut p = POINT {
                        x: r.left,
                        y: r.top,
                    };
                    let _ = ScreenToClient(self.window, &mut p);
                    if p.y == top && IsWindowVisible(h).as_bool() {
                        let _ = SetWindowPos(
                            h,
                            Some(HWND_TOP),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                        self.shape_panel(h, r.right - r.left, r.bottom - r.top, shape);
                        return;
                    }
                }
                child = GetWindow(h, GW_HWNDNEXT).ok();
            }
        }
    }

    unsafe fn shape_panel(&self, h: HWND, width: i32, height: i32, shape: &[(f64, f64, f64, f64)]) {
        let k = self.dpi as f64 / 96.0;
        let marks = if self.marks { MARKS_HEIGHT } else { 0 };
        let base = ((BAR_HEIGHT + marks) as f64 * k).round() as i32;
        let region = CreateRectRgn(0, 0, width, base);
        let rail = CreateRectRgn(0, 0, (RAIL_WIDTH as f64 * k).round() as i32, height);
        let _ = CombineRgn(Some(region), Some(region), Some(rail), RGN_OR);
        let _ = DeleteObject(rail.into());
        for &(x, y, w, hh) in shape {
            // скругление как у рамки (10 px): иначе в углах видна подложка панели
            let round = (20.0 * k).round() as i32;
            let part = CreateRoundRectRgn(
                (x * k).floor() as i32,
                (y * k).floor() as i32,
                ((x + w) * k).ceil() as i32 + 1,
                ((y + hh) * k).ceil() as i32 + 1,
                round,
                round,
            );
            let _ = CombineRgn(Some(region), Some(region), Some(part), RGN_OR);
            let _ = DeleteObject(part.into());
        }
        // после SetWindowRgn регионом владеет система
        let _ = SetWindowRgn(h, Some(region), true);
    }

    /// Расширения открывают страницы (`chrome.tabs.create`, `windows.create`) отдельными окнами
    /// WebView2 мимо нас — события на это нет. Находим такие цели протоколом отладки,
    /// закрываем окно и открываем адрес своей вкладкой, как в Chrome. Только окна расширений:
    /// страницы других программ в том же процессе браузера (Efirra) не наши.
    fn adopt_request(&self) {
        let queue = self.queue.clone();
        unsafe {
            let _ = self.chrome_view.CallDevToolsProtocolMethod(
                &HSTRING::from("Target.getTargets"),
                &HSTRING::from("{}"),
                &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |r, json| {
                    if r.is_ok() {
                        queue.push(Event::Targets(json));
                    }
                    Ok(())
                })),
            );
        }
    }

    fn adopt(&mut self, json: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
            return;
        };
        let mut waiting = false;
        for t in v["targetInfos"].as_array().into_iter().flatten() {
            let (Some(kind), Some(id), Some(url)) = (
                t["type"].as_str(),
                t["targetId"].as_str(),
                t["url"].as_str(),
            ) else {
                continue;
            };
            // только окна расширений: страницы других программ в том же процессе браузера (Efirra)
            // забирать нельзя — так панель Efirra закрывалась и становилась нашей вкладкой
            if kind != "page"
                || !self.extension_targets.contains(id)
                || self.own_targets.contains(id)
            {
                continue;
            }
            let lower = url.to_ascii_lowercase();
            if !(lower.starts_with("https://")
                || lower.starts_with("http://")
                || lower.starts_with("chrome-extension://"))
            {
                // окно ещё без адреса — посмотрим чуть позже
                if url.is_empty() || url == "about:blank" {
                    waiting = true;
                }
                continue;
            }
            let params = serde_json::json!({ "targetId": id }).to_string();
            unsafe {
                let _ = self.chrome_view.CallDevToolsProtocolMethod(
                    &HSTRING::from("Target.closeTarget"),
                    &HSTRING::from(params),
                    &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
                );
            }
            self.own_targets.insert(id.to_string());
            self.extension_targets.remove(id);
            if extension_ad(url) {
                continue;
            }
            self.open_tab(Some(url.to_string()), true, None, None);
        }
        if waiting && self.adopt_tries < 10 {
            self.adopt_tries += 1;
            unsafe {
                let _ = SetTimer(Some(self.host), ADOPT_TIMER, 500, None);
            }
        } else {
            self.adopt_tries = 0;
        }
    }

    /// Открыта страница расширения в Chrome Web Store: скачать и поставить в фоне.
    /// Версия WebView2 для магазина: «158.0.4370.45 beta» → «158.0.4370.45».
    fn browser_version(&self) -> String {
        let mut version = PWSTR::null();
        let version = unsafe { self.env.BrowserVersionString(&mut version) }
            .map(|_| take_pwstr(version))
            .unwrap_or_default();
        version
            .split_whitespace()
            .next()
            .unwrap_or("158.0")
            .to_string()
    }

    /// Панелям всех окон: чем кончилась установка (`cancelled` — человек отказался).
    fn installed_message(&mut self, id: &str, ok: bool, cancelled: bool) {
        let json = serde_json::json!({
            "installed": { "id": id, "ok": ok, "cancelled": cancelled },
        })
        .to_string();
        self.each_window(|b| unsafe {
            let _ = b
                .chrome_view
                .PostWebMessageAsJson(&HSTRING::from(json.as_str()));
        });
    }

    /// Раз за запуск: новые версии расширений из магазина — в фоне, встанут при перезапуске.
    fn check_extension_updates(&self) {
        let dir = self.session_dir.join("Extensions");
        let version = self.browser_version();
        std::thread::spawn(move || {
            let found = crate::store::check_updates(&dir, &version);
            if found > 0 {
                eprintln!("[vervalivo] обновлений расширений: {found}, встанут при перезапуске");
            }
        });
    }

    fn install_from_store(&self) {
        let Some(id) = self
            .tab(self.active)
            .and_then(|t| crate::store::store_id(&t.url))
        else {
            return;
        };
        let version = self.browser_version();
        let dir = self.session_dir.join("Extensions");
        let window = self.host.0 as isize;
        std::thread::spawn(move || {
            let result = crate::store::install(&id, &version, &dir);
            let boxed = Box::into_raw(Box::new((id, result)));
            let sent = unsafe {
                PostMessageW(
                    Some(HWND(window as *mut _)),
                    WM_INSTALLED,
                    WPARAM(0),
                    LPARAM(boxed as isize),
                )
            };
            if sent.is_err() {
                // окна уже нет: забираем коробку сами
                drop(unsafe { Box::from_raw(boxed) });
            }
        });
    }

    /// Масштаб вкладки поменяли: это и масштаб по умолчанию — для всех страниц и в настройках.
    fn zoom_changed(&mut self, id: u32) {
        let Some(page) = self.tab(id).and_then(|t| t.page.as_ref()) else {
            return;
        };
        let mut factor = 1.0;
        unsafe {
            let _ = page.controller.ZoomFactor(&mut factor);
        }
        let percent = (factor * 100.0).round() as u32;
        if percent == self.settings.zoom || !(25..=500).contains(&percent) {
            return;
        }
        self.set_zoom(percent);
        if id == self.active {
            let json = serde_json::json!({ "zoomBubble": percent }).to_string();
            unsafe {
                let _ = self.chrome_view.PostWebMessageAsJson(&HSTRING::from(json));
            }
        }
    }

    /// Масштаб по умолчанию: в настройки и всем страницам всех окон.
    fn set_zoom(&mut self, percent: u32) {
        self.settings.apply(&serde_json::json!({ "zoom": percent }));
        self.settings.save(&self.session_dir);
        let factor = self.settings.zoom_factor();
        let settings =
            HSTRING::from(serde_json::json!({ "settings": self.settings.to_value() }).to_string());
        for page in self.every_tab().filter_map(|t| t.page.as_ref()) {
            unsafe {
                let mut now = 1.0;
                let _ = page.controller.ZoomFactor(&mut now);
                if (now - factor).abs() > 0.001 {
                    let _ = page.controller.SetZoomFactor(factor);
                }
                // открытые настройки показывают новый масштаб
                if pages::name(&source(&page.view)) == Some("settings") {
                    let _ = page.view.PostWebMessageAsJson(&settings);
                }
            }
        }
    }

    // ---------- обновление самого Vervalivo ----------

    /// Спросить релизы в фоне. Сборка разработки (exe из `target\`) себя не обновляет.
    fn check_update(&mut self) {
        let dev = std::env::current_exe()
            .map(|p| {
                p.to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("\\target\\")
            })
            .unwrap_or(true);
        if dev {
            self.update_state = serde_json::json!({ "state": "dev" });
            self.push_update();
            return;
        }
        if self.update_state["state"] == "checking" || self.update_ready.is_some() {
            return;
        }
        self.update_state = serde_json::json!({ "state": "checking" });
        let dir = self.session_dir.clone();
        let window = self.host.0 as isize;
        std::thread::spawn(move || {
            let found: UpdateFound = crate::update::check().and_then(|release| {
                release
                    .map(|r| crate::update::download(&r, &dir).map(|p| (r, p)))
                    .transpose()
            });
            let boxed = Box::into_raw(Box::new(found));
            let sent = unsafe {
                PostMessageW(
                    Some(HWND(window as *mut _)),
                    WM_UPDATE,
                    WPARAM(0),
                    LPARAM(boxed as isize),
                )
            };
            if sent.is_err() {
                drop(unsafe { Box::from_raw(boxed) });
            }
        });
    }

    fn update_json(&self) -> serde_json::Value {
        serde_json::json!({ "update": self.update_state, "version": env!("CARGO_PKG_VERSION") })
    }

    /// Состояние обновления — в открытые настройки.
    fn push_update(&self) {
        let json = HSTRING::from(self.update_json().to_string());
        for page in self.every_tab().filter_map(|t| t.page.as_ref()) {
            unsafe {
                if pages::name(&source(&page.view)) == Some("settings") {
                    let _ = page.view.PostWebMessageAsJson(&json);
                }
            }
        }
    }

    /// Поставить скачанное и перезапуститься: сессия на диск, новый exe ждёт мьютекс.
    fn apply_update(&mut self) {
        let Some(path) = self.update_ready.take() else {
            return;
        };
        self.save_session();
        if let Err(e) = crate::update::apply(&path) {
            self.update_state = serde_json::json!({ "state": "error", "error": e });
            self.push_update();
            return;
        }
        if let Ok(exe) = std::env::current_exe() {
            let mut cmd = std::process::Command::new(exe);
            cmd.arg("--restarted");
            if let Some(name) = &self.profile {
                cmd.arg(format!("--profile={name}"));
            }
            let _ = cmd.spawn();
        }
        self.restarting = true;
        // окна убираем сразу: до выхода ждём движок (до 4 с, потом в `win.rs` ещё его сторожей),
        // и пустое окно висело на экране «Не отвечает» (0.1.9 → 0.2.0, 2026-12-11). Не прячем, а
        // закрываем: спрятанное окно находит новый exe и отдаёт адреса ему, умирающему, — и сам
        // выходит; так 0.2.3 после обновления не открывалась (2026-12-12). Страницы закрываем во
        // всех окнах — иначе движок жив, пока открыты вкладки других окон
        let windows: Vec<HWND> = std::iter::once(self.window)
            .chain(self.parked.iter().map(|w| w.window))
            .collect();
        self.each_window(|b| b.close_contents());
        for window in windows {
            unsafe {
                let _ = DestroyWindow(window);
            }
        }
        self.quit_after_browser();
    }

    /// Выйти, когда процесс браузера WebView2 действительно закрылся (не дольше 4 с). Пока он
    /// жив, следующий запуск с той же папкой подключится к нему, умирающему, и его вкладки
    /// повиснут без загрузки (так было после перезапуска 01.12). Мьютекс одного экземпляра
    /// держим до выхода: следующий запуск ждёт его, а окон, куда отдать адреса, уже нет.
    fn quit_after_browser(&self) {
        crate::win::exit_deadline();
        unsafe {
            let _ = DestroyWindow(self.host);
            let mut token = 0i64;
            let waiting = self
                .env
                .cast::<ICoreWebView2Environment5>()
                .and_then(|env| {
                    env.add_BrowserProcessExited(
                        &BrowserProcessExitedEventHandler::create(Box::new(|_, _| {
                            PostQuitMessage(0);
                            Ok(())
                        })),
                        &mut token,
                    )
                })
                .is_ok();
            if waiting {
                SetTimer(None, 0, 4000, Some(quit_now));
            } else {
                PostQuitMessage(0);
            }
        }
    }

    /// «Стоп». Переход ещё не начался (ждёт расширения или сайт молчит): Stop у WebView2 ничего
    /// не делает и событий не шлёт — кнопка так и оставалась «стопом», обновить было нельзя.
    /// Отменяем свой отложенный переход сами; адрес остаётся, «Обновить» его откроет.
    fn stop_active(&mut self) {
        let id = self.active;
        self.with_view(|v| unsafe { v.Stop() });
        let Some(tab) = self.tab_mut(id) else { return };
        let Some(page) = tab.page.as_ref() else {
            return;
        };
        if unsafe { source(&page.view) } == "about:blank" {
            page.navigated.set(true);
            page.first_url.borrow_mut().take();
            tab.loading = false;
            self.stuck.retain(|s| s.0 != id);
            self.panel_dirty = true;
        }
    }

    /// Во вкладке ещё ничего не открылось (about:blank, переход не начался или сайт молчит), а у
    /// вкладки есть адрес: открыть его. Reload здесь обновил бы пустую страницу, и адрес
    /// пропал бы. `true` — открыли.
    fn start_unloaded(&mut self, id: u32) -> bool {
        let Some(tab) = self.tab(id) else {
            return false;
        };
        let Some(page) = tab.page.as_ref() else {
            return false;
        };
        let url = tab.url.clone();
        if pages::is_blank(&url) || unsafe { source(&page.view) } != "about:blank" {
            return false;
        }
        let mut back = BOOL(0);
        unsafe {
            let _ = page.view.CanGoBack(&mut back);
        }
        if back.as_bool() {
            return false;
        }
        page.navigated.set(true);
        page.first_url.borrow_mut().take();
        tab.allow_internal.set(pages::is_internal(&url));
        unsafe {
            let _ = page.view.Navigate(&HSTRING::from(url.as_str()));
        }
        self.stuck.retain(|s| s.0 != id);
        true
    }

    /// Первая загрузка новой страницы висит (сайт так и не ответил, заголовка нет): обновить
    /// один раз, как сделал бы человек. Так висели вкладки после перезапуска 01.12 (вероятно,
    /// расширение-прокси ещё не поднялось) — обновление руками помогало.
    fn check_stuck(&mut self) {
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.stuck)
            .into_iter()
            .partition(|(_, at)| *at <= now);
        self.stuck = later;
        for (id, _) in due {
            let Some(tab) = self.tab(id) else { continue };
            let Some(page) = tab.page.as_ref() else {
                continue;
            };
            // в странице всё ещё ничего: about:blank, ни один ответ сайта не закрепился.
            // Переход не начался вовсе (после перезапуска 01.12 так висела вкладка YouTube:
            // чёрная, без заголовка и без загрузки) — открыть сразу; начался, но сайт молчит
            // 12 с — открыть заново. Reload тут не годится: он повторил бы about:blank
            let url = tab.url.clone();
            let empty = unsafe { source(&page.view) } == "about:blank";
            let started = page.navigated.get();
            if !started && !self.ext_ready.get() {
                // ждёт расширения запуска: переход отдаст `ExtensionsReady`
                self.stuck.push((id, now + Duration::from_secs(1)));
                continue;
            }
            let last_check = !self.stuck.iter().any(|s| s.0 == id);
            if empty && url.starts_with("http") && (!started || last_check) {
                page.navigated.set(true);
                eprintln!("[vervalivo] вкладка {id}: страница пустая — открываю {url} заново");
                unsafe {
                    let _ = page.view.Navigate(&HSTRING::from(url.as_str()));
                }
                // второй проверки для этой вкладки уже не нужно
                self.stuck.retain(|s| s.0 != id);
            }
        }
        if let Some(next) = self.stuck.iter().map(|(_, at)| *at).min() {
            let wait = next.saturating_duration_since(now).as_millis().max(100) as u32;
            unsafe {
                let _ = SetTimer(Some(self.host), STUCK_TIMER, wait, None);
            }
        }
    }

    /// Вкладки всех обычных окон для Efirra (приватные не отдаём).
    fn tabs_for_efirra(&self) -> serde_json::Value {
        let mut out = Vec::new();
        let mut add = |tabs: &Vec<Tab>, space: u32, active: u32| {
            for t in tabs
                .iter()
                .filter(|t| !pages::is_internal(&t.url) && !t.url.is_empty())
            {
                out.push(crate::efirra::tab_value(
                    t.id,
                    &t.url,
                    &t.title,
                    space,
                    t.id == active,
                    t.audio,
                ));
            }
        };
        if !self.private {
            add(&self.tabs, self.space, self.active);
            for s in &self.stash {
                add(&s.tabs, s.space, 0);
            }
        }
        for w in self.parked.iter().filter(|w| !w.private) {
            add(&w.tabs, w.space, w.active);
            for s in &w.stash {
                add(&s.tabs, s.space, 0);
            }
        }
        serde_json::Value::Array(out)
    }

    // ---------- Ctrl+Tab: недавние вкладки ----------

    /// Шаг перебора: первый Ctrl+Tab — прошлая вкладка, следующие с зажатым Ctrl — дальше назад.
    fn cycle_tab(&mut self, forward: bool) {
        let window = self.window;
        if self.cycle.as_ref().is_none_or(|c| c.0 != window) {
            // порядок на начало перебора: недавние, потом остальные вкладки окна по порядку
            let mut order: Vec<u32> = self
                .recent
                .iter()
                .copied()
                .filter(|id| self.index(*id).is_some())
                .collect();
            for t in &self.tabs {
                if !order.contains(&t.id) {
                    order.push(t.id);
                }
            }
            if let Some(i) = order.iter().position(|id| *id == self.active) {
                let id = order.remove(i);
                order.insert(0, id);
            }
            self.cycle = Some((window, order, 0));
            unsafe {
                let _ = SetTimer(Some(self.host), CYCLE_TIMER, 50, None);
            }
        }
        let open: Vec<u32> = self.tabs.iter().map(|t| t.id).collect();
        let Some((_, order, at)) = self.cycle.as_mut() else {
            return;
        };
        // закрытые за время перебора — прочь, место в списке остаётся за открытой
        let current = order.get(*at).copied();
        order.retain(|id| open.contains(id));
        *at = order
            .iter()
            .position(|id| Some(*id) == current)
            .unwrap_or(0);
        let n = order.len();
        if n == 0 {
            return;
        }
        *at = if forward {
            (*at + 1) % n
        } else {
            (*at + n - 1) % n
        };
        let id = order[*at];
        self.activate(id);
    }

    /// Отпустили Ctrl — перебор окончен, открытая вкладка становится первой в недавних.
    fn cycle_check(&mut self) {
        // физически: клавиатуру получает окно WebView2 другого процесса, очередь окна её не видит
        let held = unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(VK_CONTROL.0 as i32)
        } < 0;
        if held && self.cycle.is_some() {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.host), CYCLE_TIMER);
        }
        if let Some((window, _, _)) = self.cycle.take() {
            if self.focus_window(window) {
                let id = self.active;
                self.recent.retain(|r| *r != id);
                self.recent.insert(0, id);
            }
        }
    }

    // ---------- пространства ----------

    /// Открыть в окне другое пространство: вкладки нынешнего откладываются (не закрываются).
    fn switch_space(&mut self, id: u32) {
        if id == self.space || !self.spaces.has(id) {
            return;
        }
        self.leave_page_fullscreen();
        if let Some(tab) = self.tab_mut(self.active) {
            tab.hidden_since = Some(Instant::now());
            if let Some(page) = &tab.page {
                unsafe {
                    let _ = page.controller.SetIsVisible(false);
                    set_memory_low(&page.view, true);
                }
            }
        }
        self.show_sleep(None);
        let current = Stashed {
            space: self.space,
            tabs: std::mem::take(&mut self.tabs),
            active: self.active,
        };
        self.stash.push(current);
        let next = self
            .stash
            .iter()
            .position(|s| s.space == id)
            .map(|i| self.stash.remove(i));
        self.space = id;
        self.active = 0;
        match next {
            Some(s) if !s.tabs.is_empty() => {
                self.tabs = s.tabs;
                let active = if self.tabs.iter().any(|t| t.id == s.active) {
                    s.active
                } else {
                    self.tabs[0].id
                };
                // спящая вкладка покажет экран сна: так не грузим то, что открыли случайно
                self.activate(active);
            }
            _ => {
                self.open_tab(None, true, None, None);
            }
        }
        self.stash.retain(|s| !s.tabs.is_empty());
        self.layout();
        self.panel_dirty = true;
        self.session_dirty = true;
    }

    /// Убрать пространство: его вкладки закрываются во всех окнах.
    fn remove_space(&mut self, id: u32) {
        if self.spaces.list.len() <= 1 || !self.spaces.has(id) {
            return;
        }
        self.each_window(|b| {
            if b.space == id {
                let other = b
                    .spaces
                    .list
                    .iter()
                    .map(|s| s.id)
                    .find(|s| *s != id)
                    .expect("пространств больше одного");
                b.switch_space(other);
            }
            if let Some(i) = b.stash.iter().position(|s| s.space == id) {
                let gone = b.stash.remove(i);
                for tab in gone.tabs {
                    b.drop_asks(tab.id);
                    if let Some(page) = tab.page {
                        unsafe {
                            let _ = page.controller.Close();
                        }
                    }
                }
            }
            b.panel_dirty = true;
        });
        self.spaces.remove(id);
        self.spaces.save();
        self.forget_empty_groups();
        self.session_dirty = true;
    }

    // ---------- экран сна ----------

    /// Показать экран сна окна с этими данными (`None` — спрятать). WebView2 создаётся
    /// при первом сне и дальше живёт: один на окно.
    fn show_sleep(&mut self, info: Option<serde_json::Value>) {
        let Some(info) = info else {
            if let Some(SleepView {
                controller: Some(c),
                view: Some(v),
                ..
            }) = &self.sleep_view
            {
                unsafe {
                    let mut shown = BOOL(0);
                    let _ = c.IsVisible(&mut shown);
                    if shown.as_bool() {
                        let _ = c.SetIsVisible(false);
                        set_memory_low(v, true);
                    }
                }
            }
            return;
        };
        let view = self.sleep_view.get_or_insert(SleepView {
            controller: None,
            view: None,
            ready: false,
        });
        if let (Some(c), Some(v), true) = (&view.controller, &view.view, view.ready) {
            unsafe {
                set_memory_low(v, false);
                let _ = v.PostWebMessageAsJson(&HSTRING::from(info.to_string()));
                let _ = c.SetIsVisible(true);
                if !self.hold_focus {
                    let _ = c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }
            return;
        }
        if view.controller.is_some() {
            // страница ещё грузится: покажет, что спит, когда поздоровается
            return;
        }
        let queue = self.queue.clone();
        let window = self.window;
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                queue.push(Event::SleepCreated(window, result.ok().and(controller)));
                Ok(())
            },
        ));
        unsafe {
            if self
                .env
                .CreateCoreWebView2Controller(self.window, &handler)
                .is_err()
            {
                self.sleep_view = None;
            }
        }
    }

    fn sleep_created(&mut self, controller: Option<ICoreWebView2Controller>) {
        let Some(controller) = controller else {
            self.sleep_view = None;
            return;
        };
        let window = self.window;
        let result = unsafe {
            (|| -> WinResult<ICoreWebView2> {
                let view = crate::side::own_view(
                    &self.env,
                    &controller,
                    &self.queue,
                    SLEEP_URL,
                    move |json| Event::SleepMessage(window, json),
                    move || Event::SleepGone(window),
                )?;
                remember_target(&view, &self.queue);
                listen_keys(&controller, &self.queue)?;
                controller.SetIsVisible(false)?;
                Ok(view)
            })()
        };
        match result {
            Ok(view) => {
                self.sleep_view = Some(SleepView {
                    controller: Some(controller),
                    view: Some(view),
                    ready: false,
                });
                self.apply_smart_screen();
                self.layout();
            }
            Err(e) => {
                eprintln!("[vervalivo] экран сна: {e}");
                unsafe {
                    let _ = controller.Close();
                }
                self.sleep_view = None;
            }
        }
    }

    fn sleep_message(&mut self, json: &str) {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(json) else {
            return;
        };
        match msg["cmd"].as_str() {
            Some("hello") => {
                let lang = HSTRING::from(self.lang_json().to_string());
                if let Some(v) = self.sleep_view.as_mut() {
                    v.ready = true;
                    if let Some(view) = &v.view {
                        unsafe {
                            let _ = view.PostWebMessageAsJson(&lang);
                        }
                    }
                }
                // открытая вкладка спит — показать её экран
                if self.tab(self.active).is_some_and(|t| t.dozing) {
                    self.show_active();
                }
            }
            Some("wake") => self.wake_active(),
            Some("never") => {
                let url = self
                    .tab(self.active)
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                if let Some(host) = crate::bookmarks::host_of(&url) {
                    if !self.settings.never_sleep.contains(&host) {
                        self.settings.never_sleep.push(host);
                        self.settings.save(&self.session_dir);
                    }
                }
                self.wake_active();
            }
            _ => {}
        }
    }

    // ---------- плитки новой вкладки ----------

    /// Значки плиток, у которых его нет: каждый адрес — раз за запуск, в своём потоке.
    fn fetch_missing_icons(&mut self) {
        let wanted: Vec<(u32, String)> = self
            .tiles
            .list
            .iter()
            .filter(|t| t.icon.is_empty() && !t.custom && !self.icon_tried.contains(&t.url))
            .map(|t| (t.id, t.url.clone()))
            .collect();
        for (id, url) in wanted {
            self.fetch_icon(id, url.clone(), url);
        }
    }

    /// Значок сайта в своём потоке; каждый `key` — раз за запуск. Ответ — `Event::TileIcon`
    /// с `id` и `key` (адрес плитки или сайт закладки).
    fn fetch_icon(&mut self, id: u32, url: String, key: String) {
        // значок качает `curl`, мимо VPN: сайт увидел бы настоящий адрес — обойдёмся буквой
        if self.settings.vpn.on {
            return;
        }
        if !self.icon_tried.insert(key.clone()) {
            return;
        }
        let window = self.host.0 as isize;
        std::thread::spawn(move || {
            let icon = crate::tiles::fetch_icon(&url);
            let boxed = Box::into_raw(Box::new((id, key, icon)));
            let sent = unsafe {
                PostMessageW(
                    Some(HWND(window as *mut _)),
                    WM_ICON,
                    WPARAM(0),
                    LPARAM(boxed as isize),
                )
            };
            if sent.is_err() {
                drop(unsafe { Box::from_raw(boxed) });
            }
        });
    }

    /// Плитки — во все открытые новые вкладки всех окон.
    fn push_tiles(&self) {
        let json = HSTRING::from(serde_json::json!({ "tiles": self.tiles.to_value() }).to_string());
        for page in self.every_tab().filter_map(|t| t.page.as_ref()) {
            unsafe {
                if pages::name(&source(&page.view)) == Some("newtab") {
                    let _ = page.view.PostWebMessageAsJson(&json);
                }
            }
        }
    }

    // ---------- боковая панель перевода ----------

    /// Открыть панель перевода в этом окне; с текстом — сразу перевести его.
    fn side_translate(&mut self, text: Option<String>) {
        let to = if self.menu_words.borrow().ru {
            "ru"
        } else {
            "en"
        };
        let msg = serde_json::json!({
            "translate": text.unwrap_or_default(),
            "to": to,
            "private": self.private,
        });
        let window = self.window;
        if let Some(side) = self.side.as_mut() {
            if side.window != window {
                // панель живёт в другом окне: забираем сюда, там страница снова во всю ширину
                let old = side.window;
                side.window = window;
                side.open = false;
                side.shown = 0.0;
                if let Some(c) = &side.controller {
                    unsafe {
                        let _ = c.SetParentWindow(window);
                    }
                }
                if self.focus_window(old) {
                    self.layout();
                    self.focus_window(window);
                }
            }
        }
        let side = self
            .side
            .get_or_insert_with(|| crate::side::Side::new(window));
        if side.ready {
            if let Some(view) = &side.view {
                unsafe {
                    let _ = view.PostWebMessageAsJson(&HSTRING::from(msg.to_string()));
                }
            }
        } else {
            side.pending = Some(msg);
        }
        if side.controller.is_some() {
            self.side_show(true);
            return;
        }
        if side.creating {
            return;
        }
        // WebView2 ещё нет: создаём, выедет, когда будет готов
        side.creating = true;
        let queue = self.queue.clone();
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                queue.push(Event::SideCreated(result.ok().and(controller)));
                Ok(())
            },
        ));
        if unsafe { self.env.CreateCoreWebView2Controller(window, &handler) }.is_err() {
            self.side = None;
        }
    }

    fn side_created(&mut self, controller: Option<ICoreWebView2Controller>) {
        let Some(controller) = controller else {
            self.side = None;
            return;
        };
        let Some(side) = self.side.as_mut() else {
            unsafe {
                let _ = controller.Close();
            }
            return;
        };
        let result = unsafe {
            (|| -> WinResult<ICoreWebView2> {
                let view = crate::side::setup(&self.env, &controller, &self.queue)?;
                remember_target(&view, &self.queue);
                listen_keys(&controller, &self.queue)?;
                Ok(view)
            })()
        };
        match result {
            Ok(view) => {
                side.view = Some(view);
                side.controller = Some(controller);
                side.creating = false;
                self.apply_smart_screen();
                self.side_show(true);
            }
            Err(e) => {
                eprintln!("[vervalivo] панель перевода: {e}");
                unsafe {
                    let _ = controller.Close();
                }
                self.side = None;
            }
        }
    }

    /// Выехать или уехать. Закрытая панель прячется и засыпает, но не закрывается.
    fn side_show(&mut self, open: bool) {
        let Some(side) = self.side.as_mut() else {
            return;
        };
        let Some(controller) = side.controller.clone() else {
            return;
        };
        if side.open == open {
            if open {
                unsafe {
                    let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }
            return;
        }
        if open {
            unsafe {
                let _ = controller.SetIsVisible(true);
                if let Some(view) = &side.view {
                    set_memory_low(view, false);
                }
            }
        }
        side.start(open);
        side.step();
        unsafe {
            let _ = SetTimer(Some(self.host), SIDE_TIMER, crate::side::STEP_MS, None);
        }
        self.layout();
    }

    fn side_step(&mut self) {
        let Some(side) = self.side.as_mut() else {
            unsafe {
                let _ = KillTimer(Some(self.host), SIDE_TIMER);
            }
            return;
        };
        let moving = side.step();
        let open = side.open;
        let controller = side.controller.clone();
        let view = side.view.clone();
        self.layout();
        if moving {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.host), SIDE_TIMER);
            if open {
                if let Some(c) = controller {
                    let _ = c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            } else {
                if let Some(c) = controller {
                    let _ = c.SetIsVisible(false);
                }
                if let Some(view) = view {
                    set_memory_low(&view, true);
                    if let Ok(v3) = view.cast::<ICoreWebView2_3>() {
                        let _ =
                            v3.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| {
                                Ok(())
                            })));
                    }
                }
                self.focus_page();
            }
        }
    }

    fn side_message(&mut self, json: &str) {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(json) else {
            return;
        };
        match msg["cmd"].as_str() {
            Some("hello") => {
                let hello = self.lang_json();
                let Some(side) = self.side.as_mut() else {
                    return;
                };
                side.ready = true;
                let pending = side.pending.take();
                if let Some(view) = &side.view {
                    unsafe {
                        let _ = view.PostWebMessageAsJson(&HSTRING::from(hello.to_string()));
                        if let Some(p) = pending {
                            let _ = view.PostWebMessageAsJson(&HSTRING::from(p.to_string()));
                        }
                    }
                }
            }
            Some("close") => self.side_show(false),
            Some("openGoogle") => {
                let text = msg["text"].as_str().unwrap_or_default();
                let to = msg["to"].as_str().unwrap_or("en");
                // язык — только буквы и дефис: в адрес идёт как есть
                if !text.is_empty() && to.chars().all(|c| c.is_ascii_alphabetic() || c == '-') {
                    let url = address::translate_text(text, to);
                    self.open_tab(Some(url), true, None, None);
                }
            }
            _ => {}
        }
    }

    /// Закрыть панель совсем: её окно закрывается или процесс страницы упал.
    fn side_drop(&mut self) {
        if let Some(side) = self.side.take() {
            unsafe {
                let _ = KillTimer(Some(self.host), SIDE_TIMER);
                if let Some(c) = side.controller {
                    let _ = c.Close();
                }
            }
            self.layout();
        }
    }

    fn active_find(&self) -> Option<ICoreWebView2Find> {
        let page = self.tab(self.active)?.page.as_ref()?;
        unsafe { page.view.cast::<ICoreWebView2_28>().ok()?.Find().ok() }
    }

    fn with_find(&self, f: impl FnOnce(&ICoreWebView2Find) -> WinResult<()>) {
        if let Some(find) = self.active_find() {
            let _ = f(&find);
        }
    }

    /// Свой поиск по странице: подсветка всех совпадений, без окна поиска WebView2.
    fn find(&self, text: &str) {
        let Some(find) = self.active_find() else {
            return;
        };
        unsafe {
            if text.is_empty() {
                let _ = find.Stop();
                self.push_find();
                return;
            }
            let Ok(env15) = self.env.cast::<ICoreWebView2Environment15>() else {
                return;
            };
            let Ok(options) = env15.CreateFindOptions() else {
                return;
            };
            let _ = options.SetFindTerm(&HSTRING::from(text));
            let _ = options.SetSuppressDefaultFindDialog(true);
            let _ = options.SetShouldHighlightAllMatches(true);
            let _ = find.Start(
                &options,
                &FindStartCompletedHandler::create(Box::new(|_| Ok(()))),
            );
        }
    }

    fn push_find(&self) {
        let (mut index, mut count) = (0, 0);
        if let Some(find) = self.active_find() {
            unsafe {
                let _ = find.ActiveMatchIndex(&mut index);
                let _ = find.MatchCount(&mut count);
            }
        }
        let json = serde_json::json!({ "find": { "index": index, "count": count } }).to_string();
        unsafe {
            let _ = self.chrome_view.PostWebMessageAsJson(&HSTRING::from(json));
        }
    }

    /// Расширения для страницы настроек (и выключенные).
    fn ext_list(&self) -> Vec<serde_json::Value> {
        let pending = crate::store::pending(&self.session_dir.join("Extensions"));
        self.exts
            .iter()
            .map(|e| {
                let update = e
                    .dir
                    .file_name()
                    .is_some_and(|n| pending.iter().any(|p| *p == n.to_string_lossy()));
                serde_json::json!({
                    "id": e.id, "name": e.name, "icon": e.icon, "enabled": e.enabled,
                    "update": update,
                })
            })
            .collect()
    }

    /// Проверяет ли сейчас сайты SmartScreen: он ходит к Microsoft и к DNS мимо прокси, поэтому с
    /// VPN его можно приостановить.
    fn smart_screen_on(&self) -> bool {
        let vpn = &self.settings.vpn;
        self.settings.smart_screen && !(vpn.on && vpn.quiet)
    }

    /// Всем нашим страницам сразу: движок проверяет сайты, пока этого хочет хоть одна (панель,
    /// экран сна, перевод, окно расширения), и выключатель на одних вкладках ничего не выключал.
    fn apply_smart_screen(&self) {
        let on = self.smart_screen_on();
        let controllers = [
            self.popup.as_ref().and_then(|p| p.controller.as_ref()),
            self.vpn.view.as_ref(),
            self.side.as_ref().and_then(|s| s.controller.as_ref()),
        ];
        let sleep = std::iter::once(&self.sleep_view)
            .chain(self.parked.iter().map(|w| &w.sleep_view))
            .filter_map(|s| s.as_ref()?.view.clone());
        let views = std::iter::once(&self.chrome_view)
            .chain(self.parked.iter().map(|w| &w.chrome_view))
            .chain(
                self.every_tab()
                    .filter_map(|t| Some(&t.page.as_ref()?.view)),
            )
            .cloned()
            .chain(sleep)
            .chain(
                controllers
                    .into_iter()
                    .flatten()
                    .filter_map(|c| unsafe { c.CoreWebView2() }.ok()),
            );
        for view in views {
            unsafe {
                if let Ok(settings) = view.Settings() {
                    set_smart_screen(&settings, on);
                }
            }
        }
    }

    // ---------- VPN (`vpn.rs`) ----------

    /// Расширение, выбранное для VPN.
    fn vpn_ext(&self) -> Option<&crate::extensions::Ext> {
        let folder = &self.settings.vpn.ext;
        self.exts
            .iter()
            .find(|e| !folder.is_empty() && e.folder() == *folder)
    }

    fn vpn_connected(&self) -> bool {
        matches!(self.vpn.mode.as_str(), "fixed_servers" | "pac_script")
            && (!self.settings.vpn.use_proxy || self.vpn.own)
    }

    /// Для кнопки: выключен, подключён, ждём или беда — и почему (ключ словаря панели).
    fn vpn_value(&self) -> serde_json::Value {
        let c = &self.settings.vpn;
        let (state, why) = if !c.on {
            ("off", "")
        } else if self.vpn.refused {
            ("fail", "vpnRefused")
        } else if self.vpn.dead {
            ("fail", "vpnDead")
        } else if self.vpn_connected() {
            ("on", "")
        } else if self.vpn.busy {
            ("wait", "vpnWait")
        } else if c.use_proxy {
            ("fail", "vpnConflict")
        } else if self.vpn.was {
            ("fail", "vpnLost")
        } else {
            ("wait", "vpnOpenExt")
        };
        // расширение удалили с диска — щелчок откроет настройки, а не промолчит
        let set = c.is_set() && (c.use_proxy || self.vpn_ext().is_some());
        serde_json::json!({ "set": set, "state": state, "why": why })
    }

    /// Свой прокси с паролем — под рукой, только пока он включён.
    fn vpn_login(&self) {
        let c = &self.settings.vpn;
        let proxy = c.proxy.as_ref().filter(|_| c.on && c.use_proxy);
        crate::vpn::set_route(&self.session_dir, proxy);
    }

    fn vpn_switch(&mut self, on: bool) {
        let on = on
            && self.settings.vpn.is_set()
            && (self.settings.vpn.use_proxy || self.vpn_ext().is_some());
        self.settings.vpn.on = on;
        self.settings.save(&self.session_dir);
        let (use_proxy, folder) = (self.settings.vpn.use_proxy, self.settings.vpn.ext.clone());
        // расширение работает, только пока VPN идёт через него
        if on || !use_proxy {
            self.vpn_enable_ext(&folder, on && !use_proxy);
        }
        self.vpn.refused = false;
        self.vpn.dead = false;
        self.vpn.was = false;
        self.vpn_login();
        self.vpn_run();
        self.vpn_check(true);
        self.apply_smart_screen();
        if !on && self.vpn.hold.is_some() {
            self.release_first_pages();
        }
        unsafe {
            if on && !use_proxy {
                let _ = SetTimer(Some(self.host), VPN_TIMER, 2500, None);
            } else {
                let _ = KillTimer(Some(self.host), VPN_TIMER);
            }
        }
        self.each_window(|b| b.panel_dirty = true);
    }

    fn vpn_enable_ext(&mut self, folder: &str, on: bool) {
        let ext = self
            .exts
            .iter_mut()
            .find(|e| e.enabled != on && !folder.is_empty() && e.folder() == folder);
        if let Some(ext) = ext {
            ext.enabled = on;
            crate::extensions::set_enabled(&self.chrome_view, ext, on);
            self.push_extensions();
        }
    }

    /// Выбранное расширение включили или выключили не кнопкой VPN — кнопка следует за ним.
    fn vpn_follow(&mut self, folder: &str, on: bool) {
        let c = &self.settings.vpn;
        if !c.use_proxy && !c.ext.is_empty() && c.ext == folder && c.on != on {
            self.vpn_switch(on);
        }
    }

    /// Выбранное расширение удалили.
    fn vpn_forget(&mut self, folder: &str) {
        if self.settings.vpn.ext != folder {
            return;
        }
        self.settings.vpn.ext.clear();
        if self.settings.vpn.use_proxy {
            self.settings.save(&self.session_dir);
        } else {
            self.vpn_switch(false);
        }
    }

    /// Служебное расширение нужно, как только есть хоть одно VPN-расширение: оно закрывает WebRTC.
    fn vpn_guard(&mut self) {
        if self.ext_ready.get()
            && self.vpn.helper.is_none()
            && !self.vpn.asked
            && self.exts.iter().any(|e| e.proxy)
        {
            self.vpn_install();
        }
    }

    fn vpn_install(&mut self) {
        // уже ставится (`vpn_guard`): ответ будет один на всех
        if self.vpn.asked {
            return;
        }
        self.vpn.asked = true;
        let dir = crate::vpn::helper_dir(&self.session_dir);
        match crate::vpn::write_helper(&dir) {
            Ok(changed) => {
                crate::extensions::ensure_helper(&self.chrome_view, dir, changed, &self.queue)
            }
            Err(e) => {
                eprintln!("[vervalivo] служебное расширение VPN: {e}");
                self.queue.push(Event::VpnHelper(None));
            }
        }
    }

    /// Передать служебному расширению, какой прокси нужен сейчас, и узнать, что вышло.
    fn vpn_run(&mut self) {
        if self.vpn.busy {
            self.vpn.again = true;
            return;
        }
        self.vpn.busy = true;
        if self.vpn.helper.is_none() {
            self.vpn_install();
            return;
        }
        let queue = self.queue.clone();
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                queue.push(Event::VpnView(result.ok().and(controller)));
                Ok(())
            },
        ));
        let made = unsafe { self.env.CreateCoreWebView2Controller(self.host, &handler) };
        if made.is_err() {
            self.queue.push(Event::VpnView(None));
        }
    }

    fn vpn_helper(&mut self, id: Option<String>) {
        self.vpn.asked = false;
        self.vpn.helper = id;
        if self.vpn.busy {
            self.vpn.busy = false;
            if self.vpn.helper.is_some() {
                self.vpn_run();
            } else {
                self.vpn_mode("error");
            }
        }
    }

    fn vpn_view(&mut self, controller: Option<ICoreWebView2Controller>) {
        let (Some(controller), Some(id)) = (controller, self.vpn.helper.clone()) else {
            self.vpn_answer("vpn:error.view");
            return;
        };
        let c = &self.settings.vpn;
        let url = crate::vpn::job_url(&id, c.proxy.as_ref().filter(|_| c.on && c.use_proxy));
        let queue = self.queue.clone();
        let result = unsafe {
            (|| -> WinResult<()> {
                controller.SetIsVisible(false)?;
                let view = controller.CoreWebView2()?;
                remember_target(&view, &queue);
                let mut token = 0i64;
                let q = queue.clone();
                view.add_DocumentTitleChanged(
                    &DocumentTitleChangedEventHandler::create(Box::new(move |view, _| {
                        let Some(view) = view else { return Ok(()) };
                        let mut title = PWSTR::null();
                        view.DocumentTitle(&mut title)?;
                        let title = take_pwstr(title);
                        if title.starts_with("vpn:") {
                            q.push(Event::VpnAnswer(title));
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
                let q = queue.clone();
                view.add_NavigationCompleted(
                    &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                        let mut ok = windows::core::BOOL(0);
                        if let Some(args) = args {
                            args.IsSuccess(&mut ok)?;
                        }
                        if !ok.as_bool() {
                            q.push(Event::VpnAnswer("vpn:error.page".into()));
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
                view.Navigate(&HSTRING::from(url))
            })()
        };
        self.vpn.view = Some(controller);
        self.apply_smart_screen();
        if result.is_err() {
            self.vpn_answer("vpn:error.open");
        }
    }

    fn vpn_answer(&mut self, text: &str) {
        if let Some(c) = self.vpn.view.take() {
            unsafe {
                let _ = c.Close();
            }
        }
        self.vpn.busy = false;
        let mode = text.trim_start_matches("vpn:");
        if mode.starts_with("error") {
            eprintln!("[vervalivo] VPN: {mode}");
            // расширения могло не стать в профиле — в следующий раз поставим заново
            self.vpn.helper = None;
        }
        self.vpn_mode(mode);
        if std::mem::take(&mut self.vpn.again) {
            self.vpn_run();
        }
    }

    fn vpn_mode(&mut self, text: &str) {
        if let Some((mode, own)) = crate::vpn::read_mode(text) {
            self.vpn.mode = mode;
            self.vpn.own = own;
            if self.settings.vpn.on && self.vpn_connected() {
                self.vpn.was = true;
                if self.vpn.hold.is_some() {
                    self.release_first_pages();
                }
            }
            self.each_window(|b| b.panel_dirty = true);
        }
    }

    /// Спросить прокси, отвечает ли он (в потоке). Не отвечает — кнопка об этом скажет, а
    /// страницы не открываются: мимо прокси молча не ходим. `fresh` — прокси мог смениться, прежний
    /// ответ не нужен; иначе ждём того, что уже спросили.
    fn vpn_check(&mut self, fresh: bool) {
        if self.vpn.checking && !fresh {
            return;
        }
        self.vpn.checking = false;
        self.vpn.check = self.vpn.check.wrapping_add(1);
        let c = &self.settings.vpn;
        let Some(proxy) = c.proxy.clone().filter(|_| c.on && c.use_proxy) else {
            return;
        };
        self.vpn.checking = true;
        let (window, check) = (self.host.0 as isize, self.vpn.check);
        std::thread::spawn(move || {
            let ok = crate::vpn::alive(&proxy.host, proxy.port);
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(window as *mut _)),
                    WM_VPN,
                    WPARAM(ok as usize),
                    LPARAM(check as isize),
                );
            }
        });
    }

    /// Расширение включено, а VPN не подключён: в первый раз его надо подключить в его окне.
    fn vpn_late(&mut self) {
        if !self.settings.vpn.on || self.settings.vpn.use_proxy || self.vpn_connected() {
            return;
        }
        self.focus_window(self.last_active);
        unsafe {
            let _ = self
                .chrome_view
                .PostWebMessageAsJson(&HSTRING::from(r#"{"vpnPopup":true}"#));
        }
    }

    /// Всё для карточки VPN; `error` — чем не подошёл прокси (ключ словаря).
    fn vpn_card(&self, error: Option<&str>) {
        let c = &self.settings.vpn;
        let exts: Vec<_> = self
            .exts
            .iter()
            .filter(|e| e.proxy)
            .map(|e| {
                serde_json::json!({
                    "folder": e.folder(), "name": e.name, "icon": e.icon,
                    "popup": e.enabled && e.popup.is_some(),
                })
            })
            .collect();
        let card = serde_json::json!({ "vpnCard": {
            "exts": exts,
            "ext": c.ext,
            "useProxy": c.use_proxy,
            "quiet": c.quiet,
            "smartScreen": self.settings.smart_screen,
            "proxy": c.proxy.as_ref().map(|p| serde_json::json!({
                "scheme": p.scheme, "address": format!("{}:{}", p.host, p.port), "user": p.user,
            })),
            "password": crate::vpn::has_password(&self.session_dir),
            "error": error,
        }});
        unsafe {
            if error.is_none() {
                let _ = self
                    .chrome
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
            let _ = self
                .chrome_view
                .PostWebMessageAsJson(&HSTRING::from(card.to_string()));
        }
    }

    /// «Включить» в карточке: запомнить выбор и включить.
    fn vpn_save(&mut self, msg: &serde_json::Value) {
        let text = |key: &str| msg[key].as_str().unwrap_or_default();
        let old = self.settings.vpn.clone();
        let mut new = old.clone();
        new.use_proxy = msg["useProxy"].as_bool() == Some(true);
        new.quiet = msg["quiet"].as_bool() == Some(true);
        if new.use_proxy {
            match crate::vpn::parse(text("address"), text("scheme"), text("user")) {
                Ok((proxy, password)) => {
                    // пустое поле — пароль прежний, пока адрес и имя те же: чужому прокси не отдаём
                    let same = old
                        .proxy
                        .as_ref()
                        .is_some_and(|p| p.host == proxy.host && p.user == proxy.user);
                    let password = password.unwrap_or_else(|| text("password").to_string());
                    if !same || !password.is_empty() {
                        crate::vpn::save_password(&self.session_dir, &password);
                    }
                    new.proxy = Some(proxy);
                }
                Err(e) => {
                    self.vpn_card(Some(e));
                    return;
                }
            }
        } else {
            new.ext = text("ext").to_string();
        }
        // прежнее VPN-расширение больше не нужно: два сразу спорили бы за прокси
        if old.ext != new.ext {
            self.vpn_enable_ext(&old.ext, false);
        }
        self.settings.vpn = new;
        self.vpn_switch(true);
        unsafe {
            let _ = self
                .chrome_view
                .PostWebMessageAsJson(&HSTRING::from(r#"{"vpnSaved":true}"#));
        }
    }

    fn push_extensions(&self) {
        let list: Vec<_> = self
            .exts
            .iter()
            .filter(|e| e.enabled)
            .map(|e| {
                serde_json::json!({
                    "id": e.id, "name": e.name, "icon": e.icon, "popup": e.popup.is_some(),
                    "options": e.options.is_some(),
                    "store": e.dir.file_name().is_some_and(|n| crate::store::is_id(&n.to_string_lossy())),
                    "pinned": self.settings.ext_pinned.contains(&e.id),
                    "recent": self.settings.ext_recent.iter().position(|r| *r == e.id),
                })
            })
            .collect();
        let json = HSTRING::from(serde_json::json!({ "extensions": list }).to_string());
        unsafe {
            let _ = self.chrome_view.PostWebMessageAsJson(&json);
            for w in &self.parked {
                let _ = w.chrome_view.PostWebMessageAsJson(&json);
            }
        }
    }

    /// `right`, `bottom` — край кнопки в точках панели.
    fn open_popup(&mut self, ext: String, right: f64, bottom: f64) {
        // щелчок по кнопке открытого окна: окно уже закрылось от потери фокуса — не открываем снова
        if self
            .popup_closed
            .as_ref()
            .is_some_and(|(id, at)| *id == ext && at.elapsed() < Duration::from_millis(400))
        {
            return;
        }
        self.close_popup();
        if !self.exts.iter().any(|e| e.id == ext && e.popup.is_some()) {
            return;
        }
        let k = self.dpi as f64 / 96.0;
        let mut p = POINT {
            x: (right * k).round() as i32,
            y: (bottom * k).round() as i32 + self.frame_top(),
        };
        unsafe {
            let _ = ClientToScreen(self.window, &mut p);
        }
        // сначала за краем экрана и с запасом: содержимое меряем, потом ставим на место
        let Ok(window) = crate::popup::create(self.window, -32000, -32000, 800, 600) else {
            return;
        };
        let (page_url, page_title) = self
            .tab(self.active)
            .map(|t| (t.url.clone(), t.title.clone()))
            .unwrap_or_default();
        self.popup = Some(Popup {
            ext,
            page_url,
            page_title,
            window,
            controller: None,
            right: p.x,
            top: p.y,
            measures: 0,
        });
        let queue = self.queue.clone();
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                queue.push(Event::PopupCreated(result.ok().and(controller)));
                Ok(())
            },
        ));
        unsafe {
            if self
                .env
                .CreateCoreWebView2Controller(window, &handler)
                .is_err()
            {
                self.close_popup();
            }
        }
    }

    fn popup_created(&mut self, controller: Option<ICoreWebView2Controller>) {
        let Some(controller) = controller else {
            self.close_popup();
            return;
        };
        let Some(popup) = self.popup.as_mut() else {
            // окно уже закрыли
            unsafe {
                let _ = controller.Close();
            }
            return;
        };
        let Some(ext) = self.exts.iter().find(|e| e.id == popup.ext) else {
            // расширение успели удалить
            unsafe {
                let _ = controller.Close();
            }
            self.close_popup();
            return;
        };
        let url = format!(
            "chrome-extension://{}/{}",
            ext.id,
            ext.popup.as_deref().unwrap_or_default()
        );
        let queue = self.queue.clone();
        let result = unsafe {
            (|| -> WinResult<()> {
                controller.SetBounds(RECT {
                    left: 0,
                    top: 0,
                    right: 800,
                    bottom: 600,
                })?;
                controller.SetIsVisible(true)?;
                let view = controller.CoreWebView2()?;
                remember_target(&view, &queue);
                crate::vpn::answer_proxy(&view, &queue);
                let mut token = 0i64;
                let q = queue.clone();
                view.add_WindowCloseRequested(
                    &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                        q.push(Event::ClosePopup);
                        Ok(())
                    })),
                    &mut token,
                )?;
                // `chrome.tabs.create` приходит последней активной странице — часто этой. Без ответа
                // движок открывает своё окно, а мы тут же закрываем кнопку: он падал (2026-12-23)
                let q = queue.clone();
                view.add_NewWindowRequested(
                    &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut url = PWSTR::null();
                        args.Uri(&mut url)?;
                        args.SetHandled(true)?;
                        q.push(Event::PopupTab(take_pwstr(url)));
                        Ok(())
                    })),
                    &mut token,
                )?;
                let q = queue.clone();
                view.add_NavigationCompleted(
                    &NavigationCompletedEventHandler::create(Box::new(move |_, _| {
                        q.push(Event::PopupLoaded);
                        Ok(())
                    })),
                    &mut token,
                )?;
                // у WebView2 окно кнопки — само себе «окно и вкладка»: подменяем запрос
                // «активная вкладка текущего окна» на открытую страницу, как в Chrome
                let target =
                    serde_json::json!({ "url": popup.page_url, "title": popup.page_title });
                let shim = POPUP_SHIM.replace("TARGET", &target.to_string());
                let nav = view.clone();
                view.AddScriptToExecuteOnDocumentCreated(
                    &HSTRING::from(shim),
                    &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                        move |_, _| {
                            nav.Navigate(&HSTRING::from(url))?;
                            Ok(())
                        },
                    )),
                )?;
                controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)?;
                Ok(())
            })()
        };
        popup.controller = Some(controller);
        self.apply_smart_screen();
        if let Err(e) = result {
            eprintln!("[vervalivo] окно расширения: {e}");
            self.close_popup();
        }
    }

    /// Размер по содержимому, как у Chrome: ширина без переносов, высота при этой ширине.
    fn popup_measure(&self) {
        let Some(view) = self
            .popup
            .as_ref()
            .and_then(|p| p.controller.as_ref())
            .and_then(|c| unsafe { c.CoreWebView2() }.ok())
        else {
            return;
        };
        let script = "(() => { const d = document.documentElement;             d.style.width = 'max-content';             const w = Math.ceil(d.getBoundingClientRect().width);             d.style.width = w + 'px';             const b = document.body; \
            const h = Math.ceil(b ? b.getBoundingClientRect().bottom \
                + parseFloat(getComputedStyle(b).marginBottom) : d.scrollHeight);             d.style.width = '';             return [w, h]; })()";
        let queue = self.queue.clone();
        unsafe {
            let _ = view.ExecuteScript(
                &HSTRING::from(script),
                &ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
                    let size = result
                        .ok()
                        .and_then(|_| serde_json::from_str::<(f64, f64)>(&json).ok())
                        .unwrap_or((380.0, 500.0));
                    queue.push(Event::PopupSize(size.0 as i32, size.1 as i32));
                    Ok(())
                })),
            );
        }
    }

    fn popup_resize(&mut self, w: i32, h: i32) {
        let Some(popup) = self.popup.as_mut() else {
            return;
        };
        if let Some(delay) = POPUP_REMEASURE.get(popup.measures) {
            unsafe {
                let _ = SetTimer(Some(self.host), POPUP_TIMER, *delay, None);
            }
        }
        popup.measures += 1;
        let popup = &*popup;
        // содержимое тянется на всё окно (100vw) и своей ширины не знает — обычная ширина окна кнопки
        let w = if w < 200 { 380 } else { w };
        let k = self.dpi as f64 / 96.0;
        // рамка окна — по точке с каждой стороны
        let w = ((w.clamp(25, 800) as f64) * k).round() as i32 + 2;
        let h = ((h.clamp(25, 600) as f64) * k).round() as i32 + 2;
        // кнопка у левого края (VPN): окно не выезжает за наше
        let mut frame = RECT::default();
        let x = unsafe { GetWindowRect(self.window, &mut frame) }
            .map_or(popup.right - w, |_| (popup.right - w).max(frame.left));
        unsafe {
            let _ = SetWindowPos(
                popup.window,
                Some(HWND_TOP),
                x,
                popup.top,
                w,
                h,
                SWP_NOACTIVATE,
            );
            if let Some(c) = &popup.controller {
                let _ = c.SetBounds(RECT {
                    left: 0,
                    top: 0,
                    right: w - 2,
                    bottom: h - 2,
                });
            }
        }
    }

    fn close_popup(&mut self) {
        if let Some(popup) = self.popup.take() {
            self.popup_closed = Some((popup.ext, Instant::now()));
            unsafe {
                if let Some(c) = popup.controller {
                    let _ = c.Close();
                }
                let _ = DestroyWindow(popup.window);
            }
        }
    }

    /// Язык всем: панели и открытым своим страницам.
    /// Фон вкладок под текущую тему.
    fn background(&self) -> COREWEBVIEW2_COLOR {
        let light = light_now(&self.settings.theme);
        let id = if light {
            &self.settings.theme_light
        } else {
            &self.settings.theme_dark
        };
        let theme = crate::themes::pick(&self.themes, id, !light);
        theme_background(theme.vars.get("sky").and_then(|v| v.as_str()).unwrap_or(""))
    }

    /// Язык и часовой пояс для своих страниц.
    fn lang_json(&self) -> serde_json::Value {
        let light = crate::themes::pick(&self.themes, &self.settings.theme_light, false);
        let dark = crate::themes::pick(&self.themes, &self.settings.theme_dark, true);
        serde_json::json!({
            "lang": self.settings.lang,
            "timezone": self.settings.timezone,
            "clocks": self.settings.clocks,
            "themeVars": { "light": light.vars, "dark": dark.vars },
        })
    }

    fn push_lang(&self) {
        let json = HSTRING::from(self.lang_json().to_string());
        let panels =
            std::iter::once(&self.chrome_view).chain(self.parked.iter().map(|w| &w.chrome_view));
        unsafe {
            for panel in panels {
                let _ = panel.PostWebMessageAsJson(&json);
            }
            for page in self.every_tab().filter_map(|t| t.page.as_ref()) {
                if pages::is_internal(&source(&page.view)) {
                    let _ = page.view.PostWebMessageAsJson(&json);
                }
            }
        }
    }

    /// Своя страница: уже открыта — переключиться, иначе новая вкладка.
    fn open_internal(&mut self, name: &str) {
        let url = format!("{}{name}", pages::PREFIX);
        let open = self
            .tabs
            .iter()
            .find(|t| pages::name(&t.url) == Some(name))
            .map(|t| t.id);
        match open {
            Some(id) => self.activate(id),
            None => {
                self.open_tab(Some(url), true, None, None);
            }
        }
    }

    fn internal_message(&mut self, id: u32, json: &str) {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(json) else {
            return;
        };
        let Some(view) = self
            .tab(id)
            .and_then(|t| t.page.as_ref())
            .map(|p| p.view.clone())
        else {
            return;
        };
        let reply = |value: serde_json::Value| unsafe {
            // ответ только своей странице: вкладка могла уйти на сайт
            if pages::is_internal(&source(&view)) {
                let _ = view.PostWebMessageAsJson(&HSTRING::from(value.to_string()));
            }
        };
        // каждой своей странице — только её команды
        let page = unsafe { source(&view) };
        let cmd = msg["cmd"].as_str().unwrap_or_default();
        if !pages::allowed(pages::name(&page).unwrap_or_default(), cmd) {
            eprintln!("[vervalivo] {page}: команда «{cmd}» не для этой страницы");
            return;
        }
        match msg["cmd"].as_str() {
            Some("hello") => reply(self.lang_json()),
            Some("tiles") => {
                self.fetch_missing_icons();
                reply(serde_json::json!({ "tiles": self.tiles.to_value() }));
                return;
            }
            Some("tileOpen") => {
                if let Some(tile) = msg["id"].as_u64() {
                    self.tile_open = Some((id, tile as u32));
                }
                return;
            }
            Some("tileSave") => {
                if let Ok(fetch) = self.tiles.upsert(&msg["tile"]) {
                    self.tiles.save();
                    if let Some(id) = fetch {
                        if let Some(t) = self.tiles.list.iter().find(|t| t.id == id) {
                            // правка адреса — новая попытка
                            self.icon_tried.remove(&t.url);
                        }
                    }
                    self.fetch_missing_icons();
                    self.push_tiles();
                }
                return;
            }
            Some("spaceEdit") => {
                if let Some(space) = msg["id"].as_u64() {
                    self.spaces.edit(space as u32, &msg);
                    self.spaces.save();
                    self.each_window(|b| b.panel_dirty = true);
                }
                reply(serde_json::json!({ "spaces": self.spaces.to_value() }));
                return;
            }
            Some("themes") => {
                reply(serde_json::json!({ "themes": crate::themes::to_value(&self.themes) }));
                return;
            }
            Some("themesReload") => {
                self.themes = crate::themes::load(&self.session_dir, self.menu_words.borrow().ru);
                reply(serde_json::json!({ "themes": crate::themes::to_value(&self.themes) }));
                self.push_lang();
                return;
            }
            Some("openThemesFolder") => {
                let dir = self.session_dir.join("Themes");
                let _ = std::fs::create_dir_all(&dir);
                open_folder(&dir);
                return;
            }
            // редактор тем: встроенная сохраняется копией, своя — в свой файл; сразу выбрана
            Some("themeSave") => {
                let dark = msg["dark"].as_bool().unwrap_or(true);
                match crate::themes::save(
                    &self.session_dir,
                    msg["base"].as_str().unwrap_or_default(),
                    msg["name"].as_str().unwrap_or_default(),
                    dark,
                    &msg["vars"],
                ) {
                    Ok(theme) => {
                        self.themes =
                            crate::themes::load(&self.session_dir, self.menu_words.borrow().ru);
                        if dark {
                            self.settings.theme_dark = theme;
                        } else {
                            self.settings.theme_light = theme;
                        }
                        self.settings.save(&self.session_dir);
                        self.push_lang();
                    }
                    Err(e) => eprintln!("[vervalivo] тема не сохранилась: {e}"),
                }
                reply(serde_json::json!({
                    "themes": crate::themes::to_value(&self.themes),
                    "settings": self.settings.to_value(),
                }));
                return;
            }
            Some("themeRemove") => {
                let theme = msg["id"].as_str().unwrap_or_default();
                if crate::themes::remove(&self.session_dir, theme) {
                    self.themes =
                        crate::themes::load(&self.session_dir, self.menu_words.borrow().ru);
                    // выбранная пропала — встроенная по умолчанию
                    if self.settings.theme_dark == theme {
                        self.settings.theme_dark = crate::themes::DARK_DEFAULT.into();
                    }
                    if self.settings.theme_light == theme {
                        self.settings.theme_light = crate::themes::LIGHT_DEFAULT.into();
                    }
                    self.settings.save(&self.session_dir);
                    self.push_lang();
                }
                reply(serde_json::json!({
                    "themes": crate::themes::to_value(&self.themes),
                    "settings": self.settings.to_value(),
                }));
                return;
            }
            Some("update") => {
                reply(self.update_json());
                return;
            }
            Some("updateCheck") => {
                self.check_update();
                reply(self.update_json());
                return;
            }
            Some("updateApply") => {
                self.apply_update();
                return;
            }
            Some("setClocks") => {
                self.settings
                    .apply(&serde_json::json!({ "clocks": msg["clocks"] }));
                self.settings.save(&self.session_dir);
                self.push_lang();
                return;
            }
            Some("tileMove") => {
                if let (Some(id), Some(to)) = (msg["id"].as_u64(), msg["to"].as_u64()) {
                    self.tiles.move_to(id as u32, to as usize);
                    self.tiles.save();
                    self.push_tiles();
                }
                return;
            }
            Some("tileRemove") => {
                if let Some(id) = msg["id"].as_u64() {
                    self.tiles.remove(id as u32);
                    self.tiles.save();
                    self.push_tiles();
                }
                return;
            }
            Some("changes") => {
                let list: serde_json::Value =
                    serde_json::from_str(pages::CHANGES).unwrap_or_default();
                reply(serde_json::json!({ "changes": list, "current": env!("CARGO_PKG_VERSION") }));
                return;
            }
            Some("settings") => {
                let engines: Vec<_> = ENGINES
                    .iter()
                    .map(|e| serde_json::json!({ "key": e.0, "name": e.1 }))
                    .collect();
                reply(serde_json::json!({
                    "settings": self.settings.to_value(),
                    "engines": engines,
                    "spaces": self.spaces.to_value(),
                }));
            }
            Some("setSettings") => {
                let lang = (
                    self.settings.lang.clone(),
                    self.settings.timezone.clone(),
                    self.settings.theme_light.clone(),
                    self.settings.theme_dark.clone(),
                );
                let zoom = self.settings.zoom;
                let folder = self.settings.download_dir.clone();
                let smart_screen = self.settings.smart_screen;
                self.settings.apply(&msg["values"]);
                if self.settings.smart_screen != smart_screen {
                    self.apply_smart_screen();
                }
                if self.settings.download_dir != folder {
                    unsafe {
                        crate::downloads::set_folder(
                            &self.chrome_view,
                            &self.settings.download_dir,
                        );
                    }
                }
                self.settings.save(&self.session_dir);
                if self.settings.zoom != zoom {
                    let factor = self.settings.zoom_factor();
                    for page in self.every_tab().filter_map(|t| t.page.as_ref()) {
                        unsafe {
                            let _ = page.controller.SetZoomFactor(factor);
                        }
                    }
                }
                unsafe {
                    set_theme(&self.chrome_view, &self.settings.theme);
                    for w in &self.parked {
                        set_theme(&w.chrome_view, &self.settings.theme);
                    }
                    let background = self.background();
                    for page in self.every_tab().filter_map(|t| t.page.as_ref()) {
                        set_theme(&page.view, &self.settings.theme);
                        if let Ok(c2) = page.controller.cast::<ICoreWebView2Controller2>() {
                            let _ = c2.SetDefaultBackgroundColor(background);
                        }
                    }
                }
                if (
                    self.settings.lang.clone(),
                    self.settings.timezone.clone(),
                    self.settings.theme_light.clone(),
                    self.settings.theme_dark.clone(),
                ) != lang
                {
                    self.push_lang();
                }
                self.update_menu_words();
                reply(serde_json::json!({ "settings": self.settings.to_value() }));
            }
            Some("closeTab") => {
                self.close_tab(id);
                return;
            }
            Some("extensions") => {
                reply(serde_json::json!({ "extensions": self.ext_list() }));
                return;
            }
            Some("extRemove") => {
                let id = msg["id"].as_str().unwrap_or_default();
                if let Some(i) = self.exts.iter().position(|e| e.id == id) {
                    let ext = self.exts.remove(i);
                    crate::extensions::remove(&self.chrome_view, &ext);
                    self.vpn_forget(&ext.folder());
                    self.push_extensions();
                }
                return;
            }
            Some("extEnable") => {
                let id = msg["id"].as_str().unwrap_or_default();
                let on = msg["on"].as_bool().unwrap_or(true);
                if let Some(ext) = self.exts.iter_mut().find(|e| e.id == id) {
                    ext.enabled = on;
                    crate::extensions::set_enabled(&self.chrome_view, ext, on);
                    let folder = ext.folder();
                    self.vpn_follow(&folder, on);
                    self.push_extensions();
                }
                return;
            }
            Some("openExtensionsFolder") => {
                let dir = self.session_dir.join("Extensions");
                let _ = std::fs::create_dir_all(&dir);
                open_folder(&dir);
                return;
            }
            Some("sources") => {
                let list: Vec<_> = crate::import::sources()
                    .into_iter()
                    .map(|s| serde_json::json!({ "key": s.key, "name": s.name }))
                    .collect();
                reply(serde_json::json!({ "sources": list }));
                return;
            }
            Some("import") => {
                let key = msg["key"].as_str().unwrap_or_default();
                let Some(src) = crate::import::sources().into_iter().find(|s| s.key == key) else {
                    return;
                };
                let marks = self
                    .bookmarks
                    .as_ref()
                    .map(|b| crate::import::bookmarks(&src.dir.join("Bookmarks"), b))
                    .unwrap_or(0);
                let visits = self
                    .history
                    .as_ref()
                    .map(|h| crate::import::history(&src.dir.join("History"), h, 20_000))
                    .unwrap_or(0);
                reply(serde_json::json!({
                    "imported": { "key": key, "bookmarks": marks, "history": visits }
                }));
                self.push_bookmarks();
                return;
            }
            Some("makeDefault") => {
                let result = crate::default::register();
                reply(serde_json::json!({ "madeDefault": result.is_ok() }));
                if let Err(e) = result {
                    eprintln!("[vervalivo] браузер по умолчанию: {e}");
                }
                return;
            }
            Some("clearHistory") => {
                if let Some(h) = &self.history {
                    h.clear();
                }
                return;
            }
            Some("passwords") => {
                reply(serde_json::json!({ "passwords": self.passwords.summary() }));
                return;
            }
            Some("source") => {
                if let Some((_, url, text)) = self.sources.iter().find(|s| s.0 == id) {
                    reply(serde_json::json!({ "source": { "url": url, "text": text } }));
                }
                return;
            }
            Some("passwordLock") => {
                reply(serde_json::json!({ "lock": self.lock_kind(), "open": self.pw_open() }));
                return;
            }
            // показать или скопировать — только при открытом замке; иначе странице «закрыто»,
            // она спросит Windows (или свой пароль) и повторит
            Some("passwordReveal" | "passwordCopy") if !self.pw_open() => {
                reply(serde_json::json!({ "locked": self.lock_kind() }));
                return;
            }
            Some("passwordUnlock") => {
                // окно Windows (Hello или пароль учётной записи); ответ — `Event::Auth`
                if !matches!(self.passwords.lock(), crate::passwords::Lock::Own { .. }) {
                    self.pw_auth_tab = Some(id);
                    let ru = self.menu_words.borrow().ru;
                    crate::winauth::verify(self.window, self.host, ru);
                }
                return;
            }
            Some("passwordUnlockOwn") => {
                let mut typed = msg["password"].as_str().unwrap_or_default().to_string();
                let ok = self.passwords.check_own(&typed);
                crate::passwords::wipe(&mut typed);
                if ok {
                    self.pw_unlocked = Some(Instant::now());
                }
                reply(serde_json::json!({ if ok { "unlocked" } else { "authFailed" }: true }));
                return;
            }
            Some("passwordSetOwn" | "passwordSkipOwn" | "passwordClearOwn") => {
                // свой пароль — только если у Windows пароля нет (узнали в этот запуск) или
                // замок уже открыт и он не Windows: иначе так обошли бы проверку Windows
                use crate::passwords::Lock;
                let windows = matches!(self.passwords.lock(), Lock::Windows);
                let allowed = self.pw_no_windows || (self.pw_open() && !windows);
                if allowed {
                    let mut typed = msg["password"].as_str().unwrap_or_default().to_string();
                    let ok = match cmd {
                        "passwordSetOwn" if typed.chars().count() >= 4 => {
                            self.passwords.set_own(&typed)
                        }
                        "passwordSetOwn" => false,
                        _ => {
                            self.passwords.set_lock(Lock::Open);
                            true
                        }
                    };
                    crate::passwords::wipe(&mut typed);
                    if ok {
                        self.pw_unlocked = Some(Instant::now());
                    }
                }
                reply(serde_json::json!({ "lock": self.lock_kind(), "open": self.pw_open() }));
                return;
            }
            Some("passwordReveal") => {
                if let Some(login) = msg["id"]
                    .as_u64()
                    .and_then(|i| self.passwords.get(i as u32))
                {
                    reply(serde_json::json!({
                        "revealed": { "id": login.id, "password": &*login.password.reveal() },
                    }));
                }
                return;
            }
            Some("passwordCopy") => {
                // пароль кладёт браузер сам: без журнала Win+V и облака, через 30 с стирает
                let seq = msg["id"]
                    .as_u64()
                    .and_then(|i| self.passwords.get(i as u32))
                    .and_then(|login| {
                        crate::clip::copy_secret(self.host, &login.password.reveal())
                    });
                if seq.is_some() {
                    self.clip_seq = seq;
                    unsafe {
                        let _ = SetTimer(
                            Some(self.host),
                            CLIP_TIMER,
                            crate::clip::CLEAR_AFTER_MS,
                            None,
                        );
                    }
                }
                reply(serde_json::json!({ "passwordCopied": seq.is_some() }));
                return;
            }
            Some("passwordRemove") => {
                if let Some(id) = msg["id"].as_u64() {
                    self.passwords.remove(id as u32);
                }
                reply(serde_json::json!({ "passwords": self.passwords.summary() }));
                return;
            }
            Some("passwordsImport") => {
                let added = crate::passwords::pick_csv(self.window)
                    .and_then(|path| std::fs::read_to_string(path).ok())
                    .map(|text| self.passwords.import_csv(&text));
                reply(serde_json::json!({
                    "passwords": self.passwords.summary(),
                    "importedPasswords": added,
                }));
                return;
            }
            Some("profileList") | Some("profileRemove") => {
                let mut failed = false;
                if msg["cmd"] == "profileRemove" {
                    if let Some(name) = msg["name"].as_str() {
                        failed = self.profile.as_deref() == Some(name)
                            || !crate::profiles::remove(&self.profile_base, name);
                    }
                }
                reply(serde_json::json!({
                    "profiles": {
                        "current": self.profile,
                        "list": crate::profiles::list(&self.profile_base),
                        "failed": failed,
                    }
                }));
                return;
            }
            Some("pickDownloadDir") => {
                if let Some(dir) = crate::downloads::pick_folder(self.window) {
                    self.settings.download_dir = dir;
                    self.settings.save(&self.session_dir);
                    unsafe {
                        crate::downloads::set_folder(
                            &self.chrome_view,
                            &self.settings.download_dir,
                        );
                    }
                }
                reply(serde_json::json!({ "settings": self.settings.to_value() }));
                return;
            }
            Some("permissions") | Some("permissionReset") => {
                let whole_site = msg["site"].as_bool() == Some(true);
                if msg["cmd"] == "permissionReset" && whole_site {
                    let entry = format!(
                        "{} {}",
                        msg["kind"].as_str().unwrap_or_default(),
                        msg["origin"].as_str().unwrap_or_default()
                    );
                    self.settings.blocked.retain(|b| *b != entry);
                    self.settings.save(&self.session_dir);
                }
                // звук вкладки для программы — свой список в настройках, не WebView2
                let audio = msg["kind"] == "tabAudio";
                if msg["cmd"] == "permissionReset" && audio {
                    let origin = msg["origin"].as_str().unwrap_or_default();
                    self.settings.forget_audio_rule(origin, msg["app"].as_str());
                    self.settings.save(&self.session_dir);
                }
                // запреты на весь сайт — свои, к списку WebView2
                let mut ours: Vec<serde_json::Value> = self
                    .settings
                    .blocked
                    .iter()
                    .filter_map(|b| b.split_once(' '))
                    .map(|(kind, site)| {
                        serde_json::json!({ "origin": site, "kind": kind, "allow": false, "site": true })
                    })
                    .collect();
                ours.extend(self.settings.tab_audio.iter().map(|r| {
                    serde_json::json!({
                        "origin": r.origin, "kind": "tabAudio", "allow": r.allow,
                        "app": r.exe, "appName": r.name,
                    })
                }));
                let page = view.clone();
                let send_list = move || unsafe {
                    let target = page.clone();
                    crate::permissions::list(&page, move |mut list| {
                        list.extend(ours);
                        let answer = serde_json::json!({ "permissions": list });
                        if pages::is_internal(&source(&target)) {
                            let _ = target.PostWebMessageAsJson(&HSTRING::from(answer.to_string()));
                        }
                    });
                };
                unsafe {
                    if msg["cmd"] == "permissionReset" && !whole_site && !audio {
                        let origin = msg["origin"].as_str().unwrap_or_default();
                        let kind = msg["kind"].as_str().unwrap_or_default();
                        crate::permissions::reset(&view, origin, kind, send_list);
                    } else {
                        send_list();
                    }
                }
                return;
            }
            Some("clearData") => {
                let kind = msg["kind"].as_str().unwrap_or_default().to_string();
                let kinds = match kind.as_str() {
                    "cache" => COREWEBVIEW2_BROWSING_DATA_KINDS(
                        COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0
                            | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE.0,
                    ),
                    "site" => COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE,
                    _ => return,
                };
                let page = view.clone();
                let done = ClearBrowsingDataCompletedHandler::create(Box::new(move |result| {
                    let answer = serde_json::json!({ "cleared": kind, "ok": result.is_ok() });
                    unsafe {
                        if pages::is_internal(&source(&page)) {
                            let _ = page.PostWebMessageAsJson(&HSTRING::from(answer.to_string()));
                        }
                    }
                    Ok(())
                }));
                unsafe {
                    let profile = self
                        .chrome_view
                        .cast::<ICoreWebView2_13>()
                        .and_then(|v| v.Profile())
                        .and_then(|p| p.cast::<ICoreWebView2Profile2>());
                    if let Ok(profile) = profile {
                        let _ = profile.ClearBrowsingData(kinds, &done);
                    }
                }
                return;
            }
            _ => {}
        }
        let mut marks_changed = false;
        if let Some(bookmarks) = &self.bookmarks {
            match msg["cmd"].as_str() {
                Some("bookmarks") => {
                    let list: Vec<_> = bookmarks
                        .all()
                        .into_iter()
                        .map(|b| {
                            serde_json::json!({ "url": b.url, "title": b.title, "folder": b.folder })
                        })
                        .collect();
                    reply(serde_json::json!({ "bookmarks": list }));
                }
                Some("bookmarkRemove") => {
                    if let Some(url) = msg["url"].as_str() {
                        bookmarks.remove(url);
                        marks_changed = true;
                    }
                }
                Some("bookmarkRename") => {
                    if let (Some(url), Some(title)) = (msg["url"].as_str(), msg["title"].as_str()) {
                        bookmarks.rename(url, title);
                        marks_changed = true;
                    }
                    if let (Some(url), Some(folder)) = (msg["url"].as_str(), msg["folder"].as_str())
                    {
                        bookmarks.set_folder(url, folder);
                        marks_changed = true;
                    }
                }
                _ => {}
            }
        }
        if marks_changed {
            self.push_bookmarks();
        }
        let Some(history) = &self.history else { return };
        match msg["cmd"].as_str() {
            Some("history") => {
                let q = msg["q"].as_str().unwrap_or_default();
                let offset = msg["offset"].as_u64().unwrap_or(0) as usize;
                let limit = msg["limit"].as_u64().unwrap_or(100).min(500) as usize;
                let items: Vec<_> = history
                    .recent(q, offset, limit)
                    .into_iter()
                    .map(|e| serde_json::json!({ "url": e.url, "title": e.title, "last": e.last }))
                    .collect();
                reply(serde_json::json!({ "history": { "q": q, "items": items } }));
            }
            Some("historyRemove") => {
                if let Some(url) = msg["url"].as_str() {
                    history.remove(url);
                }
            }
            Some("historyClear") => history.clear(),
            _ => {}
        }
    }

    /// «Назад» и «Вперёд»: сначала история движка, за её краем — своя (`trail.rs`).
    fn step(&mut self, back: bool) {
        let Some(tab) = self.tab_mut(self.active) else {
            return;
        };
        let mut can = BOOL(0);
        if let Some(page) = &tab.page {
            unsafe {
                let _ = if back {
                    page.view.CanGoBack(&mut can)
                } else {
                    page.view.CanGoForward(&mut can)
                };
            }
        }
        if tab.trail.engine_can(back, can.as_bool()) {
            // спящую сначала будим: иначе страница уйдёт назад невидимой под экраном сна
            self.wake_active();
            self.with_view(|v| unsafe {
                if back {
                    v.GoBack()
                } else {
                    v.GoForward()
                }
            });
            return;
        }
        let alive = tab.page.is_some() && !tab.dozing;
        let current = tab.url.clone();
        match tab.trail.step(back, &current, alive) {
            Some(url) => self.load(url),
            None => self.wake_active(),
        }
    }

    /// Новый адрес в открытой вкладке.
    fn navigate(&mut self, url: String) {
        if let Some(tab) = self.tab_mut(self.active) {
            if tab.dozing || tab.page.is_none() || tab.trail.hopping() {
                let current = tab.url.clone();
                tab.trail.leave(&current, &url);
            }
        }
        self.load(url);
    }

    fn load(&mut self, url: String) {
        if let Some(tab) = self.tab_mut(self.active) {
            if tab.dozing {
                // спящая вкладка уходит на другой адрес: старую страницу не будим, а закрываем —
                // замороженную (а то и вытесненную в файл подкачки) Chromium сначала
                // размораживает, и переход ждал этого 3–5 с. Новая страница — за доли секунды;
                // «Назад» помнит `trail`
                tab.dozing = false;
                if let Some(page) = tab.page.take() {
                    unsafe {
                        let _ = page.controller.Close();
                    }
                    tab.asleep = false;
                }
                tab.pending = Some(url.clone());
                let id = self.active;
                self.create_page(id);
                self.show_active();
            }
        }
        let Some(tab) = self.tab_mut(self.active) else {
            return;
        };
        tab.url = url.clone();
        tab.allow_internal.set(pages::is_internal(&url));
        match &tab.page {
            Some(page) => unsafe {
                let _ = page.view.Navigate(&HSTRING::from(url));
            },
            None => tab.pending = Some(url),
        }
        self.focus_page();
    }

    /// Подписи контекстного меню — на языке интерфейса, поиск — поисковиком из настроек.
    fn update_menu_words(&self) {
        let ru = russian(&self.settings.lang);
        let engine = self.settings.engine_name();
        let mut words = self.menu_words.borrow_mut();
        words.ru = ru;
        words.engine = engine.to_string();
    }

    fn with_view(&self, f: impl FnOnce(&ICoreWebView2) -> WinResult<()>) {
        if let Some(page) = self.tab(self.active).and_then(|t| t.page.as_ref()) {
            let _ = f(&page.view);
        }
    }

    fn key(&mut self, action: Action) {
        let index = self.index(self.active).unwrap_or(0);
        let count = self.tabs.len();
        match action {
            Action::NewTab => {
                self.open_tab(None, true, None, None);
            }
            Action::NewWindow => {
                if self.add_window(None) {
                    self.open_tab(None, true, None, None);
                }
            }
            Action::PrivateWindow => {
                if self.add_window_as(None, true) {
                    self.open_tab(None, true, None, None);
                }
            }
            Action::CloseTab => self.close_tab(self.active),
            Action::ReopenTab => {
                if let Some(url) = self.closed.pop() {
                    self.open_tab(Some(url), true, None, Some(index));
                } else {
                    self.restore_previous();
                }
            }
            Action::RecentTab | Action::RecentTabBack if count > 1 => {
                self.cycle_tab(action == Action::RecentTab);
            }
            // по кругу, мимо вкладок в свёрнутых группах: их на полосе не видно
            Action::NextTab | Action::PrevTab if count > 0 => {
                let step = if action == Action::NextTab {
                    1
                } else {
                    count - 1
                };
                let next = (1..count)
                    .map(|n| &self.tabs[(index + n * step) % count])
                    .find(|t| self.on_strip(t))
                    .map(|t| t.id);
                if let Some(next) = next {
                    self.activate(next);
                }
            }
            Action::Tab(n) if n < count => self.activate(self.tabs[n].id),
            Action::LastTab if count > 0 => self.activate(self.tabs[count - 1].id),
            Action::FocusAddress => self.focus_address(),
            Action::Reload => {
                if self.tab(self.active).is_some_and(|t| t.dozing) {
                    self.wake_active();
                } else if !self.start_unloaded(self.active) {
                    self.with_view(|v| unsafe { v.Reload() });
                }
            }
            Action::Back => self.step(true),
            Action::Forward => self.step(false),
            Action::Fullscreen => {
                self.key_fullscreen = !self.key_fullscreen;
                self.apply_fullscreen();
            }
            Action::DevTools => {
                crate::extwin::devtools_opening();
                self.with_view(|v| unsafe { v.OpenDevToolsWindow() })
            }
            Action::Translator => self.side_translate(None),
            Action::ExitFullscreen => {
                if self.key_fullscreen {
                    self.key_fullscreen = false;
                    self.apply_fullscreen();
                } else if self.page_fullscreen {
                    // полный экран попросила страница (видео): она же и выходит
                    self.with_view(|v| unsafe {
                        v.ExecuteScript(
                            &HSTRING::from("document.exitFullscreen && document.exitFullscreen()"),
                            None,
                        )
                    });
                }
            }
            Action::History => self.open_internal("history"),
            Action::Bookmark => self.toggle_bookmark(),
            Action::BookmarkPage => self.open_internal("bookmarks"),
            Action::Settings => self.open_internal("settings"),
            Action::Passwords => self.open_internal("passwords"),
            Action::SavePage => self.with_view(|v| unsafe {
                v.cast::<ICoreWebView2_25>()?
                    .ShowSaveAsUI(&ShowSaveAsUICompletedHandler::create(Box::new(|_, _| {
                        Ok(())
                    })))
            }),
            Action::ViewSource => {
                // `view-source:` WebView2 не открывает: просим у самой страницы её адрес ещё раз
                // (из кэша, как Chrome) и показываем на своей странице
                let Some(tab) = self.tab(self.active) else {
                    return;
                };
                let url = tab.url.clone();
                let web = url.starts_with("http://") || url.starts_with("https://");
                let Some(page) = tab.page.as_ref().filter(|_| web) else {
                    return;
                };
                let params = serde_json::json!({
                    "expression": "fetch(location.href, { cache: 'force-cache', credentials: 'include' }).then(r => r.text())",
                    "awaitPromise": true,
                    "returnByValue": true,
                });
                let queue = self.queue.clone();
                unsafe {
                    let _ = page.view.CallDevToolsProtocolMethod(
                        &HSTRING::from("Runtime.evaluate"),
                        &HSTRING::from(params.to_string()),
                        &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                            move |r, json| {
                                let json = if r.is_ok() { json } else { String::new() };
                                queue.push(Event::Source(url, json));
                                Ok(())
                            },
                        )),
                    );
                }
            }
            Action::ZoomReset => self.set_zoom(100),
            Action::Downloads => unsafe {
                let _ = self
                    .chrome
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                let _ = self
                    .chrome_view
                    .PostWebMessageAsJson(&HSTRING::from(r#"{"openDownloads":true}"#));
            },
            Action::Find => unsafe {
                let _ = self
                    .chrome
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                let _ = self
                    .chrome_view
                    .PostWebMessageAsJson(&HSTRING::from(r#"{"openFind":true}"#));
            },
            Action::Print => self.with_view(|v| unsafe {
                v.cast::<ICoreWebView2_16>()?
                    .ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER)
            }),
            _ => {}
        }
    }

    /// Перевод страницы целиком: Google Переводчик открывает её у себя на языке Vervalivo.
    /// Перевод страницы на месте (`page_translate`): собрать текст, перевести в своём потоке,
    /// поставить на место. Переведённая — вернуть к оригиналу.
    fn translate_page(&mut self) {
        let tab = self.active;
        let Some(t) = self.tab(tab) else { return };
        if !(t.url.starts_with("http://") || t.url.starts_with("https://")) {
            return;
        }
        let Some(page) = &t.page else { return };
        let queue = self.queue.clone();
        unsafe {
            let _ = page.view.ExecuteScript(
                &HSTRING::from(crate::page_translate::COLLECT),
                &ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
                    if result.is_ok() {
                        queue.push(Event::PageText(tab, json));
                    }
                    Ok(())
                })),
            );
        }
    }

    fn translate_texts(&mut self, tab: u32, json: &str) {
        // `None` — страница вернулась к оригиналу
        let Some(texts) = crate::page_translate::texts_of(json) else {
            return;
        };
        let to = if self.menu_words.borrow().ru {
            "ru"
        } else {
            "en"
        };
        let window = self.host.0 as isize;
        std::thread::spawn(move || {
            let result = crate::page_translate::translate(&texts, to);
            let boxed = Box::into_raw(Box::new((tab, result)));
            let sent = unsafe {
                PostMessageW(
                    Some(HWND(window as *mut _)),
                    WM_TRANSLATED,
                    WPARAM(0),
                    LPARAM(boxed as isize),
                )
            };
            if sent.is_err() {
                drop(unsafe { Box::from_raw(boxed) });
            }
        });
    }

    /// Открытая страница (видео) была во весь экран, а вкладка закрывается или сменяется другой:
    /// страница выходит из полного экрана, у окна снова есть панель. Иначе новая вкладка
    /// оставалась во весь экран без панели, и Esc её не возвращал.
    fn leave_page_fullscreen(&mut self) {
        if !self.page_fullscreen {
            return;
        }
        self.with_view(|v| unsafe {
            v.ExecuteScript(
                &HSTRING::from("document.exitFullscreen && document.exitFullscreen()"),
                None,
            )
        });
        self.page_fullscreen = false;
        self.apply_fullscreen();
    }

    fn apply_fullscreen(&mut self) {
        let on = self.page_fullscreen || self.key_fullscreen;
        KEY_FULLSCREEN.store(self.key_fullscreen, std::sync::atomic::Ordering::Relaxed);
        self.menu_words.borrow_mut().fullscreen = on;
        // во весь экран: сначала убрать панель и отдать странице всё окно, потом растянуть окно —
        // без кадра с растянутой панелью; обратно — наоборот
        unsafe {
            if on {
                let _ = self.chrome.SetIsVisible(false);
                self.layout();
            }
            crate::window::set_fullscreen(self.window, on);
            if !on {
                let _ = self.chrome.SetIsVisible(true);
            }
        }
        self.layout();
    }

    // ---------- окно ----------

    pub fn resize(&mut self, client: RECT, dpi: u32) {
        self.client = client;
        self.dpi = dpi;
        self.layout();
    }

    /// Сверху над панелью — полоса для изменения размера; в развёрнутом окне и во весь
    /// экран её нет.
    fn frame_top(&self) -> i32 {
        let full = self.page_fullscreen || self.key_fullscreen;
        let zoomed = unsafe { IsZoomed(self.window).as_bool() };
        if full || zoomed {
            0
        } else {
            FRAME_TOP * self.dpi as i32 / 96
        }
    }

    fn layout(&mut self) {
        let mut client = self.client;
        client.top += self.frame_top();
        let full = self.page_fullscreen || self.key_fullscreen;
        let bar = if full {
            0
        } else {
            let marks = if self.marks { MARKS_HEIGHT } else { 0 };
            (BAR_HEIGHT + marks) * self.dpi as i32 / 96
        };
        let rail = if full {
            0
        } else {
            RAIL_WIDTH * self.dpi as i32 / 96
        };
        let split = (client.top + bar).min(client.bottom);
        unsafe {
            // окно панели — на всю высоту, видна только полоса сверху и колонка слева
            // (`shape_panel`): боковая панель без своего процесса
            let _ = self.chrome.SetBounds(client);
            // боковая панель перевода: место под неё страница отдаёт сразу, панель выезжает в него
            let width = crate::side::WIDTH * self.dpi as i32 / 96;
            let room = match &self.side {
                Some(side) if !full && side.takes_room(self.window) => width,
                _ => 0,
            };
            let page_rect = RECT {
                left: client.left + rail,
                top: split,
                right: client.right - room,
                bottom: client.bottom,
            };
            let dozing = self.tab(self.active).is_some_and(|t| t.dozing);
            if let Some(page) = self.tab(self.active).and_then(|t| t.page.as_ref()) {
                if !dozing {
                    let _ = page.controller.SetBounds(page_rect);
                }
            }
            if let Some(c) = self.sleep_view.as_ref().and_then(|v| v.controller.as_ref()) {
                let _ = c.SetBounds(if dozing { page_rect } else { RECT::default() });
            }
            if let Some(side) = self.side.as_ref().filter(|s| s.window == self.window) {
                if let Some(c) = &side.controller {
                    let shown = if room > 0 { side.shown } else { 0.0 };
                    let left = client.right - (width as f32 * shown).round() as i32;
                    let _ = c.SetBounds(RECT {
                        left,
                        top: split,
                        right: left + width,
                        bottom: client.bottom,
                    });
                }
            }
        }
        let rects = self.panel_rects.clone();
        self.raise_panel(&rects);
    }

    /// Свёрнутое окно прячет страницы: Chromium перестаёт рисовать и сбавляет таймеры.
    pub fn set_visible(&mut self, visible: bool) {
        if visible {
            self.set_lean(false);
        }
        unsafe {
            let _ = self
                .chrome
                .SetIsVisible(visible && !self.key_fullscreen && !self.page_fullscreen);
            let dozing = self.tab(self.active).is_some_and(|t| t.dozing);
            if let Some(page) = self.tab(self.active).and_then(|t| t.page.as_ref()) {
                let _ = page.controller.SetIsVisible(visible && !dozing);
            }
            if let Some(c) = self.sleep_view.as_ref().and_then(|v| v.controller.as_ref()) {
                let _ = c.SetIsVisible(visible && dozing);
            }
            if let Some(side) = &self.side {
                if side.window == self.window && side.open {
                    if let Some(c) = &side.controller {
                        let _ = c.SetIsVisible(visible);
                    }
                }
            }
        }
    }

    /// Окна не видно уже давно — панель и открытая страница отдают память (игре она нужнее), как
    /// невидимые вкладки; показали — берут обратно. Играет звук — страницу не трогаем.
    fn set_lean(&mut self, on: bool) {
        let key = self.window.0 as isize;
        if on == self.lean.contains(&key) {
            return;
        }
        if on {
            self.lean.push(key);
        } else {
            self.lean.retain(|w| *w != key);
        }
        unsafe {
            set_memory_low(&self.chrome_view, on);
            if let Some(tab) = self.tab(self.active).filter(|t| !(on && t.audio)) {
                if let Some(page) = &tab.page {
                    set_memory_low(&page.view, on || tab.dozing);
                }
            }
        }
    }

    /// Напомнить WebView2 панели и открытой страницы, где они: после показа они иногда
    /// остаются тёмными, пока окно не сдвинут.
    fn repaint(&self) {
        unsafe {
            let _ = self.chrome.NotifyParentWindowPositionChanged();
            if let Some(page) = self.tab(self.active).and_then(|t| t.page.as_ref()) {
                let _ = page.controller.NotifyParentWindowPositionChanged();
            }
        }
    }

    pub fn focus_page(&self) {
        if let Some(page) = self.tab(self.active).and_then(|t| t.page.as_ref()) {
            unsafe {
                let _ = page
                    .controller
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
    }

    fn focus_address(&self) {
        unsafe {
            let _ = self
                .chrome
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            let _ = self
                .chrome_view
                .PostWebMessageAsJson(&HSTRING::from(r#"{"focusAddress":true}"#));
        }
    }

    /// Громкость Vervalivo, которую человек поставил в микшере (у каждого устройства своя), — до
    /// следующего запуска. Раз в 30 с и при выходе (`save_session`).
    fn save_mixer_volumes(&mut self) {
        if let Some(volumes) = crate::mixer::changed_volumes() {
            self.settings.mixer_volumes = volumes;
            self.settings.save(&self.session_dir);
        }
    }

    fn save_session(&mut self) {
        self.save_mixer_volumes();
        let session = self.session();
        session::save(&self.session_dir, &session);
    }

    /// Все обычные окна с вкладками.
    fn session(&mut self) -> Session {
        let mut windows = Vec::new();
        self.each_window(|b| {
            if !b.private {
                windows.push(b.saved_window());
            }
        });
        if windows.is_empty() {
            windows.extend(self.last_normal.clone());
        }
        Session { windows }
    }

    /// Окно для сессии: где стоит и его вкладки.
    fn saved_window(&self) -> SavedWin {
        let saved = |t: &Tab| {
            let url = t.pending.clone().unwrap_or_else(|| t.url.clone());
            (!pages::is_blank(&url)).then(|| SavedTab {
                url,
                title: t.title.clone(),
                favicon: t.favicon.clone(),
                pinned: t.pinned,
                group: t
                    .group
                    .and_then(|g| self.window_groups().iter().position(|x| x.id == g)),
                space: 0,
                current: false,
                keep_awake: t.keep_awake,
            })
        };
        let groups = self
            .window_groups()
            .iter()
            .map(|g| crate::session::SavedGroup {
                name: g.name.clone(),
                color: g.color.clone(),
                collapsed: g.collapsed,
                pinned: g.pinned,
            })
            .collect();
        let mut tabs: Vec<SavedTab> = Vec::new();
        let mut active = 0;
        let spaces = std::iter::once((self.space, &self.tabs, self.active))
            .chain(self.stash.iter().map(|s| (s.space, &s.tabs, s.active)));
        for (space, list, current) in spaces {
            for t in list.iter() {
                if let Some(mut st) = saved(t) {
                    st.space = space;
                    st.current = t.id == current;
                    if t.id == self.active {
                        active = tabs.len();
                    }
                    tabs.push(st);
                }
            }
        }
        let mut window = None;
        if !self.page_fullscreen && !self.key_fullscreen {
            let mut p = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if unsafe { GetWindowPlacement(self.window, &mut p) }.is_ok() {
                let r = p.rcNormalPosition;
                window = Some(SavedWindow {
                    left: r.left,
                    top: r.top,
                    right: r.right,
                    bottom: r.bottom,
                    maximized: p.showCmd == SW_SHOWMAXIMIZED.0 as u32,
                });
            }
        }
        SavedWin {
            window,
            tabs,
            active,
            groups,
            space: self.space,
        }
    }

    /// Закрыть вкладки и панель окна, с которым работаем.
    fn close_contents(&mut self) {
        for stashed in std::mem::take(&mut self.stash) {
            self.tabs.extend(stashed.tabs);
        }
        if let Some(c) = self.sleep_view.take().and_then(|v| v.controller) {
            unsafe {
                let _ = c.Close();
            }
        }
        let ids: Vec<u32> = self.tabs.iter().map(|t| t.id).collect();
        for id in ids {
            self.drop_asks(id);
        }
        for tab in self.tabs.drain(..) {
            if let Some((_, deferral)) = tab.new_window {
                unsafe {
                    let _ = deferral.Complete();
                }
            }
            if let Some(page) = tab.page {
                unsafe {
                    let _ = page.controller.Close();
                }
            }
        }
        unsafe {
            let _ = self.chrome.Close();
        }
    }
}

// ---------- создание WebView2 ----------

/// Открыть папку в Проводнике через оболочку Windows, а не запуском `explorer.exe` с аргументом:
/// так папка открывается и когда сам браузер запущен из ограниченного задания (job).
fn open_folder(dir: &std::path::Path) {
    unsafe {
        let result = windows::Win32::UI::Shell::ShellExecuteW(
            None,
            windows::core::w!("open"),
            &HSTRING::from(dir.as_os_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
        // меньше 32 — ошибка оболочки
        if result.0 as isize <= 32 {
            eprintln!("[vervalivo] папка не открылась: код {}", result.0 as isize);
        }
    }
}

/// Дополнительные аргументы браузера WebView2. Их же Efirra берёт из реестра (`BrowserArguments`):
/// другой процесс войдёт в нашу папку профиля, только если параметры совпадают до последнего флага.
pub fn browser_arguments(settings: &Settings) -> String {
    // окно, целиком закрытое другим (например, Efirra на весь экран), Chromium перестаёт рисовать и через
    // секунду-две выбрасывает картинку страницы: захват окна в Efirra отдавал пустоту. Рисуем всегда
    let mut args = vec!["--disable-features=CalculateNativeWinOcclusion".to_string()];
    if settings.fps60 {
        args.push("--enable-features=ThrottleMainFrameTo60Hz".to_string());
    }
    if settings.site_chrome {
        if let Some(major) = webview2_major() {
            args.push(format!("--user-agent=\"{}\"", chrome_user_agent(&major)));
        }
    }
    // звук вкладки для Efirra без окна WebView2: «эту вкладку» флаг выдаёт сразу, а чужие захваты
    // проходят своё окно (`ScreenCaptureStarting`, есть с движка 131) — без него флаг не ставим
    if webview2_major()
        .and_then(|m| m.parse::<u32>().ok())
        .is_some_and(|m| m >= CAPTURE_GUARD_MAJOR)
    {
        args.push(CAPTURE_FLAG.to_string());
    }
    // проверка звука вкладки за экраном: звук страницы без щелчка. Только с тестовой папкой
    if std::env::var_os("VERVALIVO_HOME").is_some()
        && std::env::var_os("VERVALIVO_TEST_TAB_CAPTURE").is_some()
    {
        args.push("--autoplay-policy=no-user-gesture-required".to_string());
    }
    args.join(" ")
}

/// Флаг захвата своей вкладки без окна WebView2 и движок, с которого есть сторож `ScreenCaptureStarting`.
pub const CAPTURE_FLAG: &str = "--auto-accept-this-tab-capture";
const CAPTURE_GUARD_MAJOR: u32 = 131;

/// Строка Chrome той же версии, что у движка, — как её шлёт Chrome (младшие цифры скрыты нулями).
pub fn chrome_user_agent(major: &str) -> String {
    format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/{major}.0.0.0 Safari/537.36"
    )
}

/// Главная цифра версии установленного WebView2 («158»), до создания окружения.
fn webview2_major() -> Option<String> {
    let mut version = PWSTR::null();
    unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) }.ok()?;
    let text = take_pwstr(version);
    let major = text.split(['.', ' ']).next()?.to_string();
    (!major.is_empty() && major.chars().all(|c| c.is_ascii_digit())).then_some(major)
}

/// Папку профиля уже держит движок WebView2 с другими параметрами (старая копия Vervalivo,
/// Efirra с параметрами прошлой версии). Движок своего процесса — `ERROR_INVALID_STATE` на первой
/// странице, чужого — `ERROR_BUSY` (проверено 2026-12-13).
pub fn folder_busy(e: &windows::core::Error) -> bool {
    const INVALID_STATE: u32 = 0x8007_139F;
    const BUSY: u32 = 0x8007_00AA;
    matches!(e.code().0 as u32, INVALID_STATE | BUSY)
}

/// Язык окон Vervalivo — русский? `lang` из настроек: "ru", "en" или "auto" (как в Windows).
pub fn russian(lang: &str) -> bool {
    match lang {
        "ru" => true,
        "en" => false,
        // основной язык интерфейса Windows русский (LANG_RUSSIAN)
        _ => unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == 0x19 },
    }
}

/// Окружение WebView2 на папке профиля. Ошибка — как её отдал WebView2 (`FOLDER_BUSY` и др.).
pub fn create_environment(
    data_dir: &str,
    args: &str,
) -> Result<ICoreWebView2Environment, windows::core::Error> {
    let (tx, rx) = channel();
    let options = webview2_com::CoreWebView2EnvironmentOptions::default();
    unsafe {
        if !args.is_empty() {
            options.set_additional_browser_arguments(args.to_string());
        }
        options.set_are_browser_extensions_enabled(true);
        let scheme =
            webview2_com::CoreWebView2CustomSchemeRegistration::new(pages::SCHEME.to_string());
        scheme.set_treat_as_secure(true);
        scheme.set_has_authority_component(true);
        options.set_scheme_registrations(vec![Some(scheme.into())]);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let data_dir = HSTRING::from(data_dir);
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &data_dir, &options, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error, environment| {
            error?;
            let _ = tx.send(environment.ok_or_else(|| windows::core::Error::from(E_POINTER)));
            Ok(())
        }),
    )
    .map_err(|e| match e {
        webview2_com::Error::WindowsError(e) => e,
        other => windows::core::Error::new(E_FAIL, format!("{other:?}")),
    })?;
    rx.recv()
        .map_err(|_| windows::core::Error::new(E_FAIL, "WebView2 не ответил"))?
}

/// Только при запуске, до цикла сообщений: ждёт во вложенном цикле.
/// Панель окна: своя страница в своём WebView2.
fn make_panel(
    env: &ICoreWebView2Environment,
    window: HWND,
    queue: &Rc<Queue>,
) -> Result<(ICoreWebView2Controller, ICoreWebView2), String> {
    setup_panel(create_controller_blocking(env, window)?, window, queue)
}

/// Настроить панель в уже созданной странице (первое окно: её создаёт запуск, `win.rs`).
pub fn setup_panel(
    chrome: ICoreWebView2Controller,
    window: HWND,
    queue: &Rc<Queue>,
) -> Result<(ICoreWebView2Controller, ICoreWebView2), String> {
    let fail = |what: &str, e: windows::core::Error| format!("{what}: {e}");
    let view = unsafe {
        if let Ok(c2) = chrome.cast::<ICoreWebView2Controller2>() {
            // цвет панели, чтобы при запуске не мигало белым
            let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                A: 255,
                R: 0x0e,
                G: 0x13,
                B: 0x22,
            });
        }
        let view = chrome.CoreWebView2().map_err(|e| fail("панель", e))?;
        setup_chrome(&view, queue, window).map_err(|e| fail("настройка панели", e))?;
        listen_keys(&chrome, queue).map_err(|e| fail("клавиши", e))?;
        view.NavigateToString(&HSTRING::from(chrome_page()))
            .map_err(|e| fail("панель", e))?;
        view
    };
    Ok((chrome, view))
}

/// Клиентская часть окна и его масштаб.
pub fn client_and_dpi(window: HWND) -> (RECT, u32) {
    let mut client = RECT::default();
    unsafe {
        let _ = GetClientRect(window, &mut client);
        (client, GetDpiForWindow(window).max(96))
    }
}

fn create_controller_blocking(
    environment: &ICoreWebView2Environment,
    window: HWND,
) -> Result<ICoreWebView2Controller, String> {
    create_controller(environment, window).map_err(|e| format!("окно WebView2 не создалось: {e}"))
}

/// Страница WebView2 в окне. Ошибка — как её отдал WebView2: `FOLDER_BUSY`, если папку профиля
/// держит движок с другими параметрами (окружение при этом создаётся без ошибки).
pub fn create_controller(
    environment: &ICoreWebView2Environment,
    window: HWND,
) -> Result<ICoreWebView2Controller, windows::core::Error> {
    let environment = environment.clone();
    let (tx, rx) = channel();
    CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            environment
                .CreateCoreWebView2Controller(window, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error, controller| {
            error?;
            let _ = tx.send(controller.ok_or_else(|| windows::core::Error::from(E_POINTER)));
            Ok(())
        }),
    )
    .map_err(|e| match e {
        webview2_com::Error::WindowsError(e) => e,
        other => windows::core::Error::new(E_FAIL, format!("{other:?}")),
    })?;
    rx.recv()
        .map_err(|_| windows::core::Error::new(E_FAIL, "WebView2 не ответил"))?
}

/// Панель — наша страница: никуда не уходит, меню и масштаб браузера ей не нужны.
unsafe fn setup_chrome(view: &ICoreWebView2, queue: &Rc<Queue>, window: HWND) -> WinResult<()> {
    let settings = view.Settings()?;
    settings.SetAreHostObjectsAllowed(false)?;
    settings.SetIsStatusBarEnabled(false)?;
    settings.SetIsZoomControlEnabled(false)?;
    settings.SetAreDefaultContextMenusEnabled(false)?;
    settings.SetAreDevToolsEnabled(cfg!(debug_assertions))?;
    if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
        // клавиши браузера (F5, Ctrl+P…) на панели не нужны: свои ловим сами
        s3.SetAreBrowserAcceleratorKeysEnabled(false)?;
    }
    // `app-region: drag` на полосе вкладок: за неё окно тянут, как за заголовок
    if let Ok(s9) = settings.cast::<ICoreWebView2Settings9>() {
        s9.SetIsNonClientRegionSupportEnabled(true)?;
    }
    let mut token = 0i64;
    // панель — только своя страница (и она же заново после падения), никаких переходов
    view.add_NavigationStarting(
        &NavigationStartingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                if !take_pwstr(uri).starts_with("data:text/html") {
                    args.SetCancel(true)?;
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    // упала панель — загрузить заново; упал сам WebView2 — перезапуститься
    let q = queue.clone();
    view.add_ProcessFailed(
        &ProcessFailedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                args.ProcessFailedKind(&mut kind)?;
                #[cfg(debug_assertions)]
                eprintln!("[vervalivo] панель: процесс упал, вид {}", kind.0);
                if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                    q.push(Event::BrowserGone);
                } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE
                {
                    q.push(Event::PanelCrashed(window));
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    let q = queue.clone();
    view.add_WebMessageReceived(
        &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut json = PWSTR::null();
                args.WebMessageAsJson(&mut json)?;
                q.push(Event::Panel(window, take_pwstr(json)));
            }
            Ok(())
        })),
        &mut token,
    )
}

/// Новое окно — от щелчка человека по ссылке, а не окно входа со своими размерами
/// (`window.open(…, "width=…")`): такие закрывают себя сами.
unsafe fn link_click(args: &ICoreWebView2NewWindowRequestedEventArgs) -> bool {
    let mut user = BOOL(0);
    let mut sized = BOOL(0);
    let _ = args.IsUserInitiated(&mut user);
    if let Ok(features) = args.WindowFeatures() {
        let _ = features.HasSize(&mut sized);
    }
    user.as_bool() && !sized.as_bool()
}

/// Запомнить свою цель протокола отладки: чужие окна отличаем от своих по ней.
unsafe fn remember_target(view: &ICoreWebView2, queue: &Rc<Queue>) {
    let q = queue.clone();
    let _ = view.CallDevToolsProtocolMethod(
        &HSTRING::from("Target.getTargetInfo"),
        &HSTRING::from("{}"),
        &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |r, json| {
            if r.is_ok() {
                if let Some(id) = serde_json::from_str::<serde_json::Value>(&json)
                    .ok()
                    .and_then(|v| v["targetInfo"]["targetId"].as_str().map(str::to_string))
                {
                    q.push(Event::OwnTarget(id));
                }
            }
            Ok(())
        })),
    );
}

/// Окно, которое открыло расширение (`chrome.tabs.create`, `windows.create`): страница, к которой
/// в момент создания не подключён ни один хозяин. Страницы программ на WebView2 — наши вкладки,
/// панели Efirra и любые другие в той же папке профиля — WebView2 создаёт уже подключёнными
/// (`attached: true`, проверено 2026-11-30). Возвращает номер цели.
fn extension_window(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let info = &v["targetInfo"];
    (info["type"] == "page" && info["attached"] == false)
        .then(|| info["targetId"].as_str().map(str::to_string))
        .flatten()
}

unsafe extern "system" fn quit_now(_: HWND, _: u32, _: usize, _: u32) {
    PostQuitMessage(0);
}

/// Страница, у которой уже есть адрес, который можно открыть вкладкой. Возвращает номер цели.
fn target_with_url(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let info = &v["targetInfo"];
    let url = info["url"].as_str()?.to_ascii_lowercase();
    let usable = url.starts_with("https://")
        || url.starts_with("http://")
        || url.starts_with("chrome-extension://");
    (info["type"] == "page" && usable)
        .then(|| info["targetId"].as_str().map(str::to_string))
        .flatten()
}

/// Рекламная вкладка, которую расширение открывает само (AdBlock: «обновлён, купите Premium»).
/// `chrome.tabs.create` в WebView2 не возвращает вкладку, AdBlock считает показ неудачным и
/// открывает её снова и снова. Кто открыл, движок не говорит — узнаём по двум меткам сразу:
/// кампания и `s=ipmnt` (реклама в новой вкладке). Кнопки AdBlock, что нажал человек, — без второй.
fn extension_ad(url: &str) -> bool {
    let query = url.split_once('?').map_or("", |(_, q)| q);
    query.split('&').any(|p| p.starts_with("ipm-campaign-id="))
        && query.split('&').any(|p| p == "s=ipmnt")
}

/// Слушать появление новых целей: так видно окна, которые открыли расширения.
unsafe fn watch_targets(view: &ICoreWebView2, queue: &Rc<Queue>) {
    let Ok(receiver) =
        view.GetDevToolsProtocolEventReceiver(&HSTRING::from("Target.targetCreated"))
    else {
        return;
    };
    let q = queue.clone();
    let mut token = 0i64;
    let _ = receiver.add_DevToolsProtocolEventReceived(
        &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut raw = PWSTR::null();
            args.ParameterObjectAsJson(&mut raw)?;
            let raw = take_pwstr(raw);
            if let Some(note) = crate::vpn::note(&raw) {
                q.push(Event::VpnNote(note));
            }
            if let Some(id) = extension_window(&raw) {
                q.push(Event::TargetCreated(id));
            }
            Ok(())
        })),
        &mut token,
    );
    // окно расширения получило адрес — забрать вкладкой сразу, не ждать таймера
    if let Ok(receiver) =
        view.GetDevToolsProtocolEventReceiver(&HSTRING::from("Target.targetInfoChanged"))
    {
        let q = queue.clone();
        let mut token = 0i64;
        let _ = receiver.add_DevToolsProtocolEventReceived(
            &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut raw = PWSTR::null();
                args.ParameterObjectAsJson(&mut raw)?;
                let raw = take_pwstr(raw);
                if let Some(note) = crate::vpn::note(&raw) {
                    q.push(Event::VpnNote(note));
                }
                if let Some(id) = target_with_url(&raw) {
                    q.push(Event::TargetUrl(id));
                }
                Ok(())
            })),
            &mut token,
        );
    }
    let _ = view.CallDevToolsProtocolMethod(
        &HSTRING::from("Target.setDiscoverTargets"),
        &HSTRING::from(r#"{"discover":true}"#),
        &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
    );
}

/// Сайт не получает мост к браузеру: ни объектов хоста, ни сообщений.
/// Сообщения включены ради своих страниц; от чужих их не слушаем (см. `wire_page`).
unsafe fn setup_page(view: &ICoreWebView2, smart_screen: bool) -> WinResult<()> {
    let settings = view.Settings()?;
    settings.SetAreHostObjectsAllowed(false)?;
    settings.SetIsWebMessageEnabled(true)?;
    // страница ошибки — своя (`errors.rs`), не страница Edge
    settings.SetIsBuiltInErrorPageEnabled(false)?;
    // пароли — свои (`passwords.rs`), формы (адреса, имена) запоминает WebView2
    if let Ok(s4) = settings.cast::<ICoreWebView2Settings4>() {
        s4.SetIsPasswordAutosaveEnabled(false)?;
        s4.SetIsGeneralAutofillEnabled(true)?;
    }
    set_smart_screen(&settings, smart_screen);
    Ok(())
}

/// Microsoft SmartScreen (адреса страниц и загрузок проверяет Microsoft): по умолчанию включён,
/// в настройках можно выключить. Действует со следующего перехода.
unsafe fn set_smart_screen(settings: &ICoreWebView2Settings, on: bool) {
    if let Ok(s8) = settings.cast::<ICoreWebView2Settings8>() {
        let _ = s8.SetIsReputationCheckingRequired(on);
    }
}

/// Фон пустой WebView2 (пока страница не нарисовалась) — цвет фона темы, `#rrggbb`.
fn theme_background(sky: &str) -> COREWEBVIEW2_COLOR {
    let hex = sky.trim_start_matches('#');
    let byte = |i: usize| {
        hex.get(i..i + 2)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
    };
    match (byte(0), byte(2), byte(4)) {
        (Some(r), Some(g), Some(b)) => COREWEBVIEW2_COLOR {
            A: 255,
            R: r,
            G: g,
            B: b,
        },
        _ => COREWEBVIEW2_COLOR {
            A: 255,
            R: 0x1a,
            G: 0x1b,
            B: 0x1e,
        },
    }
}

/// Светлая ли сейчас тема: по настройке, а «как в Windows» — по теме приложений Windows.
fn light_now(mode: &str) -> bool {
    match mode {
        "light" => true,
        "dark" => false,
        _ => {
            use windows::Win32::System::Registry::{
                RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
            };
            let mut value = 0u32;
            let mut size = 4u32;
            let ok = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    windows::core::w!(
                        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
                    ),
                    windows::core::w!("AppsUseLightTheme"),
                    RRF_RT_REG_DWORD,
                    None,
                    Some(&mut value as *mut u32 as *mut _),
                    Some(&mut size),
                )
            };
            ok.is_ok() && value == 1
        }
    }
}

/// Тема профиля WebView2: `prefers-color-scheme` для сайтов и своих страниц (панель тоже).
unsafe fn set_theme(view: &ICoreWebView2, theme: &str) {
    let scheme = match theme {
        "light" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
        "auto" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO,
        _ => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
    };
    if let Ok(profile) = view.cast::<ICoreWebView2_13>().and_then(|v| v.Profile()) {
        let _ = profile.SetPreferredColorScheme(scheme);
    }
}

unsafe fn set_memory_low(view: &ICoreWebView2, low: bool) {
    if let Ok(v19) = view.cast::<ICoreWebView2_19>() {
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        let _ = v19.SetMemoryUsageTargetLevel(level);
    }
}

fn mods() -> Mods {
    let down = |vk: u16| unsafe { GetKeyState(vk as i32) } < 0;
    Mods {
        ctrl: down(VK_CONTROL.0),
        shift: down(VK_SHIFT.0),
        alt: down(VK_MENU.0),
    }
}

unsafe fn listen_keys(controller: &ICoreWebView2Controller, queue: &Rc<Queue>) -> WinResult<()> {
    let q = queue.clone();
    let mut token = 0i64;
    controller.add_AcceleratorKeyPressed(
        &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            args.KeyEventKind(&mut kind)?;
            if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
            {
                return Ok(());
            }
            let mut vk = 0u32;
            args.VirtualKey(&mut vk)?;
            let m = mods();
            let escape = vk == keys::ESCAPE
                && !m.ctrl
                && !m.shift
                && !m.alt
                && KEY_FULLSCREEN.load(std::sync::atomic::Ordering::Relaxed);
            let Some(action) = (if escape {
                Some(Action::ExitFullscreen)
            } else {
                keys::action(vk, m)
            }) else {
                return Ok(());
            };
            args.SetHandled(true)?;
            let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
            args.PhysicalKeyStatus(&mut status)?;
            let repeat = status.WasKeyDown.as_bool();
            if !repeat
                || matches!(
                    action,
                    Action::NextTab | Action::PrevTab | Action::RecentTab | Action::RecentTabBack
                )
            {
                q.push(Event::Key(action));
            }
            Ok(())
        })),
        &mut token,
    )
}

/// Своё контекстное меню (правка меню WebView2, см. `menu.rs`).
unsafe fn wire_menu(
    id: u32,
    view: &ICoreWebView2,
    queue: &Rc<Queue>,
    env: &ICoreWebView2Environment,
    words: Rc<RefCell<crate::menu::Words>>,
) -> WinResult<()> {
    let (Ok(view), Ok(env)) = (
        view.cast::<ICoreWebView2_11>(),
        env.cast::<ICoreWebView2Environment9>(),
    ) else {
        return Ok(());
    };
    let q = queue.clone();
    let mut token = 0i64;
    view.add_ContextMenuRequested(
        &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                if let Err(e) = crate::menu::adjust(id, &args, &env, &q, &words) {
                    eprintln!("[vervalivo] меню: {e}");
                }
            }
            Ok(())
        })),
        &mut token,
    )
}

unsafe fn wire_page(
    id: u32,
    view: &ICoreWebView2,
    queue: &Rc<Queue>,
    env: &ICoreWebView2Environment,
    allow_internal: Rc<Cell<bool>>,
    cert_allowed: Rc<RefCell<HashSet<String>>>,
) -> WinResult<()> {
    let mut token = 0i64;
    crate::vpn::answer_proxy(view, queue);
    // ошибка сертификата: пропускаем только там, где человек сам нажал «Всё равно перейти»
    // (своя страница ошибки, адреса этого компьютера и домашней сети); иначе — как обычно,
    // переход не удаётся и рисуется своя страница ошибки
    if let Ok(v14) = view.cast::<ICoreWebView2_14>() {
        v14.add_ServerCertificateErrorDetected(
            &ServerCertificateErrorDetectedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.RequestUri(&mut uri)?;
                let origin = crate::passwords::origin(&take_pwstr(uri));
                if origin.is_some_and(|o| cert_allowed.borrow().contains(&o)) {
                    args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_ALWAYS_ALLOW)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    // сообщения скрипта паролей — только из его изолированного мира (канал `PW_BINDING`
    // есть только там); сайт берём у WebView2, не со слов страницы
    if let Ok(receiver) =
        view.GetDevToolsProtocolEventReceiver(&HSTRING::from("Runtime.bindingCalled"))
    {
        let q = queue.clone();
        receiver.add_DevToolsProtocolEventReceived(
            &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |sender, args| {
                let (Some(view), Some(args)) = (sender, args) else {
                    return Ok(());
                };
                let mut raw = PWSTR::null();
                args.ParameterObjectAsJson(&mut raw)?;
                let Ok(call) = serde_json::from_str::<serde_json::Value>(&take_pwstr(raw)) else {
                    return Ok(());
                };
                let payload = call["payload"].as_str().unwrap_or_default();
                let context = call["executionContextId"].as_i64().unwrap_or(0);
                // звук вкладки для Efirra: канал есть только в мире `tab_audio::WORLD`
                if call["name"] == crate::tab_audio::BINDING
                    && payload.len() <= crate::tab_audio::MAX_PAYLOAD
                    && context != 0
                {
                    q.push(Event::TabAudio(id, payload.to_string(), context));
                    return Ok(());
                }
                if call["name"] == PW_BINDING && payload.len() < 8192 && context != 0 {
                    q.push(Event::Password(
                        id,
                        source(&view),
                        payload.to_string(),
                        context,
                    ));
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    if let Ok(receiver) =
        view.GetDevToolsProtocolEventReceiver(&HSTRING::from("Runtime.executionContextCreated"))
    {
        let q = queue.clone();
        receiver.add_DevToolsProtocolEventReceived(
            &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut raw = PWSTR::null();
                args.ParameterObjectAsJson(&mut raw)?;
                let raw = take_pwstr(raw);
                // дёшево отсеять: событий много (каждый документ и рамка)
                if raw.contains(PW_WORLD) {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                        let context = &v["context"];
                        if context["name"] == PW_WORLD {
                            if let Some(n) = context["id"].as_i64() {
                                q.push(Event::PwWorld(id, n));
                            }
                        }
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    // куда шли последние переходы (номер перехода → адрес): по нему видно, сменился ли документ
    let targets: Rc<RefCell<Vec<(u64, String)>>> = Rc::default();
    let started = targets.clone();
    // на свои страницы сайт сам не уходит: только наш переход, переход со своей же страницы,
    // назад-вперёд и обновление
    let q = queue.clone();
    view.add_NavigationStarting(
        &NavigationStartingEventHandler::create(Box::new(move |sender, args| {
            let (Some(view), Some(args)) = (sender, args) else {
                return Ok(());
            };
            let mut uri = PWSTR::null();
            args.Uri(&mut uri)?;
            let uri = take_pwstr(uri);
            let mut nav = 0u64;
            if args.NavigationId(&mut nav).is_ok() {
                let mut list = started.borrow_mut();
                list.retain(|(n, _)| *n != nav);
                list.push((nav, uri.clone()));
                if list.len() > 8 {
                    list.remove(0);
                }
            }
            if pages::is_internal(&uri) && !allow_internal.replace(false) {
                let mut kind = COREWEBVIEW2_NAVIGATION_KIND::default();
                if let Ok(a3) = args.cast::<ICoreWebView2NavigationStartingEventArgs3>() {
                    let _ = a3.NavigationKind(&mut kind);
                }
                let moving = kind == COREWEBVIEW2_NAVIGATION_KIND_BACK_OR_FORWARD
                    || kind == COREWEBVIEW2_NAVIGATION_KIND_RELOAD;
                if !moving && !pages::is_internal(&source(&view)) {
                    args.SetCancel(true)?;
                    return Ok(());
                }
            }
            q.push(Event::Loading(id, true));
            Ok(())
        })),
        &mut token,
    )?;
    // свои страницы vervalivo:// — из памяти программы
    view.AddWebResourceRequestedFilter(
        &HSTRING::from(format!("{}*", pages::PREFIX)),
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    )?;
    let e = env.clone();
    view.add_WebResourceRequested(
        &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                pages::respond(&e, &args)?;
            }
            Ok(())
        })),
        &mut token,
    )?;
    let q = queue.clone();
    view.add_WebMessageReceived(
        &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut src = PWSTR::null();
            args.Source(&mut src)?;
            let src = take_pwstr(src);
            let mut json = PWSTR::null();
            args.WebMessageAsJson(&mut json)?;
            let json = take_pwstr(json);
            // говорить с браузером могут только свои страницы; сайты — ничего, кроме кнопок
            // магазина и своей страницы ошибки сертификата (обе проверяются при разборе).
            // Скрипт паролей говорит своим каналом из изолированного мира (`PW_BINDING`)
            if pages::is_internal(&src) {
                q.push(Event::Internal(id, json));
            } else if json == r#"{"vzPwHint":true}"# {
                q.push(Event::PwHint(id));
            } else if json == r#"{"vzCertProceed":true}"# {
                // проверка — в разборе: вкладка стоит на своей странице ошибки сертификата
                q.push(Event::CertProceed(id, src));
            } else if json == r#"{"vzStore":"install"}"# && crate::store::store_id(&src).is_some() {
                // кнопка «Установить» самого магазина, и только на странице расширения
                q.push(Event::StoreInstall(id));
            } else if crate::pip::parse(&json).is_some() {
                q.push(Event::Pip(id, None, json));
            }
            Ok(())
        })),
        &mut token,
    )?;
    // плееры часто стоят в рамке с другого сайта: их скрипт видео говорит отсюда
    if let Ok(v4) = view.cast::<ICoreWebView2_4>() {
        let q = queue.clone();
        v4.add_FrameCreated(
            &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    wire_frame(id, &args.Frame()?, &q);
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    macro_rules! on {
        ($add:ident, $handler:ident, $event:expr) => {{
            let q = queue.clone();
            view.$add(
                &$handler::create(Box::new(move |_, _| {
                    q.push($event);
                    Ok(())
                })),
                &mut token,
            )?;
        }};
    }
    on!(
        add_SourceChanged,
        SourceChangedEventHandler,
        Event::Changed(id)
    );
    let q = queue.clone();
    view.add_HistoryChanged(
        &HistoryChangedEventHandler::create(Box::new(move |view, _| {
            q.push(Event::Changed(id));
            let Some(view) = view else { return Ok(()) };
            let q = q.clone();
            view.CallDevToolsProtocolMethod(
                &HSTRING::from("Page.getNavigationHistory"),
                &HSTRING::from("{}"),
                &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |r, json| {
                    if r.is_ok() {
                        q.push(Event::Trail(id, json));
                    }
                    Ok(())
                })),
            )
        })),
        &mut token,
    )?;
    on!(
        add_DocumentTitleChanged,
        DocumentTitleChangedEventHandler,
        Event::Changed(id)
    );
    let q = queue.clone();
    view.add_NavigationCompleted(
        &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
            let mut ok = BOOL(0);
            let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
            if let Some(args) = &args {
                let _ = args.IsSuccess(&mut ok);
                let _ = args.WebErrorStatus(&mut status);
            }
            q.push(Event::Loaded(id, ok.as_bool()));
            // переход стал загрузкой: WebView2 отдаёт «связь оборвана» (9) при ответе 200 —
            // своя страница ошибки закрыла бы страницу, с которой качают
            let mut http = 0i32;
            if let Some(a2) = args
                .as_ref()
                .and_then(|a| a.cast::<ICoreWebView2NavigationCompletedEventArgs2>().ok())
            {
                let _ = a2.HttpStatusCode(&mut http);
            }
            let download = status == COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
                && (200..300).contains(&http);
            if !ok.as_bool() && !download && crate::errors::shown(status) {
                let mut nav = 0u64;
                let target = args
                    .as_ref()
                    .filter(|a| a.NavigationId(&mut nav).is_ok())
                    .and_then(|_| {
                        let list = targets.borrow();
                        list.iter().find(|(n, _)| *n == nav).map(|(_, u)| u.clone())
                    })
                    .unwrap_or_default();
                q.push(Event::Failed(id, status, target, http));
            }
            Ok(())
        })),
        &mut token,
    )?;
    on!(
        add_ContainsFullScreenElementChanged,
        ContainsFullScreenElementChangedEventHandler,
        Event::Fullscreen(id)
    );
    on!(
        add_WindowCloseRequested,
        WindowCloseRequestedEventHandler,
        Event::CloseRequested(id)
    );
    if let Ok(v15) = view.cast::<ICoreWebView2_15>() {
        let q = queue.clone();
        v15.add_FaviconChanged(
            &FaviconChangedEventHandler::create(Box::new(move |_, _| {
                q.push(Event::Changed(id));
                Ok(())
            })),
            &mut token,
        )?;
    }
    if let Ok(v8) = view.cast::<ICoreWebView2_8>() {
        let q = queue.clone();
        v8.add_IsDocumentPlayingAudioChanged(
            &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |_, _| {
                q.push(Event::Changed(id));
                Ok(())
            })),
            &mut token,
        )?;
        let q = queue.clone();
        v8.add_IsMutedChanged(
            &IsMutedChangedEventHandler::create(Box::new(move |_, _| {
                q.push(Event::Changed(id));
                Ok(())
            })),
            &mut token,
        )?;
    }
    if let Ok(find) = view.cast::<ICoreWebView2_28>().and_then(|v| v.Find()) {
        let q = queue.clone();
        find.add_ActiveMatchIndexChanged(
            &FindActiveMatchIndexChangedEventHandler::create(Box::new(move |_, _| {
                q.push(Event::FindChanged(id));
                Ok(())
            })),
            &mut token,
        )?;
        let q = queue.clone();
        find.add_MatchCountChanged(
            &FindMatchCountChangedEventHandler::create(Box::new(move |_, _| {
                q.push(Event::FindChanged(id));
                Ok(())
            })),
            &mut token,
        )?;
    }
    let q = queue.clone();
    view.add_ProcessFailed(
        &ProcessFailedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                args.ProcessFailedKind(&mut kind)?;
                #[cfg(debug_assertions)]
                eprintln!("[vervalivo] вкладка {id}: процесс упал, вид {}", kind.0);
                if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                    q.push(Event::Crashed(id));
                } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE {
                    q.push(Event::Hung(id));
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    if let Ok(v4) = view.cast::<ICoreWebView2_4>() {
        let q = queue.clone();
        v4.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let deferral = args.GetDeferral()?;
                    q.push(Event::Download(id, args, deferral));
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    // показ экрана или вкладки: флаг `--auto-accept-this-tab-capture` выдал бы сайту его вкладку
    // молча, поэтому каждый захват сначала проходит своё окно (кроме своего скрипта звука)
    if let Ok(v27) = view.cast::<ICoreWebView2_27>() {
        let q = queue.clone();
        v27.add_ScreenCaptureStarting(
            &ScreenCaptureStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                match crate::permissions::Capture::new(id, args) {
                    Ok(ask) => q.push(Event::Capture(ask)),
                    Err(e) => eprintln!("[vervalivo] показ экрана: {e}"),
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    let q = queue.clone();
    view.add_PermissionRequested(
        &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            match crate::permissions::Ask::new(id, args) {
                Ok(ask) => q.push(Event::Permission(ask)),
                Err(e) => eprintln!("[vervalivo] разрешение: {e}"),
            }
            Ok(())
        })),
        &mut token,
    )?;
    let q = queue.clone();
    view.add_NewWindowRequested(
        &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            // Ctrl+щелчок — во вкладку за текущей, не переключаясь
            let m = mods();
            let deferral = args.GetDeferral()?;
            q.push(Event::NewWindow {
                opener: id,
                args,
                deferral,
                background: m.ctrl && !m.shift,
            });
            Ok(())
        })),
        &mut token,
    )?;
    Ok(())
}

/// Рамка страницы и рамки в ней: от них слушаем только скрипт видео.
unsafe fn wire_frame(id: u32, frame: &ICoreWebView2Frame, queue: &Rc<Queue>) {
    let mut token = 0i64;
    if let Ok(f2) = frame.cast::<ICoreWebView2Frame2>() {
        let q = queue.clone();
        let _ = f2.add_WebMessageReceived(
            &FrameWebMessageReceivedEventHandler::create(Box::new(move |frame, args| {
                let (Some(frame), Some(args)) = (frame, args) else {
                    return Ok(());
                };
                let mut json = PWSTR::null();
                args.WebMessageAsJson(&mut json)?;
                let json = take_pwstr(json);
                if crate::pip::parse(&json).is_some() {
                    q.push(Event::Pip(id, Some(frame), json));
                }
                Ok(())
            })),
            &mut token,
        );
    }
    if let Ok(f7) = frame.cast::<ICoreWebView2Frame7>() {
        let q = queue.clone();
        let _ = f7.add_FrameCreated(
            &FrameChildFrameCreatedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    wire_frame(id, &args.Frame()?, &q);
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

/// Ввод похож на адрес (не поиск): то же правило, что в адресной строке.
fn looks_like_address(text: &str) -> bool {
    !address::is_search(text)
}

unsafe fn source(view: &ICoreWebView2) -> String {
    let mut uri = PWSTR::null();
    if view.Source(&mut uri).is_err() {
        return String::new();
    }
    take_pwstr(uri)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Невидимое окно (не показывается) для страницы в тестах.
    fn hidden_window() -> HWND {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                windows::core::w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        }
    }

    /// Настоящий WebView2, окна не показываются: папку держит движок с другими параметрами —
    /// WebView2 отвечает `FOLDER_BUSY`, а мы видим, кто держит. Нужен установленный WebView2.
    #[test]
    #[ignore]
    fn other_arguments_in_the_same_profile() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
        }
        let dir = std::env::temp_dir().join(format!("vervalivo-busy-{}", std::process::id()));
        let data = dir.to_string_lossy().into_owned();
        let first = create_environment(&data, "--enable-features=ThrottleMainFrameTo60Hz")
            .expect("первое окружение");
        // движок запускается с первой страницей
        let page = create_controller_blocking(&first, hidden_window()).expect("страница");
        // окружение с другими параметрами создаётся, а страница в нём — уже нет
        let other = create_environment(
            &data,
            "--disable-features=CalculateNativeWinOcclusion --enable-features=ThrottleMainFrameTo60Hz",
        )
        .expect("второе окружение");
        let busy = create_controller(&other, hidden_window())
            .expect_err("с другими параметрами WebView2 в папку не пускает");
        assert!(folder_busy(&busy), "{busy}");
        let engines = crate::single::profile_engines(&dir);
        assert!(
            engines.iter().any(|e| e.parent == std::process::id()),
            "{engines:?}"
        );
        unsafe {
            let _ = page.Close();
        }
    }

    #[test]
    fn adblock_new_tab_ads_are_recognised() {
        let ad =
            "https://getadblock.com/ru/whats-new/?s=ipmnt&ipm-campaign-id=2026-12-23-ab-nt&bc=1";
        assert!(extension_ad(ad));
        assert!(!extension_ad(
            "https://getadblock.com/ru/premium/?s=other&ipm-campaign-id=1"
        ));
        assert!(!extension_ad("https://example.com/?s=ipmnt"));
        assert!(!extension_ad(
            "https://example.com/s=ipmnt&ipm-campaign-id=1"
        ));
    }

    #[test]
    fn only_extension_windows_are_taken_as_tabs() {
        // окно расширения (`chrome.tabs.create`) — так его показал WebView2 2026-11-30
        let ext = r#"{"targetInfo":{"attached":false,"browserContextId":"0","canAccessOpener":false,"pid":0,"targetId":"686474C2","title":"","type":"page","url":""}}"#;
        assert_eq!(extension_window(ext).as_deref(), Some("686474C2"));
        // панель Efirra в той же папке профиля и наши вкладки — подключены к своей программе
        let other_app = r#"{"targetInfo":{"attached":true,"browserContextId":"0","canAccessOpener":false,"pid":3672,"targetId":"41204574","title":"check","type":"page","url":"http://127.0.0.1:19611/check?src=dock"}}"#;
        assert_eq!(extension_window(other_app), None);
        let worker = r#"{"targetInfo":{"attached":false,"targetId":"3CEE07D3","type":"service_worker","url":"chrome-extension://x/bg.js"}}"#;
        assert_eq!(extension_window(worker), None);
        assert_eq!(extension_window("not json"), None);
    }
}

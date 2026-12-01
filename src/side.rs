//! Боковая панель перевода: своя страница `vervalivo://translate` справа от страницы.
//! Одна на всё приложение: переезжает в окно, где её открыли. Закрыли — уезжает,
//! прячется и засыпает (`MemoryUsageTargetLevel LOW`, `TrySuspend`), но страница жива:
//! история переводов остаётся в ней до закрытия Vervalivo.

use std::rc::Rc;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{Interface, Result as WinResult, HSTRING, PWSTR};
use windows::Win32::Foundation::HWND;

use crate::browser::{Event, Queue};
use crate::pages;

/// Ширина панели, точки.
pub const WIDTH: i32 = 380;
/// Шаг выезда, мс.
pub const STEP_MS: u32 = 10;
const SLIDE: Duration = Duration::from_millis(160);
pub const URL: &str = "vervalivo://translate/";

pub struct Side {
    pub controller: Option<ICoreWebView2Controller>,
    pub view: Option<ICoreWebView2>,
    /// Окно, в котором панель живёт.
    pub window: HWND,
    /// Куда едет: открыта или закрыта.
    pub open: bool,
    /// Сколько панели видно сейчас: 0 — спрятана, 1 — вся.
    pub shown: f32,
    from: f32,
    started: Instant,
    /// WebView2 создаётся: второй раз не создавать.
    pub creating: bool,
    /// Страница загрузилась и поздоровалась: ей можно писать.
    pub ready: bool,
    /// Что отдать странице, когда она будет готова.
    pub pending: Option<serde_json::Value>,
}

impl Side {
    pub fn new(window: HWND) -> Self {
        Self {
            controller: None,
            view: None,
            window,
            open: false,
            shown: 0.0,
            from: 0.0,
            started: Instant::now(),
            creating: false,
            ready: false,
            pending: None,
        }
    }

    /// Начать выезд (`open`) или уезд с того места, где панель сейчас.
    pub fn start(&mut self, open: bool) {
        self.open = open;
        self.from = self.shown;
        self.started = Instant::now();
    }

    /// Следующий шаг по времени. `false` — доехала.
    pub fn step(&mut self) -> bool {
        let t = self.started.elapsed().as_secs_f32() / SLIDE.as_secs_f32();
        let to = if self.open { 1.0 } else { 0.0 };
        self.shown = slide(self.from, to, t);
        t < 1.0
    }

    /// Занимает ли панель место в окне `window`: открыта или ещё уезжает.
    pub fn takes_room(&self, window: HWND) -> bool {
        self.window == window && (self.open || self.shown > 0.0)
    }
}

/// Плавно, с замедлением к концу: `t` — доля времени 0…1.
pub fn slide(from: f32, to: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powi(3);
    from + (to - from) * eased
}

/// WebView2 панели перевода.
pub unsafe fn setup(
    env: &ICoreWebView2Environment,
    controller: &ICoreWebView2Controller,
    queue: &Rc<Queue>,
) -> WinResult<ICoreWebView2> {
    own_view(env, controller, queue, URL, Event::SideMessage, || {
        Event::SideGone
    })
}

/// WebView2 для одной своей страницы (`url`): никуда не уходит, окон не открывает,
/// сообщения — только от неё (`message`), упал процесс — `gone`.
pub unsafe fn own_view(
    env: &ICoreWebView2Environment,
    controller: &ICoreWebView2Controller,
    queue: &Rc<Queue>,
    url: &'static str,
    message: impl Fn(String) -> Event + 'static,
    gone: impl Fn() -> Event + 'static,
) -> WinResult<ICoreWebView2> {
    if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
        // цвет панели, чтобы при открытии не мигало белым
        let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
            A: 255,
            R: 0x0e,
            G: 0x13,
            B: 0x22,
        });
    }
    let view = controller.CoreWebView2()?;
    let settings = view.Settings()?;
    settings.SetAreHostObjectsAllowed(false)?;
    settings.SetIsStatusBarEnabled(false)?;
    settings.SetIsZoomControlEnabled(false)?;
    settings.SetAreDevToolsEnabled(cfg!(debug_assertions))?;
    if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
        // F5 и прочее перезагрузили бы саму панель: клавиши браузера ловим сами
        s3.SetAreBrowserAcceleratorKeysEnabled(false)?;
    }
    let mut token = 0i64;
    // из панели никуда не уходим и окон не открываем: ссылки — через браузер
    view.add_NavigationStarting(
        &NavigationStartingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                if !take_pwstr(uri).starts_with(url) {
                    args.SetCancel(true)?;
                }
            }
            Ok(())
        })),
        &mut token,
    )?;
    view.add_NewWindowRequested(
        &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
            if let Some(args) = args {
                args.SetHandled(true)?;
            }
            Ok(())
        })),
        &mut token,
    )?;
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
            if !take_pwstr(src).starts_with(url) {
                return Ok(());
            }
            let mut json = PWSTR::null();
            args.WebMessageAsJson(&mut json)?;
            q.push(message(take_pwstr(json)));
            Ok(())
        })),
        &mut token,
    )?;
    let q = queue.clone();
    view.add_ProcessFailed(
        &ProcessFailedEventHandler::create(Box::new(move |_, _| {
            q.push(gone());
            Ok(())
        })),
        &mut token,
    )?;
    view.Navigate(&HSTRING::from(url))?;
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slides() {
        assert_eq!(slide(0.0, 1.0, 0.0), 0.0);
        assert_eq!(slide(0.0, 1.0, 1.0), 1.0);
        assert_eq!(slide(0.0, 1.0, 5.0), 1.0);
        assert_eq!(slide(1.0, 0.0, 1.0), 0.0);
        // быстро в начале, медленно в конце
        assert!(slide(0.0, 1.0, 0.5) > 0.8);
        // уезд с середины пути
        assert!((slide(0.4, 0.0, 0.0) - 0.4).abs() < 1e-6);
        let mut side = Side::new(HWND::default());
        assert!(!side.takes_room(HWND::default()));
        side.start(true);
        assert!(side.takes_room(HWND::default()));
        assert!(!side.takes_room(HWND(1 as _)));
    }
}

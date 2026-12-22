//! Мини-окно видео («картинка в картинке»). Само окно, крестик, паузу и полосу времени даёт движок; у него
//! есть «без звука», а громкости нет — её ползунок рисуем мы, своим окошком поверх. Он виден, пока мышь над
//! мини-окном, и меняет звук самого видео (`ui/video.js`).

use std::cell::Cell;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2Frame, ICoreWebView2Frame2,
};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW,
    MonitorFromPoint, PtInRect, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::browser::Event;

/// Как часто смотрим, где мини-окно и над ним ли мышь (только пока оно открыто).
pub const STEP_MS: u32 = 100;
/// Ползунок в точках при 100 %.
const WIDTH: i32 = 116;
const HEIGHT: i32 = 28;
const PAD: i32 = 12;

/// Скрипт страницы с подписью кнопки на языке Vervalivo. `button` — показывать ли её.
pub fn script(ru: bool, button: bool) -> String {
    let tip = if ru {
        "Открыть в мини-окне"
    } else {
        "Open in a mini window"
    };
    include_str!("../ui/video.js")
        .replace("BUTTON_ON", if button { "true" } else { "false" })
        .replace("TIP_TEXT", tip)
}

/// Кому говорить громкость: странице вкладки или рамке в ней (плеер с другого сайта).
pub enum Target {
    Page(ICoreWebView2),
    Frame(ICoreWebView2Frame),
}

impl Target {
    pub fn set_volume(&self, volume: f64) {
        let json = HSTRING::from(serde_json::json!({ "vzPipVolume": volume }).to_string());
        unsafe {
            let _ = match self {
                Self::Page(view) => view.PostWebMessageAsJson(&json),
                Self::Frame(frame) => frame
                    .cast::<ICoreWebView2Frame2>()
                    .and_then(|f| f.PostWebMessageAsJson(&json)),
            };
        }
    }
}

/// Что сказал скрипт страницы.
#[derive(Debug, PartialEq)]
pub enum Message {
    /// Видео в мини-окне: громкость 0…1 (без звука — 0) и только что ли нажали кнопку на видео.
    Open(f64, bool),
    /// Мини-окно закрылось; `true` — видео играет дальше, то есть нажали «вернуться во вкладку».
    Closed(bool),
}

/// Сообщение могла прислать и сама страница: берём только понятное и в пределах.
pub fn parse(json: &str) -> Option<Message> {
    if json.len() > 200 || !json.starts_with(r#"{"vzPip":"#) {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let m = &v["vzPip"];
    if m["open"].as_bool()? {
        let volume = m["volume"].as_f64().filter(|v| (0.0..=1.0).contains(v))?;
        Some(Message::Open(
            volume,
            m["button"].as_bool().unwrap_or(false),
        ))
    } else {
        Some(Message::Closed(m["back"].as_bool().unwrap_or(false)))
    }
}

pub struct Pip {
    pub tab: u32,
    pub target: Target,
    engine: u32,
    /// Мини-окно движка; сразу после открытия его ещё может не быть.
    window: Option<HWND>,
    /// Сколько шагов ждём его появления.
    waited: u32,
    bar: Option<HWND>,
    volume: f64,
    last: RECT,
    shown: bool,
    /// Мышь была над мини-окном на последних шагах (для «вернуться во вкладку»).
    hovered: u32,
    /// Страница сказала, что мини-окно закрывается: другого не ждём.
    closing: bool,
    /// Куда поставить мини-окно, когда появится: под кнопку, которую нажали.
    under: Option<POINT>,
}

thread_local! {
    /// Тянут ползунок.
    static DRAGGING: Cell<bool> = const { Cell::new(false) };
    static LEVEL: Cell<f64> = const { Cell::new(0.0) };
}

impl Pip {
    pub fn new(tab: u32, target: Target, engine: u32, volume: f64) -> Self {
        LEVEL.set(volume);
        Self {
            tab,
            target,
            engine,
            window: None,
            waited: 0,
            bar: None,
            volume,
            last: RECT::default(),
            shown: false,
            hovered: 0,
            closing: false,
            under: None,
        }
    }

    /// Нажали кнопку на видео: мини-окно — под неё, туда, где сейчас мышь.
    pub fn under_mouse(&mut self) {
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) }.is_ok() {
            self.under = Some(p);
        }
    }

    /// Та же вкладка: громкость сменилась или в мини-окно отдали другое видео.
    pub fn reopened(&mut self, target: Target, volume: f64) {
        self.target = target;
        self.closing = false;
        self.volume(volume);
    }

    pub fn closing(&mut self) {
        self.closing = true;
    }

    /// Громкость видео поменялась.
    pub fn volume(&mut self, volume: f64) {
        // пока тянут, отстающие ответы страницы ползунок не дёргают
        if DRAGGING.get() || (self.volume - volume).abs() < 0.001 {
            return;
        }
        self.volume = volume;
        LEVEL.set(volume);
        self.draw();
    }

    /// Человек сдвинул ползунок.
    pub fn slide(&mut self, volume: f64) {
        self.volume = volume;
        LEVEL.set(volume);
        self.target.set_volume(volume);
        self.draw();
    }

    /// Мини-окно закрыл человек кнопкой «вернуться во вкладку»: мышь только что была над окном (иначе
    /// его закрыл сайт) и не на крестике. По паузе крестик узнаётся не всегда: прямой поток он не
    /// останавливает.
    pub fn returned(&self) -> bool {
        let mut p = POINT::default();
        let mut k = 96;
        unsafe {
            let _ = GetCursorPos(&mut p);
            if let Some(w) = self.window {
                k = GetDpiForWindow(w).max(96) as i32;
            }
        }
        self.hovered > 0 && !on_cross(&self.last, p, k)
    }

    /// Шаг слежения. `false` — мини-окна больше нет.
    pub fn step(&mut self) -> bool {
        unsafe {
            // закрытое мини-окно движок бывает только прячет, а не уничтожает
            if self.window.is_some_and(|w| !IsWindowVisible(w).as_bool()) {
                // закрылось; сразу может открыться новое (другое видео той же вкладки)
                self.window = None;
                self.waited = 0;
                self.shown = false;
                if let Some(bar) = self.bar {
                    let _ = ShowWindow(bar, SW_HIDE);
                }
            }
            let window = match self.window {
                Some(w) => w,
                None if self.closing => return false,
                None => match find(self.engine) {
                    Some(w) => {
                        self.window = Some(w);
                        w
                    }
                    None => {
                        self.waited += 1;
                        return self.waited < 50;
                    }
                },
            };
            if let Some(at) = self.under.take() {
                put_under(window, at);
            }
            let mut r = RECT::default();
            let mut p = POINT::default();
            let _ = GetWindowRect(window, &mut r);
            let _ = GetCursorPos(&mut p);
            let inside = PtInRect(&r, p).as_bool();
            self.hovered = if inside {
                10
            } else {
                self.hovered.saturating_sub(1)
            };
            // двигают или тянут за край — ползунок не мешается, вернётся на новом месте
            let still = r == self.last;
            self.last = r;
            let show = DRAGGING.get() || (inside && still && !IsIconic(window).as_bool());
            if show != self.shown {
                self.shown = show;
                if show {
                    self.place(window, &r);
                } else if let Some(bar) = self.bar {
                    let _ = ShowWindow(bar, SW_HIDE);
                }
            }
            true
        }
    }

    unsafe fn place(&mut self, window: HWND, r: &RECT) {
        let k = GetDpiForWindow(window).max(96) as i32;
        let px = |v: i32| v * k / 96;
        if self.bar.is_none() {
            self.bar = create();
        }
        let Some(bar) = self.bar else { return };
        // слева от «без звука» движка, на той же строке
        let _ = SetWindowPos(
            bar,
            Some(HWND_TOPMOST),
            (r.right - px(48) - px(WIDTH)).max(r.left + px(4)),
            r.bottom - px(28) - px(HEIGHT) / 2,
            px(WIDTH),
            px(HEIGHT),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        self.draw();
    }

    fn draw(&self) {
        if let Some(bar) = self.bar {
            paint(bar, self.volume);
        }
    }
}

impl Drop for Pip {
    fn drop(&mut self) {
        DRAGGING.set(false);
        if let Some(bar) = self.bar {
            unsafe {
                let _ = DestroyWindow(bar);
            }
        }
    }
}

/// Поставить окно под точку, посередине, целиком на том же мониторе.
unsafe fn put_under(window: HWND, at: POINT) {
    let mut r = RECT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
    if GetWindowRect(window, &mut r).is_err() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return;
    }
    let gap = 26 * GetDpiForWindow(window).max(96) as i32 / 96;
    let (x, y) = below(at, gap, (r.right - r.left, r.bottom - r.top), &info.rcWork);
    let _ = SetWindowPos(
        window,
        None,
        x,
        y,
        0,
        0,
        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
    );
}

fn below(at: POINT, gap: i32, (w, h): (i32, i32), work: &RECT) -> (i32, i32) {
    (
        (at.x - w / 2).min(work.right - w).max(work.left),
        (at.y + gap).min(work.bottom - h).max(work.top),
    )
}

/// Крестик мини-окна — правый верхний угол.
fn on_cross(window: &RECT, p: POINT, dpi: i32) -> bool {
    p.x > window.right - 40 * dpi / 96 && p.y < window.top + 44 * dpi / 96
}

/// Мини-окно движка: его процесс, окно браузера поверх всех. Имя окна не смотрим: оно на языке Windows.
fn find(engine: u32) -> Option<HWND> {
    unsafe extern "system" fn each(window: HWND, out: LPARAM) -> windows::core::BOOL {
        let out = &mut *(out.0 as *mut (u32, Option<HWND>));
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let ex = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        if pid == out.0
            && ex & WS_EX_TOPMOST.0 != 0
            && style & WS_THICKFRAME.0 != 0
            && IsWindowVisible(window).as_bool()
        {
            let mut class = [0u16; 32];
            let n = GetClassNameW(window, &mut class).max(0) as usize;
            if String::from_utf16_lossy(&class[..n]) == "Chrome_WidgetWin_1" {
                out.1 = Some(window);
                return false.into();
            }
        }
        true.into()
    }
    let mut out = (engine, None);
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out.1
}

const CLASS: PCWSTR = w!("VervalivoPipVolume");

fn create() -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        // второй раз класс уже есть: это не ошибка
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            ..Default::default()
        });
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            CLASS,
            w!("Vervalivo"),
            WS_POPUP,
            0,
            0,
            WIDTH,
            HEIGHT,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()
    }
}

/// Громкость в точке `x` ползунка шириной `width`.
fn level_at(x: i32, width: i32) -> f64 {
    let pad = f64::from(PAD * width) / f64::from(WIDTH);
    ((f64::from(x) - pad) / (f64::from(width) - 2.0 * pad)).clamp(0.0, 1.0)
}

extern "system" fn proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let slide = || unsafe {
        let mut r = RECT::default();
        let _ = GetClientRect(window, &mut r);
        let x = (lparam.0 & 0xffff) as i16 as i32;
        crate::push(Event::PipSlide(level_at(x, r.right)));
    };
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            DRAGGING.set(true);
            unsafe { SetCapture(window) };
            slide();
            LRESULT(0)
        }
        WM_MOUSEMOVE if DRAGGING.get() => {
            slide();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            DRAGGING.set(false);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let step = f64::from((wparam.0 >> 16) as u16 as i16) / 120.0 * 0.05;
            crate::push(Event::PipSlide((LEVEL.get() + step).clamp(0.0, 1.0)));
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
}

/// Доля точки, закрытая фигурой: край размыт на одну точку.
fn edge(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// Расстояние от точки до отрезка (x0…x1, y) минус радиус: полоска со скруглёнными концами.
fn capsule(px: f32, py: f32, x0: f32, x1: f32, y: f32, radius: f32) -> f32 {
    let dx = px - px.clamp(x0, x1.max(x0));
    let dy = py - y;
    (dx * dx + dy * dy).sqrt() - radius
}

/// Нарисовать ползунок: тёмная подложка, дорожка, заполненная часть, кружок.
fn paint(window: HWND, volume: f64) {
    unsafe {
        let mut r = RECT::default();
        if GetClientRect(window, &mut r).is_err() || r.right <= 0 || r.bottom <= 0 {
            return;
        }
        let (width, height) = (r.right, r.bottom);
        let dc = CreateCompatibleDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        if let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            let pixels =
                std::slice::from_raw_parts_mut(bits as *mut u32, (width * height) as usize);
            let k = width as f32 / WIDTH as f32;
            let (h, mid) = (height as f32, height as f32 / 2.0);
            let (x0, x1) = (PAD as f32 * k, width as f32 - PAD as f32 * k);
            let knob = x0 + (x1 - x0) * volume as f32;
            for (i, pixel) in pixels.iter_mut().enumerate() {
                let px = (i as i32 % width) as f32 + 0.5;
                let py = (i as i32 / width) as f32 + 0.5;
                // (цвет, непрозрачность, фигура) снизу вверх
                let layers = [
                    (
                        0.05,
                        0.72,
                        capsule(px, py, mid, width as f32 - mid, mid, h / 2.0),
                    ),
                    (1.0, 0.35, capsule(px, py, x0, x1, mid, 1.5 * k)),
                    (1.0, 1.0, capsule(px, py, x0, knob, mid, 1.5 * k)),
                    (1.0, 1.0, capsule(px, py, knob, knob, mid, 6.0 * k)),
                ];
                let (mut color, mut alpha) = (0.0f32, 0.0f32);
                for (c, a, d) in layers {
                    let a = a * edge(d);
                    // цвет уже умножен на непрозрачность, как ждёт UpdateLayeredWindow
                    color = c * a + color * (1.0 - a);
                    alpha = a + alpha * (1.0 - a);
                }
                let c = (color * 255.0).round() as u32;
                *pixel = ((alpha * 255.0).round() as u32) << 24 | c << 16 | c << 8 | c;
            }
            let old = SelectObject(dc, bitmap.into());
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let size = SIZE {
                cx: width,
                cy: height,
            };
            let _ = UpdateLayeredWindow(
                window,
                None,
                None,
                Some(&size),
                Some(dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(dc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sane_messages_from_pages() {
        assert_eq!(
            parse(r#"{"vzPip":{"open":true,"volume":0.35}}"#),
            Some(Message::Open(0.35, false))
        );
        assert_eq!(
            parse(r#"{"vzPip":{"open":false,"back":true}}"#),
            Some(Message::Closed(true))
        );
        assert_eq!(
            parse(r#"{"vzPip":{"open":false}}"#),
            Some(Message::Closed(false))
        );
        for bad in [
            r#"{"vzPip":{"open":true,"volume":7}}"#,
            r#"{"vzPip":{"open":true}}"#,
            r#"{"vzPip":1}"#,
            r#"{"other":{"open":true,"volume":0.5}}"#,
            "not json",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn slider_ends_and_middle() {
        assert_eq!(level_at(0, WIDTH), 0.0);
        assert_eq!(level_at(PAD, WIDTH), 0.0);
        assert_eq!(level_at(WIDTH / 2, WIDTH), 0.5);
        assert_eq!(level_at(WIDTH, WIDTH), 1.0);
        // масштаб Windows 150 %
        assert_eq!(level_at(WIDTH * 3 / 4, WIDTH * 3 / 2), 0.5);
    }

    #[test]
    fn opens_under_the_button_and_on_screen() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let put = |x, y| below(POINT { x, y }, 26, (384, 216), &work);
        assert_eq!(put(800, 200), (608, 226));
        // у краёв — целиком на экране
        assert_eq!(put(5, 200), (0, 226));
        assert_eq!(put(1900, 1000), (1536, 824));
    }

    #[test]
    fn cross_is_not_the_way_back() {
        let r = RECT {
            left: 1512,
            top: 840,
            right: 1896,
            bottom: 1056,
        };
        assert!(on_cross(&r, POINT { x: 1872, y: 864 }, 96));
        assert!(!on_cross(&r, POINT { x: 1844, y: 864 }, 96));
        assert!(!on_cross(&r, POINT { x: 1872, y: 1028 }, 96));
    }

    #[test]
    fn script_is_filled_in() {
        let s = script(true, true);
        assert!(s.contains("Открыть в мини-окне") && s.contains("BUTTON = true"));
        assert!(script(false, false).contains("BUTTON = false"));
        assert!(!s.contains("TIP_TEXT") && !s.contains("BUTTON_ON"));
    }
}

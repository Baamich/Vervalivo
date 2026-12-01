//! Разрешения сайтов: свой вопрос в панели вместо окна WebView2, запомненное хранит
//! сам WebView2 в профиле (`SavesInProfile`), список и сброс — на странице настроек.

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    take_pwstr, GetNonDefaultPermissionSettingsCompletedHandler, SetPermissionStateCompletedHandler,
};
use windows::core::{Interface, Result as WinResult, HSTRING, PWSTR};

/// Вопрос сайта, на который ещё не ответили.
pub struct Ask {
    pub tab: u32,
    pub origin: String,
    pub kind: &'static str,
    args: ICoreWebView2PermissionRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

/// Ключи видов разрешений: по ним подписи в словарях страниц.
const KINDS: [(COREWEBVIEW2_PERMISSION_KIND, &str); 12] = [
    (COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, "mic"),
    (COREWEBVIEW2_PERMISSION_KIND_CAMERA, "camera"),
    (COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION, "location"),
    (COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS, "notifications"),
    (COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS, "sensors"),
    (COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ, "clipboard"),
    (
        COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS,
        "downloads",
    ),
    (COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE, "files"),
    (COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY, "autoplay"),
    (COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS, "fonts"),
    (
        COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES,
        "midi",
    ),
    (COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT, "windows"),
];

fn key(kind: COREWEBVIEW2_PERMISSION_KIND) -> &'static str {
    KINDS.iter().find(|k| k.0 == kind).map_or("other", |k| k.1)
}

fn kind(key: &str) -> Option<COREWEBVIEW2_PERMISSION_KIND> {
    KINDS.iter().find(|k| k.1 == key).map(|k| k.0)
}

/// `https://a.b:8080/путь` → `https://a.b:8080`.
pub fn origin(uri: &str) -> String {
    match uri.split_once("://") {
        Some((scheme, rest)) => {
            let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
            format!("{scheme}://{host}")
        }
        None => uri.to_string(),
    }
}

impl Ask {
    pub unsafe fn new(
        tab: u32,
        args: ICoreWebView2PermissionRequestedEventArgs,
    ) -> WinResult<Self> {
        let deferral = args.GetDeferral()?;
        let mut uri = PWSTR::null();
        args.Uri(&mut uri)?;
        let mut k = COREWEBVIEW2_PERMISSION_KIND::default();
        args.PermissionKind(&mut k)?;
        Ok(Self {
            tab,
            origin: origin(&take_pwstr(uri)),
            kind: key(k),
            args,
            deferral,
        })
    }

    /// Ответить. `remember` — WebView2 запомнит ответ для сайта в профиле.
    pub fn answer(self, allow: bool, remember: bool) {
        unsafe {
            if let Ok(a3) = self
                .args
                .cast::<ICoreWebView2PermissionRequestedEventArgs3>()
            {
                let _ = a3.SetSavesInProfile(remember);
            }
            let state = if allow {
                COREWEBVIEW2_PERMISSION_STATE_ALLOW
            } else {
                COREWEBVIEW2_PERMISSION_STATE_DENY
            };
            let _ = self.args.SetState(state);
            let _ = self.deferral.Complete();
        }
    }
}

unsafe fn profile(view: &ICoreWebView2) -> Option<ICoreWebView2Profile4> {
    view.cast::<ICoreWebView2_13>()
        .and_then(|v| v.Profile())
        .and_then(|p| p.cast::<ICoreWebView2Profile4>())
        .ok()
}

/// Запомненные разрешения: `done` получает список `{origin, kind, allow}`.
pub unsafe fn list(view: &ICoreWebView2, done: impl FnOnce(Vec<serde_json::Value>) + 'static) {
    let Some(profile) = profile(view) else {
        done(Vec::new());
        return;
    };
    let handler =
        GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |_, collection| {
            let mut out = Vec::new();
            if let Some(c) = collection {
                let mut count = 0u32;
                let _ = c.Count(&mut count);
                for i in 0..count {
                    let Ok(s) = c.GetValueAtIndex(i) else {
                        continue;
                    };
                    let mut origin = PWSTR::null();
                    let mut k = COREWEBVIEW2_PERMISSION_KIND::default();
                    let mut state = COREWEBVIEW2_PERMISSION_STATE::default();
                    if s.PermissionOrigin(&mut origin).is_err()
                        || s.PermissionKind(&mut k).is_err()
                        || s.PermissionState(&mut state).is_err()
                    {
                        continue;
                    }
                    out.push(serde_json::json!({
                        "origin": take_pwstr(origin),
                        "kind": key(k),
                        "allow": state == COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                    }));
                }
            }
            done(out);
            Ok(())
        }));
    let _ = profile.GetNonDefaultPermissionSettings(&handler);
}

/// Запретить сайту навсегда: запись в профиль прямо, а не только «запомнить ответ» на
/// вопрос — так запрет держится и для следующих вопросов того же вида.
pub unsafe fn block(view: &ICoreWebView2, origin: &str, kind_key: &str) {
    let (Some(profile), Some(k)) = (profile(view), kind(kind_key)) else {
        return;
    };
    let handler = SetPermissionStateCompletedHandler::create(Box::new(|_| Ok(())));
    let _ = profile.SetPermissionState(
        k,
        &HSTRING::from(origin),
        COREWEBVIEW2_PERMISSION_STATE_DENY,
        &handler,
    );
}

/// Сайту можно запускать звук без щелчка (как Chrome делает для сайтов, где человек уже
/// слушал звук).
pub unsafe fn allow_autoplay(view: &ICoreWebView2, origin: &str) {
    let Some(profile) = profile(view) else { return };
    let handler = SetPermissionStateCompletedHandler::create(Box::new(|_| Ok(())));
    let _ = profile.SetPermissionState(
        COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY,
        &HSTRING::from(origin),
        COREWEBVIEW2_PERMISSION_STATE_ALLOW,
        &handler,
    );
}

/// Забыть ответ: сайт спросит снова. `done` — когда профиль записал.
pub unsafe fn reset(
    view: &ICoreWebView2,
    origin: &str,
    kind_key: &str,
    done: impl FnOnce() + 'static,
) {
    let (Some(profile), Some(k)) = (profile(view), kind(kind_key)) else {
        return;
    };
    let handler = SetPermissionStateCompletedHandler::create(Box::new(move |_| {
        done();
        Ok(())
    }));
    let _ = profile.SetPermissionState(
        k,
        &HSTRING::from(origin),
        COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
        &handler,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_and_kinds() {
        assert_eq!(
            origin("https://meet.example.com:8443/a/b?c#d"),
            "https://meet.example.com:8443"
        );
        assert_eq!(origin("http://localhost"), "http://localhost");
        assert_eq!(key(COREWEBVIEW2_PERMISSION_KIND_CAMERA), "camera");
        assert_eq!(
            kind("notifications"),
            Some(COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS)
        );
        assert_eq!(kind("evil"), None);
    }
}

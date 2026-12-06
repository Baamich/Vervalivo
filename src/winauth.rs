//! «Это вы?» перед показом и копированием паролей. Windows Hello (PIN, отпечаток, лицо), если
//! он настроен, иначе пароль учётной записи Windows в её собственном окне (`CredUI`), проверка
//! `LogonUser`. Окна — системные: подделать их страница не может, пароль Windows Vervalivo
//! не хранит. Всё в своём потоке: окна Windows модальные и крутят свой цикл сообщений.

use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Security::Credentials::{
    CredUIPromptForWindowsCredentialsW, CredUnPackAuthenticationBufferW,
    CREDUIWIN_ENUMERATE_CURRENT_USER, CREDUI_INFOW, CRED_PACK_PROTECTED_CREDENTIALS,
};
use windows::Win32::Security::{LogonUserW, LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Ответ проверки окну-хозяину: `wparam` — код ниже.
pub const WM_AUTH: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 40;

pub const VERIFIED: usize = 1;
pub const CANCELLED: usize = 2;
/// У учётной записи Windows нет пароля: подтверждать нечем — свой пароль Vervalivo или ничего.
pub const NO_WINDOWS_PASSWORD: usize = 3;
pub const FAILED: usize = 4;

/// Спросить «это вы?» поверх окна `owner`; ответ — `WM_AUTH` окну `host`.
pub fn verify(owner: HWND, host: HWND, ru: bool) {
    let (owner, host) = (owner.0 as isize, host.0 as isize);
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let message = if ru {
            "Vervalivo: подтвердите, что это вы, чтобы показать или скопировать пароли"
        } else {
            "Vervalivo: confirm it's you to show or copy passwords"
        };
        let owner = HWND(owner as *mut _);
        let code = hello(owner, message).unwrap_or_else(|| windows_password(owner, message, ru));
        unsafe {
            let _ = PostMessageW(Some(HWND(host as *mut _)), WM_AUTH, WPARAM(code), LPARAM(0));
        }
    });
}

/// Windows Hello. `None` — не настроен (или недоступен): спросить пароль Windows.
fn hello(owner: HWND, message: &str) -> Option<usize> {
    use windows::Security::Credentials::UI::{
        UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
    };
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    let available = UserConsentVerifier::CheckAvailabilityAsync()
        .and_then(|op| op.join())
        .ok()?;
    if available != UserConsentVerifierAvailability::Available {
        return None;
    }
    let interop =
        windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>().ok()?;
    let op: windows_future::IAsyncOperation<UserConsentVerificationResult> = unsafe {
        interop
            .RequestVerificationForWindowAsync(owner, &HSTRING::from(message))
            .ok()?
    };
    Some(match op.join() {
        Ok(UserConsentVerificationResult::Verified) => VERIFIED,
        Ok(UserConsentVerificationResult::Canceled) => CANCELLED,
        _ => FAILED,
    })
}

/// Окно Windows «введите пароль этой учётной записи», проверка `LogonUser`.
fn windows_password(owner: HWND, message: &str, ru: bool) -> usize {
    let text = HSTRING::from(message);
    let caption = HSTRING::from(if ru {
        "Vervalivo — пароли"
    } else {
        "Vervalivo — passwords"
    });
    let info = CREDUI_INFOW {
        cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32,
        hwndParent: owner,
        pszMessageText: windows::core::PCWSTR(text.as_ptr()),
        pszCaptionText: windows::core::PCWSTR(caption.as_ptr()),
        ..Default::default()
    };
    let mut package = 0u32;
    let mut out: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut out_size = 0u32;
    let answer = unsafe {
        CredUIPromptForWindowsCredentialsW(
            Some(&info),
            0,
            &mut package,
            None,
            0,
            &mut out,
            &mut out_size,
            None,
            CREDUIWIN_ENUMERATE_CURRENT_USER,
        )
    };
    if answer != 0 || out.is_null() {
        // 1223 — «Отмена»
        return CANCELLED;
    }
    let mut user = vec![0u16; 514];
    let mut domain = vec![0u16; 338];
    let mut password = vec![0u16; 1024];
    let (mut ul, mut dl, mut pl) = (
        user.len() as u32,
        domain.len() as u32,
        password.len() as u32,
    );
    let unpacked = unsafe {
        CredUnPackAuthenticationBufferW(
            CRED_PACK_PROTECTED_CREDENTIALS,
            out,
            out_size,
            Some(PWSTR(user.as_mut_ptr())),
            &mut ul,
            Some(PWSTR(domain.as_mut_ptr())),
            Some(&mut dl),
            Some(PWSTR(password.as_mut_ptr())),
            &mut pl,
        )
    };
    unsafe {
        // буфер Windows с паролем — нулями, потом освободить
        std::ptr::write_bytes(out as *mut u8, 0, out_size as usize);
        CoTaskMemFree(Some(out as *const _));
    }
    let code = if unpacked.is_ok() {
        logon(&user, &domain, &password)
    } else {
        FAILED
    };
    for b in password.iter_mut() {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    code
}

/// Подходит ли пароль учётной записи. `NO_WINDOWS_PASSWORD` — пустой пароль, а Windows
/// отвечает «пустые пароли запрещены» (1327): пароля у учётной записи нет.
fn logon(user: &[u16], domain: &[u16], password: &[u16]) -> usize {
    let end = |s: &[u16]| s.iter().position(|c| *c == 0).unwrap_or(s.len());
    let mut user: Vec<u16> = user[..end(user)].to_vec();
    let mut domain: Vec<u16> = domain[..end(domain)].to_vec();
    // «ДОМЕН\имя» одним полем
    if domain.is_empty() {
        if let Some(i) = user.iter().position(|c| *c == u16::from(b'\\')) {
            domain = user[..i].to_vec();
            user = user[i + 1..].to_vec();
        }
    }
    let empty = end(password) == 0;
    user.push(0);
    domain.push(0);
    let mut token = HANDLE::default();
    let ok = unsafe {
        LogonUserW(
            windows::core::PCWSTR(user.as_ptr()),
            if domain.len() > 1 {
                windows::core::PCWSTR(domain.as_ptr())
            } else {
                windows::core::PCWSTR::null()
            },
            windows::core::PCWSTR(password.as_ptr()),
            LOGON32_LOGON_INTERACTIVE,
            LOGON32_PROVIDER_DEFAULT,
            &mut token,
        )
    };
    if ok.is_ok() {
        unsafe {
            let _ = CloseHandle(token);
        }
        return VERIFIED;
    }
    let error = unsafe { GetLastError() }.0;
    if empty && error == 1327 {
        NO_WINDOWS_PASSWORD
    } else {
        FAILED
    }
}

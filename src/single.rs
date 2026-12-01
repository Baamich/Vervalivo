//! Один экземпляр на папку данных: второй запуск отдаёт свои адреса первому и выходит.
//! Так работают ссылки из других программ, когда Vervalivo — браузер по умолчанию.

use std::path::Path;
use std::time::{Duration, Instant};

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, SendMessageTimeoutW, ASFW_ANY, SMTO_ABORTIFHUNG,
    WM_COPYDATA,
};

/// Метка наших сообщений WM_COPYDATA.
pub const MAGIC: usize = 0x565A_4F31;

fn hash(root: &Path) -> u64 {
    // FNV-1a: стабильно между запусками, в отличие от DefaultHasher
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in root.to_string_lossy().to_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub fn class_name(root: &Path) -> HSTRING {
    HSTRING::from(format!("VervalivoWindow-{:016x}", hash(root)))
}

/// Адреса из командной строки: флаги пропускаем, файлы — как `file:///`.
pub fn targets(args: impl Iterator<Item = String>) -> Vec<String> {
    args.filter(|a| !a.starts_with("--") && !a.trim().is_empty())
        .map(|a| {
            let p = Path::new(&a);
            if p.is_absolute() && p.is_file() {
                format!("file:///{}", a.replace('\\', "/"))
            } else {
                a
            }
        })
        .collect()
}

pub fn encode(targets: &[String]) -> Vec<u16> {
    targets.join("\n").encode_utf16().collect()
}

pub fn decode(data: &[u16]) -> Vec<String> {
    String::from_utf16_lossy(data)
        .split('\n')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Перезапуск после падения WebView2: старый экземпляр ещё закрывается — ждём, пока он
/// отпустит мьютекс (до 10 с), иначе адреса уйдут умирающему.
pub fn wait_free(root: &Path) {
    let name = HSTRING::from(format!("Local\\Vervalivo-{:016x}", hash(root)));
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        let Ok(mutex) = (unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) }) else {
            return;
        };
        unsafe {
            let _ = CloseHandle(mutex);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Открыт ли экземпляр с этой папкой данных.
pub fn running(root: &Path) -> bool {
    let name = HSTRING::from(format!("Local\\Vervalivo-{:016x}", hash(root)));
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) } {
        Ok(mutex) => {
            unsafe {
                let _ = CloseHandle(mutex);
            }
            true
        }
        Err(_) => false,
    }
}

/// Уже запущен — передать ему адреса. `true` — передали, нам выходить.
pub fn forward(root: &Path, targets: &[String]) -> bool {
    let name = HSTRING::from(format!("Local\\Vervalivo-{:016x}", hash(root)));
    let class = class_name(root);
    let data = encode(targets);
    // первый экземпляр мог ещё не успеть создать окно, а закрывающийся окон уже не имеет и
    // ждёт свой процесс WebView2 — тогда ждём, пока он уйдёт, и запускаемся сами
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        // мьютекс держим до конца процесса: по нему следующие запуски видят, что мы есть
        let mutex = unsafe { CreateMutexW(None, false, &name) };
        let exists = mutex.is_ok() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if !exists {
            std::mem::forget(mutex);
            return false;
        }
        if let Ok(mutex) = mutex {
            unsafe {
                let _ = CloseHandle(mutex);
            }
        }
        if let Ok(window) = unsafe { FindWindowW(&class, PCWSTR::null()) } {
            let cds = COPYDATASTRUCT {
                dwData: MAGIC,
                cbData: (data.len() * 2) as u32,
                lpData: data.as_ptr() as *mut _,
            };
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let mut result = 0usize;
                let _ = SendMessageTimeoutW(
                    window,
                    WM_COPYDATA,
                    WPARAM(0),
                    LPARAM(&cds as *const _ as isize),
                    SMTO_ABORTIFHUNG,
                    5000,
                    Some(&mut result),
                );
            }
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // окна так и нет (первый завис или падает) — запускаемся сами
    std::mem::forget(unsafe { CreateMutexW(None, false, &name) });
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let t = vec!["https://пример.рф/".to_string(), "example.com".to_string()];
        assert_eq!(decode(&encode(&t)), t);
        assert!(decode(&encode(&[])).is_empty());
        let args = ["--flag", "example.com", " "].map(String::from);
        assert_eq!(targets(args.into_iter()), ["example.com"]);
        assert_ne!(
            class_name(Path::new("C:\\a")),
            class_name(Path::new("C:\\b"))
        );
        assert_eq!(
            class_name(Path::new("C:\\A")),
            class_name(Path::new("c:\\a"))
        );
    }
}

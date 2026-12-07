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

/// Процесс браузера WebView2 прошлого запуска ещё жив: он держит `EBWebView\lockfile` своей
/// папки открытым без общего доступа. Если запуститься сейчас, новые вкладки и панель
/// подключатся к нему, умирающему: страницы виснут, панель остаётся тёмной, а его процессы
/// без живого родителя Диспетчер задач показывает отдельно, как «Microsoft Edge WebView2».
/// Ждём, пока он уйдёт (обычно 1–5 с), но не дольше 9 с: второй запуск ждёт наше окно 10 с.
/// `true` — папку никто не держит.
pub fn wait_webview(data_dir: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    let lock = data_dir.join("EBWebView").join("lockfile");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(9) {
        // 32 — файл открыт другим процессом, 5 — он уже удаляется при закрытии
        let busy = match std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&lock)
        {
            Ok(_) => false,
            Err(e) => matches!(e.raw_os_error(), Some(32 | 5)),
        };
        if !busy {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Ждать, пока процесс закроется, не дольше `limit`. `true` — его больше нет.
pub fn wait_exit(pid: u32, limit: Duration) -> bool {
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    if pid == 0 {
        return false;
    }
    unsafe {
        // не открылся — процесса уже нет
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return true;
        };
        let done = WaitForSingleObject(process, limit.as_millis() as u32) == WAIT_OBJECT_0;
        let _ = CloseHandle(process);
        done
    }
}

/// Командная строка чужого процесса (`ProcessCommandLineInformation`), или `None`.
fn command_line(pid: u32) -> Option<String> {
    use windows::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows::Win32::Foundation::UNICODE_STRING;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut size = 0u32;
        let _ = NtQueryInformationProcess(
            process,
            ProcessCommandLineInformation,
            std::ptr::null_mut(),
            0,
            &mut size,
        );
        let mut buf = vec![0u64; (size as usize).div_ceil(8).max(4)];
        let status = NtQueryInformationProcess(
            process,
            ProcessCommandLineInformation,
            buf.as_mut_ptr() as *mut _,
            (buf.len() * 8) as u32,
            &mut size,
        );
        let _ = CloseHandle(process);
        if status.is_err() {
            return None;
        }
        let text = &*(buf.as_ptr() as *const UNICODE_STRING);
        let chars = std::slice::from_raw_parts(text.Buffer.0, usize::from(text.Length) / 2);
        Some(String::from_utf16_lossy(chars))
    }
}

/// Сторож падений WebView2 (`crashpad-handler`) переживает свой процесс браузера и висит до
/// перезагрузки — по одному с каждого запуска, в Диспетчере задач отдельной строкой «Microsoft
/// Edge WebView2». Завершаем только свои: папка профиля наша, а родителя уже нет (`all` — движок
/// этой папки закрыт: все её сторожа).
pub fn reap_crashpad(data_dir: &Path, all: bool) {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    // `--user-data-dir=C:\…\EBWebView` без кавычек, с пробелами в пути — весь аргумент в кавычках
    let dir = data_dir.join("EBWebView").to_string_lossy().to_lowercase();
    let ours = [
        format!("--user-data-dir={dir} "),
        format!("--user-data-dir={dir}\""),
    ];
    let mut list = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
                list.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    for (pid, parent, name) in &list {
        // `all`: движка на этой папке нет — его сторожа лишние, чей бы номер ни носил родитель
        // (номер ушедшего процесса Windows отдаёт новым, и «родитель жив» обманывает)
        if name != "msedgewebview2.exe" || (!all && list.iter().any(|(p, _, _)| p == parent)) {
            continue;
        }
        let Some(line) = command_line(*pid).map(|l| l.to_lowercase()) else {
            continue;
        };
        if line.contains("--type=crashpad-handler") && ours.iter().any(|o| line.contains(o)) {
            unsafe {
                if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, *pid) {
                    let _ = TerminateProcess(process, 0);
                    let _ = CloseHandle(process);
                }
            }
        }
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

    /// Уборка сторожей падений на настоящей папке: `VERVALIVO_REAP` — папка `Profile`.
    #[test]
    #[ignore]
    fn reaps_orphaned_crashpad() {
        reap_crashpad(Path::new(&std::env::var("VERVALIVO_REAP").unwrap()), false);
    }

    #[test]
    fn waits_for_the_old_webview_to_let_go() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("vervalivo-lock-{}", std::process::id()));
        let lock = dir.join("EBWebView").join("lockfile");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        // файла нет — ждать нечего
        let start = Instant::now();
        assert!(wait_webview(&dir));
        assert!(start.elapsed() < Duration::from_millis(100));
        // файл держат без общего доступа, как процесс браузера WebView2, и отпускают через 0,4 с
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(&lock)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop(held);
        });
        let start = Instant::now();
        wait_webview(&dir);
        let waited = start.elapsed();
        release.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(waited >= Duration::from_millis(350), "{waited:?}");
        assert!(waited < Duration::from_secs(3), "{waited:?}");
    }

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

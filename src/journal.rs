//! Журнал запуска и выхода: `vervalivo.log` в папке данных. Только то, что объясняет «не
//! открылась» и «не закрылась»: версия, номера процессов, кто держит папку профиля, ошибки
//! WebView2, сколько шёл выход. Адресов, вкладок и других данных о человеке здесь нет. Больше
//! 256 КБ — прежний уходит в `vervalivo.old.log`, так журнал не растёт.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const LIMIT: u64 = 256 * 1024;

static PATH: OnceLock<PathBuf> = OnceLock::new();

/// Писать в журнал этой папки данных (до неё строки не пишутся).
pub fn init(root: &Path) {
    let path = root.join("vervalivo.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT) {
        let _ = std::fs::rename(&path, root.join("vervalivo.old.log"));
    }
    let _ = PATH.set(path);
}

/// Паника — в журнал: только место в коде, без текста (в нём бывают куски адресов и заголовков).
pub fn log_panics() {
    std::panic::set_hook(Box::new(|info| {
        if let Some(at) = info.location() {
            line(&format!(
                "паника: {}:{}:{}",
                at.file(),
                at.line(),
                at.column()
            ));
        }
        eprintln!("[vervalivo] {info}");
    }));
}

/// Строка журнала: время, номер процесса, текст. Ошибки записи не важны.
pub fn line(text: &str) {
    let Some(path) = PATH.get() else { return };
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [{}] {text}\r\n",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds,
        std::process::id()
    );
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_lines_and_rotates() {
        let dir = std::env::temp_dir().join(format!("vervalivo-journal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // большой прошлый журнал уходит в .old
        std::fs::write(dir.join("vervalivo.log"), vec![b'x'; LIMIT as usize + 1]).unwrap();
        init(&dir);
        line("запуск");
        let text = std::fs::read_to_string(dir.join("vervalivo.log")).unwrap();
        let old = std::fs::metadata(dir.join("vervalivo.old.log"))
            .unwrap()
            .len();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            text.ends_with(&format!("[{}] запуск\r\n", std::process::id())),
            "{text}"
        );
        assert_eq!(old, LIMIT + 1);
    }
}

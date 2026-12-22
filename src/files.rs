//! Файлы данных (настройки, сессия, пароли…): читаем терпеливо, пишем так, чтобы сбой не оставил
//! пустой или наполовину записанный файл.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// Содержимое файла. `Ok(None)` — файла нет. Файл бывает занят на миг (антивирус, копирование):
/// пробуем ещё, прежде чем считать его потерянным.
pub fn read(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    flush();
    let mut tries = 0;
    loop {
        match std::fs::read(path) {
            Ok(data) => return Ok(Some(data)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if tries >= 5 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(60));
            }
        }
    }
}

/// Файлы, которые есть, но не прочитались: перед записью поверх `write` отложит их в сторону.
static SUSPECT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Файл не прочитался или повреждён. Сразу не трогаем: он мог быть просто занят и в следующий
/// запуск прочитается. Но следующая запись положила бы поверх него значения по умолчанию.
pub fn suspect(path: &Path) {
    let mut list = SUSPECT.lock().unwrap_or_else(|e| e.into_inner());
    if !list.iter().any(|p| p == path) {
        list.push(path.to_path_buf());
    }
}

/// JSON из файла. `None` — файла нет или он не читается (`suspect`).
pub fn read_json(path: &Path) -> Option<serde_json::Value> {
    let data = match read(path) {
        Ok(data) => data?,
        Err(e) => {
            eprintln!("[vervalivo] {} не читается: {e}", path.display());
            suspect(path);
            return None;
        }
    };
    let parsed = serde_json::from_slice(&data).ok();
    if parsed.is_none() && !data.is_empty() {
        eprintln!("[vervalivo] {} повреждён", path.display());
        suspect(path);
    }
    parsed
}

/// Непрочитанный файл — рядом под именем `<имя>.lost-<время>`: его ещё можно спасти.
pub fn keep(path: &Path) -> Option<PathBuf> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let name = path.file_name()?.to_string_lossy().into_owned();
    let aside = path.with_file_name(format!("{name}.lost-{stamp}"));
    std::fs::rename(path, &aside)
        .or_else(|_| std::fs::copy(path, &aside).map(|_| ()))
        .ok()
        .map(|()| aside)
}

/// Очередь записи: номер следующей, последняя записанная у каждого файла, сколько ещё не на диске.
struct Queue {
    next: u64,
    done: Vec<(PathBuf, u64)>,
    pending: usize,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    next: 1,
    done: Vec::new(),
    pending: 0,
});
static EMPTY: Condvar = Condvar::new();
/// Пишет кто-то один.
static DISK: Mutex<()> = Mutex::new(());

fn queue() -> std::sync::MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner())
}

fn number() -> u64 {
    let mut q = queue();
    q.next += 1;
    q.next
}

/// Записать сейчас и дождаться диска.
pub fn write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    store(number(), path, data)
}

/// Записать в своём потоке: окно не ждёт диск (антивирус держал запись до 190 мс, 2026-12-22).
/// Перед выходом — `flush`.
pub fn write_later(path: &Path, data: String) {
    let (number, path) = (number(), path.to_path_buf());
    queue().pending += 1;
    std::thread::spawn(move || {
        if let Err(e) = store(number, &path, data.as_bytes()) {
            eprintln!("[vervalivo] {} не сохранился: {e}", path.display());
        }
        queue().pending -= 1;
        EMPTY.notify_all();
    });
}

/// Дождаться отложенных записей, не дольше 5 с.
pub fn flush() {
    let _ = EMPTY.wait_timeout_while(queue(), Duration::from_secs(5), |q| q.pending > 0);
}

/// Во временный файл, на диск, подменить: выключили питание посреди записи — цел прежний файл или
/// новый, но не пустой. Опоздавшая запись новую не затирает.
fn store(number: u64, path: &Path, data: &[u8]) -> std::io::Result<()> {
    let _one = DISK.lock().unwrap_or_else(|e| e.into_inner());
    if queue().done.iter().any(|(p, n)| p == path && *n > number) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    {
        let mut list = SUSPECT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = list.iter().position(|p| p == path) {
            list.swap_remove(i);
            keep(path);
        }
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let temp = path.with_file_name(name);
    let mut file = std::fs::File::create(&temp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temp, path)?;
    let mut q = queue();
    q.done.retain(|(p, _)| p != path);
    q.done.push((path.to_path_buf(), number));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_write_does_not_win() {
        let dir = std::env::temp_dir().join(format!("vervalivo-later-{}", std::process::id()));
        let path = dir.join("session.json");
        let (old, new) = (number(), number());
        store(new, &path, b"new").unwrap();
        store(old, &path, b"old").unwrap();
        assert_eq!(read(&path).unwrap().unwrap(), b"new");
        for i in 0..20 {
            write_later(&path, format!("{i}"));
        }
        // чтение ждёт отложенных записей и видит последнюю
        assert_eq!(read(&path).unwrap().unwrap(), b"19");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("vervalivo-files-{}", std::process::id()));
        let path = dir.join("settings.json");
        assert_eq!(read_json(&path), None);
        write(&path, br#"{"a":1}"#).unwrap();
        assert_eq!(read_json(&path), Some(serde_json::json!({ "a": 1 })));
        // повреждённый — в сторону, а не под нож следующей записи
        std::fs::write(&path, "{\"a\":").unwrap();
        assert_eq!(read_json(&path), None);
        assert!(path.exists());
        write(&path, b"{}").unwrap();
        assert_eq!(read_json(&path), Some(serde_json::json!({})));
        let kept: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.lost-")
            })
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(kept[0].path()).unwrap(), b"{\"a\":");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

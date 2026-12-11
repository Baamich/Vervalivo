//! Один экземпляр на папку данных (Linux и macOS): первый запуск слушает сокет
//! `<папка>/vervalivo.sock`, второй отдаёт ему свои адреса и выходит. На macOS ссылки из других
//! программ ещё приходят событием `Opened` (Apple Events) — это в `mod.rs`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn socket(root: &Path) -> PathBuf {
    root.join("vervalivo.sock")
}

/// Уже запущен — отдать адреса (пустой список — «открой окно») и вернуть `true`.
pub fn forward(root: &Path, targets: &[String]) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket(root)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut text = String::new();
    for t in targets {
        // адрес в одну строку: перевод строки в нём был бы вторым адресом
        text.push_str(&t.replace(['\n', '\r'], ""));
        text.push('\n');
    }
    text.push_str("\u{1}end\n");
    stream.write_all(text.as_bytes()).is_ok()
}

/// Слушать вторые запуски: каждый — `on_open(адреса)` из своего потока.
pub fn listen(root: &Path, on_open: impl Fn(Vec<String>) + Send + 'static) {
    let path = socket(root);
    // сокет остался от упавшего запуска (никто не ответил в `forward`) — убрать
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[vervalivo] второй запуск не найдёт этот: {e}");
            return;
        }
    };
    // только этот пользователь
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut urls = Vec::new();
            for line in BufReader::new(stream)
                .lines()
                .map_while(Result::ok)
                .take(64)
            {
                if line == "\u{1}end" {
                    break;
                }
                if !line.is_empty() && line.len() <= 64 * 1024 {
                    urls.push(line);
                }
            }
            on_open(urls);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_launch_hands_over_its_links() {
        let dir = std::env::temp_dir().join(format!("vz-single-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!forward(&dir, &[]));
        let (tx, rx) = std::sync::mpsc::channel();
        listen(&dir, move |urls| {
            let _ = tx.send(urls);
        });
        assert!(forward(&dir, &["https://a.b/\nx".into(), "c".into()]));
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, vec!["https://a.b/x".to_string(), "c".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

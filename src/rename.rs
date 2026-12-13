//! Переезд со старого имени Vzorra (до 2026-11-30): папка данных, адреса своих страниц
//! в сохранённых списках и регистрация браузера в Windows. Делается один раз, тихо, при запуске;
//! не вышло — работаем со старой папкой, ничего не теряется.

use std::path::{Path, PathBuf};

use windows::core::HSTRING;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    KEY_READ, RRF_RT_REG_SZ,
};

const OLD_DIR: &str = "Vzorra";
const NEW_DIR: &str = "Vervalivo";
const OLD_PREFIX: &str = "vzorra://";
/// Файлы со списками адресов: сессия, плитки, пространства, настройки (домашняя страница).
const SAVED: [&str; 4] = ["session.json", "tiles.json", "spaces.json", "settings.json"];
/// Ветки старой регистрации под HKCU. Значение `Vzorra` в `RegisteredApplications` — отдельно.
const OLD_KEYS: [&str; 2] = [
    r"Software\Clients\StartMenuInternet\Vzorra",
    r"Software\Vzorra",
];
/// Старые классы ссылок и файлов. Если Vzorra был выбран браузером по умолчанию, выбор Windows
/// хранит по этому имени и сменить его программе не даёт: тогда класс остаётся и ведёт на новый exe.
const OLD_CLASSES: [(&str, &str); 2] = [
    ("VzorraURL", "Vervalivo URL"),
    ("VzorraHTML", "Vervalivo HTML Document"),
];
/// Где Windows хранит выбор «открывать этим» для ссылок и файлов.
const CHOICES: [&str; 7] = [
    r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoice",
    r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.htm\UserChoice",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.html\UserChoice",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.xhtml\UserChoice",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.svg\UserChoice",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf\UserChoice",
];

/// Папка данных в `local` (`%LOCALAPPDATA%`). Старая папка переезжает под новое имя;
/// занята (старый браузер ещё открыт) — остаёмся в ней до следующего раза.
pub fn data_dir(local: &Path) -> PathBuf {
    let new = local.join(NEW_DIR);
    let old = local.join(OLD_DIR);
    if new.exists() || !old.is_dir() {
        return new;
    }
    match std::fs::rename(&old, &new) {
        Ok(()) => {
            fix_saved(&new);
            new
        }
        Err(e) => {
            eprintln!("[vervalivo] папка данных не переехала ({e}), пока работаю со старой");
            old
        }
    }
}

/// `vzorra://…` в сохранённых списках — теперь `vervalivo://…`. Профили лежат вложенными папками.
fn fix_saved(dir: &Path) {
    let Ok(list) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in list.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            // папки WebView2 и расширений не наши списки
            if name != "Profile" && name != "Extensions" {
                fix_saved(&path);
            }
        } else if SAVED.iter().any(|s| name == *s) {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let fixed = replace_prefix(&text);
                if fixed != text {
                    let _ = std::fs::write(&path, fixed);
                }
            }
        }
    }
}

/// Тот же путь в старой папке данных (`%LOCALAPPDATA%\Vzorra\…`), если путь — в новой.
pub fn old_path(path: &Path) -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let rest = path.strip_prefix(local.join(NEW_DIR)).ok()?;
    Some(local.join(OLD_DIR).join(rest))
}

fn replace_prefix(text: &str) -> String {
    text.replace(OLD_PREFIX, crate::pages::PREFIX)
}

fn key_exists(path: &str) -> bool {
    let mut key = HKEY::default();
    let ok = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(path),
            None,
            KEY_READ,
            &mut key,
        )
    }
    .is_ok();
    if ok {
        let _ = unsafe { windows::Win32::System::Registry::RegCloseKey(key) };
    }
    ok
}

/// Строка из HKCU (до 1024 знаков), или `None`.
pub fn read_text(path: &str, name: &str) -> Option<String> {
    let (key, name) = (HSTRING::from(path), HSTRING::from(name));
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Старые классы, которые Windows держит выбранными по умолчанию для ссылок или файлов.
fn chosen_old_classes() -> Vec<&'static str> {
    let chosen: Vec<String> = CHOICES
        .iter()
        .filter_map(|path| read_text(path, "ProgId"))
        .collect();
    OLD_CLASSES
        .iter()
        .map(|(class, _)| *class)
        .filter(|class| chosen.iter().any(|c| c.eq_ignore_ascii_case(class)))
        .collect()
}

/// Старый класс ведёт на этот exe: ссылки, открытые «браузером по умолчанию», идут сюда.
fn write_old_class(class: &str, name: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.display().to_string();
    let root = format!(r"Software\Classes\{class}");
    let mut values = vec![
        (root.clone(), String::new(), name.to_string()),
        (
            format!(r"{root}\DefaultIcon"),
            String::new(),
            format!("{exe},0"),
        ),
        (
            format!(r"{root}\shell\open\command"),
            String::new(),
            format!("\"{exe}\" \"%1\""),
        ),
    ];
    if class.ends_with("URL") {
        values.push((root, "URL Protocol".to_string(), String::new()));
    }
    for (path, value_name, value) in values {
        unsafe { crate::default::write(&path, &value_name, &value) }
            .map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(())
}

/// Старая регистрация браузера и ключ для Efirra указывали на старый exe: убираем их, а если браузер
/// был зарегистрирован — регистрируем этот exe под новым именем, без окна параметров. Старые классы
/// ссылок, выбранные в Windows по умолчанию, остаются и при каждом запуске ведут на этот exe: выбор
/// браузера по умолчанию Windows программам менять не даёт, а без класса ссылки бы не открывались.
pub fn registration() {
    let was_registered = key_exists(OLD_KEYS[0]);
    let chosen = chosen_old_classes();
    for (class, name) in OLD_CLASSES {
        let key = format!(r"Software\Classes\{class}");
        if chosen.contains(&class) {
            if let Err(e) = write_old_class(class, name) {
                eprintln!("[vervalivo] старый класс {class}: {e}");
            }
        } else if key_exists(&key) {
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key.as_str()));
                let _ = windows::Win32::System::Registry::RegDeleteKeyW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(key.as_str()),
                );
            }
        }
    }
    if !OLD_KEYS.iter().any(|k| key_exists(k)) {
        return;
    }
    unsafe {
        for key in OLD_KEYS {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key));
            let _ = windows::Win32::System::Registry::RegDeleteKeyW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
            );
        }
        let _ = RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(r"Software\RegisteredApplications"),
            &HSTRING::from(OLD_DIR),
        );
    }
    if was_registered {
        if let Err(e) = crate::default::write_all() {
            eprintln!("[vervalivo] регистрация под новым именем: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_data_moves_and_old_pages_get_the_new_scheme() {
        let local = std::env::temp_dir().join(format!("vervalivo-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&local);
        let old = local.join(OLD_DIR);
        std::fs::create_dir_all(old.join("profiles").join("Дом")).unwrap();
        std::fs::create_dir_all(old.join("Profile")).unwrap();
        std::fs::write(
            old.join("session.json"),
            r#"{"tabs":[{"url":"vzorra://welcome/"},{"url":"https://vzorra.example/"}]}"#,
        )
        .unwrap();
        std::fs::write(
            old.join("profiles").join("Дом").join("tiles.json"),
            r#"[{"url":"vzorra://history"}]"#,
        )
        .unwrap();
        // чужие файлы WebView2 не трогаем
        std::fs::write(old.join("Profile").join("session.json"), "vzorra://x").unwrap();

        let dir = data_dir(&local);
        assert_eq!(dir, local.join(NEW_DIR));
        assert!(!old.exists());
        let session = std::fs::read_to_string(dir.join("session.json")).unwrap();
        assert!(session.contains("vervalivo://welcome/"));
        // только наша схема, не любое «vzorra» в адресе
        assert!(session.contains("https://vzorra.example/"));
        let tiles =
            std::fs::read_to_string(dir.join("profiles").join("Дом").join("tiles.json")).unwrap();
        assert!(tiles.contains("vervalivo://history"));
        assert_eq!(
            std::fs::read_to_string(dir.join("Profile").join("session.json")).unwrap(),
            "vzorra://x"
        );
        // второй запуск: новая папка уже есть, ничего не делаем
        assert_eq!(data_dir(&local), local.join(NEW_DIR));
        let _ = std::fs::remove_dir_all(&local);
    }
}

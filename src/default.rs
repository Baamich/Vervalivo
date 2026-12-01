//! Браузер по умолчанию: регистрация в Windows (только своя ветка реестра пользователя)
//! и переход в «Приложения по умолчанию». Выбрать за человека Windows 10 не даёт, и правильно.
//! Пишет в реестр только по кнопке в настройках.

use std::path::Path;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Shell::{SHChangeNotify, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const APP: &str = r"Software\Clients\StartMenuInternet\Vervalivo";

/// Что пишем: (ветка под HKCU, имя значения — пусто для «по умолчанию», значение).
pub fn entries(exe: &Path) -> Vec<(String, String, String)> {
    let exe = exe.display().to_string();
    let open = format!("\"{exe}\" \"%1\"");
    let icon = format!("{exe},0");
    let caps = format!(r"{APP}\Capabilities");
    let mut e = vec![
        (APP.to_string(), String::new(), "Vervalivo".to_string()),
        (format!(r"{APP}\DefaultIcon"), String::new(), icon.clone()),
        (
            format!(r"{APP}\shell\open\command"),
            String::new(),
            format!("\"{exe}\""),
        ),
        (caps.clone(), "ApplicationName".into(), "Vervalivo".into()),
        (
            caps.clone(),
            "ApplicationDescription".into(),
            "Vervalivo".into(),
        ),
        (caps.clone(), "ApplicationIcon".into(), icon.clone()),
        (
            format!(r"{caps}\StartMenu"),
            "StartMenuInternet".into(),
            "Vervalivo".into(),
        ),
        (
            r"Software\RegisteredApplications".into(),
            "Vervalivo".into(),
            caps.clone(),
        ),
    ];
    for scheme in ["http", "https"] {
        e.push((
            format!(r"{caps}\URLAssociations"),
            scheme.into(),
            "VervalivoURL".into(),
        ));
    }
    for ext in [".htm", ".html", ".xhtml", ".svg", ".pdf"] {
        e.push((
            format!(r"{caps}\FileAssociations"),
            ext.into(),
            "VervalivoHTML".into(),
        ));
    }
    for (class, name) in [
        ("VervalivoURL", "Vervalivo URL"),
        ("VervalivoHTML", "Vervalivo HTML Document"),
    ] {
        let root = format!(r"Software\Classes\{class}");
        e.push((root.clone(), String::new(), name.into()));
        e.push((format!(r"{root}\DefaultIcon"), String::new(), icon.clone()));
        e.push((
            format!(r"{root}\shell\open\command"),
            String::new(),
            open.clone(),
        ));
        if class == "VervalivoURL" {
            e.push((root.clone(), "URL Protocol".into(), String::new()));
        }
    }
    e
}

pub unsafe fn write(path: &str, name: &str, value: &str) -> windows::core::Result<()> {
    let mut key = HKEY::default();
    RegCreateKeyExW(
        HKEY_CURRENT_USER,
        &HSTRING::from(path),
        None,
        PCWSTR::null(),
        REG_OPTION_NON_VOLATILE,
        KEY_WRITE,
        None,
        &mut key,
        None,
    )
    .ok()?;
    let data: Vec<u8> = value
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    let name = HSTRING::from(name);
    let result = RegSetValueExW(
        key,
        if name.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(name.as_ptr())
        },
        None,
        REG_SZ,
        Some(&data),
    )
    .ok();
    let _ = RegCloseKey(key);
    result
}

/// Записать регистрацию этого exe, ничего не открывая.
pub fn write_all() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    unsafe {
        for (path, name, value) in entries(&exe) {
            write(&path, &name, &value).map_err(|e| format!("{path}: {e}"))?;
        }
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
    Ok(())
}

/// Зарегистрироваться и открыть выбор браузера в параметрах Windows.
pub fn register() -> Result<(), String> {
    write_all()?;
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:defaultapps"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_layout() {
        let e = entries(Path::new(r"C:\Program Files\Vervalivo\vervalivo.exe"));
        let find = |path: &str, name: &str| {
            e.iter()
                .find(|x| x.0 == path && x.1 == name)
                .map(|x| x.2.clone())
        };
        assert_eq!(
            find(r"Software\Classes\VervalivoURL\shell\open\command", "").as_deref(),
            Some(r#""C:\Program Files\Vervalivo\vervalivo.exe" "%1""#)
        );
        assert_eq!(
            find(r"Software\RegisteredApplications", "Vervalivo").as_deref(),
            Some(r"Software\Clients\StartMenuInternet\Vervalivo\Capabilities")
        );
        assert_eq!(
            find(
                r"Software\Clients\StartMenuInternet\Vervalivo\Capabilities\URLAssociations",
                "https"
            )
            .as_deref(),
            Some("VervalivoURL")
        );
        // всё только в своей ветке пользователя
        assert!(e.iter().all(|x| x.0.starts_with(r"Software\")));
    }
}

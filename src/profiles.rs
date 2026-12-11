//! Профили: «работа», «дом», другой человек. Каждый — своя папка данных в `Profiles/<имя>`
//! и свой экземпляр Vervalivo (`--profile=<имя>`): вкладки, история, пароли, расширения раздельно.
//! Основной профиль — сама папка данных.

use std::path::{Path, PathBuf};

const DIR: &str = "Profiles";

/// Имя из `--profile=<имя>`.
pub fn from_args(args: impl Iterator<Item = String>) -> Option<String> {
    args.filter_map(|a| a.strip_prefix("--profile=").map(str::to_string))
        .find_map(|n| safe(&n))
}

/// Имя, годное для папки: без путей и запрещённых знаков, до 40 знаков.
pub fn safe(name: &str) -> Option<String> {
    let name = name.trim();
    let bad = |c: char| {
        matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
    };
    let ok = !name.is_empty()
        && name.chars().count() <= 40
        && !name.chars().any(bad)
        && !name.starts_with('.')
        && !name.ends_with(['.', ' ']);
    ok.then(|| name.to_string())
}

/// Папка данных профиля.
pub fn root(base: &Path, name: Option<&str>) -> PathBuf {
    match name {
        Some(n) => base.join(DIR).join(n),
        None => base.to_path_buf(),
    }
}

/// Профили, кроме основного, по имени.
pub fn list(base: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(base.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| safe(&e.file_name().to_string_lossy()))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Удалить профиль со всеми данными. Открытый (свой процесс жив) не удаляем.
#[cfg(windows)]
pub fn remove(base: &Path, name: &str) -> bool {
    let Some(name) = safe(name) else { return false };
    let dir = root(base, Some(&name));
    if crate::single::running(&dir) {
        return false;
    }
    std::fs::remove_dir_all(dir).is_ok()
}

/// Открыть профиль: отдельный процесс (если уже открыт — он сам откроет новую вкладку).
pub fn launch(base: &Path, name: Option<&str>) -> bool {
    if let Some(n) = name {
        if std::fs::create_dir_all(root(base, Some(n))).is_err() {
            return false;
        }
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut cmd = std::process::Command::new(exe);
    if let Some(n) = name {
        cmd.arg(format!("--profile={n}"));
    }
    cmd.spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(safe("  Работа "), Some("Работа".into()));
        assert_eq!(safe("../x"), None);
        assert_eq!(safe("a:b"), None);
        assert_eq!(safe(""), None);
        assert_eq!(safe("."), None);
        assert_eq!(safe(&"я".repeat(41)), None);
        let args = ["vervalivo.exe", "--profile=Дом", "https://a.b/"].map(String::from);
        assert_eq!(from_args(args.into_iter()), Some("Дом".into()));
        let base = Path::new("V");
        assert_eq!(
            root(base, Some("Дом")),
            Path::new("V").join("Profiles").join("Дом")
        );
        assert_eq!(root(base, None), base);
    }
}

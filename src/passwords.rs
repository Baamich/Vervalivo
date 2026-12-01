//! Свои пароли: хранилище в `passwords.dat`, зашифровано DPAPI Windows (расшифрует только
//! эта учётная запись Windows на этом компьютере). Никуда не отправляется.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

/// Больше не храним.
const LIMIT: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub struct Login {
    pub id: u32,
    /// `https://site.ru` — без пути.
    pub origin: String,
    pub username: String,
    pub password: String,
    pub created: u64,
}

pub struct Passwords {
    list: Vec<Login>,
    next_id: u32,
    file: PathBuf,
    /// Сайты, где сохранять не предлагаем («Никогда»).
    never: Vec<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Начало адреса без пути: `https://a.b:8080/x` → `https://a.b:8080`.
pub fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then(|| format!("{scheme}://{}", host.to_ascii_lowercase()))
}

unsafe fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    let ok = if protect {
        CryptProtectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    } else {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    ok.ok()?;
    let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
    let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
    Some(bytes)
}

impl Passwords {
    pub fn load(dir: &Path) -> Self {
        let file = dir.join("passwords.dat");
        let mut me = Self {
            list: Vec::new(),
            next_id: 1,
            file,
            never: Vec::new(),
        };
        let Some(v) = std::fs::read(&me.file)
            .ok()
            .and_then(|raw| unsafe { dpapi(&raw, false) })
            .and_then(|plain| serde_json::from_slice::<Value>(&plain).ok())
        else {
            return me;
        };
        let s = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        for l in v["logins"].as_array().into_iter().flatten().take(LIMIT) {
            let login = Login {
                id: me.next_id,
                origin: s(l, "origin"),
                username: s(l, "username"),
                password: s(l, "password"),
                created: l["created"].as_u64().unwrap_or(0),
            };
            me.next_id += 1;
            me.list.push(login);
        }
        me.never = v["never"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect();
        me
    }

    fn save(&self) {
        let logins: Vec<_> = self
            .list
            .iter()
            .map(|l| {
                json!({
                    "origin": l.origin, "username": l.username, "password": l.password,
                    "created": l.created,
                })
            })
            .collect();
        let plain = json!({ "logins": logins, "never": self.never }).to_string();
        let Some(sealed) = (unsafe { dpapi(plain.as_bytes(), true) }) else {
            eprintln!("[vervalivo] пароли не зашифровались");
            return;
        };
        let temp = self.file.with_extension("dat.tmp");
        let ok = std::fs::write(&temp, sealed).and_then(|_| std::fs::rename(&temp, &self.file));
        if let Err(e) = ok {
            eprintln!("[vervalivo] пароли не сохранились: {e}");
        }
    }

    /// Учётные записи сайта.
    pub fn for_origin(&self, origin: &str) -> Vec<&Login> {
        self.list.iter().filter(|l| l.origin == origin).collect()
    }

    /// Стоит ли спрашивать «сохранить?»: такого пароля ещё нет и сайт не в «никогда».
    pub fn should_offer(&self, origin: &str, username: &str, password: &str) -> bool {
        !password.is_empty()
            && !self.never.iter().any(|n| n == origin)
            && !self
                .list
                .iter()
                .any(|l| l.origin == origin && l.username == username && l.password == password)
    }

    /// Сохранить; тот же сайт и имя — заменить пароль. Запись того же сайта без имени и с тем же
    /// паролем (раньше имя не ловилось) получает имя, а не остаётся рядом пустой.
    pub fn store(&mut self, origin: &str, username: &str, password: &str) {
        if let Some(l) = self
            .list
            .iter_mut()
            .find(|l| l.origin == origin && l.username == username)
        {
            l.password = password.to_string();
        } else if let Some(l) = self.list.iter_mut().find(|l| {
            !username.is_empty()
                && l.origin == origin
                && l.username.is_empty()
                && l.password == password
        }) {
            l.username = username.to_string();
        } else if self.list.len() < LIMIT {
            self.list.push(Login {
                id: self.next_id,
                origin: origin.to_string(),
                username: username.to_string(),
                password: password.to_string(),
                created: now(),
            });
            self.next_id += 1;
        }
        self.save();
    }

    pub fn never(&mut self, origin: &str) {
        if !self.never.iter().any(|n| n == origin) {
            self.never.push(origin.to_string());
            self.save();
        }
    }

    pub fn remove(&mut self, id: u32) {
        self.list.retain(|l| l.id != id);
        self.save();
    }

    pub fn get(&self, id: u32) -> Option<&Login> {
        self.list.iter().find(|l| l.id == id)
    }

    /// Список без паролей: для страницы `vervalivo://passwords`.
    pub fn summary(&self) -> Value {
        let mut list: Vec<_> = self.list.iter().collect();
        list.sort_by(|a, b| a.origin.cmp(&b.origin).then(a.username.cmp(&b.username)));
        Value::Array(
            list.into_iter()
                .map(|l| json!({ "id": l.id, "origin": l.origin, "username": l.username }))
                .collect(),
        )
    }

    /// CSV, который выгружают Chrome, Opera и Edge: `name,url,username,password,note`.
    /// Возвращает, сколько добавлено.
    pub fn import_csv(&mut self, text: &str) -> usize {
        let rows = parse_csv(text);
        let Some(head) = rows.first() else { return 0 };
        let col = |name: &str| {
            head.iter()
                .position(|h| h.trim().eq_ignore_ascii_case(name))
        };
        let (Some(url), Some(user), Some(pass)) = (col("url"), col("username"), col("password"))
        else {
            return 0;
        };
        let mut added = 0;
        for row in rows.iter().skip(1) {
            let get = |i: usize| row.get(i).map(String::as_str).unwrap_or_default();
            let Some(o) = origin(get(url)) else { continue };
            if get(pass).is_empty() || self.list.len() >= LIMIT {
                continue;
            }
            let exists = self
                .list
                .iter()
                .any(|l| l.origin == o && l.username == get(user) && l.password == get(pass));
            if !exists {
                self.list.push(Login {
                    id: self.next_id,
                    origin: o,
                    username: get(user).to_string(),
                    password: get(pass).to_string(),
                    created: now(),
                });
                self.next_id += 1;
                added += 1;
            }
        }
        if added > 0 {
            self.save();
        }
        added
    }
}

/// Выбрать файл CSV окном Windows.
pub fn pick_csv(owner: windows::Win32::Foundation::HWND) -> Option<std::path::PathBuf> {
    use windows::core::w;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
    };
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filter = [COMDLG_FILTERSPEC {
            pszName: w!("CSV"),
            pszSpec: w!("*.csv"),
        }];
        dialog.SetFileTypes(&filter).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(options | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)
            .ok()?;
        dialog.Show(Some(owner)).ok()?;
        let name = dialog
            .GetResult()
            .ok()?
            .GetDisplayName(SIGDN_FILESYSPATH)
            .ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        path.map(std::path::PathBuf::from)
    }
}

/// CSV с кавычками и переносами внутри кавычек.
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', true) => quoted = false,
            ('"', false) if field.is_empty() => quoted = true,
            (',', false) => row.push(std::mem::take(&mut field)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (c, _) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_round_trip() {
        let dir = std::env::temp_dir().join(format!("vervalivo-pw-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut p = Passwords::load(&dir);
        assert!(p.should_offer("https://a.ru", "u", "x"));
        p.store("https://a.ru", "u", "x");
        assert!(!p.should_offer("https://a.ru", "u", "x"));
        p.store("https://a.ru", "u", "y");
        assert_eq!(p.for_origin("https://a.ru").len(), 1);
        p.never("https://b.ru");
        assert!(!p.should_offer("https://b.ru", "u", "x"));
        // на диске — не открытым текстом
        let raw = std::fs::read(dir.join("passwords.dat")).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("https://a.ru"));
        // запись без имени получает имя при следующем входе, а не остаётся второй
        p.store("https://c.ru", "", "z");
        p.store("https://c.ru", "ivan", "z");
        assert_eq!(p.for_origin("https://c.ru").len(), 1);
        assert_eq!(p.for_origin("https://c.ru")[0].username, "ivan");
        let back = Passwords::load(&dir);
        assert_eq!(back.for_origin("https://a.ru")[0].password, "y");
        assert!(!back.should_offer("https://b.ru", "u", "x"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn csv_from_chrome() {
        let dir = std::env::temp_dir().join(format!("vervalivo-csv-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut p = Passwords::load(&dir);
        let csv = "name,url,username,password,note\r\n\
                   a.ru,https://a.ru/login,ivan,\"p,a\"\"ss\",\r\n\
                   bad,chrome://x,u,p,\r\n\
                   b,https://B.ru:8443/,,secret,\"много\nстрок\"\r\n";
        assert_eq!(p.import_csv(csv), 2);
        assert_eq!(p.for_origin("https://a.ru")[0].password, "p,a\"ss");
        assert_eq!(p.for_origin("https://b.ru:8443").len(), 1);
        assert_eq!(p.import_csv(csv), 0);
        assert_eq!(origin("ftp://x"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

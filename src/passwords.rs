//! Свои пароли: хранилище в `passwords.dat`, зашифровано DPAPI Windows (расшифрует только
//! эта учётная запись Windows на этом компьютере). Никуда не отправляется. В памяти каждый
//! пароль тоже зашифрован (`Secret`, `CryptProtectMemory`): открытым он живёт только на миг,
//! когда нужен, и временные копии, которые принадлежат нам, затираются нулями.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptProtectMemory, CryptUnprotectData, CryptUnprotectMemory,
    CRYPTPROTECTMEMORY_BLOCK_SIZE, CRYPTPROTECTMEMORY_SAME_PROCESS, CRYPTPROTECT_UI_FORBIDDEN,
    CRYPT_INTEGER_BLOB,
};

/// Больше не храним.
const LIMIT: usize = 5000;

/// Затереть байты нулями так, что компилятор эту запись не выбросит.
pub fn wipe_bytes(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Затереть строку и сделать пустой.
pub fn wipe(text: &mut String) {
    unsafe { wipe_bytes(text.as_mut_vec()) };
    text.clear();
}

/// Открытый текст пароля на время: затирается, когда больше не нужен.
pub struct Plain(String);

impl std::ops::Deref for Plain {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl Drop for Plain {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Пароль в памяти: зашифрован `CryptProtectMemory` ключом, который живёт только в этом
/// процессе. Дамп памяти или чтение её другой программой открытых паролей не покажет;
/// расшифровка — `reveal`, на время.
pub struct Secret {
    sealed: Vec<u8>,
    len: usize,
    /// `CryptProtectMemory` отказал — храним как есть (не терять же пароль).
    protected: bool,
}

impl Secret {
    pub fn new(text: &str) -> Self {
        let block = CRYPTPROTECTMEMORY_BLOCK_SIZE as usize;
        let len = text.len();
        let mut sealed = Vec::with_capacity(len.div_ceil(block).max(1) * block);
        sealed.extend_from_slice(text.as_bytes());
        sealed.resize(sealed.capacity(), 0);
        let protected = unsafe {
            CryptProtectMemory(
                sealed.as_mut_ptr() as *mut _,
                sealed.len() as u32,
                CRYPTPROTECTMEMORY_SAME_PROCESS,
            )
        }
        .is_ok();
        Self {
            sealed,
            len,
            protected,
        }
    }

    /// Открытый текст — до конца области, где он нужен.
    pub fn reveal(&self) -> Plain {
        let mut open = Vec::with_capacity(self.sealed.len());
        open.extend_from_slice(&self.sealed);
        if self.protected {
            let ok = unsafe {
                CryptUnprotectMemory(
                    open.as_mut_ptr() as *mut _,
                    open.len() as u32,
                    CRYPTPROTECTMEMORY_SAME_PROCESS,
                )
            };
            if ok.is_err() {
                wipe_bytes(&mut open);
                return Plain(String::new());
            }
        }
        wipe_bytes(&mut open[self.len..]);
        open.truncate(self.len);
        match String::from_utf8(open) {
            Ok(text) => Plain(text),
            Err(e) => {
                wipe_bytes(&mut e.into_bytes());
                Plain(String::new())
            }
        }
    }

    pub fn is(&self, text: &str) -> bool {
        self.len == text.len() && *self.reveal() == *text
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Clone for Secret {
    fn clone(&self) -> Self {
        Secret::new(&self.reveal())
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe_bytes(&mut self.sealed);
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[derive(Clone, Debug)]
pub struct Login {
    pub id: u32,
    /// `https://site.ru` — без пути.
    pub origin: String,
    pub username: String,
    pub password: Secret,
    pub created: u64,
}

pub struct Passwords {
    list: Vec<Login>,
    next_id: u32,
    file: PathBuf,
    /// Сайты, где сохранять не предлагаем («Никогда»).
    never: Vec<String>,
    lock: Lock,
}

/// Чем закрыт показ и копирование паролей на странице `vervalivo://passwords`.
#[derive(Clone, Debug, PartialEq)]
pub enum Lock {
    /// Ещё не спрашивали: сначала Windows (Hello или пароль учётной записи).
    Unknown,
    /// Подтверждение Windows — у учётной записи есть пароль, тогда обязательно.
    Windows,
    /// Пароля у Windows нет, человек выбрал «Пропустить».
    Open,
    /// Пароля у Windows нет, задан свой: PBKDF2-HMAC-SHA256 (CNG), соль, число повторов.
    Own {
        salt: Vec<u8>,
        hash: Vec<u8>,
        rounds: u32,
    },
}

/// Повторов PBKDF2 для своего пароля (рекомендация OWASP для HMAC-SHA256 — 600 000).
const ROUNDS: u32 = 600_000;

fn derive(password: &str, salt: &[u8], rounds: u32) -> Vec<u8> {
    use windows::Win32::Security::Cryptography::{
        BCryptDeriveKeyPBKDF2, BCRYPT_HMAC_SHA256_ALG_HANDLE,
    };
    let mut out = vec![0u8; 32];
    let ok = unsafe {
        BCryptDeriveKeyPBKDF2(
            BCRYPT_HMAC_SHA256_ALG_HANDLE,
            Some(password.as_bytes()),
            Some(salt),
            u64::from(rounds),
            &mut out,
            0,
        )
    };
    if ok.is_err() {
        out.clear();
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .filter_map(|i| u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok())
        .collect()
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

/// Зашифровать и расшифровать маленький секрет вне хранилища (пароль прокси, `vpn.rs`).
pub fn seal(data: &[u8]) -> Option<Vec<u8>> {
    unsafe { dpapi(data, true) }
}

pub fn unseal(data: &[u8]) -> Option<Vec<u8>> {
    unsafe { dpapi(data, false) }
}

impl Passwords {
    pub fn load(dir: &Path) -> Self {
        let file = dir.join("passwords.dat");
        let mut me = Self {
            list: Vec::new(),
            next_id: 1,
            file,
            never: Vec::new(),
            lock: Lock::Unknown,
        };
        // файл есть, а прочитать или расшифровать не вышло (занят, сменился ключ Windows): перед
        // записью он уйдёт в сторону. Иначе первое же «Сохранить» записало бы поверх всех паролей один новый
        let raw = match crate::files::read(&me.file) {
            Ok(Some(raw)) => raw,
            Ok(None) => return me,
            Err(e) => {
                eprintln!("[vervalivo] пароли не прочитались: {e}");
                crate::files::suspect(&me.file);
                return me;
            }
        };
        let parsed = unsafe { dpapi(&raw, false) }.and_then(|mut plain| {
            let v = serde_json::from_slice::<Value>(&plain).ok();
            wipe_bytes(&mut plain);
            v
        });
        let Some(mut v) = parsed else {
            eprintln!("[vervalivo] пароли не расшифровались");
            crate::files::suspect(&me.file);
            return me;
        };
        let s = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        for l in v["logins"].as_array_mut().into_iter().flatten().take(LIMIT) {
            // пароль — сразу под шифр памяти, разобранная копия затирается
            let password = match l.get_mut("password") {
                Some(Value::String(p)) => {
                    let secret = Secret::new(p);
                    wipe(p);
                    secret
                }
                _ => Secret::new(""),
            };
            let login = Login {
                id: me.next_id,
                origin: s(l, "origin"),
                username: s(l, "username"),
                password,
                created: l["created"].as_u64().unwrap_or(0),
            };
            me.next_id += 1;
            me.list.push(login);
        }
        let lock = &v["lock"];
        me.lock = match lock["kind"].as_str() {
            Some("windows") => Lock::Windows,
            Some("open") => Lock::Open,
            Some("own") => {
                let salt = unhex(lock["salt"].as_str().unwrap_or_default());
                let hash = unhex(lock["hash"].as_str().unwrap_or_default());
                let rounds = lock["rounds"].as_u64().unwrap_or(0) as u32;
                if salt.len() >= 16 && hash.len() == 32 && rounds >= 100_000 {
                    Lock::Own { salt, hash, rounds }
                } else {
                    // повреждённое — не открываем без пароля: спросить Windows
                    Lock::Unknown
                }
            }
            _ => Lock::Unknown,
        };
        me.never = v["never"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect();
        me
    }

    fn save(&self) {
        // открытый текст хранилища — в один заранее отведённый буфер (без переездов, после
        // которых старые копии остались бы в памяти незатёртыми), после шифрования — нули
        let room: usize = self
            .list
            .iter()
            .map(|l| 120 + 6 * (l.origin.len() + l.username.len() + l.password.len))
            .sum::<usize>()
            + self.never.iter().map(|n| 8 + 6 * n.len()).sum::<usize>()
            + 64;
        let mut plain = String::with_capacity(room);
        plain.push_str(r#"{"logins":["#);
        for (i, l) in self.list.iter().enumerate() {
            if i > 0 {
                plain.push(',');
            }
            let head = json!({ "origin": l.origin, "username": l.username, "created": l.created })
                .to_string();
            plain.push_str(&head[..head.len() - 1]);
            plain.push_str(r#","password":"#);
            let mut quoted = serde_json::to_string(&*l.password.reveal()).unwrap_or_default();
            plain.push_str(&quoted);
            wipe(&mut quoted);
            plain.push('}');
        }
        plain.push_str(r#"],"never":"#);
        plain.push_str(&json!(self.never).to_string());
        let lock = match &self.lock {
            Lock::Unknown => json!(null),
            Lock::Windows => json!({ "kind": "windows" }),
            Lock::Open => json!({ "kind": "open" }),
            Lock::Own { salt, hash, rounds } => {
                json!({ "kind": "own", "salt": hex(salt), "hash": hex(hash), "rounds": rounds })
            }
        };
        plain.push_str(r#","lock":"#);
        plain.push_str(&lock.to_string());
        plain.push('}');
        let sealed = unsafe { dpapi(plain.as_bytes(), true) };
        wipe(&mut plain);
        let Some(sealed) = sealed else {
            eprintln!("[vervalivo] пароли не зашифровались");
            return;
        };
        if let Err(e) = crate::files::write(&self.file, &sealed) {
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
                .any(|l| l.origin == origin && l.username == username && l.password.is(password))
    }

    /// Сохранить; тот же сайт и имя — заменить пароль. Запись того же сайта без имени и с тем же
    /// паролем (раньше имя не ловилось) получает имя, а не остаётся рядом пустой.
    pub fn store(&mut self, origin: &str, username: &str, password: &str) {
        if let Some(l) = self
            .list
            .iter_mut()
            .find(|l| l.origin == origin && l.username == username)
        {
            l.password = Secret::new(password);
        } else if let Some(l) = self.list.iter_mut().find(|l| {
            !username.is_empty()
                && l.origin == origin
                && l.username.is_empty()
                && l.password.is(password)
        }) {
            l.username = username.to_string();
        } else if self.list.len() < LIMIT {
            self.list.push(Login {
                id: self.next_id,
                origin: origin.to_string(),
                username: username.to_string(),
                password: Secret::new(password),
                created: now(),
            });
            self.next_id += 1;
        }
        self.save();
    }

    pub fn lock(&self) -> &Lock {
        &self.lock
    }

    pub fn set_lock(&mut self, lock: Lock) {
        if self.lock != lock {
            self.lock = lock;
            self.save();
        }
    }

    /// Свой пароль для показа паролей (только когда у Windows пароля нет).
    pub fn set_own(&mut self, password: &str) -> bool {
        use windows::Win32::Security::Cryptography::{
            BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        };
        let mut salt = vec![0u8; 16];
        if unsafe { BCryptGenRandom(None, &mut salt, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_err() {
            return false;
        }
        let hash = derive(password, &salt, ROUNDS);
        if hash.len() != 32 {
            return false;
        }
        self.set_lock(Lock::Own {
            salt,
            hash,
            rounds: ROUNDS,
        });
        true
    }

    /// Подходит ли свой пароль (сравнение без раннего выхода).
    pub fn check_own(&self, password: &str) -> bool {
        let Lock::Own { salt, hash, rounds } = &self.lock else {
            return false;
        };
        let got = derive(password, salt, *rounds);
        got.len() == hash.len() && got.iter().zip(hash).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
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
                .any(|l| l.origin == o && l.username == get(user) && l.password.is(get(pass)));
            if !exists {
                self.list.push(Login {
                    id: self.next_id,
                    origin: o,
                    username: get(user).to_string(),
                    password: Secret::new(get(pass)),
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
        assert_eq!(&*back.for_origin("https://a.ru")[0].password.reveal(), "y");
        // кавычки, обратная косая и не-ASCII в пароле переживают запись и чтение
        p.store("https://d.ru", "q", "a\"b\\c\nпароль");
        let back = Passwords::load(&dir);
        assert_eq!(
            &*back.for_origin("https://d.ru")[0].password.reveal(),
            "a\"b\\c\nпароль"
        );
        assert!(!back.should_offer("https://b.ru", "u", "x"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_vault_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("vervalivo-pw-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("passwords.dat"), b"not dpapi").unwrap();
        let mut p = Passwords::load(&dir);
        p.store("https://a.example", "u", "p");
        let kept = std::fs::read_dir(&dir).unwrap().flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("passwords.dat.lost-")
                && std::fs::read(e.path()).unwrap() == b"not dpapi"
        });
        assert!(kept);
        assert_eq!(Passwords::load(&dir).list.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn own_password_lock() {
        let dir = std::env::temp_dir().join(format!("vervalivo-lock-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut p = Passwords::load(&dir);
        assert_eq!(p.lock(), &Lock::Unknown);
        assert!(p.set_own("кот и луна"));
        assert!(p.check_own("кот и луна") && !p.check_own("кот и Луна") && !p.check_own(""));
        // переживает запись; на диске не открытым текстом
        let back = Passwords::load(&dir);
        assert!(back.check_own("кот и луна"));
        let raw = std::fs::read(dir.join("passwords.dat")).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("own"));
        p.set_lock(Lock::Open);
        assert_eq!(Passwords::load(&dir).lock(), &Lock::Open);
        assert!(!Passwords::load(&dir).check_own("кот и луна"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Хранилище для живой проверки: `VERVALIVO_PW_DIR` — папка данных, свой пароль «test-lock»
    /// и один вход.
    #[test]
    #[ignore]
    fn make_own_lock() {
        let dir = PathBuf::from(std::env::var("VERVALIVO_PW_DIR").unwrap());
        let mut p = Passwords::load(&dir);
        p.store("https://example.com", "ivan", "s3cret");
        assert!(p.set_own("test-lock"));
    }

    #[test]
    fn secrets_in_memory() {
        for text in [
            "",
            "x",
            "ровно16байт!!",
            "пароль с пробелами и \u{1F511}",
            &"a".repeat(100),
        ] {
            let s = Secret::new(text);
            assert_eq!(&*s.reveal(), text);
            assert!(s.is(text) && !s.is("другое"));
            // в памяти не открытым текстом (кроме пустого)
            if text.len() >= 4 {
                assert!(!s.sealed.windows(text.len()).any(|w| w == text.as_bytes()));
            }
            assert_eq!(&*s.clone().reveal(), text);
        }
        assert_eq!(format!("{:?}", Secret::new("тайна")), "Secret(***)");
        let mut t = String::from("секрет");
        wipe(&mut t);
        assert!(t.is_empty());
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
        assert_eq!(
            &*p.for_origin("https://a.ru")[0].password.reveal(),
            "p,a\"ss"
        );
        assert_eq!(p.for_origin("https://b.ru:8443").len(), 1);
        assert_eq!(p.import_csv(csv), 0);
        assert_eq!(origin("ftp://x"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

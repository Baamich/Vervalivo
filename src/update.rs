//! Обновление самого Vervalivo (шаг 4.3) из публичных релизов GitHub (шаг 8.4).
//! Раз за запуск в фоне спрашиваем последний релиз; новее — качаем exe в `update/`, сверяем
//! SHA-256 из файла `.sha256` того же релиза и подпись ключом релизов (`.sig`, ECDSA P-256,
//! открытый ключ вшит в exe): SHA-256 из того же релиза не спасает, если чужой получит доступ
//! к релизам на GitHub, а подписать без ключа владельца он не сможет. Ставим только по кнопке: работающий exe Windows
//! переименовать даёт — старый становится `vervalivo.old.exe`, новый встаёт на его место,
//! Vervalivo перезапускается. `vervalivo.old.exe` стирается при следующем запуске.
//! Сеть — `curl.exe` из Windows, как у магазина расширений.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// Репозиторий Vervalivo на GitHub: он публичный, релизы берутся прямо из него
/// (решение 2026-11-30, отдельного репозитория только с exe нет).
pub const REPO: &str = "Baamich/Vervalivo";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Больше exe не качаем: защита от чужого ответа.
const MAX_SIZE: &str = "104857600";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub exe: String,
    pub sha256: Option<String>,
    pub sig: Option<String>,
    pub notes: String,
}

/// Ответ `releases/latest` GitHub: версия из `tag_name` (`v0.2.0` или `0.2.0`), exe и `.sha256`.
pub fn parse(json: &str) -> Option<Release> {
    let v: Value = serde_json::from_str(json).ok()?;
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let version = v["tag_name"].as_str()?.trim_start_matches('v').to_string();
    if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let assets = v["assets"].as_array()?;
    // в релизе ещё и установщик (`Vervalivo-Setup-…`): обновляется только сам браузер
    let url = |suffix: &str| {
        assets.iter().find_map(|a| {
            let name = a["name"].as_str()?.to_ascii_lowercase();
            let url = a["browser_download_url"].as_str()?;
            (name.ends_with(suffix)
                && !name.contains("setup")
                && url.starts_with("https://github.com/"))
            .then(|| url.to_string())
        })
    };
    Some(Release {
        version,
        exe: url(".exe")?,
        sha256: url(".exe.sha256").or_else(|| url(".sha256")),
        sig: url(".exe.sig"),
        notes: v["body"]
            .as_str()
            .unwrap_or_default()
            .chars()
            // текст релиза на двух языках: английская половина — после русской
            .take(16_000)
            .collect(),
    })
}

fn curl(args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new("curl.exe");
    crate::vpn::through(&mut command);
    let out = command
        .args([
            "-sSLfg",
            "--max-time",
            "120",
            "--proto",
            "=https",
            "-A",
            "Vervalivo",
        ])
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// Новый релиз, если он новее этого Vervalivo. Долго (сеть): только в своём потоке.
/// GitHub не ответил — ошибка, а не «это последняя версия». Ошибки здесь и ниже — ключами: слова в
/// словаре настроек (`upErr_…`).
pub fn check() -> Result<Option<Release>, String> {
    let api = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body = curl(&["-H", "Accept: application/vnd.github+json", "--", &api]).ok_or("net")?;
    Ok(parse(&String::from_utf8_lossy(&body))
        .filter(|r| crate::store::newer(&r.version, env!("CARGO_PKG_VERSION"))))
}

/// SHA-256 файла (CNG Windows), строчными hex.
pub fn sha256(path: &Path) -> Option<String> {
    let data = std::fs::read(path).ok()?;
    sha256_bytes(&data).map(|out| out.iter().map(|b| format!("{b:02x}")).collect())
}

/// SHA-256 байтов (CNG Windows).
pub fn sha256_bytes(data: &[u8]) -> Option<[u8; 32]> {
    use windows::Win32::Security::Cryptography::{
        BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData, BCRYPT_HASH_HANDLE,
        BCRYPT_SHA256_ALG_HANDLE,
    };
    let mut hash = BCRYPT_HASH_HANDLE::default();
    let mut out = [0u8; 32];
    unsafe {
        BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash, None, None, 0)
            .ok()
            .ok()?;
        let done = BCryptHashData(hash, data, 0).ok().is_ok()
            && BCryptFinishHash(hash, &mut out, 0).ok().is_ok();
        let _ = BCryptDestroyHash(hash);
        done.then_some(out)
    }
}

/// Открытые ключи релизов: X‖Y точки P-256 в hex, по ключу в строке (`scripts/release-key.ps1`).
/// Новый ключ (старый потерян) встаёт рядом, старые остаются.
const KEYS: &str = include_str!("../keys/release-p256.pub");

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// Подпись ECDSA P-256 (r‖s, 64 байта) над SHA-256 сообщения, ключ — X‖Y (64 байта). CNG Windows.
pub fn verify_with(public: &[u8], message: &[u8], signature: &[u8]) -> bool {
    use windows::Win32::Security::Cryptography::{
        BCryptDestroyKey, BCryptImportKeyPair, BCryptVerifySignature, BCRYPT_ECCPUBLIC_BLOB,
        BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_FLAGS,
        BCRYPT_KEY_HANDLE,
    };
    if public.len() != 64 || signature.len() != 64 {
        return false;
    }
    let Some(hash) = sha256_bytes(message) else {
        return false;
    };
    // BCRYPT_ECCKEY_BLOB: магия, длина координаты, затем X и Y
    let mut blob = Vec::with_capacity(72);
    blob.extend_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(public);
    let mut key = BCRYPT_KEY_HANDLE::default();
    unsafe {
        if BCryptImportKeyPair(
            BCRYPT_ECDSA_P256_ALG_HANDLE,
            None,
            BCRYPT_ECCPUBLIC_BLOB,
            &mut key,
            &blob,
            0,
        )
        .is_err()
        {
            return false;
        }
        let ok = BCryptVerifySignature(key, None, &hash, signature, BCRYPT_FLAGS(0)).is_ok();
        let _ = BCryptDestroyKey(key);
        ok
    }
}

/// Файл подписан ключом релизов Vervalivo: подпись над `<вид> <версия> <sha256>` — подписанный
/// установщик не сойдёт за exe обновления, а старая версия — за новую.
pub fn signed(kind: &str, version: &str, sha256: &str, signature_hex: &str) -> bool {
    signed_by(KEYS, kind, version, sha256, signature_hex)
}

fn signed_by(keys: &str, kind: &str, version: &str, sha256: &str, signature_hex: &str) -> bool {
    let Some(signature) = from_hex(signature_hex) else {
        return false;
    };
    let message = format!("{kind} {version} {sha256}");
    keys.lines()
        .filter_map(from_hex)
        .any(|key| verify_with(&key, message.as_bytes(), &signature))
}

/// Скачать exe релиза в `dir/update`, сверить SHA-256 и подпись. Путь к готовому файлу.
pub fn download(release: &Release, dir: &Path) -> Result<PathBuf, String> {
    let folder = dir.join("update");
    let _ = std::fs::create_dir_all(&folder);
    let file = folder.join(format!("vervalivo-{}.exe", release.version));
    let part = file.with_extension("part");
    // скачали в прошлый запуск и ещё не поставили: второй раз не качаем, но проверяем так же
    if std::fs::rename(&file, &part).is_err() {
        let target = part.to_string_lossy().to_string();
        curl(&[
            "--max-filesize",
            MAX_SIZE,
            "-o",
            &target,
            "--",
            &release.exe,
        ])
        .ok_or("net")?;
    }
    let expected = release
        .sha256
        .as_ref()
        .and_then(|url| curl(&["--max-filesize", "4096", "--", url]))
        .map(|text| String::from_utf8_lossy(&text).to_ascii_lowercase())
        .and_then(|t| t.split_whitespace().next().map(str::to_string))
        .ok_or("sum")?;
    let actual = sha256(&part);
    if actual.as_deref() != Some(expected.as_str()) {
        let _ = std::fs::remove_file(&part);
        return Err("sum".into());
    }
    // без подписи ключом релизов не ставим, даже если сумма сошлась
    let signature = release
        .sig
        .as_ref()
        .and_then(|url| curl(&["--max-filesize", "1024", "--", url]))
        .map(|text| String::from_utf8_lossy(&text).trim().to_ascii_lowercase());
    let valid =
        signature.is_some_and(|sig| signed("vervalivo-update", &release.version, &expected, &sig));
    if !valid {
        let _ = std::fs::remove_file(&part);
        return Err("sig".into());
    }
    std::fs::rename(&part, &file).map_err(|e| e.to_string())?;
    Ok(file)
}

/// Поставить скачанный exe на место работающего. После — перезапуск.
pub fn apply(new_exe: &Path) -> Result<(), String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let old = current.with_file_name("vervalivo.old.exe");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&current, &old).map_err(|e| format!("старый exe не отодвинулся: {e}"))?;
    if let Err(e) = std::fs::copy(new_exe, &current) {
        // не встал новый — возвращаем старый
        let _ = std::fs::rename(&old, &current);
        return Err(format!("новый exe не встал: {e}"));
    }
    let _ = std::fs::remove_file(new_exe);
    Ok(())
}

/// При запуске: стереть exe прошлой версии и недокачанное.
pub fn cleanup(dir: &Path) {
    if let Ok(current) = std::env::current_exe() {
        let _ = std::fs::remove_file(current.with_file_name("vervalivo.old.exe"));
    }
    if let Ok(entries) = std::fs::read_dir(dir.join("update")) {
        for e in entries.flatten() {
            // недокачанное и версии, что уже стоят (или старше): новее текущей — ещё пригодится
            let name = e.file_name().to_string_lossy().into_owned();
            let newer = name
                .strip_prefix("vervalivo-")
                .and_then(|n| n.strip_suffix(".exe"))
                .is_some_and(|v| crate::store::newer(v, env!("CARGO_PKG_VERSION")));
            if !newer {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases() {
        let json = r#"{"tag_name":"v9.1.0","draft":false,"prerelease":false,"body":"Новое",
            "assets":[{"name":"Vervalivo-Setup-9.1.0.exe","browser_download_url":"https://github.com/o/r/releases/download/v9.1.0/Vervalivo-Setup-9.1.0.exe"},
                      {"name":"Vervalivo-9.1.0.exe","browser_download_url":"https://github.com/o/r/releases/download/v9.1.0/Vervalivo-9.1.0.exe"},
                      {"name":"Vervalivo-9.1.0.exe.sha256","browser_download_url":"https://github.com/o/r/releases/download/v9.1.0/Vervalivo-9.1.0.exe.sha256"},
                      {"name":"Vervalivo-9.1.0.exe.sig","browser_download_url":"https://github.com/o/r/releases/download/v9.1.0/Vervalivo-9.1.0.exe.sig"}]}"#;
        let r = parse(json).unwrap();
        assert_eq!(r.version, "9.1.0");
        assert!(r
            .sig
            .as_deref()
            .unwrap()
            .ends_with("/Vervalivo-9.1.0.exe.sig"));
        assert!(r.exe.ends_with(".exe") && r.sha256.unwrap().ends_with(".sha256"));
        // установщик в том же релизе обновлением не берётся
        assert!(r.exe.ends_with("/Vervalivo-9.1.0.exe"), "{}", r.exe);
        // чужой адрес загрузки и черновик — не берём
        assert!(parse(&json.replace(
            "https://github.com/o/r/releases/download/v9.1.0/Vervalivo-9.1.0.exe\"",
            "https://evil.example/x.exe\""
        ))
        .is_none());
        assert!(parse(&json.replace("\"draft\":false", "\"draft\":true")).is_none());
        assert!(parse(&json.replace("v9.1.0\",\"draft", "v9.1.0;rm\",\"draft")).is_none());

        let dir = std::env::temp_dir().join(format!("vervalivo-update-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("a.txt"), b"abc").unwrap();
        assert_eq!(
            sha256(&dir.join("a.txt")).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signatures() {
        // подписано временным ключом CNG (ECDsaCng, как в scripts/release.ps1)
        let key = "1322cab95eba370ea7a5110bf04b79e78b3e6600685dc0bbe89701cd76028536\
                   e563ee8ea7ef8e2b3e6bdde6b243dc2b143398abed8f1effa757b0a8d0ca58ae";
        let sig = "c0462c27d9cde44b28b626cd322ada769cca6b18b33c7fcc00a6d1a3482c0774\
                   9e97e13b5b464c4794e54319a5320de20f622c91a6073f6bbed45b89bf4e2e20";
        let hash = "ab".repeat(32);
        let keys = format!("{}\n{key}", "00".repeat(64));
        assert!(signed_by(&keys, "vervalivo-update", "9.1.0", &hash, sig));
        // другая версия (откат), другой вид файла, другой файл, чужой ключ — нет
        assert!(!signed_by(&keys, "vervalivo-update", "9.0.0", &hash, sig));
        assert!(!signed_by(&keys, "vervalivo-setup", "9.1.0", &hash, sig));
        assert!(!signed_by(
            &keys,
            "vervalivo-update",
            "9.1.0",
            &"ac".repeat(32),
            sig
        ));
        assert!(!signed_by(
            &"00".repeat(64),
            "vervalivo-update",
            "9.1.0",
            &hash,
            sig
        ));
        assert!(!signed_by(&keys, "vervalivo-update", "9.1.0", &hash, "zz"));
        // вшитый ключ релизов на месте и разбирается
        assert!(KEYS.lines().filter_map(from_hex).any(|k| k.len() == 64));
    }

    /// Подпись настоящим ключом релизов: `VERVALIVO_SIG` — подпись `vervalivo-update 0.0.1 <sha256 "abc">`,
    /// сделанная так же, как в `scripts/release.ps1`.
    #[test]
    #[ignore]
    fn release_key_signs() {
        let sig = std::env::var("VERVALIVO_SIG").unwrap();
        // `VERVALIVO_KEYS` — свой список ключей (проверка скрипта на тестовом ключе)
        let keys = std::env::var("VERVALIVO_KEYS").unwrap_or_else(|_| KEYS.to_string());
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(signed_by(&keys, "vervalivo-update", "0.0.1", abc, &sig));
        assert!(!signed_by(&keys, "vervalivo-update", "0.0.2", abc, &sig));
    }

    /// Собранный `scripts/release.ps1` exe этой версии подписан вшитым ключом:
    /// `VERVALIVO_DIST` — путь к `dist\Vervalivo-<версия>.exe`.
    #[test]
    #[ignore]
    fn dist_exe_is_signed() {
        let exe = PathBuf::from(std::env::var("VERVALIVO_DIST").unwrap());
        let sig = std::fs::read_to_string(exe.with_extension("exe.sig")).unwrap();
        let hash = sha256(&exe).unwrap();
        let version = env!("CARGO_PKG_VERSION");
        assert!(signed("vervalivo-update", version, &hash, &sig));
        assert!(!signed("vervalivo-setup", version, &hash, &sig));
    }
}

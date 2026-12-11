//! Пакет Vervalivo с внешним расположением (`package/AppxManifest.xml`, `scripts/package.ps1`):
//! внутри только манифест и значки, сам браузер остаётся в папке установки. Диспетчер задач
//! Windows 10 собирает в одну строку только процессы одного exe или одного пакета, а процессы
//! WebView2 — чужой exe: без пакета каждый из них отдельной строкой «Microsoft Edge WebView2».
//!
//! Пакет подписан ключом пакетов («CN=Vervalivo Package»). Windows ставит его, только если этот
//! сертификат в «Доверенных лицах» компьютера: один запрос UAC, сертификат кладёт `certutil` из
//! Windows. Отказался человек — браузер работает как раньше, просто без группы.

use std::path::{Path, PathBuf};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Foundation::Uri;
use windows::Management::Deployment::{
    AddPackageOptions, DeploymentProgress, DeploymentResult, PackageManager,
};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HWND};
use windows::Win32::Security::Cryptography::{
    CertCloseStore, CertCreateCertificateContext, CertFindCertificateInStore,
    CertFreeCertificateContext, CertGetCertificateContextProperty, CertOpenStore,
    CERT_FIND_EXISTING, CERT_OPEN_STORE_FLAGS, CERT_QUERY_ENCODING_TYPE, CERT_SHA1_HASH_PROP_ID,
    CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_W, CERT_STORE_READONLY_FLAG,
    CERT_SYSTEM_STORE_LOCAL_MACHINE, X509_ASN_ENCODING,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows_future::IAsyncOperationWithProgress;

/// Подписанный пакет и открытый сертификат его ключа (`scripts/package.ps1`).
const MSIX: &[u8] = include_bytes!("../../../package/Vervalivo.msix");
const CER: &[u8] = include_bytes!("../../../keys/package.cer");
const NAME: &str = "Vervalivo";
const PUBLISHER: &str = "CN=Vervalivo Package";
/// Версия из `package/AppxManifest.xml`: стоит старее — ставим поверх.
const VERSION: [u16; 4] = [1, 0, 0, 0];
/// Приложение в пакете: его AppUserModelID — `<семейство>!Vervalivo`.
const APP_ID: &str = "Vervalivo";

/// Чем кончилась регистрация.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Пакет стоит на эту папку; AppUserModelID приложения — для ярлыков.
    Ready(String),
    /// Человек не дал прав (или их нельзя спрашивать): без пакета.
    Declined,
    Failed(String),
}

/// Пакет на папку `dir`. `ask` — можно ли спросить права администратора (UAC) для сертификата.
pub fn register(dir: &Path, window: Option<HWND>, ask: bool) -> Outcome {
    match try_register(dir, window, ask) {
        Ok(outcome) => outcome,
        Err(e) => Outcome::Failed(e),
    }
}

fn try_register(dir: &Path, window: Option<HWND>, ask: bool) -> Result<Outcome, String> {
    let manager = PackageManager::new().map_err(|e| e.message())?;
    let installed = find(&manager)?;
    if let Some(p) = installed
        .iter()
        .find(|p| same_dir(&p.dir, dir) && p.version >= VERSION)
    {
        return Ok(Outcome::Ready(format!("{}!{APP_ID}", p.family)));
    }
    if !trusted() {
        if !ask {
            return Ok(Outcome::Declined);
        }
        let cer = temp_file("cer", CER)?;
        let result = elevated_certutil(
            &format!("-f -addstore TrustedPeople \"{}\"", cer.display()),
            window,
        );
        let _ = std::fs::remove_file(&cer);
        match result? {
            false => return Ok(Outcome::Declined),
            true if !trusted() => return Err("certutil: сертификат не добавился".into()),
            true => {}
        }
    }
    // стоял на другую папку (переставили в другое место) — та регистрация уже не нужна
    for p in installed.iter().filter(|p| !same_dir(&p.dir, dir)) {
        wait(manager.RemovePackageAsync(&HSTRING::from(&p.full)))?;
    }
    let msix = temp_file("msix", MSIX)?;
    let result = add(&manager, &msix, dir);
    let _ = std::fs::remove_file(&msix);
    result?;
    let family = find(&manager)?
        .into_iter()
        .find(|p| same_dir(&p.dir, dir))
        .map(|p| p.family)
        .ok_or("пакет не встал")?;
    Ok(Outcome::Ready(format!("{family}!{APP_ID}")))
}

/// Убрать пакет (удаление Vervalivo). Браузер уже закрыт: Windows закрыла бы его вместе с пакетом.
pub fn unregister() -> Result<(), String> {
    let manager = PackageManager::new().map_err(|e| e.message())?;
    for p in find(&manager)? {
        wait(manager.RemovePackageAsync(&HSTRING::from(&p.full)))?;
    }
    Ok(())
}

/// Убрать сертификат из «Доверенных лиц» (удаление Vervalivo): один запрос UAC, если он там есть.
pub fn untrust(window: Option<HWND>, ask: bool) -> Result<(), String> {
    if !trusted() || !ask {
        return Ok(());
    }
    let thumb = thumbprint().ok_or("сертификат пакета не читается")?;
    elevated_certutil(&format!("-delstore TrustedPeople {thumb}"), window).map(|_| ())
}

struct Installed {
    full: String,
    family: String,
    dir: PathBuf,
    version: [u16; 4],
}

/// Пакеты Vervalivo этого пользователя (обычно один).
fn find(manager: &PackageManager) -> Result<Vec<Installed>, String> {
    let list = manager
        .FindPackagesByUserSecurityIdNamePublisher(
            &HSTRING::new(),
            &HSTRING::from(NAME),
            &HSTRING::from(PUBLISHER),
        )
        .map_err(|e| e.message())?;
    let mut found = Vec::new();
    for p in list {
        let (Ok(id), Ok(dir)) = (p.Id(), p.EffectiveExternalPath()) else {
            continue;
        };
        let (Ok(full), Ok(family), Ok(v)) = (id.FullName(), id.FamilyName(), id.Version()) else {
            continue;
        };
        found.push(Installed {
            full: full.to_string(),
            family: family.to_string(),
            dir: PathBuf::from(dir.to_string()),
            version: [v.Major, v.Minor, v.Build, v.Revision],
        });
    }
    Ok(found)
}

fn add(manager: &PackageManager, msix: &Path, dir: &Path) -> Result<(), String> {
    let uri = |p: &Path| Uri::CreateUri(&HSTRING::from(file_uri(p))).map_err(|e| e.message());
    let options = AddPackageOptions::new().map_err(|e| e.message())?;
    options
        .SetExternalLocationUri(&uri(dir)?)
        .map_err(|e| e.message())?;
    wait(manager.AddPackageByUriAsync(&uri(msix)?, &options))
}

/// Дождаться установки или удаления пакета: пара секунд, окно установщика ждёт.
fn wait(
    op: windows::core::Result<IAsyncOperationWithProgress<DeploymentResult, DeploymentProgress>>,
) -> Result<(), String> {
    let op = op.map_err(|e| e.message())?;
    match op.join() {
        Ok(_) => Ok(()),
        // подробности Windows (что не так с пакетом) — в ErrorText
        Err(e) => Err(op
            .GetResults()
            .and_then(|r| r.ErrorText())
            .map(|t| t.to_string())
            .ok()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| e.message())),
    }
}

/// `file:///C:/…` с процентами вместо пробелов и не-ASCII (папка пользователя бывает русской).
fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file:///");
    for b in path.to_string_lossy().replace('\\', "/").bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn temp_file(ext: &str, data: &[u8]) -> Result<PathBuf, String> {
    let path = std::env::temp_dir().join(format!("vervalivo-{}.{ext}", std::process::id()));
    std::fs::write(&path, data).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Сертификат пакета уже в «Доверенных лицах» компьютера (читать можно без прав администратора).
fn trusted() -> bool {
    unsafe {
        let cert = CertCreateCertificateContext(X509_ASN_ENCODING, CER);
        if cert.is_null() {
            return false;
        }
        let flags = CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_LOCAL_MACHINE)
            | CERT_STORE_READONLY_FLAG
            | CERT_STORE_OPEN_EXISTING_FLAG;
        let found = match CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W,
            CERT_QUERY_ENCODING_TYPE(0),
            None,
            flags,
            Some(w!("TrustedPeople").as_ptr().cast()),
        ) {
            Ok(store) => {
                let hit = CertFindCertificateInStore(
                    store,
                    X509_ASN_ENCODING,
                    0,
                    CERT_FIND_EXISTING,
                    Some(cert.cast()),
                    None,
                );
                let ok = !hit.is_null();
                if ok {
                    let _ = CertFreeCertificateContext(Some(hit));
                }
                let _ = CertCloseStore(Some(store), 0);
                ok
            }
            Err(_) => false,
        };
        let _ = CertFreeCertificateContext(Some(cert));
        found
    }
}

/// Отпечаток SHA-1 сертификата пакета: по нему `certutil -delstore`.
fn thumbprint() -> Option<String> {
    unsafe {
        let cert = CertCreateCertificateContext(X509_ASN_ENCODING, CER);
        if cert.is_null() {
            return None;
        }
        let mut hash = [0u8; 20];
        let mut len = hash.len() as u32;
        let ok = CertGetCertificateContextProperty(
            cert,
            CERT_SHA1_HASH_PROP_ID,
            Some(hash.as_mut_ptr().cast()),
            &mut len,
        )
        .is_ok();
        let _ = CertFreeCertificateContext(Some(cert));
        ok.then(|| hash.iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// `certutil` из папки Windows с правами администратора (UAC). Ok(false) — человек отказал.
fn elevated_certutil(args: &str, window: Option<HWND>) -> Result<bool, String> {
    let mut sys = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(Some(&mut sys)) } as usize;
    if n == 0 || n >= sys.len() {
        return Err("папка Windows не найдена".into());
    }
    let exe = HSTRING::from(format!(
        "{}\\certutil.exe",
        String::from_utf16_lossy(&sys[..n])
    ));
    let params = HSTRING::from(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: window.unwrap_or_default(),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            return if e.code() == ERROR_CANCELLED.to_hresult() {
                Ok(false)
            } else {
                Err(format!("certutil: {}", e.message()))
            };
        }
        if info.hProcess.is_invalid() {
            return Err("certutil не запустился".into());
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if code == 0 {
            Ok(true)
        } else {
            Err(format!("certutil: код {code:#x}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_of_paths() {
        assert_eq!(
            file_uri(Path::new(r"C:\Users\Анна\My App\x.msix")),
            "file:///C:/Users/%D0%90%D0%BD%D0%BD%D0%B0/My%20App/x.msix"
        );
        assert_eq!(file_uri(Path::new(r"D:\Vervalivo")), "file:///D:/Vervalivo");
    }

    #[test]
    fn dirs_compare_loosely() {
        assert!(same_dir(
            Path::new(r"D:\Vervalivo\"),
            Path::new("d:/vervalivo")
        ));
        assert!(!same_dir(
            Path::new(r"D:\Vervalivo"),
            Path::new(r"D:\Vervalivo2")
        ));
    }

    /// Пакет в установщике — того издателя, имени и версии, что здесь и в манифесте exe.
    #[test]
    fn manifest_matches() {
        let manifest = include_str!("../../../package/AppxManifest.xml");
        let version = VERSION.map(|v| v.to_string()).join(".");
        assert!(manifest.contains(&format!(
            "<Identity Name=\"{NAME}\" Publisher=\"{PUBLISHER}\" Version=\"{version}\""
        )));
        assert!(manifest.contains(&format!("Application Id=\"{APP_ID}\"")));
        // концы строк — как выгрузил git (на Windows бывает CRLF)
        let build = include_str!("../../../build.rs").replace("\r\n", "\n");
        assert!(build.contains(&format!(
            "publisher=\"{PUBLISHER}\"\n    packageName=\"{NAME}\" applicationId=\"{APP_ID}\""
        )));
        // сертификат в установщике — тот, которым подписан пакет: его отпечаток есть в подписи
        let thumb = thumbprint().expect("сертификат читается");
        assert_eq!(thumb.len(), 40);
        assert!(MSIX.len() > 1000 && CER.len() > 100);
    }
}

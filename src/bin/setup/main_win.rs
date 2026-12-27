//! Установщик Vervalivo: один файл, ставит только для этого пользователя. Права администратора —
//! один запрос UAC на сертификат пакета (`package`): с пакетом Диспетчер задач показывает браузер
//! и все процессы WebView2 одной строкой. Отказ — браузер всё равно ставится.
//! Сам браузер дописан в конец этого файла (`scripts/release.ps1`):
//! [установщик][vervalivo.exe][длина, 8 байт][метка, 8 байт].
//! Установленная копия без браузера в хвосте — это `uninstall.exe`, она же удаляет.
//!
//! без аргументов                     окно установки: папка, ярлыки, запуск
//! --uninstall                        окно удаления; данные остаются, если не попросить
//! --silent [--dir <папка>]           то же без окна (проверки), с `--uninstall` — удаление
//! VERVALIVO_SETUP_TEST=1             ярлыки в `<папка>\shortcuts`, реестр в своей ветке: для проверок

#[path = "package.rs"]
mod package;

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, GetStockObject, COLOR_WINDOW, HBRUSH, HFONT, WHITE_BRUSH,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READWRITE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Variant::{VT_EMPTY, VT_LPWSTR};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, FOLDERID_RoamingAppData,
    FileOpenDialog, IFileOpenDialog, IShellLinkW, SHGetKnownFolderPath, ShellExecuteW, ShellLink,
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, KNOWN_FOLDER_FLAG, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const MAGIC: &[u8; 8] = b"VRVLPAYL";
const APP: &str = "Vervalivo";
const EXE: &str = "vervalivo.exe";
const UNINSTALLER: &str = "uninstall.exe";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Vervalivo";
const TEST_KEY: &str = r"Software\VervalivoSetupTest";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------- тексты ----------

struct Words {
    title_install: &'static str,
    title_remove: &'static str,
    folder: &'static str,
    browse: &'static str,
    start_menu: &'static str,
    desktop: &'static str,
    launch: &'static str,
    install: &'static str,
    remove: &'static str,
    cancel: &'static str,
    close: &'static str,
    remove_data: &'static str,
    done_install: &'static str,
    no_group: &'static str,
    group_failed: &'static str,
    done_remove: &'static str,
    failed: &'static str,
    no_payload: &'static str,
    intro: &'static str,
    intro_remove: &'static str,
}

const RU: Words = Words {
    title_install: "Установка Vervalivo",
    title_remove: "Удаление Vervalivo",
    folder: "Папка:",
    browse: "Обзор…",
    start_menu: "Ярлык в меню «Пуск»",
    desktop: "Ярлык на рабочем столе",
    launch: "Запустить Vervalivo после установки",
    install: "Установить",
    remove: "Удалить",
    cancel: "Отмена",
    close: "Закрыть",
    remove_data: "Удалить и мои данные: вкладки, закладки, пароли, историю",
    done_install: "Готово: Vervalivo установлен.",
    no_group: "Готово, но без сертификата: процессы браузера в Диспетчере задач — отдельными строками.",
    group_failed: "Готово, но процессы браузера в Диспетчере задач — отдельными строками:",
    done_remove: "Готово: Vervalivo удалён.",
    failed: "Не получилось",
    no_payload: "В установщике нет самого браузера: скачай установщик заново.",
    intro: "Ставится только для тебя и обновляется сам. Windows один раз спросит про сертификат             Vervalivo: с ним браузер — одна строка в Диспетчере задач.",
    intro_remove: "Браузер, ярлыки, его регистрация и сертификат в Windows будут удалены.",
};

const EN: Words = Words {
    title_install: "Install Vervalivo",
    title_remove: "Remove Vervalivo",
    folder: "Folder:",
    browse: "Browse…",
    start_menu: "Start menu shortcut",
    desktop: "Desktop shortcut",
    launch: "Start Vervalivo after installing",
    install: "Install",
    remove: "Remove",
    cancel: "Cancel",
    close: "Close",
    remove_data: "Also remove my data: tabs, bookmarks, passwords, history",
    done_install: "Done: Vervalivo is installed.",
    no_group: "Done, but without the certificate: the browser's processes are separate entries in Task Manager.",
    group_failed: "Done, but the browser's processes stay separate entries in Task Manager:",
    done_remove: "Done: Vervalivo is removed.",
    failed: "Failed",
    no_payload: "The browser is missing from this installer: download it again.",
    intro: "Installs just for you and updates itself. Windows asks once about the Vervalivo             certificate: with it the browser is one entry in Task Manager.",
    intro_remove: "The browser, its shortcuts, its Windows registration and certificate will be removed.",
};

fn words() -> &'static Words {
    let lang = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    // 0x19 — русский
    if lang & 0x3ff == 0x19 {
        &RU
    } else {
        &EN
    }
}

// ---------- места ----------

fn test_mode() -> bool {
    std::env::var_os("VERVALIVO_SETUP_TEST").is_some()
}

fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn default_dir() -> PathBuf {
    known(&FOLDERID_LocalAppData)
        .unwrap_or_else(|| PathBuf::from("C:\\"))
        .join("Programs")
        .join(APP)
}

/// Куда кладём ярлыки: меню «Пуск» и рабочий стол (в проверке — в папку установки).
fn shortcut_paths(dir: &Path) -> (PathBuf, PathBuf) {
    if test_mode() {
        let s = dir.join("shortcuts");
        return (
            s.join("start").join("Vervalivo.lnk"),
            s.join("desktop").join("Vervalivo.lnk"),
        );
    }
    (
        known(&FOLDERID_Programs)
            .unwrap_or_default()
            .join("Vervalivo.lnk"),
        known(&FOLDERID_Desktop)
            .unwrap_or_default()
            .join("Vervalivo.lnk"),
    )
}

fn uninstall_key() -> String {
    if test_mode() {
        format!(r"{TEST_KEY}\Uninstall")
    } else {
        UNINSTALL_KEY.to_string()
    }
}

// ---------- полезная нагрузка ----------

/// Свой файл: (установщик без хвоста, браузер из хвоста, если есть).
fn own_parts() -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let data = std::fs::read(&me).map_err(|e| e.to_string())?;
    Ok(split(data))
}

fn split(mut data: Vec<u8>) -> (Vec<u8>, Option<Vec<u8>>) {
    let n = data.len();
    if n < 16 || &data[n - 8..] != MAGIC {
        return (data, None);
    }
    let len = u64::from_le_bytes(data[n - 16..n - 8].try_into().unwrap_or([0; 8])) as usize;
    if len == 0 || len > n - 16 {
        return (data, None);
    }
    let start = n - 16 - len;
    let payload = data[start..n - 16].to_vec();
    data.truncate(start);
    (data, Some(payload))
}

// ---------- реестр ----------

unsafe fn reg_set(path: &str, name: &str, value: RegValue) -> windows::core::Result<()> {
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
    let name = HSTRING::from(name);
    let result = match value {
        RegValue::Text(text) => {
            let data: Vec<u8> = text
                .encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect();
            RegSetValueExW(key, &name, None, REG_SZ, Some(&data))
        }
        RegValue::Number(n) => RegSetValueExW(key, &name, None, REG_DWORD, Some(&n.to_le_bytes())),
    };
    let _ = RegCloseKey(key);
    result.ok()
}

enum RegValue {
    Text(String),
    Number(u32),
}

// ---------- ярлык ----------

/// `aumid` — AppUserModelID пакета: окно браузера с пакетом носит его, и ярлык с тем же
/// значением — та же кнопка на панели задач, а не вторая рядом.
fn make_shortcut(link: &Path, target: &Path, aumid: Option<&str>) -> Result<(), String> {
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    unsafe {
        let shell: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        shell
            .SetPath(&HSTRING::from(target.as_os_str()))
            .map_err(|e| e.to_string())?;
        if let Some(dir) = target.parent() {
            let _ = shell.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()));
        }
        let _ = shell.SetDescription(&HSTRING::from(APP));
        set_aumid(&shell, aumid)?;
        let file: IPersistFile = shell.cast().map_err(|e| e.to_string())?;
        file.Save(&HSTRING::from(link.as_os_str()), true)
            .map_err(|e| e.to_string())
    }
}

/// AppUserModelID ярлыка; `None` — убрать (пакета нет: у окна ID по пути exe, как у ярлыка без него).
fn set_aumid(shell: &IShellLinkW, aumid: Option<&str>) -> Result<(), String> {
    unsafe {
        let store: IPropertyStore = shell.cast().map_err(|e| e.to_string())?;
        // строка наша и живёт до конца вызова, SetValue её копирует. ManuallyDrop: у PROPVARIANT
        // свой Drop (PropVariantClear), он отдал бы нашу строку CoTaskMemFree — порча кучи
        let text = HSTRING::from(aumid.unwrap_or_default());
        let value = std::mem::ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: if aumid.is_some() { VT_LPWSTR } else { VT_EMPTY },
                    Anonymous: PROPVARIANT_0_0_0 {
                        pwszVal: PWSTR(text.as_ptr() as *mut u16),
                    },
                    ..Default::default()
                }),
            },
        });
        store
            .SetValue(&PKEY_AppUserModel_ID, &*value)
            .and_then(|_| store.Commit())
            .map_err(|e| e.to_string())
    }
}

/// Ярлыки Vervalivo, закреплённые на панели задач: им тот же AppUserModelID, что у окна, иначе
/// запущенный браузер — вторая кнопка рядом с закреплённой.
fn update_pins(exe: &Path, aumid: Option<&str>) {
    let Some(roaming) = known(&FOLDERID_RoamingAppData) else {
        return;
    };
    let dir = roaming.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for link in entries.flatten().map(|e| e.path()) {
        if link
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
        {
            let _ = update_pin(&link, exe, aumid);
        }
    }
}

fn update_pin(link: &Path, exe: &Path, aumid: Option<&str>) -> windows::core::Result<()> {
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = shell.cast()?;
        file.Load(&HSTRING::from(link.as_os_str()), STGM_READWRITE)?;
        let mut target = [0u16; 1024];
        shell.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        let n = target.iter().position(|&c| c == 0).unwrap_or(target.len());
        let target = PathBuf::from(String::from_utf16_lossy(&target[..n]));
        let same = |a: &Path, b: &Path| {
            a.to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy())
        };
        if !same(&target, exe) {
            return Ok(());
        }
        set_aumid(&shell, aumid).map_err(|_| windows::core::Error::from(E_FAIL))?;
        file.Save(PCWSTR::null(), true)
    }
}

// ---------- установка и удаление ----------

struct Choice {
    dir: PathBuf,
    start_menu: bool,
    desktop: bool,
    launch: bool,
}

/// Ставит браузер. Ответ — чем кончилась регистрация пакета (`None` — в проверке её нет).
/// `ask` — можно спросить права администратора на сертификат пакета (UAC).
fn install(
    choice: &Choice,
    window: Option<HWND>,
    ask: bool,
) -> Result<Option<package::Outcome>, String> {
    let (stub, payload) = own_parts()?;
    let payload = payload.ok_or(words().no_payload)?;
    let dir = &choice.dir;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let exe = dir.join(EXE);
    // браузер может быть открыт: работающий exe Windows переименовать даёт, а заменить — нет.
    // Старый браузер сам стирает vervalivo.old.exe при следующем запуске
    if exe.exists() {
        let old = dir.join("vervalivo.old.exe");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&exe, &old).map_err(|e| format!("{EXE}: {e}"))?;
    }
    std::fs::write(&exe, &payload).map_err(|e| format!("{EXE}: {e}"))?;
    // браузер не был открыт — старый файл не занят, убираем сразу
    let _ = std::fs::remove_file(dir.join("vervalivo.old.exe"));
    let uninstaller = dir.join(UNINSTALLER);
    // сам установщик тоже может быть открыт (удаление из «Приложений»): так же — через переименование
    if uninstaller.exists() && std::fs::write(&uninstaller, &stub).is_err() {
        let _ = std::fs::rename(&uninstaller, dir.join("uninstall.old.exe"));
    }
    std::fs::write(&uninstaller, &stub).map_err(|e| format!("{UNINSTALLER}: {e}"))?;
    let outcome = (!test_mode()).then(|| package::register(dir, window, ask));
    let aumid = match &outcome {
        Some(package::Outcome::Ready(id)) => Some(id.as_str()),
        _ => None,
    };
    let (start, desk) = shortcut_paths(dir);
    if choice.start_menu {
        make_shortcut(&start, &exe, aumid)?;
    } else {
        let _ = std::fs::remove_file(&start);
    }
    if choice.desktop {
        make_shortcut(&desk, &exe, aumid)?;
    } else {
        let _ = std::fs::remove_file(&desk);
    }
    if !test_mode() {
        update_pins(&exe, aumid);
    }
    let key = uninstall_key();
    let text = |s: &str| RegValue::Text(s.to_string());
    let values = [
        ("DisplayName", text(APP)),
        ("DisplayVersion", text(env!("CARGO_PKG_VERSION"))),
        ("Publisher", text("Baamich")),
        ("URLInfoAbout", text("https://github.com/Baamich/Vervalivo")),
        (
            "DisplayIcon",
            RegValue::Text(format!("{},0", exe.display())),
        ),
        ("InstallLocation", RegValue::Text(dir.display().to_string())),
        (
            "UninstallString",
            RegValue::Text(format!("\"{}\" --uninstall", uninstaller.display())),
        ),
        ("NoModify", RegValue::Number(1)),
        ("NoRepair", RegValue::Number(1)),
        (
            "EstimatedSize",
            RegValue::Number((payload.len() / 1024) as u32),
        ),
    ];
    for (name, value) in values {
        unsafe { reg_set(&key, name, value) }.map_err(|e| format!("{name}: {e}"))?;
    }
    if choice.launch && !test_mode() {
        unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(exe.as_os_str()),
                PCWSTR::null(),
                &HSTRING::from(dir.as_os_str()),
                SW_SHOWNORMAL,
            );
        }
    }
    Ok(outcome)
}

/// Ветки реестра, которые пишет сам браузер: регистрация в Windows и адрес для Efirra.
const BROWSER_KEYS: [&str; 4] = [
    r"Software\Clients\StartMenuInternet\Vervalivo",
    r"Software\Classes\VervalivoURL",
    r"Software\Classes\VervalivoHTML",
    r"Software\Vervalivo",
];

/// `ask` — можно спросить права администратора, чтобы убрать сертификат пакета (UAC).
fn uninstall(dir: &Path, data: bool, window: Option<HWND>, ask: bool) -> Result<(), String> {
    let exe = dir.join(EXE);
    // открытый браузер не удалить: человек закрывает его сам
    if exe.exists() {
        let probe = dir.join("vervalivo.removing.exe");
        std::fs::rename(&exe, &probe).map_err(|_| close_first())?;
        if std::fs::remove_file(&probe).is_err() {
            let _ = std::fs::rename(&probe, &exe);
            return Err(close_first());
        }
    }
    // только свои файлы, по именам: в папке, вписанной руками, может лежать чужое
    for name in ["vervalivo.old.exe", "uninstall.old.exe", UNINSTALLER] {
        let _ = std::fs::remove_file(dir.join(name));
    }
    if !test_mode() {
        // браузер уже закрыт (проверено выше): Windows закрыла бы его вместе с пакетом
        let _ = package::unregister();
        let _ = package::untrust(window, ask);
    }
    let (start, desk) = shortcut_paths(dir);
    let _ = std::fs::remove_file(start);
    let _ = std::fs::remove_file(desk);
    if test_mode() {
        let _ = std::fs::remove_dir_all(dir.join("shortcuts"));
    }
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(uninstall_key()));
        if !test_mode() {
            for key in BROWSER_KEYS {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key));
            }
            let _ = RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\RegisteredApplications"),
                w!("Vervalivo"),
            );
        }
    }
    if data && !test_mode() {
        if let Some(local) = known(&FOLDERID_LocalAppData) {
            let _ = std::fs::remove_dir_all(local.join(APP));
        }
    }
    // себя удалить нельзя, пока работаем: через пару секунд после выхода — cmd без окна.
    // `rmdir` без `/s`: уйдёт только пустая папка, чужие файлы в ней целы
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let script = format!(
        "ping -n 3 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"",
        me.display(),
        dir.display()
    );
    let _ = std::process::Command::new("cmd.exe")
        .raw_arg(format!("/c {script}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    Ok(())
}

fn close_first() -> String {
    if words().install == "Установить" {
        "Vervalivo открыт: закрой его и нажми «Удалить» ещё раз.".into()
    } else {
        "Vervalivo is open: close it and press Remove again.".into()
    }
}

// ---------- окно ----------

const ID_DIR: i32 = 101;
const ID_BROWSE: i32 = 102;
const ID_START: i32 = 103;
const ID_DESK: i32 = 104;
const ID_LAUNCH: i32 = 105;
const ID_OK: i32 = 106;
const ID_CANCEL: i32 = 107;
const ID_STATUS: i32 = 108;
const ID_DATA: i32 = 109;

thread_local! {
    static REMOVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn item(window: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(Some(window), id).unwrap_or_default() }
}

fn checked(window: HWND, id: i32) -> bool {
    unsafe { SendMessageW(item(window, id), BM_GETCHECK, None, None).0 == 1 }
}

fn text_of(window: HWND, id: i32) -> String {
    let h = item(window, id);
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn set_text(window: HWND, id: i32, text: &str) {
    unsafe {
        let _ = SetWindowTextW(item(window, id), &HSTRING::from(text));
    }
}

fn pick_folder(window: HWND) -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
            .ok()?;
        dialog.Show(Some(window)).ok()?;
        let item = dialog.GetResult().ok()?;
        let path: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const _));
        // своя подпапка: выбрали «Программы» — встанем в «Программы\Vervalivo»
        text.map(|t| {
            let p = PathBuf::from(&t);
            if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(APP)) {
                t
            } else {
                p.join(APP).display().to_string()
            }
        })
    }
}

fn on_ok(window: HWND) {
    let w = words();
    if DONE.get() {
        unsafe { PostQuitMessage(0) };
        return;
    }
    let result = if REMOVE.get() {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        uninstall(&dir, checked(window, ID_DATA), Some(window), true)
            .map(|_| w.done_remove.to_string())
    } else {
        let choice = Choice {
            dir: PathBuf::from(text_of(window, ID_DIR).trim()),
            start_menu: checked(window, ID_START),
            desktop: checked(window, ID_DESK),
            launch: checked(window, ID_LAUNCH),
        };
        set_text(window, ID_STATUS, "…");
        install(&choice, Some(window), true).map(|outcome| match outcome {
            Some(package::Outcome::Declined) => w.no_group.to_string(),
            Some(package::Outcome::Failed(e)) => format!("{} {e}", w.group_failed),
            _ => w.done_install.to_string(),
        })
    };
    match result {
        Ok(done) => {
            DONE.set(true);
            set_text(window, ID_STATUS, &done);
            set_text(window, ID_OK, w.close);
            unsafe {
                let _ = ShowWindow(item(window, ID_CANCEL), SW_HIDE);
                for id in [ID_DIR, ID_BROWSE, ID_START, ID_DESK, ID_LAUNCH, ID_DATA] {
                    let _ = EnableWindow(item(window, id), false);
                }
            }
        }
        Err(e) => set_text(window, ID_STATUS, &format!("{}: {e}", w.failed)),
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as i32;
            match id {
                ID_BROWSE => {
                    if let Some(dir) = pick_folder(window) {
                        set_text(window, ID_DIR, &dir);
                    }
                }
                ID_OK => on_ok(window),
                ID_CANCEL => PostQuitMessage(0),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(window, msg, wparam, lparam),
    }
}

fn ui_font(scale: f32) -> HFONT {
    unsafe {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let _ = SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            Some(&mut metrics as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        // шрифт системы для 96 точек: под свой масштаб
        metrics.lfMessageFont.lfHeight = (metrics.lfMessageFont.lfHeight as f32 * scale) as i32;
        CreateFontIndirectW(&metrics.lfMessageFont)
    }
}

fn run_window(remove: bool) {
    let w = words();
    REMOVE.set(remove);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let scale = GetDpiForSystem() as f32 / 96.0;
        let px = |v: i32| (v as f32 * scale) as i32;
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("VervalivoSetup");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
            ..Default::default()
        });
        let _ = COLOR_WINDOW;
        let (width, height) = (px(520), px(if remove { 230 } else { 290 }));
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let _ = AdjustWindowRect(&mut rect, style, false);
        let (ww, wh) = (rect.right - rect.left, rect.bottom - rect.top);
        let x = (GetSystemMetrics(SM_CXSCREEN) - ww) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - wh) / 2;
        let title = if remove {
            w.title_remove
        } else {
            w.title_install
        };
        let Ok(window) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &HSTRING::from(title),
            style,
            x,
            y,
            ww,
            wh,
            None,
            None,
            Some(instance.into()),
            None,
        ) else {
            return;
        };
        let font = ui_font(scale);
        let child = |kind: PCWSTR,
                     text: &str,
                     extra: WINDOW_STYLE,
                     id: i32,
                     x: i32,
                     y: i32,
                     cw: i32,
                     ch: i32| {
            if let Ok(h) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                kind,
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | extra,
                px(x),
                px(y),
                px(cw),
                px(ch),
                Some(window),
                Some(HMENU(id as isize as *mut _)),
                Some(instance.into()),
                None,
            ) {
                SendMessageW(
                    h,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        };
        let checkbox = WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP;
        let button = WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP;
        if remove {
            child(
                w!("STATIC"),
                w.intro_remove,
                WINDOW_STYLE(0),
                0,
                20,
                18,
                480,
                40,
            );
            child(
                w!("BUTTON"),
                w.remove_data,
                checkbox,
                ID_DATA,
                20,
                70,
                480,
                24,
            );
            child(
                w!("STATIC"),
                "",
                WINDOW_STYLE(0),
                ID_STATUS,
                20,
                110,
                480,
                50,
            );
            child(w!("BUTTON"), w.cancel, button, ID_CANCEL, 300, 180, 100, 30);
            child(
                w!("BUTTON"),
                w.remove,
                button | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
                ID_OK,
                410,
                180,
                100,
                30,
            );
        } else {
            child(w!("STATIC"), w.intro, WINDOW_STYLE(0), 0, 20, 18, 480, 36);
            child(w!("STATIC"), w.folder, WINDOW_STYLE(0), 0, 20, 64, 60, 24);
            child(
                w!("EDIT"),
                &default_dir().display().to_string(),
                WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                ID_DIR,
                80,
                60,
                320,
                26,
            );
            child(w!("BUTTON"), w.browse, button, ID_BROWSE, 410, 59, 100, 28);
            child(
                w!("BUTTON"),
                w.start_menu,
                checkbox,
                ID_START,
                20,
                104,
                480,
                24,
            );
            child(w!("BUTTON"), w.desktop, checkbox, ID_DESK, 20, 132, 480, 24);
            child(
                w!("BUTTON"),
                w.launch,
                checkbox,
                ID_LAUNCH,
                20,
                160,
                480,
                24,
            );
            child(
                w!("STATIC"),
                "",
                WINDOW_STYLE(0),
                ID_STATUS,
                20,
                196,
                480,
                40,
            );
            child(w!("BUTTON"), w.cancel, button, ID_CANCEL, 300, 245, 100, 30);
            child(
                w!("BUTTON"),
                w.install,
                button | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
                ID_OK,
                410,
                245,
                100,
                30,
            );
            for id in [ID_START, ID_DESK, ID_LAUNCH] {
                SendMessageW(item(window, id), BM_SETCHECK, Some(WPARAM(1)), None);
            }
        }
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(window);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // Tab и Enter между полями, как в диалоге
            if !IsDialogMessageW(window, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = DestroyWindow(window);
    }
}

pub fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let remove = args.iter().any(|a| a == "--uninstall");
    if args.iter().any(|a| a == "--silent") {
        let dir = args
            .iter()
            .position(|a| a == "--dir")
            .and_then(|i| args.get(i + 1))
            .map(PathBuf::from);
        let result = if remove {
            let dir = dir
                .or_else(|| {
                    std::env::current_exe()
                        .ok()?
                        .parent()
                        .map(Path::to_path_buf)
                })
                .unwrap_or_default();
            uninstall(&dir, false, None, false)
        } else {
            // без окна UAC не спрашиваем: пакет — только если сертификат уже доверен
            install(
                &Choice {
                    dir: dir.unwrap_or_else(default_dir),
                    start_menu: true,
                    desktop: true,
                    launch: false,
                },
                None,
                false,
            )
            .map(|_| ())
        };
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    run_window(remove);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ярлык с AppUserModelID пакета и без него (пакета нет — ID убирается).
    #[test]
    fn shortcut_aumid() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let dir = std::env::temp_dir().join(format!("vervalivo-lnk-{}", std::process::id()));
        let link = dir.join("Vervalivo.lnk");
        let target = std::env::current_exe().unwrap();
        make_shortcut(&link, &target, Some("Vervalivo_t1msny7chejhj!Vervalivo")).unwrap();
        make_shortcut(&link, &target, None).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn payload_round_trip() {
        let stub = b"MZstub".to_vec();
        let payload = b"MZbrowser".to_vec();
        let mut file = stub.clone();
        file.extend_from_slice(&payload);
        file.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        file.extend_from_slice(MAGIC);
        assert_eq!(split(file), (stub.clone(), Some(payload)));
        // установленная копия без хвоста — только удаление
        assert_eq!(split(stub.clone()), (stub, None));
        // испорченная длина не принимается за браузер
        let mut bad = b"MZx".to_vec();
        bad.extend_from_slice(&999u64.to_le_bytes());
        bad.extend_from_slice(MAGIC);
        assert!(split(bad).1.is_none());
    }
}

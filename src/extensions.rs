//! Расширения Chrome: распакованные папки в `Extensions/` рядом с профилем.
//! WebView2 ставит их только из папки; установка из магазина — шаг 5.1.
//! Своей панели кнопок у WebView2 нет: значок и окно кнопки берём из manifest.json сами.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    take_pwstr, BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler,
    ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler,
};
use windows::core::{Interface, HSTRING, PWSTR};

use crate::browser::{Event, Queue};

/// Кнопка расширения на панели.
#[derive(Clone, Debug, PartialEq)]
pub struct Ext {
    pub id: String,
    /// Папка в `Extensions/`: её имя — id в магазине, если ставили оттуда.
    pub dir: PathBuf,
    pub name: String,
    /// Страница окна кнопки (`action.default_popup`), путь внутри расширения.
    pub popup: Option<String>,
    /// Значок как `data:image/png;base64,…`: панель не может читать файлы расширения.
    pub icon: Option<String>,
    /// Выключено человеком: не работает, кнопки на панели нет, но не удалено.
    pub enabled: bool,
    /// Страница настроек (`options_ui.page` или `options_page`), путь внутри расширения.
    pub options: Option<String>,
    /// Умеет менять прокси — VPN-расширение (`vpn.rs`).
    pub proxy: bool,
}

impl Ext {
    /// Имя папки: в отличие от номера, не меняется.
    pub fn folder(&self) -> String {
        self.dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// Выключенные расширения — по имени папки (id WebView2 меняется, папка — нет).
fn off_file(dir: &Path) -> PathBuf {
    dir.join("disabled.json")
}

pub fn off_list(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(off_file(dir))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default()
}

fn save_off_list(dir: &Path, list: &[String]) {
    let _ = std::fs::write(off_file(dir), serde_json::json!(list).to_string());
}

/// Включить или выключить; помним между запусками.
pub fn set_enabled(view: &ICoreWebView2, ext: &Ext, on: bool) {
    if let (Some(root), Some(folder)) = (ext.dir.parent(), ext.dir.file_name()) {
        let folder = folder.to_string_lossy().into_owned();
        let mut list = off_list(root);
        list.retain(|f| *f != folder);
        if !on {
            list.push(folder);
        }
        save_off_list(root, &list);
    }
    let Some(profile) = profile(view) else { return };
    enable(&profile, ext.id.clone(), on);
}

fn enable(profile: &ICoreWebView2Profile7, id: String, on: bool) {
    unsafe {
        let _ = profile.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(
            Box::new(move |result, list| {
                let Some(list) = list.filter(|_| result.is_ok()) else {
                    return Ok(());
                };
                let mut count = 0u32;
                list.Count(&mut count)?;
                for i in 0..count {
                    let ext = list.GetValueAtIndex(i)?;
                    let mut eid = PWSTR::null();
                    ext.Id(&mut eid)?;
                    if take_pwstr(eid) == id {
                        ext.Enable(
                            on,
                            &BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(()))),
                        )?;
                    }
                }
                Ok(())
            }),
        ));
    }
}

fn profile(view: &ICoreWebView2) -> Option<ICoreWebView2Profile7> {
    let p = unsafe {
        view.cast::<ICoreWebView2_13>()
            .and_then(|v| v.Profile())
            .and_then(|p| p.cast::<ICoreWebView2Profile7>())
    };
    if p.is_err() {
        eprintln!("[vervalivo] расширения: WebView2 слишком старый");
    }
    p.ok()
}

/// Номер, который WebView2 даёт распакованной папке без `"key"`: SHA-256 пути в UTF-16, как у Chromium
/// (проверено 2026-11-30 на своём расширении).
pub fn path_id(dir: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    let bytes: Vec<u8> = dir
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::store::id_of_key(&bytes)
}

/// Записи профиля, которые больше не нужны: номер папки по старому пути (до переезда Vzorra →
/// Vervalivo) и номер по пути у папки, которая теперь с ключом магазина и получит его номер.
fn stale_ids(folders: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for folder in folders {
        if let Some(old) = crate::rename::old_path(folder).and_then(|p| path_id(&p)) {
            out.push(old);
        }
        if crate::store::has_key(folder) {
            out.extend(path_id(folder));
        }
    }
    out
}

/// Поставить все папки из `Extensions/`. Когда все ответили (встали или нет) — `ExtensionsReady`:
/// первые переходы вкладок ждут его, иначе прокси или блокировщик включался посреди загрузки
/// страницы, и та оставалась недогруженной.
/// `updated` — папки, которые только что обновились: их ставим заново в любом случае.
pub fn load(view: &ICoreWebView2, dir: &Path, queue: &Rc<Queue>, updated: &[String]) {
    let ready = || queue.push(crate::browser::Event::ExtensionsReady);
    let Ok(entries) = std::fs::read_dir(dir) else {
        ready();
        return;
    };
    let Some(profile) = profile(view) else {
        ready();
        return;
    };
    // только папки расширений: служебные (`.updates`, `.removed-…`) и файлы — мимо
    let folders: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let hidden = p
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'));
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
            if hidden
                && name
                    .as_deref()
                    .is_some_and(|n| n.starts_with(".removed-") || n == crate::store::PENDING)
            {
                // скачанное, но не подтверждённое в прошлый раз (окно закрыли) — тоже прочь
                // удалённое в прошлый раз, что не стёрлось сразу (файлы были заняты)
                let _ = std::fs::remove_dir_all(p);
            }
            !hidden && p.join("manifest.json").is_file()
        })
        .collect();
    if folders.is_empty() {
        ready();
        return;
    }
    let stale = stale_ids(&folders);
    let off_names = off_list(dir);
    let updated = updated.to_vec();
    let queue = queue.clone();
    let start_profile = profile.clone();
    let handler =
        ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |result, list| unsafe {
            // что уже стоит в профиле: номер → (расширение, включено ли)
            let mut installed = Vec::new();
            if let Some(list) = list.filter(|_| result.is_ok()) {
                let mut count = 0u32;
                let _ = list.Count(&mut count);
                for i in 0..count {
                    let Ok(ext) = list.GetValueAtIndex(i) else {
                        continue;
                    };
                    let mut eid = PWSTR::null();
                    let _ = ext.Id(&mut eid);
                    let eid = take_pwstr(eid);
                    if stale.contains(&eid) {
                        // папки по этому номеру уже нет: запись убираем, данные её не нужны
                        let _ = ext.Remove(&BrowserExtensionRemoveCompletedHandler::create(
                            Box::new(|_| Ok(())),
                        ));
                        continue;
                    }
                    let mut on = windows::core::BOOL(1);
                    let _ = ext.IsEnabled(&mut on);
                    installed.push((eid, ext, on.as_bool()));
                }
            }
            // профиль помнит поставленное и сам поднимает его с движком; повторная установка той
            // же папки — переустановка (документация `AddBrowserExtension`), у AdBlock — 16 с
            // (2026-12-11), и всё это время первые вкладки ждали. Ставим только то, чего в
            // профиле нет: новое, обновлённое (новое содержимое папки WebView2 из профиля
            // убирает сам) и папки, номер которых заранее не узнать
            let mut to_add = std::collections::VecDeque::new();
            let mut to_enable = Vec::new();
            for folder in &folders {
                let name = folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let want_on = !off_names.contains(&name);
                let found = folder_id(folder)
                    .filter(|_| !updated.contains(&name))
                    .and_then(|id| {
                        installed
                            .iter()
                            .find(|(eid, _, _)| *eid == id)
                            .map(|(eid, ext, on)| (eid.clone(), ext.clone(), *on))
                    });
                match found {
                    Some((eid, ext, on)) => {
                        let mut ext_name = PWSTR::null();
                        let _ = ext.Name(&mut ext_name);
                        if on != want_on {
                            let _ = ext.Enable(
                                want_on,
                                &BrowserExtensionEnableCompletedHandler::create(Box::new(|_| {
                                    Ok(())
                                })),
                            );
                        }
                        let mut info = describe(folder, eid, take_pwstr(ext_name));
                        info.enabled = want_on;
                        queue.push(Event::Extension(info));
                    }
                    None => {
                        // выключенное WebView2 помнит, и такую папку поставить снова не даёт:
                        // сначала включить, потом ставить (выключит снова `add`)
                        if let Some(id) = folder_id(folder) {
                            if let Some((_, ext, false)) =
                                installed.iter().find(|(eid, _, _)| *eid == id)
                            {
                                to_enable.push(ext.clone());
                            }
                        }
                        to_add.push_back(folder.clone());
                    }
                }
            }
            let profile = start_profile.clone();
            let q = queue.clone();
            let go = move || add_in_turn(profile.clone(), to_add.clone(), q.clone());
            if to_enable.is_empty() {
                go();
                return Ok(());
            }
            let left = Rc::new(std::cell::Cell::new(to_enable.len()));
            let go: Rc<dyn Fn()> = Rc::new(go);
            for ext in to_enable {
                let mine = left.clone();
                let go = go.clone();
                let done = BrowserExtensionEnableCompletedHandler::create(Box::new(move |_| {
                    mine.set(mine.get() - 1);
                    if mine.get() == 0 {
                        go();
                    }
                    Ok(())
                }));
                if ext.Enable(true, &done).is_err() {
                    left.set(left.get() - 1);
                }
            }
            if left.get() == 0 {
                go();
            }
            Ok(())
        }));
    unsafe {
        if profile.GetBrowserExtensions(&handler).is_err() {
            ready();
        }
    }
}

/// Номер, под которым папка стоит в профиле: с ключом магазина — имя папки (номер магазина,
/// `store::store_key`), без ключа — от пути. Ключ есть, а имя не номер — не знаем (`None`).
fn folder_id(folder: &Path) -> Option<String> {
    if crate::store::has_key(folder) {
        let name = folder.file_name()?.to_string_lossy().into_owned();
        return crate::store::is_id(&name).then_some(name);
    }
    path_id(folder)
}

/// Поставить одну распакованную папку (после установки из магазина).
pub fn add_folder(view: &ICoreWebView2, path: PathBuf, queue: &Rc<Queue>) {
    if let Some(profile) = profile(view) {
        add(&profile, path, queue, None);
    }
}

/// Служебное расширение не из `Extensions/` (`vpn.rs`): в списках его нет, номер — событием.
/// Стоит и не менялось — не переустанавливаем.
pub fn ensure_helper(view: &ICoreWebView2, dir: PathBuf, changed: bool, queue: &Rc<Queue>) {
    let Some(profile) = profile(view) else {
        queue.push(Event::VpnHelper(None));
        return;
    };
    let q = queue.clone();
    let start = profile.clone();
    let handler =
        ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |result, list| unsafe {
            let want = path_id(&dir);
            if let Some(list) = list.filter(|_| result.is_ok() && !changed) {
                let mut count = 0u32;
                let _ = list.Count(&mut count);
                for i in 0..count {
                    let mut id = PWSTR::null();
                    list.GetValueAtIndex(i)?.Id(&mut id)?;
                    let id = take_pwstr(id);
                    if Some(&id) == want.as_ref() {
                        q.push(Event::VpnHelper(Some(id)));
                        return Ok(());
                    }
                }
            }
            let answer = q.clone();
            let done = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(
                move |result, extension| {
                    let mut id = PWSTR::null();
                    let id = match (result, extension) {
                        (Ok(()), Some(ext)) => ext.Id(&mut id).ok().map(|_| take_pwstr(id)),
                        (result, _) => {
                            eprintln!("[vervalivo] служебное расширение VPN: {result:?}");
                            None
                        }
                    };
                    answer.push(Event::VpnHelper(id));
                    Ok(())
                },
            ));
            if start
                .AddBrowserExtension(&HSTRING::from(dir.as_os_str()), &done)
                .is_err()
            {
                q.push(Event::VpnHelper(None));
            }
            Ok(())
        }));
    if unsafe { profile.GetBrowserExtensions(&handler) }.is_err() {
        queue.push(Event::VpnHelper(None));
    }
}

/// Убрать расширение из профиля и его папку с диска. Сначала профиль, потом папка: пока
/// расширение работает, его файлы заняты. Не стёрлась — переименовываем, дочистим при запуске,
/// иначе наполовину удалённая папка встала бы снова.
pub fn remove(view: &ICoreWebView2, ext: &Ext) {
    let dir = ext.dir.clone();
    let wipe = move || {
        if std::fs::remove_dir_all(&dir).is_err() && dir.exists() {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let _ = std::fs::rename(&dir, dir.with_file_name(format!(".removed-{name}-{stamp}")));
        }
    };
    let Some(profile) = profile(view) else {
        wipe();
        return;
    };
    let id = ext.id.clone();
    unsafe {
        let _ = profile.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(
            Box::new(move |result, list| {
                let Some(list) = list.filter(|_| result.is_ok()) else {
                    wipe();
                    return Ok(());
                };
                let mut count = 0u32;
                list.Count(&mut count)?;
                let mut found = false;
                for i in 0..count {
                    let ext = list.GetValueAtIndex(i)?;
                    let mut eid = PWSTR::null();
                    ext.Id(&mut eid)?;
                    if take_pwstr(eid) == id {
                        found = true;
                        let wipe = wipe.clone();
                        ext.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(
                            move |_| {
                                wipe();
                                Ok(())
                            },
                        )))?;
                    }
                }
                if !found {
                    wipe();
                }
                Ok(())
            }),
        ));
    }
}

/// Папки запуска — по одной: следующая, когда ответила прошлая; после последней —
/// `ExtensionsReady`. Все сразу WebView2 158 ставит первую за 0,15 с, а остальные отвечают
/// через ~21 с (проверено 2026-12-11 на четырёх расширениях MV3), и всё это время первые
/// вкладки стояли пустыми.
fn add_in_turn(
    profile: ICoreWebView2Profile7,
    mut folders: std::collections::VecDeque<PathBuf>,
    queue: Rc<Queue>,
) {
    let Some(folder) = folders.pop_front() else {
        queue.push(crate::browser::Event::ExtensionsReady);
        return;
    };
    let next: Rc<dyn Fn()> = {
        let profile = profile.clone();
        let queue = queue.clone();
        let rest = RefCell::new(Some(folders));
        Rc::new(move || {
            if let Some(rest) = rest.borrow_mut().take() {
                add_in_turn(profile.clone(), rest, queue.clone());
            }
        })
    };
    add(&profile, folder, &queue, Some(next));
}

/// `answered` — зовётся, когда WebView2 ответил (встало расширение или нет).
fn add(
    profile: &ICoreWebView2Profile7,
    path: PathBuf,
    queue: &Rc<Queue>,
    answered: Option<Rc<dyn Fn()>>,
) {
    let answered = move || {
        if let Some(f) = &answered {
            f();
        }
    };
    {
        if !path.join("manifest.json").is_file() {
            answered();
            return;
        }
        let folder = path.clone();
        let q = queue.clone();
        let done = answered.clone();
        let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(
            move |result, extension| {
                match (result, extension) {
                    (Ok(()), Some(ext)) => {
                        let mut name = PWSTR::null();
                        let mut id = PWSTR::null();
                        unsafe {
                            let _ = ext.Name(&mut name);
                            let _ = ext.Id(&mut id);
                        }
                        let mut info = describe(&folder, take_pwstr(id), take_pwstr(name));
                        // выключенное в прошлый раз — выключить снова
                        let off = folder.parent().is_some_and(|root| {
                            let name = folder.file_name().map(|n| n.to_string_lossy().into_owned());
                            off_list(root).iter().any(|f| Some(f) == name.as_ref())
                        });
                        unsafe {
                            let _ = ext.Enable(
                                !off,
                                &BrowserExtensionEnableCompletedHandler::create(Box::new(|_| {
                                    Ok(())
                                })),
                            );
                        }
                        info.enabled = !off;
                        q.push(Event::Extension(info));
                    }
                    (Err(e), _) => {
                        eprintln!("[vervalivo] расширение {} не встало: {e}", folder.display())
                    }
                    _ => eprintln!("[vervalivo] расширение {}: пустой ответ", folder.display()),
                }
                done();
                Ok(())
            },
        ));
        unsafe {
            if let Err(e) = profile.AddBrowserExtension(&HSTRING::from(path.as_os_str()), &handler)
            {
                eprintln!("[vervalivo] расширение {}: {e}", path.display());
                answered();
            }
        }
    }
}

/// Кнопка из manifest.json: MV3 `action`, MV2 `browser_action`, значок — самый крупный до 32 px.
pub fn describe(dir: &Path, id: String, name: String) -> Ext {
    let manifest: Value = std::fs::read_to_string(dir.join("manifest.json"))
        .ok()
        .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default();
    let action = if manifest["action"].is_object() {
        &manifest["action"]
    } else {
        &manifest["browser_action"]
    };
    let popup = action["default_popup"]
        .as_str()
        .filter(|p| !p.is_empty())
        .map(|p| p.trim_start_matches('/').to_string());
    let icon = icon_path(&action["default_icon"])
        .or_else(|| icon_path(&manifest["icons"]))
        .and_then(|p| safe_join(dir, &p))
        .and_then(|p| std::fs::read(p).ok())
        .filter(|bytes| bytes.len() < 512 * 1024 && bytes.starts_with(b"\x89PNG"))
        .map(|bytes| format!("data:image/png;base64,{}", base64(&bytes)));
    let options = manifest["options_ui"]["page"]
        .as_str()
        .or_else(|| manifest["options_page"].as_str())
        .filter(|p| !p.is_empty() && !p.contains(".."))
        .map(|p| p.trim_start_matches('/').to_string());
    let proxy = ["permissions", "optional_permissions"]
        .iter()
        .filter_map(|k| manifest[*k].as_array())
        .flatten()
        .any(|p| p == "proxy");
    Ext {
        id,
        dir: dir.to_path_buf(),
        name,
        popup,
        icon,
        enabled: true,
        options,
        proxy,
    }
}

fn icon_path(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_string());
    }
    let map = v.as_object()?;
    let mut sizes: Vec<(u32, &str)> = map
        .iter()
        .filter_map(|(k, p)| Some((k.parse().ok()?, p.as_str()?)))
        .collect();
    sizes.sort();
    sizes
        .iter()
        .rev()
        .find(|(s, _)| *s <= 32)
        .or_else(|| sizes.first())
        .map(|(_, p)| p.to_string())
}

/// Путь внутри папки расширения, без выхода наружу через `..`.
fn safe_join(dir: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim_start_matches('/');
    if rel.split(['/', '\\']).any(|p| p == ".." || p.contains(':')) {
        return None;
    }
    Some(dir.join(rel))
}

pub use crate::pages::base64;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn id_of_an_unpacked_folder_is_from_its_path() {
        // как у Chromium: SHA-256 пути в UTF-16; сверено с номером настоящего расширения 2026-11-30
        assert_eq!(
            path_id(Path::new(r"C:\e\Extensions\abc")).as_deref(),
            Some("egflhlcikchnieagfbabkehbenjbednc")
        );
    }

    #[test]
    fn manifest_bits() {
        let v: Value =
            serde_json::from_str(r#"{"16": "a.png", "32": "b.png", "128": "c.png"}"#).unwrap();
        assert_eq!(icon_path(&v).as_deref(), Some("b.png"));
        assert_eq!(icon_path(&Value::from("x.png")).as_deref(), Some("x.png"));
        assert!(safe_join(Path::new("C:\\e"), "../evil.png").is_none());
        assert!(safe_join(Path::new("C:\\e"), "C:/evil.png").is_none());
        assert!(safe_join(Path::new("C:\\e"), "/img/a.png").is_some());

        let dir = std::env::temp_dir().join(format!("vervalivo-ext-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"browser_action": {"default_popup": "/p.html", "default_icon": "i.png"},
                "options_ui": {"page": "/opt.html"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("i.png"), b"\x89PNGxyz").unwrap();
        let e = describe(&dir, "id".into(), "Имя".into());
        assert_eq!(e.popup.as_deref(), Some("p.html"));
        assert!(e.icon.unwrap().starts_with("data:image/png;base64,iVBO"));
        assert_eq!(e.options.as_deref(), Some("opt.html"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

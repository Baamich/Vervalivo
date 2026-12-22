//! Загрузки: своя панель вместо окна WebView2 (с надписью Edge). Ход загрузки — из
//! `ICoreWebView2DownloadOperation`, готовые — в `downloads.json` (последние 100).

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{take_pwstr, BytesReceivedChangedEventHandler, StateChangedEventHandler};
use windows::core::{Result as WinResult, BOOL, HSTRING, PWSTR};

use crate::browser::{Event, Queue};

/// Больше не помним: список в панели короткий, файл маленький.
const LIMIT: usize = 100;
/// Столько строк показывает панель.
const SHOWN: usize = 30;

pub struct Download {
    pub id: u32,
    op: Option<ICoreWebView2DownloadOperation>,
    url: String,
    pub path: String,
    total: i64,
    received: i64,
    /// "progress", "paused", "done", "failed", "cancelled".
    state: &'static str,
    started: u64,
    /// Из приватного окна: на диск не пишем.
    private: bool,
    /// Вкладка, с которой качается: пока идёт загрузка, она не засыпает и не выгружается.
    tab: u32,
    /// Готового файла уже нет на месте. Диск смотрим, когда открывают список (`check_files`), а
    /// не на каждое обновление панели: файл мог лежать на уснувшем или сетевом диске.
    gone: bool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct Downloads {
    list: Vec<Download>,
    next_id: u32,
    file: PathBuf,
    /// Когда последний раз сообщали панели о ходе: чаще 4 раз в секунду не надо.
    shown: Instant,
}

impl Downloads {
    pub fn load(dir: &Path) -> Self {
        let file = dir.join("downloads.json");
        let mut list = Vec::new();
        let mut next_id = 1;
        if let Some(v) = crate::files::read_json(&file) {
            for d in v.as_array().into_iter().flatten().take(LIMIT) {
                let state = match d["state"].as_str() {
                    Some("done") => "done",
                    Some("cancelled") => "cancelled",
                    _ => "failed",
                };
                list.push(Download {
                    id: next_id,
                    op: None,
                    url: d["url"].as_str().unwrap_or_default().to_string(),
                    path: d["path"].as_str().unwrap_or_default().to_string(),
                    total: d["total"].as_i64().unwrap_or(0),
                    received: d["received"].as_i64().unwrap_or(0),
                    state,
                    started: d["started"].as_u64().unwrap_or(0),
                    private: false,
                    tab: 0,
                    gone: false,
                });
                next_id += 1;
            }
        }
        Self {
            list,
            next_id,
            file,
            shown: Instant::now(),
        }
    }

    fn save(&self) {
        let list: Vec<_> = self
            .list
            .iter()
            .filter(|d| !d.private)
            .filter(|d| d.op.is_none() || matches!(d.state, "done" | "failed" | "cancelled"))
            .map(|d| {
                json!({
                    "url": d.url, "path": d.path, "total": d.total, "received": d.received,
                    "state": d.state, "started": d.started,
                })
            })
            .collect();
        let text = Value::Array(list).to_string();
        crate::files::write_later(&self.file, text);
    }

    /// Новая загрузка: следим за ходом, окно WebView2 не показываем.
    pub unsafe fn start(
        &mut self,
        args: &ICoreWebView2DownloadStartingEventArgs,
        queue: &Rc<Queue>,
        private: bool,
        tab: u32,
    ) -> WinResult<()> {
        args.SetHandled(true)?;
        let op = args.DownloadOperation()?;
        let id = self.next_id;
        self.next_id += 1;
        let mut token = 0i64;
        let q = queue.clone();
        op.add_BytesReceivedChanged(
            &BytesReceivedChangedEventHandler::create(Box::new(move |_, _| {
                q.push(Event::DownloadChanged(id, false));
                Ok(())
            })),
            &mut token,
        )?;
        let q = queue.clone();
        op.add_StateChanged(
            &StateChangedEventHandler::create(Box::new(move |_, _| {
                q.push(Event::DownloadChanged(id, true));
                Ok(())
            })),
            &mut token,
        )?;
        let mut url = PWSTR::null();
        let _ = op.Uri(&mut url);
        let mut path = PWSTR::null();
        let _ = args.ResultFilePath(&mut path);
        let mut total = 0i64;
        let _ = op.TotalBytesToReceive(&mut total);
        self.list.insert(
            0,
            Download {
                id,
                op: Some(op),
                url: take_pwstr(url),
                path: take_pwstr(path),
                total,
                received: 0,
                state: "progress",
                started: now(),
                private,
                tab,
                gone: false,
            },
        );
        // лишнее — с конца, но идущую загрузку из списка не выкидываем
        while self.list.len() > LIMIT {
            let Some(i) = self.list.iter().rposition(|d| d.op.is_none()) else {
                break;
            };
            self.list.remove(i);
        }
        Ok(())
    }

    /// Загрузка продвинулась или сменила состояние. `true` — пора обновить панель.
    pub fn changed(&mut self, id: u32, state_changed: bool) -> bool {
        let Some(d) = self.list.iter_mut().find(|d| d.id == id) else {
            return false;
        };
        let Some(op) = &d.op else { return false };
        unsafe {
            let _ = op.BytesReceived(&mut d.received);
            let mut total = 0i64;
            if op.TotalBytesToReceive(&mut total).is_ok() && total > 0 {
                d.total = total;
            }
            let mut path = PWSTR::null();
            if op.ResultFilePath(&mut path).is_ok() {
                let p = take_pwstr(path);
                if !p.is_empty() {
                    d.path = p;
                }
            }
            let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
            let _ = op.State(&mut state);
            let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
            let _ = op.InterruptReason(&mut reason);
            d.state = match state {
                COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => "done",
                COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED
                    if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED =>
                {
                    "cancelled"
                }
                COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED
                    if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED =>
                {
                    "paused"
                }
                COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => {
                    let mut can = BOOL(0);
                    let _ = op.CanResume(&mut can);
                    if can.as_bool() {
                        "paused"
                    } else {
                        "failed"
                    }
                }
                _ => {
                    if d.state == "paused" {
                        // пауза в WebView2 158 состояние не меняет: помним сами
                        "paused"
                    } else {
                        "progress"
                    }
                }
            };
        }
        let finished = matches!(d.state, "done" | "failed" | "cancelled");
        if finished {
            d.op = None;
        }
        if state_changed || finished {
            self.save();
            return true;
        }
        if self.shown.elapsed().as_millis() >= 250 {
            self.shown = Instant::now();
            return true;
        }
        false
    }

    /// Перечитать все идущие загрузки: о конце WebView2 иногда не сообщает (вкладку закрыли
    /// или усыпили), и готовый файл висел в списке «качается». `true` — список изменился.
    pub fn refresh(&mut self) -> bool {
        let ids: Vec<u32> = self
            .list
            .iter()
            .filter(|d| d.op.is_some())
            .map(|d| d.id)
            .collect();
        let mut changed = false;
        for id in ids {
            changed |= self.changed(id, false);
            let Some(d) = self.list.iter_mut().find(|d| d.id == id) else {
                continue;
            };
            // WebView2 молчит, а файл уже на месте под своим именем: Chromium переименовывает
            // недокачанный файл в окончательный только в самом конце
            let size = std::fs::metadata(&d.path)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len() as i64);
            let whole = size.is_some_and(|n| d.total <= 0 || n == d.total);
            if d.op.is_some() && d.state == "progress" && whole {
                d.state = "done";
                d.received = size.unwrap_or(d.received);
                d.op = None;
                self.save();
                changed = true;
            }
        }
        changed
    }

    /// Список открыли: на месте ли готовые файлы. `true` — что-то изменилось.
    pub fn check_files(&mut self) -> bool {
        let mut changed = false;
        for d in self.list.iter_mut().take(SHOWN) {
            let gone = d.state == "done" && !Path::new(&d.path).is_file();
            changed |= gone != d.gone;
            d.gone = gone;
        }
        changed
    }

    /// Вкладки, с которых сейчас что-то качается.
    pub fn busy_tabs(&self) -> Vec<u32> {
        self.list
            .iter()
            .filter(|d| d.op.is_some())
            .map(|d| d.tab)
            .collect()
    }

    /// Действие из панели. `true` — список изменился.
    pub fn action(&mut self, id: u32, action: &str) -> bool {
        let Some(index) = self.list.iter().position(|d| d.id == id) else {
            return false;
        };
        let d = &mut self.list[index];
        unsafe {
            match (action, &d.op) {
                ("pause", Some(op)) => {
                    let _ = op.Pause();
                    d.state = "paused";
                }
                ("resume", Some(op)) => {
                    let _ = op.Resume();
                    d.state = "progress";
                }
                ("cancel", Some(op)) => {
                    let _ = op.Cancel();
                }
                ("open", _) if d.state == "done" => open(&d.path),
                ("folder", _) => show_in_folder(&d.path),
                ("remove", None) => {
                    self.list.remove(index);
                    self.save();
                }
                _ => return false,
            }
        }
        true
    }

    /// Убрать из списка всё, что уже не качается.
    pub fn clear(&mut self) {
        self.list.retain(|d| d.op.is_some());
        self.save();
    }

    pub fn to_value(&self) -> Value {
        let list: Vec<_> = self
            .list
            .iter()
            .take(SHOWN)
            .map(|d| {
                let name = Path::new(&d.path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| d.url.clone());
                json!({
                    "id": d.id, "name": name, "url": d.url, "total": d.total,
                    "received": d.received, "state": d.state, "exists": !d.gone,
                })
            })
            .collect();
        Value::Array(list)
    }

    /// Ход всех текущих загрузок для кольца на кнопке: (сколько качается, доля 0…1).
    pub fn progress(&self) -> (usize, f64) {
        let active: Vec<_> = self
            .list
            .iter()
            .filter(|d| matches!(d.state, "progress" | "paused"))
            .collect();
        let total: i64 = active.iter().map(|d| d.total.max(0)).sum();
        let received: i64 = active.iter().map(|d| d.received.max(0)).sum();
        let share = if total > 0 {
            received as f64 / total as f64
        } else {
            0.0
        };
        (active.len(), share.clamp(0.0, 1.0))
    }
}

/// Открыть готовый файл тем, чем открывает Windows.
fn open(path: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &HSTRING::from(path),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Проводник с выделенным файлом (если файла нет — его папка).
fn show_in_folder(path: &str) {
    use std::os::windows::process::CommandExt;
    let p = Path::new(path);
    let mut cmd = std::process::Command::new("explorer.exe");
    if p.is_file() {
        cmd.raw_arg(format!("/select,\"{path}\""));
    } else if let Some(dir) = p.parent().filter(|d| d.is_dir()) {
        cmd.arg(dir);
    } else {
        return;
    }
    let _ = cmd.spawn();
}

/// Папка загрузок профиля: своя из настроек или «Загрузки» Windows.
pub unsafe fn set_folder(view: &ICoreWebView2, folder: &str) {
    use windows::core::Interface;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let folder = if folder.is_empty() {
        let Ok(path) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) else {
            return;
        };
        let text = path.to_string().unwrap_or_default();
        windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as _));
        text
    } else {
        folder.to_string()
    };
    if !Path::new(&folder).is_dir() {
        return;
    }
    let folder = folder.as_str();
    if let Ok(profile) = view.cast::<ICoreWebView2_13>().and_then(|v| v.Profile()) {
        let _ = profile.SetDefaultDownloadFolderPath(&HSTRING::from(folder));
    }
}

/// Выбор папки — окно Windows «Выбор папки».
pub fn pick_folder(owner: windows::Win32::Foundation::HWND) -> Option<String> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
            .ok()?;
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as _));
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_and_save() {
        let dir = std::env::temp_dir().join(format!("vervalivo-dl-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(
            dir.join("downloads.json"),
            r#"[{"url":"https://a/x.zip","path":"C:\\x.zip","total":10,"received":10,"state":"done"},
               {"url":"https://a/y","path":"","state":"progress"}]"#,
        )
        .unwrap();
        let mut d = Downloads::load(&dir);
        assert_eq!(d.list.len(), 2);
        // недокачанная в прошлый раз — прервана
        assert_eq!(d.list[1].state, "failed");
        assert_eq!(d.progress().0, 0);
        assert!(d.action(2, "remove"));
        d.clear();
        assert!(d.list.is_empty());
        assert_eq!(Downloads::load(&dir).list.len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

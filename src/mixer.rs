//! Имя в микшере громкости Windows. Звук страниц играет процесс WebView2, и микшер подписывает
//! его описанием чужого exe — «Microsoft Edge WebView2». Сессиям звука наших процессов WebView2
//! даём имя «Vervalivo» и свой значок: Windows разрешает это любому клиенту сессии.

use windows::core::Interface;
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

const NAME: &str = "Vervalivo";

/// Процесс браузера WebView2 и все его потомки (звук играет служебный процесс-потомок).
fn family(browser_pid: u32) -> Vec<u32> {
    let mut pairs = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return vec![browser_pid];
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    let mut out = vec![browser_pid];
    let mut i = 0;
    while i < out.len() {
        let parent = out[i];
        for (pid, ppid) in &pairs {
            if *ppid == parent && *pid != parent && !out.contains(pid) {
                out.push(*pid);
            }
        }
        i += 1;
    }
    out
}

/// Подписать сессии звука процессов WebView2 этого браузера. Дёшево: вызываем, когда
/// вкладка начала звучать (сессия появляется с первым звуком).
pub fn name_sessions(browser_pid: u32) {
    if browser_pid == 0 {
        return;
    }
    let ours = family(browser_pid);
    // номер ресурса значка (-1, как в build.rs), а не порядковый: с «,0» микшер 01.12 показал
    // значок WebView2
    let icon = std::env::current_exe()
        .map(|p| format!("{},-1", p.display()))
        .unwrap_or_default();
    unsafe {
        let Ok(devices) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .and_then(|e| e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE))
        else {
            return;
        };
        let count = devices.GetCount().unwrap_or(0);
        for d in 0..count {
            let Ok(manager) = devices
                .Item(d)
                .and_then(|dev| dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
            else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                continue;
            };
            for s in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(control) = sessions
                    .GetSession(s)
                    .and_then(|c| c.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                if !control.GetProcessId().is_ok_and(|pid| ours.contains(&pid)) {
                    continue;
                }
                let read = |p: PWSTR| {
                    let text = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    text
                };
                if control.GetDisplayName().map(read).unwrap_or_default() != NAME {
                    let _ = control.SetDisplayName(&HSTRING::from(NAME), std::ptr::null());
                }
                if !icon.is_empty() && control.GetIconPath().map(read).unwrap_or_default() != icon {
                    let _ = control.SetIconPath(&HSTRING::from(icon.as_str()), std::ptr::null());
                }
            }
        }
    }
}

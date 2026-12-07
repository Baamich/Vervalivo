//! Vervalivo в микшере громкости Windows — с самого запуска, со своим именем и значком, как у
//! других браузеров.
//!
//! Звук страниц играет служебный процесс WebView2 (`msedgewebview2.exe`), и сам по себе микшер
//! показал бы его как «Microsoft Edge WebView2» и только когда звук пойдёт. Поэтому:
//! - сам Vervalivo держит свою сессию звука (поток создан, но не запущен — процессор и звук не
//!   тратит): строка «Vervalivo» со значком есть в микшере сразу после запуска;
//! - сессиям наших процессов WebView2 даём то же имя и значок и ту же группу (`SetGroupingParam`):
//!   сессии одной группы микшер показывает одной строкой с одним ползунком (так Windows советует
//!   браузерам из нескольких процессов). Звук страниц пляшет в строке Vervalivo;
//! - новые сессии и устройства (наушники) приходят событиями Windows, не опросом.
//!
//! Всё в своём потоке (MTA): события звука Windows шлёт из своих потоков, окно их не ждёт.

use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use windows::core::{implement, Interface, Ref, BOOL, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    eConsole, eRender, AudioSessionDisconnectReason, AudioSessionState, EDataFlow, ERole,
    IAudioClient, IAudioSessionControl, IAudioSessionControl2, IAudioSessionEvents,
    IAudioSessionEvents_Impl, IAudioSessionManager2, IAudioSessionNotification,
    IAudioSessionNotification_Impl, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, ISimpleAudioVolume, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    DEVICE_STATE, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

const NAME: &str = "Vervalivo";
/// Группа сессий Vervalivo в микшере и номер своей сессии: постоянный, общий для всех запусков.
const GROUP: GUID = GUID::from_u128(0x5f0c_2a7e_3b1d_4c86_9a51_7e2d_4b9c_1a60);

enum Msg {
    /// Появилась сессия звука (чья-то): подписать наши.
    Session,
    /// Устройства сменились: другое по умолчанию, подключили или отключили наушники.
    Devices,
}

static TX: OnceLock<Sender<Msg>> = OnceLock::new();
/// Громкость Vervalivo в микшере на каждом устройстве (номер устройства Windows → громкость),
/// как у Windows: у динамиков своя, у наушников своя. Её ставит человек, мы — новым сессиям и
/// после перезапуска. Флаг — сменилась с последнего `changed_volumes`.
static VOLUMES: Mutex<(BTreeMap<String, f32>, bool)> = Mutex::new((BTreeMap::new(), false));

/// Поставить Vervalivo в микшер. `engine` — процесс браузера WebView2, `volumes` — громкость на
/// каждом устройстве, которую человек ставил в прошлый раз.
pub fn start(engine: u32, volumes: BTreeMap<String, f32>) {
    if let Ok(mut v) = VOLUMES.lock() {
        *v = (volumes, false);
    }
    let (tx, rx) = channel();
    if TX.set(tx).is_err() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("mixer".into())
        .spawn(move || run(engine, rx));
}

/// Громкость на устройствах, если человек её менял с прошлого раза, — запомнить до следующего
/// запуска.
pub fn changed_volumes() -> Option<BTreeMap<String, f32>> {
    let mut v = VOLUMES.lock().ok()?;
    std::mem::take(&mut v.1).then(|| v.0.clone())
}

fn volume_of(device: &str) -> Option<f32> {
    VOLUMES.lock().ok()?.0.get(device).copied()
}

fn remember_volume(device: &str, level: f32) {
    if let Ok(mut v) = VOLUMES.lock() {
        let old = v.0.insert(device.to_string(), level);
        if old.is_none_or(|old| (old - level).abs() > 0.005) {
            v.1 = true;
        }
    }
}

fn send(msg: Msg) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(msg);
    }
}

#[implement(IAudioSessionNotification)]
struct Sessions;

impl IAudioSessionNotification_Impl for Sessions_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> windows::core::Result<()> {
        send(Msg::Session);
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct Devices;

impl IMMNotificationClient_Impl for Devices_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        send(Msg::Devices);
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        send(Msg::Devices);
        Ok(())
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            send(Msg::Devices);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Человек двигает ползунок Vervalivo: меняется громкость и своей сессии (она в группе).
#[implement(IAudioSessionEvents)]
struct OwnEvents {
    /// Устройство своей сессии.
    device: String,
}

impl IAudioSessionEvents_Impl for OwnEvents_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(
        &self,
        volume: f32,
        _: BOOL,
        _: *const GUID,
    ) -> windows::core::Result<()> {
        remember_volume(&self.device, volume);
        Ok(())
    }
    fn OnChannelVolumeChanged(
        &self,
        _: u32,
        _: *const f32,
        _: u32,
        _: *const GUID,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _: AudioSessionState) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> windows::core::Result<()> {
        // устройство пропало: своя сессия переедет на новое по умолчанию
        send(Msg::Devices);
        Ok(())
    }
}

/// Своя сессия: поток держим, пока Vervalivo открыт, — без него сессия истекла бы и строка
/// пропала из микшера.
struct Own {
    device: String,
    _client: IAudioClient,
    /// События о громкости приходят, только пока держим сессию и подписку.
    _control: IAudioSessionControl,
    _events: IAudioSessionEvents,
}

struct Mixer {
    engine: u32,
    devices: IMMDeviceEnumerator,
    sessions: IAudioSessionNotification,
    /// Устройства, о новых сессиях которых нам сообщают.
    watched: Vec<(String, IAudioSessionManager2)>,
    own: Option<Own>,
    icon: String,
}

fn run(engine: u32, rx: Receiver<Msg>) {
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return;
        }
        let Ok(devices) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return;
        };
        let client: IMMNotificationClient = Devices.into();
        let _ = devices.RegisterEndpointNotificationCallback(&client);
        // номер ресурса значка (-1, как в build.rs), а не порядковый: с «,0» микшер 01.12 показал
        // значок WebView2
        let icon = std::env::current_exe()
            .map(|p| format!("{},-1", p.display()))
            .unwrap_or_default();
        let mut mixer = Mixer {
            engine,
            devices,
            sessions: Sessions.into(),
            watched: Vec::new(),
            own: None,
            icon,
        };
        mixer.devices_changed();
        mixer.name_sessions();
        while let Ok(msg) = rx.recv() {
            // события идут пачками (одно устройство — три роли): разобрать разом
            let mut devices = matches!(msg, Msg::Devices);
            while let Ok(more) = rx.try_recv() {
                devices |= matches!(more, Msg::Devices);
            }
            if devices {
                mixer.devices_changed();
            }
            mixer.name_sessions();
        }
        drop(client);
    }
}

fn id_of(device: &windows::Win32::Media::Audio::IMMDevice) -> Option<String> {
    unsafe {
        let p = device.GetId().ok()?;
        let id = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        id
    }
}

fn read(p: PWSTR) -> String {
    unsafe {
        let text = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        text
    }
}

impl Mixer {
    /// Следить за новыми сессиями на всех включённых устройствах вывода; своя сессия — на
    /// устройстве по умолчанию (его показывает микшер).
    unsafe fn devices_changed(&mut self) {
        let mut active = Vec::new();
        if let Ok(list) = self
            .devices
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
        {
            for i in 0..list.GetCount().unwrap_or(0) {
                if let Ok(device) = list.Item(i) {
                    if let Some(id) = id_of(&device) {
                        active.push((id, device));
                    }
                }
            }
        }
        let sessions = &self.sessions;
        self.watched.retain(|(id, manager)| {
            let keep = active.iter().any(|(a, _)| a == id);
            if !keep {
                let _ = manager.UnregisterSessionNotification(sessions);
            }
            keep
        });
        for (id, device) in &active {
            if self.watched.iter().any(|(w, _)| w == id) {
                continue;
            }
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            // без перечня сессий Windows не шлёт событий о новых
            let _ = manager.GetSessionEnumerator();
            if manager.RegisterSessionNotification(&self.sessions).is_ok() {
                self.watched.push((id.clone(), manager));
            }
        }
        let default = self
            .devices
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|d| id_of(&d).map(|id| (id, d)));
        match default {
            Some((id, _)) if self.own.as_ref().is_some_and(|o| o.device == id) => {}
            Some((id, device)) => {
                self.own = None;
                self.own = self.open_own(id, &device);
            }
            None => self.own = None,
        }
    }

    /// Своя сессия на устройстве: поток создан, но не запущен — в микшере строка «Vervalivo»,
    /// звука и работы нет.
    unsafe fn open_own(
        &self,
        id: String,
        device: &windows::Win32::Media::Audio::IMMDevice,
    ) -> Option<Own> {
        let client = device.Activate::<IAudioClient>(CLSCTX_ALL, None).ok()?;
        let format = client.GetMixFormat().ok()?;
        let made = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            1_000_000,
            0,
            format,
            Some(&GROUP),
        );
        CoTaskMemFree(Some(format as *const _));
        made.ok()?;
        let control = client.GetService::<IAudioSessionControl>().ok()?;
        let _ = control.SetDisplayName(&HSTRING::from(NAME), std::ptr::null());
        if !self.icon.is_empty() {
            let _ = control.SetIconPath(&HSTRING::from(self.icon.as_str()), std::ptr::null());
        }
        let _ = control.SetGroupingParam(&GROUP, std::ptr::null());
        // громкость этого устройства, как человек ставил; не ставил — какую помнит Windows
        if let Ok(simple) = client.GetService::<ISimpleAudioVolume>() {
            match volume_of(&id) {
                Some(v) => {
                    let _ = simple.SetMasterVolume(v.clamp(0.0, 1.0), std::ptr::null());
                }
                None => {
                    if let Ok(v) = simple.GetMasterVolume() {
                        remember_volume(&id, v);
                    }
                }
            }
        }
        let events: IAudioSessionEvents = OwnEvents { device: id.clone() }.into();
        let _ = control.RegisterAudioSessionNotification(&events);
        Some(Own {
            device: id,
            _client: client,
            _control: control,
            _events: events,
        })
    }

    /// Сессии наших процессов WebView2: имя, значок, группа Vervalivo и громкость человека
    /// (Windows помнит громкость за exe WebView2, общий у всех программ, — у нас она сбивалась).
    unsafe fn name_sessions(&self) {
        let ours = family(self.engine);
        for (device, manager) in &self.watched {
            // громкость Vervalivo на этом устройстве (у наушников своя), не знаем — как у Windows
            let level = volume_of(device);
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
                if control.GetGroupingParam().is_ok_and(|g| g == GROUP)
                    && control.GetDisplayName().map(read).unwrap_or_default() == NAME
                {
                    continue;
                }
                // впервые видим эту сессию
                let _ = control.SetDisplayName(&HSTRING::from(NAME), std::ptr::null());
                if !self.icon.is_empty() {
                    let _ =
                        control.SetIconPath(&HSTRING::from(self.icon.as_str()), std::ptr::null());
                }
                let _ = control.SetGroupingParam(&GROUP, std::ptr::null());
                if let (Some(v), Ok(simple)) = (level, control.cast::<ISimpleAudioVolume>()) {
                    let _ = simple.SetMasterVolume(v.clamp(0.0, 1.0), std::ptr::null());
                }
            }
        }
    }
}

/// Процесс браузера WebView2 и все его потомки (звук играет служебный процесс-потомок).
fn family(browser_pid: u32) -> Vec<u32> {
    if browser_pid == 0 {
        return Vec::new();
    }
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

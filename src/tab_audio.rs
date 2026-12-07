//! Звук одной вкладки для Efirra («Вкладка Vervalivo…» в её микшере). Снаружи вкладку не выделить:
//! звук всех вкладок играет один процесс Chromium. Поэтому вкладка снимает свой звук сама
//! (`getDisplayMedia` с `preferCurrentTab`) в изолированном мире своего скрипта, а браузер пишет
//! отсчёты в именованный канал Efirra. Контракт — `docs/EFIRRA.md`.
//!
//! Захват — только после «Разрешить» в окне самого WebView2: флага `--auto-accept-this-tab-capture`
//! нет, иначе любой сайт молча снимал бы свою вкладку вместе с чужими рамками. Сайт поток не получает:
//! скрипт и канал к браузеру живут в отдельном мире.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::Arc;

/// Изолированный мир скрипта звука: свой глобальный объект, сайт его не видит.
pub const WORLD: &str = "vervalivo-efirra-audio";
/// Канал скрипта звука к браузеру (`Runtime.addBinding`): есть только в мире `WORLD`.
pub const BINDING: &str = "__vervalivoEfirraAudio";
/// Блок звука больше этого — не наш.
pub const MAX_PAYLOAD: usize = 1 << 20;
/// Начало потока для Efirra: метка, частота, число каналов.
const HEADER: &[u8; 8] = b"EFTAUD01";
const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u32 = 2;
/// Канал Efirra: только такие имена, без путей и чужих каналов.
const PIPE_PREFIX: &str = r"\\.\pipe\efirra-tab-audio-";
/// Сколько блоков ждёт записи: Efirra задумалась — новые блоки отбрасываются, память не растёт.
const QUEUE: usize = 64;

/// Снимает звук своей вкладки и отдаёт браузеру. Человек слышит вкладку как обычно.
/// `__vzAudioStop()` останавливает захват (Efirra убрала канал).
pub const SCRIPT: &str = r#"(() => {
  if (window.top !== window || !/^https?:$/.test(location.protocol)) return;
  const send = globalThis.__vervalivoEfirraAudio;
  if (!send || globalThis.__vzAudioRunning) return;
  globalThis.__vzAudioRunning = true;
  let stream = null;
  globalThis.__vzAudioStop = () => { if (stream) stream.getTracks().forEach((t) => t.stop()); };
  const encode = (bytes) => {
    let text = '';
    for (let i = 0; i < bytes.length; i += 8192) text += String.fromCharCode.apply(null, bytes.subarray(i, i + 8192));
    return btoa(text);
  };
  const run = async () => {
    // картинку Chromium требует, хоть она и не нужна. Пока вкладка снимает себя, «во весь
    // экран» страница получает размер картинки (так Chromium показывает полный экран внутри
    // снимаемой вкладки): с 16×16 видео было квадратом посреди чёрного экрана. Картинка размером
    // с экран — во весь экран как обычно
    const dpr = window.devicePixelRatio || 1;
    stream = await navigator.mediaDevices.getDisplayMedia({
      video: {
        frameRate: 1,
        width: { max: Math.round(screen.width * dpr) },
        height: { max: Math.round(screen.height * dpr) },
      },
      audio: {
        echoCancellation: false,
        noiseSuppression: false,
        autoGainControl: false,
        channelCount: 2,
        sampleRate: 48000,
        suppressLocalAudioPlayback: false,
      },
      preferCurrentTab: true,
      surfaceSwitching: 'exclude',
      selfBrowserSurface: 'include',
    });
    // картинка не нужна, только звук
    stream.getVideoTracks().forEach((t) => t.stop());
    const track = stream.getAudioTracks()[0];
    if (!track) throw new Error('no audio');
    send('!ok');
    const reader = new MediaStreamTrackProcessor({ track }).readable.getReader();
    let left = new Float32Array(4096);
    let right = new Float32Array(4096);
    let both = new Float32Array(8192);
    for (;;) {
      const { value, done } = await reader.read();
      if (done) throw new Error('stopped');
      const frames = value.numberOfFrames;
      if (left.length < frames) {
        left = new Float32Array(frames);
        right = new Float32Array(frames);
        both = new Float32Array(frames * 2);
      }
      value.copyTo(left, { planeIndex: 0, format: 'f32-planar' });
      if (value.numberOfChannels > 1) value.copyTo(right, { planeIndex: 1, format: 'f32-planar' });
      else right.set(left.subarray(0, frames));
      value.close();
      for (let i = 0; i < frames; i++) {
        both[i * 2] = left[i];
        both[i * 2 + 1] = right[i];
      }
      send(encode(new Uint8Array(both.buffer, 0, frames * 8)));
    }
  };
  run().catch((e) => { globalThis.__vzAudioRunning = false; send('!fail ' + e.name); });
})();"#;

/// Имя канала, которое прислала Efirra: только её каналы на этом компьютере.
pub fn pipe_ok(name: &str) -> bool {
    name.len() <= 200
        && name.starts_with(PIPE_PREFIX)
        && name[PIPE_PREFIX.len()..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && name.len() > PIPE_PREFIX.len()
}

/// Что прислал скрипт звука.
#[derive(Debug, PartialEq)]
pub enum Message {
    /// Захват пошёл.
    Started,
    /// Не дали или остановили: причина — имя ошибки (`NotAllowedError` — «Отмена»).
    Failed(String),
    /// Отсчёты f32 LE, два канала вперемешку.
    Samples(Vec<u8>),
}

pub fn parse(payload: &str) -> Option<Message> {
    if payload == "!ok" {
        return Some(Message::Started);
    }
    if let Some(reason) = payload.strip_prefix("!fail ") {
        return Some(Message::Failed(reason.chars().take(64).collect()));
    }
    if payload.len() > MAX_PAYLOAD {
        return None;
    }
    let bytes = decode_base64(payload)?;
    (bytes.len() % 8 == 0).then_some(Message::Samples(bytes))
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = text.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0u32);
    for c in bytes {
        bits = (bits << 6) | u32::from(value(*c)?);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    Some(out)
}

/// Запись в канал Efirra в своём потоке: окно браузера диск и канал не ждёт.
pub struct Writer {
    tx: SyncSender<Vec<u8>>,
    dead: Arc<AtomicBool>,
}

impl Writer {
    /// Подключается к каналу и сразу пишет заголовок: Efirra проверяет, кто подключился и что прислал.
    pub fn connect(pipe: &str) -> Result<Self, String> {
        if !pipe_ok(pipe) {
            return Err("не канал Efirra".to_string());
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(pipe)
            .map_err(|e| format!("канал Efirra: {e}"))?;
        let mut head = HEADER.to_vec();
        head.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
        head.extend_from_slice(&CHANNELS.to_le_bytes());
        file.write_all(&head)
            .map_err(|e| format!("канал Efirra: {e}"))?;
        let (tx, rx) = sync_channel::<Vec<u8>>(QUEUE);
        let dead = Arc::new(AtomicBool::new(false));
        let flag = dead.clone();
        std::thread::Builder::new()
            .name("efirra-audio".into())
            .spawn(move || {
                for block in rx {
                    if file.write_all(&block).is_err() {
                        // Efirra закрыла канал: её канал микшера убрали
                        break;
                    }
                }
                flag.store(true, Ordering::Relaxed);
            })
            .map_err(|e| format!("поток звука: {e}"))?;
        Ok(Self { tx, dead })
    }

    /// Отдаёт блок. `false` — Efirra больше не слушает.
    pub fn send(&self, block: Vec<u8>) -> bool {
        if self.dead.load(Ordering::Relaxed) {
            return false;
        }
        match self.tx.try_send(block) {
            Ok(()) | Err(TrySendError::Full(_)) => true,
            Err(TrySendError::Disconnected(_)) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_efirra_pipes() {
        assert!(pipe_ok(r"\\.\pipe\efirra-tab-audio-123-0-abcdef01"));
        assert!(!pipe_ok(r"\\.\pipe\efirra-tab-audio-"));
        assert!(!pipe_ok(r"\\.\pipe\other"));
        assert!(!pipe_ok(r"\\.\pipe\efirra-tab-audio-..\..\x"));
        assert!(!pipe_ok(r"C:\Windows\x"));
        assert!(!pipe_ok(r"\\server\pipe\efirra-tab-audio-1"));
    }

    #[test]
    fn messages_are_read() {
        assert_eq!(parse("!ok"), Some(Message::Started));
        assert_eq!(
            parse("!fail NotAllowedError"),
            Some(Message::Failed("NotAllowedError".into()))
        );
        // два отсчёта по 4 байта на два канала = 8 байт
        let block: Vec<u8> = [0.5f32, -0.5]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        // 3 байта — не целый кадр: не звук
        assert_eq!(parse(&encode(&[1, 2, 3])), None);
        let encoded = encode(&block);
        assert_eq!(parse(&encoded), Some(Message::Samples(block)));
        assert!(parse("не base64!").is_none());
    }

    fn encode(bytes: &[u8]) -> String {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in bytes.chunks(3) {
            let n = (u32::from(c[0]) << 16)
                | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
                | u32::from(*c.get(2).unwrap_or(&0));
            for i in 0..4 {
                if i <= c.len() {
                    out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }
}

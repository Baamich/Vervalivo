//! Пароль в буфер обмена: кладёт сам браузер, а не страница. Так можно пометить его «не для
//! журнала буфера» (Win+V) и «не в облако» и стереть через 30 с, если в буфере всё ещё он.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

/// Через сколько стирать пароль из буфера.
pub const CLEAR_AFTER_MS: u32 = 30_000;
const CF_UNICODETEXT: u32 = 13;

/// Блок памяти для буфера обмена: после `SetClipboardData` он принадлежит Windows.
unsafe fn global(bytes: &[u8]) -> Option<HGLOBAL> {
    let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
    let ptr = GlobalLock(mem) as *mut u8;
    if ptr.is_null() {
        let _ = GlobalFree(Some(mem));
        return None;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    let _ = GlobalUnlock(mem);
    Some(mem)
}

unsafe fn put(format: u32, bytes: &[u8]) -> bool {
    let Some(mem) = global(bytes) else {
        return false;
    };
    if SetClipboardData(format, Some(HANDLE(mem.0))).is_ok() {
        true
    } else {
        let _ = GlobalFree(Some(mem));
        false
    }
}

/// Буфер бывает занят другой программой на миг: пробуем несколько раз.
unsafe fn open(owner: HWND) -> bool {
    for _ in 0..10 {
        if OpenClipboard(Some(owner)).is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

/// Положить секрет в буфер. Возвращает номер содержимого буфера (`GetClipboardSequenceNumber`):
/// по нему потом видно, не положили ли туда уже что-то другое.
pub fn copy_secret(owner: HWND, text: &str) -> Option<u32> {
    let mut bytes = Vec::with_capacity(text.len() * 2 + 2);
    for c in text.encode_utf16().chain([0]) {
        bytes.extend_from_slice(&c.to_le_bytes());
    }
    let seq = put_text(owner, &bytes);
    crate::passwords::wipe_bytes(&mut bytes);
    seq
}

fn put_text(owner: HWND, bytes: &[u8]) -> Option<u32> {
    unsafe {
        if !open(owner) {
            return None;
        }
        let _ = EmptyClipboard();
        let ok = put(CF_UNICODETEXT, bytes);
        if ok {
            // журнал буфера и облачный буфер Windows 10 смотрят на эти форматы
            let no = 0u32.to_le_bytes();
            let marks: [(PCWSTR, &[u8]); 3] = [
                (w!("ExcludeClipboardContentFromMonitorProcessing"), &no),
                (w!("CanIncludeInClipboardHistory"), &no),
                (w!("CanUploadToCloudClipboard"), &no),
            ];
            for (name, value) in marks {
                let format = RegisterClipboardFormatW(name);
                if format != 0 {
                    put(format, value);
                }
            }
        }
        let _ = CloseClipboard();
        ok.then(|| GetClipboardSequenceNumber())
    }
}

/// Стереть буфер, если в нём всё ещё то, что положили мы (номер содержимого не сменился).
pub fn clear_if_unchanged(owner: HWND, sequence: u32) -> bool {
    unsafe {
        if GetClipboardSequenceNumber() != sequence || !open(owner) {
            return false;
        }
        let _ = EmptyClipboard();
        let _ = CloseClipboard();
        true
    }
}

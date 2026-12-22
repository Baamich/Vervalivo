"""Копирование пароля: кладётся с запретом журнала Win+V, через 30 с стирается. ТРОГАЕТ буфер обмена (текст
возвращает), поэтому в `run.py` не входит. Хранилище с тестовым паролем делает `cargo test make_own_lock`."""
import ctypes, ctypes.wintypes as wt, os, subprocess, time
from stand import main, wait, u32, k32, ROOT

k32.GlobalLock.restype = ctypes.c_void_p
k32.GlobalLock.argtypes = [wt.HANDLE]
k32.GlobalUnlock.argtypes = [wt.HANDLE]
k32.GlobalAlloc.restype = wt.HANDLE
u32.GetClipboardData.restype = wt.HANDLE
u32.SetClipboardData.argtypes = [wt.UINT, wt.HANDLE]


def text():
    if not wait(lambda: u32.OpenClipboard(None), 2):
        return None
    h = u32.GetClipboardData(13)
    out = ctypes.wstring_at(k32.GlobalLock(h)) if h else ""
    if h:
        k32.GlobalUnlock(h)
    u32.CloseClipboard()
    return out


def put(value):
    data = ctypes.create_unicode_buffer(value)
    h = k32.GlobalAlloc(2, ctypes.sizeof(data))
    ctypes.memmove(k32.GlobalLock(h), data, ctypes.sizeof(data))
    k32.GlobalUnlock(h)
    wait(lambda: u32.OpenClipboard(None), 2)
    u32.EmptyClipboard()
    u32.SetClipboardData(13, h)
    u32.CloseClipboard()


def scenario(s):
    before = text()
    if not before and u32.CountClipboardFormats():
        print("     в буфере не текст (картинка, файлы): вернуть не смогу, не трогаю")
        return
    env = dict(os.environ, VERVALIVO_PW_DIR=s.home)
    subprocess.run(["cargo", "test", "-q", "make_own_lock", "--", "--ignored"], cwd=ROOT, env=env, capture_output=True, check=True)
    s.start(s.base + "/a")
    s.cmd(cmd="menu", item="passwords")
    page = s.page("vervalivo://passwords")
    s.ev(page, "window.got = {}; chrome.webview.addEventListener('message', (e) => Object.assign(got, e.data));"
               "chrome.webview.postMessage({cmd: 'passwords'}); 1")
    item = wait(lambda: s.ev(page, "got.passwords && got.passwords[0]"), 4)
    s.ev(page, "chrome.webview.postMessage({cmd: 'passwordCopy', id: %d}); 1" % item["id"])
    s.check("без своего пароля не копирует", wait(lambda: s.ev(page, "got.locked"), 3) == "own" and text() == before)
    s.ev(page, "chrome.webview.postMessage({cmd: 'passwordUnlockOwn', password: 'test-lock'}); 1")
    s.check("свой пароль подошёл", wait(lambda: s.ev(page, "got.unlocked"), 5))
    s.ev(page, "chrome.webview.postMessage({cmd: 'passwordCopy', id: %d}); 1" % item["id"])
    s.check("скопировал", wait(lambda: s.ev(page, "got.passwordCopied"), 3))
    t = time.time()
    s.check("вставляется", text() == "s3cret")
    f = u32.RegisterClipboardFormatW("ExcludeClipboardContentFromMonitorProcessing")
    s.check("журнал Win+V его не берёт", u32.IsClipboardFormatAvailable(f))
    s.check("через 30 с стёрт", wait(lambda: text() == "", 34, .5) and time.time() - t > 27, time.time() - t)
    s.ev(page, "chrome.webview.postMessage({cmd: 'passwordCopy', id: %d}); 1" % item["id"])
    time.sleep(.5)
    put("своё")
    time.sleep(32)
    s.check("скопировал своё — через 30 с оно на месте", text() == "своё")
    if before is not None:
        put(before)


if __name__ == "__main__":
    main("clip", scenario)

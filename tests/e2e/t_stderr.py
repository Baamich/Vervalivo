"""Программа, запустившая Vervalivo, закрыла свой конец stderr: строка диагностики не должна ронять браузер
(так 0.2.6 упала 19.12.2026)."""
import ctypes, ctypes.wintypes as wt, time
from stand import Stand, main, wait, k32


def scenario(s):
    r, w = wt.HANDLE(), wt.HANDLE()
    k32.CreatePipe(ctypes.byref(r), ctypes.byref(w), None, 0)
    k32.SetHandleInformation(w, 1, 1)
    s.start(s.base + "/a", stderr=w)
    k32.CloseHandle(w)
    k32.CloseHandle(r)  # читать больше некому
    s.cmd(cmd="history")
    page = s.page("vervalivo://history")
    # чужая для этой страницы команда: браузер пишет строку в stderr
    s.ev(page, "chrome.webview.postMessage({cmd: 'passwords'})")
    time.sleep(1.5)
    s.check("жива после записи в оборванный stderr", s.alive())
    s.check("панель отвечает", s.alive() and s.state()["tabs"])
    s.check("в журнале нет паники", "паника" not in s.log(), s.log()[-300:])


if __name__ == "__main__":
    main("stderr", scenario)

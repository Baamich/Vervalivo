"""Настоящие клавиши и настоящее перекрытие окна. ПОКАЗЫВАЕТ окно на экране и забирает клавиатуру на ~20 с,
поэтому в `run.py` не входит и сам не начинает, если за компьютером работают (`--now` — всё равно начать)."""
import ctypes, ctypes.wintypes as wt, sys, time
import stand
from stand import Stand, wait, u32, k32


class LASTINPUT(ctypes.Structure):
    _fields_ = [("cb", wt.UINT), ("time", wt.DWORD)]


def idle():
    i = LASTINPUT(8, 0)
    u32.GetLastInputInfo(ctypes.byref(i))
    return (k32.GetTickCount() - i.time) / 1000


CTRL, SHIFT, ALT, TAB, ESC, F11 = 0x11, 0x10, 0x12, 9, 27, 0x7A


MINE = [None]  # окно, которому предназначены клавиши


def press(*keys):
    """Нажать. Передний план отобрало чужое окно — вернуть свой: иначе клавиши уйдут туда."""
    if MINE[0] and u32.GetForegroundWindow() != MINE[0]:
        print("     передний план у другого окна: возвращаю")
        to_front(MINE[0])
    for k in keys:
        u32.keybd_event(k, 0, 0, 0)
        time.sleep(.03)
    for k in reversed(keys):
        u32.keybd_event(k, 0, 2, 0)
        time.sleep(.03)
    time.sleep(.45)


def to_front(w):
    # Windows отдаёт передний план тому, кто последним нажал клавишу; 0xE8 ничего не значит (Alt
    # включил бы меню окна, и оно съело бы следующую клавишу)
    u32.keybd_event(0xE8, 0, 0, 0)
    u32.keybd_event(0xE8, 0, 2, 0)
    u32.SetForegroundWindow(w)
    return wait(lambda: u32.GetForegroundWindow() == w, 3)


def scenario(s):
    s.start(s.base + "/a")
    s.page("/a")
    w = s.windows()[0]
    if not to_front(w):
        s.check("окно вышло вперёд", False)
        return
    MINE[0] = w
    front = lambda: u32.GetForegroundWindow() == w  # окно ушло с переднего плана — клавиши не наши
    tabs = lambda: [t["url"].replace(s.base, "") for t in s.state()["tabs"]]
    time.sleep(.5)
    press(CTRL, ord("N"))
    if not s.check("Ctrl+N — новая вкладка", wait(lambda: len(tabs()) == 2, 3), tabs()):
        return
    if front():
        u32.keybd_event(CTRL, 0, 0, 0)
        u32.keybd_event(ord("N"), 0, 0, 0)
        u32.keybd_event(ord("N"), 0, 2, 0)
        u32.keybd_event(CTRL, 0, 2, 0)
        time.sleep(.12)
        for c in "12345":
            u32.keybd_event(ord(c), 0, 0, 0)
            u32.keybd_event(ord(c), 0, 2, 0)
            time.sleep(.06)
        time.sleep(.8)
        s.check("набранное сразу после Ctrl+N цело", s.ev(s.panel(), "address.value").startswith("12345"), s.ev(s.panel(), "address.value"))
        press(ESC)
        press(ESC)
        press(CTRL, ord("W"))
    press(ESC)
    press(CTRL, ord("W"))
    s.check("Ctrl+W — закрыта", wait(lambda: len(tabs()) == 1, 3), tabs())
    s.open("/b?1")
    s.page("/b?1")
    if front():
        press(CTRL, ord("T"))
        s.check("Ctrl+T на сайте ничего не открывает", len(tabs()) == 2, tabs())
        press(CTRL, ord("W"))
        wait(lambda: len(tabs()) == 1, 3)
        press(CTRL, SHIFT, ord("T"))
        s.check("Ctrl+Shift+T вернула вкладку", wait(lambda: "/b?1" in tabs(), 4), tabs())
        now = s.state()["active"]
        press(CTRL, TAB)
        s.check("Ctrl+Tab — прошлая вкладка", wait(lambda: s.state()["active"] != now, 3))
        press(F11)
        page = next(t["webSocketDebuggerUrl"] for t in s.targets() if t["url"].endswith("/a"))
        s.check("F11 — во весь экран", wait(lambda: s.ev(page, "innerHeight === screen.height"), 3))
        press(ESC)
        s.check("Esc — обратно", wait(lambda: s.ev(page, "innerHeight < screen.height - 40"), 3))
        press(CTRL, ord("F"))
        s.check("Ctrl+F — поиск", wait(lambda: s.ev(s.panel(), "!findEl.hidden"), 3))
        press(ESC)
        MINE[0] = None  # дальше впереди новые окна
        press(CTRL, ALT, ord("N"))
        s.check("Ctrl+Alt+N — новое окно", wait(lambda: len(s.windows()) == 2, 5))
        press(CTRL, SHIFT, ord("N"))
        s.check("Ctrl+Shift+N — приватное", wait(lambda: any(s.state(p).get("private") for p in s.panels()), 5))
        for h in s.windows():
            if h != w:
                u32.PostMessageW(h, 0x0010, 0, 0)
        wait(lambda: len(s.windows()) == 1, 5)
        u32.SetForegroundWindow(w)
        time.sleep(.5)
    # чужое окно во весь экран поверх (как игра): страница перестаёт рисоваться, ушло — рисуется
    import subprocess
    game = subprocess.Popen([sys.executable, "-c",
        "import tkinter as t; r = t.Tk(); r.title('cover'); r.configure(bg='black'); r.attributes('-fullscreen', True);"
        "r.after(200, r.focus_force); r.after(5000, r.destroy); r.mainloop()"])
    page = next(t["webSocketDebuggerUrl"] for t in s.targets() if t["url"].endswith("/a"))
    s.check("под чужим окном во весь экран не рисуется", wait(lambda: s.ev(page, "document.visibilityState") == "hidden", 5))
    game.wait(10)
    s.check("окно ушло — снова рисуется", wait(lambda: s.ev(page, "document.visibilityState") == "visible", 4))


def youtube(s):
    """F на YouTube, Ctrl+Tab и Ctrl+W из полного экрана, Ctrl+колесо."""
    from live import NO_COOKIES
    s.start(s.base + "/a")
    s.page("/a")
    w = s.windows()[0]
    to_front(w)
    MINE[0] = w
    s.open("https://www.youtube.com/watch?v=aqz-KE-bpKQ")
    page = s.page("youtube.com/watch", 25)
    wait(lambda: s.ev(page, NO_COOKIES, gesture=True), 8)
    time.sleep(3)
    page = s.page("youtube.com/watch", 15)
    s.ev(page, "document.querySelector('video').muted = true; document.querySelector('#movie_player').focus(); 1")
    full = lambda: s.ev(page, "!!document.fullscreenElement && innerHeight === screen.height")
    a = s.page("/a")
    normal = lambda: s.ev(a, "innerHeight < screen.height - 40")
    press(ord("F"))
    s.check("F — видео во весь экран", wait(full, 4))
    press(CTRL, TAB)
    s.check("Ctrl+Tab из полного экрана — вкладка /a, панель на месте", wait(lambda: s.state()["url"].endswith("/a") and normal(), 4))
    press(CTRL, TAB)
    wait(lambda: "youtube" in s.state()["url"], 3)
    s.ev(page, "document.querySelector('#movie_player').focus(); 1")
    press(ord("F"))
    s.check("снова во весь экран", wait(full, 4))
    press(CTRL, ord("W"))
    s.check("Ctrl+W из полного экрана — панель на месте", wait(lambda: len(s.state()["tabs"]) == 1 and normal(), 4))
    r = wt.RECT()
    u32.GetWindowRect(w, ctypes.byref(r))
    u32.SetCursorPos((r.left + r.right) // 2, (r.top + r.bottom) // 2)
    u32.keybd_event(CTRL, 0, 0, 0)
    u32.mouse_event(0x800, 0, 0, 120, 0)
    time.sleep(.2)
    u32.keybd_event(CTRL, 0, 2, 0)
    s.check("Ctrl+колесо — масштаб и подсказка", wait(lambda: s.ev(s.panel(), "!$('zoomBubble').hidden && $('zoomText').textContent"), 3))
    press(CTRL, ord("0"))
    s.check("Ctrl+0 — 100 %", wait(lambda: s.ev(a, "devicePixelRatio") == 1, 3))


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    if "--now" not in sys.argv and idle() < 180:
        print("за компьютером работают (последнее движение %.0f с назад): не начинаю" % idle())
        sys.exit(3)
    if "--youtube" in sys.argv:
        stand.main("youtube", youtube, screen=True)
    stand.main("keys", scenario, screen=True)

"""Настоящая мышь: вкладки, окно, меню. ПОКАЗЫВАЕТ окно на экране и двигает мышь ~30 с, поэтому в `run.py` не
входит и сам не начинает, если за компьютером работают (`--now` — всё равно начать)."""
import ctypes, ctypes.wintypes as wt, sys, time
import stand
from stand import wait, u32
from keys import idle, to_front


def move(x, y, steps=1, a=None):
    if a:
        for i in range(1, steps + 1):
            u32.SetCursorPos(int(a[0] + (x - a[0]) * i / steps), int(a[1] + (y - a[1]) * i / steps))
            time.sleep(.015)
    else:
        u32.SetCursorPos(int(x), int(y))
    time.sleep(.04)


def button(down, right=False):
    u32.mouse_event((8 if down else 16) if right else (2 if down else 4), 0, 0, 0, 0)
    time.sleep(.05)


def click(at, right=False, times=1):
    move(*at)
    for _ in range(times):
        button(True, right)
        button(False, right)
    time.sleep(.3)


def drag(a, b, hold=.1):
    move(*a)
    button(True)
    move(b[0], b[1], 25, a)
    time.sleep(hold)
    button(False)
    time.sleep(.5)


def scenario(s):
    s.start(s.base + "/a")
    s.page("/a")
    w = s.windows()[0]
    u32.MoveWindow(w, 200, 120, 1200, 760, True)
    s.check("окно вышло вперёд", to_front(w))

    def rect(h):
        r = wt.RECT()
        u32.GetWindowRect(h, ctypes.byref(r))
        return r.left, r.top, r.right, r.bottom

    def at(sel, panel=None, h=None, fx=.5, fy=.5):
        """Точка экрана в середине элемента панели."""
        x, y, wd, ht = s.ev(panel or s.panel(), "(() => { const r = (%s).getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })()" % sel)
        p = wt.POINT(0, 0)
        u32.ClientToScreen(h or w, ctypes.byref(p))
        return p.x + x + wd * fx, p.y + (0 if u32.IsZoomed(h or w) else 4) + y + ht * fy
    tab = lambda part: "tabsEl.querySelector('[data-id=\"%d\"]')" % s.tab(part)["id"]
    names = lambda: [t["url"].replace(s.base, "") for t in s.state()["tabs"]]
    for i in range(4):
        s.open("/b?%d" % i, background=True)
    s.open("/title?ms=60", background=True)
    wait(lambda: len(names()) == 6)
    time.sleep(1)

    # крестик с первого раза, пока рядом мигает заголовок
    ok = 0
    for part in ("/b?0", "/b?1", "/b?2"):
        move(*at(tab(part)))
        time.sleep(.1)
        n = len(names())
        click(at(tab(part) + ".querySelector('.close')"))
        ok += bool(wait(lambda: len(names()) == n - 1, 1.5))
    s.check("крестик закрывает с первого щелчка (3 из 3)", ok == 3, ok)
    click(at(tab("/b?3")))
    s.check("щелчок открывает вкладку", wait(lambda: s.state()["url"].endswith("/b?3"), 2))
    drag(at(tab("/b?3")), at(tab("/a"), fx=.1))
    s.check("вкладка перетащена в начало", names()[0] == "/b?3", names())
    click(at(tab("/a")), right=True)
    s.check("правый щелчок — меню вкладки", wait(lambda: s.ev(s.panel(), "!tabMenuEl.hidden"), 2))
    click(at("tabMenuEl.querySelector('.item')"))
    s.check("«Закрепить»", wait(lambda: s.tab("/a")["pinned"], 2))

    # пустое место полосы — заголовок окна
    empty = lambda: at("document.querySelector('.strip')", fx=.75, fy=.4)
    a, r = empty(), rect(w)
    drag(a, (a[0] + 90, a[1] + 60))
    r2 = rect(w)
    s.check("окно тянется за полосу вкладок", abs(r2[0] - r[0] - 90) < 15 and abs(r2[1] - r[1] - 60) < 15, (r, r2))
    click(empty(), times=2)
    s.check("двойной щелчок — развернуть", wait(lambda: u32.IsZoomed(w), 2))
    time.sleep(.6)
    click(empty(), times=2)
    s.check("ещё раз — обратно", wait(lambda: not u32.IsZoomed(w), 2) and rect(w) == r2, (rect(w), r2))
    r = rect(w)
    # рамка для мыши — за видимым краем: 8 точек невидимой рамки Windows
    drag((r[2] - 5, r[3] - 5), (r[2] - 105, r[3] - 85))
    r3 = rect(w)
    s.check("размер — за угол", abs(r[2] - r3[2] - 100) < 15 and abs(r[3] - r3[3] - 80) < 15, (r, r3))
    drag(((r3[0] + r3[2]) / 2, r3[1] + 2), ((r3[0] + r3[2]) / 2, r3[1] + 42))
    s.check("размер — за верхний край", abs(rect(w)[1] - r3[1] - 40) < 15, (r3, rect(w)))

    # вынести вкладку в своё окно и вернуть
    t = at(tab("/b?3"))
    drag(t, (t[0] + 60, t[1] + 330), .2)
    s.check("вынесли вкладку — новое окно", wait(lambda: len(s.windows()) == 2, 4), len(s.windows()))
    w2 = next((h for h in s.windows() if h != w), None)
    if w2:
        time.sleep(.8)
        p2 = wait(lambda: next(p for p in s.panels() if s.tab("/b?3", p)), 5)
        s.check("страница та же, во втором окне", p2 and "/b?3" not in str([x["url"] for x in s.state(next(p for p in s.panels() if p != p2))["tabs"]]))
        u32.MoveWindow(w2, 700, 520, 900, 480, True)
        time.sleep(.5)
        first = next(p for p in s.panels() if p != p2)
        src = at("tabsEl.querySelector('.tab')", p2, w2)
        r = rect(w)
        drag(src, (r[0] + 500, r[1] + 18), .2)
        s.check("вернули вкладку в первое окно", wait(lambda: len(s.windows()) == 1 and s.tab("/b?3", first), 5), len(s.windows()))
    # и из развёрнутого окна: под мышью всегда своё же окно
    u32.ShowWindow(w, 3)
    time.sleep(.7)
    t = at(tab("/b?3"))
    drag(t, (t[0] + 60, t[1] + 420), .2)
    s.check("вынесли из развёрнутого окна", u32.IsZoomed(w) and wait(lambda: len(s.windows()) == 2, 4), len(s.windows()))
    for h in s.windows():
        if h != w:
            u32.PostMessageW(h, 0x0010, 0, 0)
    wait(lambda: len(s.windows()) == 1, 4)
    to_front(w)
    click(at("document.getElementById('wClose')"))
    s.check("крестик окна закрывает Vervalivo", wait(lambda: not s.alive(), 10))


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    if "--now" not in sys.argv and idle() < 180:
        print("за компьютером работают (последнее движение %.0f с назад): не начинаю" % idle())
        sys.exit(3)
    stand.main("mouse", scenario, screen=True)

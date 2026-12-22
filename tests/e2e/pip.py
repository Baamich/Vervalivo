"""Мини-окно настоящей мышью: ползунок громкости, колесо, крестик, «вернуться во вкладку», YouTube и Twitch.
ПОКАЗЫВАЕТ окно на экране, поэтому в `run.py` не входит (`--now`, папка для снимков — последним аргументом)."""
import ctypes, ctypes.wintypes as wt, os, sys, time
import stand
from stand import wait, u32, ENUM
from keys import idle, to_front
from mouse import move, button, click, drag
from t_pip import windows
from PIL import ImageGrab

OUT = sys.argv[-1] if os.path.isdir(sys.argv[-1]) else None


def rect(h):
    r = wt.RECT()
    u32.GetWindowRect(h, ctypes.byref(r))
    return r.left, r.top, r.right, r.bottom


def bar():
    """Наш ползунок, если виден."""
    h = u32.FindWindowW("VervalivoPipVolume", None)
    return h if h and u32.IsWindowVisible(h) else None


def at(x):
    """Точка ползунка для громкости 0…1."""
    r = rect(bar())
    w = r[2] - r[0]
    pad = 12 * w / 116
    return r[0] + pad + (w - 2 * pad) * x, (r[1] + r[3]) / 2


def hover(s):
    r = rect(windows(s)[0])
    move((r[0] + r[2]) / 2, r[1] + 60)
    move((r[0] + r[2]) / 2 + 3, r[1] + 62)
    return wait(bar, 2)


def shot(name, r):
    if OUT:
        ImageGrab.grab(r).save(os.path.join(OUT, name + ".png"))


def by_button(s, page, w):
    """Навести на видео и нажать кнопку настоящей мышью."""
    x, y, vw, vh, sx, sy = s.ev(page, "(() => { const v = [...document.querySelectorAll('video')].sort((a, b) => b.clientWidth - a.clientWidth)[0];"
                                      "const r = v.getBoundingClientRect(); const b = Math.min(r.bottom, innerHeight), t = Math.max(r.top, 0);"
                                      "return [r.left, t, Math.min(r.right, innerWidth) - r.left, b - t, 0, 0]; })()")
    p = wt.POINT(0, 0)
    u32.ClientToScreen(w, ctypes.byref(p))
    marks = s.ev(s.panel(), "marksEl.hidden ? 0 : 26")
    ox, oy = p.x + 40 + x, p.y + (0 if u32.IsZoomed(w) else 4) + 64 + marks + y
    move(ox + vw / 2, oy + vh / 2)
    move(ox + vw / 2 + 20, oy + vh / 2 + 5, 6, (ox + vw / 2, oy + vh / 2))
    time.sleep(.45)
    shot("button-" + s.name + str(len(s.results)), (int(ox), int(oy), int(ox + vw), int(oy + vh)))
    s.pressed = (ox + vw / 2, oy + 30)
    click(s.pressed)
    return wait(lambda: windows(s), 4)


def under(s):
    """Мини-окно — под кнопкой, которую нажали."""
    time.sleep(.3)
    r = rect(windows(s)[0])
    x, y = s.pressed
    s.check("мини-окно под кнопкой", abs((r[0] + r[2]) / 2 - x) < 4 and 15 < r[1] - y < 40, (r, s.pressed))


def scenario(s):
    s.start(s.base + "/vid")
    page = s.page("/vid")
    w = s.windows()[0]
    u32.MoveWindow(w, 100, 60, 1200, 800, True)
    to_front(w)
    s.ev(page, "v.muted = true; v.volume = .8; 1")
    time.sleep(.6)
    s.check("кнопка на видео открывает мини-окно", by_button(s, page, w))
    under(s)
    time.sleep(.6)
    s.check("мышь над окном — ползунок", hover(s))
    time.sleep(.5)
    shot("pip-local", rect(windows(s)[0]))
    vol = lambda: s.ev(page, "v.muted ? 0 : v.volume")
    click(at(.25))
    s.check("щелчок по ползунку меняет звук видео", wait(lambda: abs(vol() - .25) < .03, 2), vol())
    drag(at(.25), at(.7))
    s.check("тянуть ползунок", wait(lambda: abs(vol() - .7) < .03, 2), vol())
    move(*at(.5))
    u32.mouse_event(0x800, 0, 0, 120, 0)
    s.check("колесо над ползунком: +5 %", wait(lambda: abs(vol() - .75) < .03, 2), vol())
    drag(at(.7), at(-.2))
    s.check("в ноль — без звука", wait(lambda: s.ev(page, "v.muted"), 2))
    s.ev(page, "v.muted = false; v.volume = .4; 1")
    time.sleep(.3)
    move(*at(.5))
    u32.mouse_event(0x800, 0, 0, 120, 0)
    s.check("звук сменили на странице — ползунок знает", wait(lambda: abs(vol() - .45) < .03, 2), vol())
    r = rect(windows(s)[0])
    drag(((r[0] + r[2]) / 2, r[1] + 70), ((r[0] + r[2]) / 2 - 300, r[1] - 130))
    r2 = rect(windows(s)[0])
    s.check("окно переносится", abs(r2[0] - r[0] + 300) < 20, (r, r2))
    s.check("ползунок переехал с ним", hover(s) and r2[0] < rect(bar())[0] < r2[2], bar() and rect(bar()))
    move(10, 300)
    s.check("мышь ушла — ползунка нет", wait(lambda: not bar(), 2))
    # вернуться во вкладку: открыта другая
    s.cmd(cmd="newTab")
    wait(lambda: "newtab" in s.state()["url"], 3)
    hover(s)
    time.sleep(.4)
    click((r2[2] - 52, r2[1] + 24))
    s.check("«вернуться во вкладку» показывает её", wait(lambda: s.state()["url"].endswith("/vid") and not windows(s), 4), s.state()["url"])
    s.check("видео идёт дальше", not s.ev(page, "v.paused"))
    time.sleep(.5)
    s.check("второй раз", by_button(s, page, w))
    time.sleep(.6)
    s.cmd(cmd="activate", id=next(t["id"] for t in s.state()["tabs"] if "newtab" in t["url"]))
    hover(s)
    time.sleep(.4)
    r = rect(windows(s)[0])
    click((r[2] - 24, r[1] + 24))
    s.check("крестик закрывает", wait(lambda: not windows(s), 3))
    time.sleep(.6)
    s.check("и остаётся открытой та вкладка, что была", "newtab" in s.state()["url"], s.state()["url"])
    s.check("ползунка не осталось", wait(lambda: not u32.FindWindowW("VervalivoPipVolume", None), 3))


def youtube(s):
    from live import NO_COOKIES
    s.start("https://www.youtube.com/watch?v=aqz-KE-bpKQ")
    w = s.windows()[0]
    u32.MoveWindow(w, 100, 60, 1300, 850, True)
    page = s.page("youtube.com/watch", 25)
    wait(lambda: s.ev(page, NO_COOKIES, gesture=True), 8)
    time.sleep(3)
    page = s.page("youtube.com/watch", 15)
    to_front(w)
    s.ev(page, "const pl = document.querySelector('#movie_player'); pl.setVolume(3); pl.unMute(); pl.playVideo(); 1", gesture=True)
    time.sleep(1.5)
    get = lambda: s.ev(page, "[document.querySelector('#movie_player').getVolume(), document.querySelector('#movie_player').isMuted()]")
    before = get()
    s.check("YouTube: мини-окно", by_button(s, page, w))
    time.sleep(1.2)
    hover(s)
    time.sleep(.5)
    shot("pip-youtube", rect(windows(s)[0]))
    s.check("сайт не поставил паузу от щелчка", not s.ev(page, "document.querySelector('video').paused"))
    s.check("громкость YouTube взята как есть", get() == before, (before, get()))
    click(at(.12))
    s.check("ползунок двигает громкость самого YouTube", wait(lambda: abs(get()[0] - 12) < 4, 2), get())
    s.cmd(cmd="newTab")
    a = s.ev(page, "document.querySelector('video').currentTime")
    time.sleep(1.5)
    s.check("в другой вкладке видео идёт", s.ev(page, "document.querySelector('video').currentTime") > a + .8)
    hover(s)
    time.sleep(.4)
    r = rect(windows(s)[0])
    click((r[2] - 24, r[1] + 24))
    s.check("крестик: окна нет, видео на паузе", wait(lambda: not windows(s) and s.ev(page, "document.querySelector('video').paused"), 3))
    s.check("вкладка YouTube вперёд не вышла", "newtab" in s.state()["url"])


def twitch(s):
    s.start("https://www.twitch.tv/directory/all")
    w = s.windows()[0]
    u32.MoveWindow(w, 100, 60, 1300, 850, True)
    page = s.page("twitch.tv", 25)
    link = wait(lambda: s.ev(page, "document.querySelector('a[data-a-target=\"preview-card-image-link\"]')?.href"), 15)
    s.cmd(go=link)
    page = wait(lambda: next(t["webSocketDebuggerUrl"] for t in s.targets() if t["type"] == "page" and link.split("/")[-1].lower() in t["url"].lower()), 10)
    s.check("трансляция идёт", wait(lambda: s.ev(page, "(() => { const v = document.querySelector('video'); if (v) v.volume = .02; return v && v.videoWidth > 0 && !v.paused; })()"), 25))
    to_front(w)
    time.sleep(1)
    s.check("Twitch: мини-окно", by_button(s, page, w))
    under(s)
    time.sleep(1.2)
    hover(s)
    time.sleep(.5)
    shot("pip-twitch", rect(windows(s)[0]))
    s.check("трансляция не на паузе", not s.ev(page, "document.querySelector('video').paused"))
    click(at(.05))
    s.check("ползунок меняет звук и не откатывается", wait(lambda: 0 < s.ev(page, "document.querySelector('video').volume") < .1, 2) and (time.sleep(1.5) or 0 < s.ev(page, "document.querySelector('video').volume") < .1),
            s.ev(page, "[document.querySelector('video').volume, document.querySelector('video').muted]"))


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    if "--now" not in sys.argv and idle() < 180:
        print("за компьютером работают (последнее движение %.0f с назад): не начинаю" % idle())
        sys.exit(3)
    name = next((n for n in ("youtube", "twitch") if n in sys.argv), "local")
    stand.main("pip-" + name, {"local": scenario, "youtube": youtube, "twitch": twitch}[name], screen=True)

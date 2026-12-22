"""Мини-окно видео: кнопка на видео (и в рамке с другого сайта, и в теневом дереве), одно окно, вкладка не засыпает."""
import ctypes, ctypes.wintypes as wt, time
from stand import main, wait, u32, ENUM, PAGES

VIDEO = ("const c=document.createElement('canvas');c.width=640;c.height=360;const x=c.getContext('2d');let n=0;"
         "setInterval(()=>{x.fillStyle='hsl('+(n++%360)+',80%,40%)';x.fillRect(0,0,640,360)},40);"
         "const v=ROOT.querySelector('video');v.srcObject=c.captureStream(25);v.play();window.v=v;")
TAG = "<video muted autoplay style='width:480px;height:270px;display:block'></video>"
PAGES["/vid"] = "<title>vid</title><body style='margin:20px'>" + TAG + "<script>" + VIDEO.replace("ROOT", "document") + "</script>"
# слой поверх плеера, как у YouTube; щелчок по нему — «пауза» сайта; запрет мини-окна — как у некоторых сайтов
PAGES["/cover"] = ("<title>cover</title><body style='margin:0'><div style='position:relative;width:480px'>" + TAG +
                   "<div id=o style='position:absolute;inset:0;z-index:2147483647'></div></div><script>window.clicks=0;"
                   "for(const k of['pointerdown','mousedown','click'])addEventListener(k,()=>clicks++,true);" + VIDEO.replace("ROOT", "document") +
                   "v.disablePictureInPicture=true</script>")
PAGES["/shadow"] = ("<title>shadow</title><body style='margin:0'><div id=h></div><script>const r=h.attachShadow({mode:'open'});r.innerHTML=\"" +
                    TAG + "\";" + VIDEO.replace("ROOT", "r") + "</script>")
PAGES["/none"] = "<title>none</title><h1>no video</h1>"


def windows(s):
    """Мини-окна движка на столе стенда: видимые, поверх всех, с рамкой."""
    out = []

    def each(h, _):
        name = ctypes.create_unicode_buffer(40)
        u32.GetClassNameW(h, name, 40)
        if name.value == "Chrome_WidgetWin_1" and u32.IsWindowVisible(h) and u32.GetWindowLongW(h, -20) & 8 and u32.GetWindowLongW(h, -16) & 0x40000:
            pid = wt.DWORD()
            u32.GetWindowThreadProcessId(h, ctypes.byref(pid))
            if not s.screen or pid.value in {p.pid for p in __import__("psutil").Process(s.main.pid).children()}:
                out.append(h)
        return True
    u32.EnumDesktopWindows(wt.HANDLE(s.desk), ENUM(each), 0)
    return out


def mouse(kind, x, y, down=0):
    return ("Input.dispatchMouseEvent", {"type": kind, "x": x, "y": y, "buttons": down, "clickCount": int(kind != "mouseMoved"),
                                         "button": "none" if kind == "mouseMoved" else "left"})


def scenario(s):
    s.start(s.base + "/none")
    page = s.page("/none")
    s.cdp_call(page, mouse("mouseMoved", 50, 50), mouse("mouseMoved", 90, 90))
    s.check("без видео в страницу ничего не добавлено", s.ev(page, "document.documentElement.children.length") == 2)
    hosts = "[...document.documentElement.children].filter((e) => e.popover === 'manual' && e.matches(':popover-open')).length"

    def by_button(ws, w=480, h=270, x0=0, y0=0):
        """Навести на видео и щёлкнуть по кнопке; координаты кнопки — как в `ui/video.js`."""
        bx, by = x0 + w / 2, y0 + 30
        s.cdp_call(ws, mouse("mouseMoved", x0 + 100, y0 + 100))
        time.sleep(.2)
        s.cdp_call(ws, mouse("mouseMoved", x0 + 110, y0 + 104))
        s.cdp_call(ws, mouse("mouseMoved", bx, by), mouse("mousePressed", bx, by, 1), mouse("mouseReleased", bx, by))

    s.open("/cover")
    page = s.page("/cover")
    wait(lambda: s.ev(page, "v.videoWidth > 0"), 5)
    s.cdp_call(page, mouse("mouseMoved", 100, 100))
    s.check("навели на видео — кнопка", wait(lambda: s.ev(page, hosts) == 1, 2))
    s.check("сама прячется", wait(lambda: s.ev(page, hosts) == 0, 4))
    by_button(page)
    s.check("щелчок — мини-окно (сайт его запрещал)", wait(lambda: len(windows(s)) == 1 and s.ev(page, "document.pictureInPictureElement === v"), 4))
    s.check("сайт щелчка не видел", s.ev(page, "clicks") == 0, s.ev(page, "clicks"))
    time.sleep(2.2)
    s.check("окно остаётся на экране", len(windows(s)) == 1)

    # видео в рамке с другого сайта
    PAGES["/framed"] = "<title>framed</title><body style='margin:0'><iframe src='http://localhost:%d/vid' width=600 height=330 style='border:0' allow='picture-in-picture'></iframe>" % s.site.server_port
    s.open("/framed")
    page = s.page("/framed")
    time.sleep(1.5)
    by_button(page, x0=20, y0=20)
    frame = wait(lambda: next(t["webSocketDebuggerUrl"] for t in s.targets() if "localhost" in t["url"] and t["type"] == "iframe"), 4)
    s.check("видео в рамке другого сайта — в мини-окне", frame and wait(lambda: s.ev(frame, "!!document.pictureInPictureElement"), 4))
    s.check("мини-окно одно", wait(lambda: len(windows(s)) == 1, 3), len(windows(s)))

    s.open("/shadow")
    page = s.page("/shadow")
    time.sleep(1)
    by_button(page)
    s.check("видео в теневом дереве (Reddit)", wait(lambda: s.ev(page, "v.getRootNode().pictureInPictureElement === v"), 4))

    # без звука и невидима дольше срока сна — не засыпает: её смотрят
    s.cmd(cmd="activate", id=s.tab("/none")["id"])
    wait(lambda: s.tab("/cover")["asleep"], 40, .5)
    s.check("обычная вкладка уснула, с мини-окном — нет", s.tab("/cover")["asleep"] and not s.tab("/shadow")["asleep"])
    t = s.ev(page, "v.currentTime")
    time.sleep(1)
    s.check("видео идёт и у невидимой вкладки", s.ev(page, "v.currentTime") > t + .5)
    s.cmd(cmd="close", id=s.tab("/shadow")["id"])
    s.check("закрыли вкладку — мини-окно закрылось", wait(lambda: not windows(s), 4), len(windows(s)))

    # видео переехало (полный экран, прокрутка, другой размер окна) — кнопка едет за ним
    PAGES["/move"] = PAGES["/vid"].replace("<body style='margin:20px'>", "<body style='margin:20px;height:3000px'>")
    s.open("/move")
    page = s.page("/move")
    wait(lambda: s.ev(page, "v.videoWidth > 0"), 5)
    off = ("(() => { const h = [...document.documentElement.children].find((e) => e.popover === 'manual' && e.matches(':popover-open')); if (!h) return 'нет кнопки';"
           "const a = h.getBoundingClientRect(), b = v.getBoundingClientRect(); const l = Math.max(b.left, 0), r = Math.min(b.right, innerWidth);"
           "return Math.abs((a.left + a.right) / 2 - (l + r) / 2) <= 1 && Math.abs(a.top - Math.max(b.top, 0) - 12) <= 1 ? 'по центру' : [a.left, a.top, b.left, b.top, b.width].join(); })()")

    def moved(what, js):
        s.cdp_call(page, mouse("mouseMoved", 400, 120))
        time.sleep(.2)
        s.cdp_call(page, mouse("mouseMoved", 410, 124))
        time.sleep(.2)
        before = s.ev(page, off)
        s.ev(page, js, gesture=True)
        time.sleep(.5)
        s.check("кнопка по центру: " + what, before == "по центру" and s.ev(page, off) == "по центру", (before, s.ev(page, off)))
    moved("сдвинули и растянули видео", "v.style.marginLeft = '220px'; v.style.width = '640px'; 1")
    moved("прокрутили страницу", "scrollTo(0, 60); 1")
    s.ev(page, "scrollTo(0, 0); 1")
    moved("вошли во весь экран", "v.requestFullscreen().then(() => 1)")
    moved("вышли из полного экрана", "document.exitFullscreen().then(() => 1)")
    s.cmd(cmd="activate", id=s.tab("/none")["id"])

    # выключили в настройках — в новых вкладках кнопки нет, а мини-окно из меню страницы работает
    s.cmd(cmd="settings")
    s.ev(s.page("vervalivo://settings"), "chrome.webview.postMessage({cmd: 'setSettings', values: {videoButton: false}}); 1")
    time.sleep(.4)
    s.open("/vid?off")
    page = s.page("/vid?off")
    time.sleep(.8)
    s.cdp_call(page, mouse("mouseMoved", 120, 120))
    time.sleep(.2)
    s.cdp_call(page, mouse("mouseMoved", 130, 124))
    time.sleep(.4)
    s.check("выключено в настройках — кнопки нет", s.ev(page, hosts) == 0)
    s.ev(page, "v.requestPictureInPicture().then(() => 1)", gesture=True)
    s.check("мини-окно без кнопки открывается и видно", wait(lambda: len(windows(s)) == 1, 4))


if __name__ == "__main__":
    main("pip", scenario, env={"VERVALIVO_SLEEP_SECS": "8"})

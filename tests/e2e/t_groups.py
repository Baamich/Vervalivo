"""Группы вкладок: свёрнутую пропускаем при закрытии вкладки, закрепление, перетаскивание мышью, новая вкладка из закреплённой."""
import time
from stand import main, wait


def scenario(s):
    s.start(s.base + "/a")
    page = s.page("/a")
    for i in range(6, 0, -1):  # фоновые встают сразу за открытой
        s.open("/b?%d" % i, background=True)
    order = lambda: [t["url"].replace(s.base, "").replace("/b?", "") for t in s.state()["tabs"]]
    wait(lambda: len(order()) == 7)
    tab = lambda n: s.tab("/a" if n == "/a" else "/b?" + n)["id"]
    active = lambda: next(t["url"].replace(s.base, "").replace("/b?", "") for t in s.state()["tabs"] if t["id"] == s.state()["active"])
    group = lambda g: next(x for x in s.state()["groups"] if x["id"] == g)
    is_ = lambda want, sec=5: wait(lambda: order() == want, sec)

    def make(*tabs):
        have = {x["id"] for x in s.state()["groups"]}
        s.cmd(cmd="tabAction", id=tab(tabs[0]), action="newGroup")
        g = wait(lambda: next((x["id"] for x in s.state()["groups"] if x["id"] not in have), None))
        for n in tabs[1:]:
            s.cmd(cmd="tabAction", id=tab(n), action="toGroup:%d" % g)
        s.cmd(cmd="group", group=g, name="G%d" % g)
        s.cmd(cmd="group", group=g, action="toggle")
        wait(lambda: group(g)["collapsed"] and group(g)["name"])
        return g

    def drag(chip, x):
        """Настоящая мышь панели (CDP): зажать ярлык группы и донести до точки `x`."""
        r = s.ev(s.panel(), "(() => { const r = document.querySelector('.gchip[data-group=\"%d\"]').getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; })()" % chip)
        mouse = lambda kind, px: ("Input.dispatchMouseEvent", {"type": kind, "x": px, "y": r[1], "button": "left", "buttons": 1, "clickCount": 1})
        s.cdp_call(s.panel(), mouse("mousePressed", r[0]), mouse("mouseMoved", (r[0] + x) / 2), mouse("mouseMoved", x), mouse("mouseReleased", x))
    at = lambda n, part=.5: s.ev(s.panel(), "(() => { const r = [...document.querySelectorAll('.tab')].find((e) => e.tab.id === %d).getBoundingClientRect(); return r.left + r.width * %s; })()" % (tab(n), part))

    g = make("2", "3")
    s.cmd(cmd="activate", id=tab("1"))
    wait(lambda: active() == "1")
    s.cmd(cmd="close", id=tab("1"))
    s.check("закрыли вкладку перед свёрнутой группой — открылась за группой, группа свёрнута",
            wait(lambda: active() == "4", 5) and group(g)["collapsed"], (active(), group(g)))
    s.check("порядок прежний", is_(["/a", "2", "3", "4", "5", "6"]), order())

    # --- закрепление ---
    s.cmd(cmd="group", group=g, action="pin")
    s.check("закрепили группу — встала слева", is_(["2", "3", "/a", "4", "5", "6"]) and group(g)["pinned"], order())
    s.cmd(cmd="tabAction", id=tab("/a"), action="pin")
    s.check("закреплённая вкладка — перед ней", is_(["/a", "2", "3", "4", "5", "6"]), order())
    s.cmd(cmd="activate", id=tab("/a"))
    s.ev(page, "document.getElementById('l').href = '/b?new'; document.getElementById('l').click()", gesture=True)
    s.check("вкладка из закреплённой — за закреплённой группой, группа не сдвинулась",
            is_(["/a", "2", "3", "new", "4", "5", "6"]) and group(g)["collapsed"], order())
    s.cmd(cmd="close", id=tab("new"))
    s.check("закрыли её — вернулись к открывшей", wait(lambda: active() == "/a", 5), active())

    # --- перетаскивание ---
    h = make("5", "6")
    s.check("вторая группа — в конце", is_(["/a", "2", "3", "4", "5", "6"]), order())
    drag(h, at("4", .2))
    s.check("группу перетащили за ярлык целиком", is_(["/a", "2", "3", "5", "6", "4"]), order())
    time.sleep(.4)
    s.check("и она осталась свёрнутой: это не щелчок", group(h)["collapsed"])
    drag(h, at("/a", .2))
    time.sleep(.5)
    s.check("обычная не влезает к закреплённым", order() == ["/a", "2", "3", "5", "6", "4"], order())
    s.cmd(cmd="group", group=h, action="pin")
    wait(lambda: group(h)["pinned"])
    first = s.ev(s.panel(), "document.querySelector('.gchip[data-group=\"%d\"]').getBoundingClientRect().left + 3" % g)
    drag(h, first)
    s.check("закреплённые группы меняются местами", is_(["/a", "5", "6", "2", "3", "4"]), order())

    # --- вкладку можно поставить перед свёрнутой группой ---
    s.cmd(cmd="group", group=h, action="unpin")
    s.check("открепили — ушла к остальным", is_(["/a", "2", "3", "5", "6", "4"]), order())
    s.cmd(cmd="activate", id=tab("4"))
    s.open("/b?7", background=True)
    s.check("новая вкладка из обычной — рядом с ней", is_(["/a", "2", "3", "5", "6", "4", "7"]), order())

    s.check("закрылась", s.close() is not None)
    s.start()
    s.check("после перезапуска группа закреплена и на месте",
            is_(["/a", "2", "3", "5", "6", "4", "7"], 10) and [x["pinned"] for x in s.state()["groups"]] == [True, False], (order(), s.state()["groups"]))

    # --- остались одни свёрнутые группы ---
    for n in ("/a", "4", "7"):
        s.cmd(cmd="close", id=tab(n))
    s.check("остались одни свёрнутые группы — новая вкладка, группы не раскрылись",
            wait(lambda: len(s.state()["tabs"]) == 5, 6) and all(x["collapsed"] for x in s.state()["groups"]), (order(), s.state()["groups"]))
    g2 = s.state()["groups"][0]["id"]
    s.cmd(cmd="group", group=g2, action="toggle")
    s.check("щелчок по ярлыку раскрывает", wait(lambda: not group(g2)["collapsed"], 3))
    s.cmd(cmd="group", group=g2, action="close")
    s.check("закрыли группу целиком", wait(lambda: len(s.state()["groups"]) == 1, 5), s.state()["groups"])


if __name__ == "__main__":
    main("groups", scenario)

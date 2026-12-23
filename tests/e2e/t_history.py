"""«Назад» и «Вперёд» во вкладке, которая спала: по страницам туда и обратно, а не по кругу между двумя."""
import time
from stand import main, wait


def scenario(s):
    s.start(s.base + "/a")
    at = lambda part: wait(lambda: part in s.state()["url"] and s.page(part, 1), 8)
    go = lambda path: s.ev(s.panel(), "send({go: '%s'}); 1" % (s.base + path))
    press = lambda cmd, part: (s.cmd(cmd=cmd), at(part))[1]
    s.page("/a")
    go("/b?1")
    at("/b?1")
    go("/b?2")
    at("/b?2")
    tab = s.tab("/b?2")["id"]
    s.check("до сна: назад", press("back", "/b?1") and s.state()["forward"], s.state()["url"])
    s.open("/b?other")
    s.check("вкладка уснула", wait(lambda: next(t for t in s.state()["tabs"] if t["id"] == tab)["asleep"], 45, 0.5))
    s.cmd(cmd="activate", id=tab)
    wait(lambda: s.state()["active"] == tab, 3)
    go("/b?3")
    s.check("из спящей — на новый адрес, вперёд некуда", at("/b?3") and not s.state()["forward"], s.state()["url"])
    s.check("назад — туда, где спала", press("back", "/b?1"), s.state()["url"])
    s.check("ещё назад — на страницу до неё, не обратно", press("back", "/a"), s.state()["url"])
    s.check("дальше назад некуда", wait(lambda: not s.state()["back"], 3))
    s.check("вперёд", press("forward", "/b?1"), s.state()["url"])
    s.check("ещё вперёд", press("forward", "/b?3"), s.state()["url"])
    s.check("дальше вперёд некуда", wait(lambda: not s.state()["forward"], 3))
    press("back", "/b?1")
    go("/b?4")
    s.check("новый адрес посреди истории: вперёд некуда, назад — на месте",
            at("/b?4") and wait(lambda: not s.state()["forward"], 3) and press("back", "/b?1") and press("back", "/a"), s.state()["url"])


if __name__ == "__main__":
    main("history", scenario, env={"VERVALIVO_SLEEP_SECS": "5"})

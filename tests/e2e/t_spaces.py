"""Вкладка в другом пространстве: звук, адрес и заголовок известны; со звуком не засыпает, тихая — засыпает."""
import time
from stand import main, wait


def scenario(s):
    s.start(s.base + "/a")
    s.open("/tone")
    s.open("/title?ms=300")
    tone, title = s.page("/tone"), s.page("/title")
    s.ev(tone, "window.stop = true; quiet().then(() => 1)")
    s.cmd(cmd="spaceAdd", name="Second", icon="star", color="#4cc38a", sleep=1, discard=30)
    s.check("второе пространство открыто", wait(lambda: not s.tab("/tone")))
    s.ev(tone, "window.stop = false; loud().then(() => 1)", gesture=True)  # звук начался уже там

    def listed(part):
        s.efirra(cmd="tabs")
        return next((t for t in s.file("efirra-tabs.json") if part in t["url"]), {})
    s.check("звук в другом пространстве замечен", wait(lambda: listed("/tone").get("audio"), 8), listed("/tone"))
    a = listed("/title")["title"]
    s.check("заголовок обновляется и там", wait(lambda: listed("/title")["title"] != a, 5))
    s.ev(title, "location.href = '/b?moved'")
    s.check("адрес обновляется и там", wait(lambda: listed("/b?moved"), 5))
    s.ev(s.panel(), "send({cmd: 'suggest', text: 'tone'}); address.focus(); typed = 'tone'; 1")
    s.check("подсказка предлагает вкладку другого пространства",
            wait(lambda: s.ev(s.panel(), "rows.some((r) => r.tab)"), 4))
    # сон через 5 с, проверка раз в 30 с
    awake = lambda ws: s.ev(ws, "1") == 1
    time.sleep(max(0, 38 - (time.time() - s.t0)))
    s.cmd(cmd="space", id=1)
    wait(lambda: s.tab("/tone"))
    s.check("со звуком — не уснула", not s.tab("/tone")["asleep"], s.tab("/tone"))
    s.check("тихая — уснула", s.tab("/a")["asleep"], s.tab("/a"))


def timed(s):
    s.t0 = time.time()
    scenario(s)


if __name__ == "__main__":
    main("spaces", timed, env={"VERVALIVO_SLEEP_SECS": "5", "VERVALIVO_TEST_TAB_CAPTURE": "1"})

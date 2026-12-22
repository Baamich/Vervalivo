"""Мало памяти: уснувшие вкладки выгружаются сразу, при открытии — экран сна, «Проснуться» — страница."""
import time
from stand import main, wait


def scenario(s):
    t0 = time.time()
    s.start(s.base + "/a")
    for i in range(3):
        s.open("/b?%d" % i, background=True)
    wait(lambda: len([t for t in s.targets() if "/b?" in t["url"]]) == 3, 8)
    loaded = lambda: len([t for t in s.targets() if "/b?" in t["url"] and t["type"] == "page"])
    s.check("загружены", loaded() == 3, loaded())
    # тик раз в 30 с: первый усыпляет, второй выгружает (без нехватки ждали бы сон ×6)
    s.check("выгрузились раньше срока", wait(lambda: loaded() == 0, 66 - (time.time() - t0), 0.5), loaded())
    s.cmd(cmd="activate", id=s.tab("/b?1")["id"])
    sleep = wait(lambda: next((t["webSocketDebuggerUrl"] for t in s.targets() if "vervalivo://sleep" in t["url"]), None), 5)
    s.check("открыли — экран сна", sleep and loaded() == 0 and "/b?1" in s.state()["url"])
    s.ev(sleep, "chrome.webview.postMessage({cmd: 'wake'})")
    s.check("«Проснуться» — страница", s.page("/b?1", 6))


if __name__ == "__main__":
    main("tight", scenario, env={"VERVALIVO_SLEEP_SECS": "12", "VERVALIVO_TIGHT": "1"})

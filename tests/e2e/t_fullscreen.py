"""Видео во весь экран: вкладку закрыли или ушли на другую — у окна снова есть панель."""
import time
from stand import main, wait


def scenario(s):
    s.start(s.base + "/a")
    s.page("/a")
    height = lambda: s.ev(s.page("/a"), "innerHeight")
    normal = height()

    def full(tag):
        s.open("/fs?" + tag)
        page = s.page("/fs?" + tag)
        wait(lambda: s.state()["url"].endswith(tag))
        s.ev(page, "document.getElementById('v').requestFullscreen().then(() => 1)", gesture=True)
        return wait(lambda: s.ev(page, "innerHeight === screen.height"), 8), page
    ok, page = full("1")
    s.check("видео во весь экран", ok)
    s.cmd(cmd="activate", id=s.tab("/a")["id"])
    s.check("ушли на другую вкладку — окно обычное", wait(lambda: height() == normal, 6), (height(), normal))
    s.cmd(cmd="activate", id=s.tab("/fs?1")["id"])
    s.check("вернулись — страница не во весь экран", wait(lambda: s.ev(page, "!document.fullscreenElement") and s.ev(page, "innerHeight") == normal, 5),
            s.ev(page, "[!!document.fullscreenElement, innerHeight].join()"))
    ok, page = full("2")
    s.check("второй раз во весь экран", ok)
    s.cmd(cmd="close", id=s.tab("/fs?2")["id"])
    s.cmd(cmd="activate", id=s.tab("/a")["id"])
    s.check("закрыли вкладку — окно обычное", wait(lambda: height() == normal, 6), (height(), normal))

    # из полного экрана сайт открывает вкладку (кнопка «Клип» на Twitch): у неё должна быть панель
    ok, page = full("3")
    s.ev(page, "window.open('/b?from-full'); 1", gesture=True)
    new = s.page("/b?from-full")
    s.check("вкладка из полного экрана — с панелью, на своём месте", wait(lambda: s.ev(new, "innerHeight") == normal, 5), (s.ev(new, "innerHeight"), normal))


if __name__ == "__main__":
    main("fullscreen", scenario)

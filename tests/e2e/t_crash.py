"""Страница падает: первый раз открывается заново, падает подряд — больше не перезагружаем сами; панель поднимается."""
import time, psutil
from stand import main, wait


def scenario(s):
    # без порта отладки: с ним WebView2 о падениях не сообщает; смотрим по запросам к своему сайту
    s.start(s.base + "/a")
    hits = lambda: s.site.hits.count("/a")
    s.check("страница открылась", wait(lambda: hits() == 1, 10))
    time.sleep(1.5)

    def renderers():
        out = []
        for p in psutil.Process(s.main.pid).children(recursive=True):
            try:
                if "--type=renderer" in " ".join(p.cmdline()):
                    out.append(p)
            except psutil.Error:
                pass
        return out

    def kill_all():
        for p in renderers():  # и страница, и панель: где кто, снаружи не видно
            p.kill()
    kill_all()
    s.check("упала — открылась заново", wait(lambda: hits() == 2, 10), hits())
    time.sleep(2)
    kill_all()
    wait(lambda: hits() == 3, 10)
    time.sleep(2)
    kill_all()
    time.sleep(4)
    s.check("третий раз подряд — сами не перезагружаем", hits() == 3, hits())
    s.check("браузер жив, панель поднялась", s.alive() and len(renderers()) >= 1, len(renderers()))
    s.check("закрывается как обычно", s.close() is not None)


if __name__ == "__main__":
    main("crash", scenario, cdp=False)

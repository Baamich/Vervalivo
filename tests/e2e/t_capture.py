"""Efirra снимает окно (`capture`): страница рисуется и в свёрнутом окне, срок кончился — снова экономит."""
import time
from stand import main, wait, u32


def scenario(s):
    s.start(s.base + "/a")
    page = s.page("/a")
    look = lambda: s.ev(page, "document.visibilityState")
    w = s.windows()[0]
    is_ = lambda what, sec=3: wait(lambda: look() == what, sec)
    s.check("открыта — рисуется", is_("visible"))
    u32.ShowWindow(w, 6)
    s.check("свёрнута — не рисуется", is_("hidden"))
    s.check("Efirra снимает — принято", s.efirra(cmd="capture", window=w, seconds=3) == 1)
    s.check("снимают — рисуется и свёрнутой", is_("visible"))
    s.check("срок кончился — не рисуется", is_("hidden", 7))
    s.efirra(cmd="capture", window=w, seconds=10)
    is_("visible")
    s.check("перестала снимать", s.efirra(cmd="capture", window=w, seconds=0) == 1 and is_("hidden"))
    s.check("чужое окно — отказ", s.efirra(cmd="capture", window=12345, seconds=5) == 0)
    u32.ShowWindow(w, 9)
    s.check("развернули — рисуется", is_("visible"))
    s.check("открыть из Efirra: свои страницы — отказ", s.efirra(cmd="open", url="vervalivo://passwords") == 0)
    s.check("открыть из Efirra: сайт", s.efirra(cmd="open", url=s.base + "/b?e", background=True) == 1 and s.page("/b?e"))


if __name__ == "__main__":
    main("capture", scenario)

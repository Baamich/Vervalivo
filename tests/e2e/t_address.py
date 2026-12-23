"""Адресная строка: ушли на страницу — выделение снято и адрес живой; недописанное не пропадает."""
import time
from stand import main, wait


def scenario(s):
    s.start(s.base + "/a")
    page = s.page("/a")
    p = s.panel()
    field = lambda: s.ev(p, "[document.activeElement === address, address.value]")

    def select():
        # щелчок через CDP — не настоящий фокус: ухода из панели потом не видно
        s.cmd(cmd="focusPanel")
        wait(lambda: s.ev(p, "document.hasFocus()"), 3)
        s.ev(p, "address.focus(); address.select(); 1")
        return wait(lambda: s.ev(p, "document.activeElement === address && document.hasFocus()"), 3)

    s.check("адрес выделен", select() and s.ev(p, "address.selectionEnd - address.selectionStart") > 5, field())
    s.cmd(cmd="focusPage")
    s.check("ушли на страницу — выделения нет", wait(lambda: not field()[0], 3), field())
    select()
    s.cmd(cmd="focusPage")
    s.ev(page, "location.href = '/b?next'; 1", gesture=True)
    s.check("перешли по ссылке — адрес новый", wait(lambda: field()[1].endswith("/b?next"), 5), field())
    select()
    s.ev(p, "document.querySelector('.strip').dispatchEvent(new PointerEvent('pointerdown', {bubbles: true})); 1")
    s.check("нажали мимо поля в панели — выделения нет", not field()[0], field())
    select()
    s.ev(p, "address.value = typed = 'недописа'; 1")
    s.cmd(cmd="focusPage")
    time.sleep(0.5)
    s.check("недописанное на месте", field()[1] == "недописа", field())
    s.ev(s.page("/b?next"), "location.href = '/b?later'; 1", gesture=True)
    s.check("страница сменилась — в поле её адрес", wait(lambda: field()[1].endswith("/b?later"), 5), field())


if __name__ == "__main__":
    main("address", scenario)

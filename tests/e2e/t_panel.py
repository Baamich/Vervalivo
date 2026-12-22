"""Панель: фокус новой вкладки, набранное не пропадает, вкладки не пересоздаются, закладки мышью."""
import sqlite3, os, time
from stand import main, wait


def scenario(s):
    db = sqlite3.connect(os.path.join(s.home, "bookmarks.db"))
    db.execute("CREATE TABLE IF NOT EXISTS bookmarks (url TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', "
               "pos INTEGER NOT NULL, added INTEGER NOT NULL DEFAULT 0, folder TEXT NOT NULL DEFAULT '')")
    for i, (t, f) in enumerate([("Aaa", ""), ("Bbb", ""), ("Fo1", "Fold"), ("Fo2", "Fold"), ("Ccc", ""), ("Ddd", "")]):
        db.execute("INSERT INTO bookmarks (url, title, pos, folder) VALUES (?, ?, ?, ?)", (s.base + "/b?" + t, t, i, f))
    db.commit()
    db.close()
    s.start(s.base + "/a")
    s.page("/a")
    p = s.panel()

    # --- новая вкладка: печатать можно сразу
    s.cmd(p, cmd="newTab")
    s.check("фокус в адресной строке", wait(lambda: s.ev(p, "document.activeElement === address"), 3, 0.02))
    s.ev(p, "address.value = 'you'; address.dispatchEvent(new InputEvent('input', {inputType: 'insertText'})); "
            "address.setSelectionRange(3, 3); 1")
    time.sleep(1.2)
    s.check("набранное цело, фокус не ушёл, буквы не выделены",
            s.ev(p, "[document.activeElement === address, address.value, address.selectionStart]") == [True, "you", 3],
            s.ev(p, "[document.activeElement === address, address.value, address.selectionStart]"))
    s.cmd(p, cmd="activate", id=s.tab("/a")["id"])
    s.check("в адресной строке — адрес открытой вкладки", wait(lambda: s.ev(p, "address.value").endswith("/a"), 3))

    # --- чужой заголовок не пересоздаёт вкладки
    s.open("/title?ms=100", background=True)
    s.page("/title")
    s.ev(p, "for (const e of tabsEl.children) e.mark = 1; 1")
    time.sleep(1)
    s.check("вкладки — те же элементы", s.ev(p, "[...tabsEl.children].every((e) => e.mark)"))
    name = "[...tabsEl.children].map((e) => e.textContent).find((x) => /^T\\d/.test(x))"
    n = s.ev(p, name)
    s.check("заголовок на панели обновляется", n and wait(lambda: s.ev(p, name) != n, 3), n)
    # одна область «не перетаскивать» на все вкладки, пустое место полосы — заголовок окна
    s.check("вкладки не тянут окно, полоса тянет", s.ev(p, "[getComputedStyle(tabsEl).appRegion, "
            "getComputedStyle(document.querySelector('.strip')).appRegion].join()") == "no-drag,drag")

    # --- закладки мышью
    def order():
        c = sqlite3.connect(os.path.join(s.home, "bookmarks.db"))
        r = " ".join(t + ("/" + f if f else "") for t, f in c.execute("SELECT title, folder FROM bookmarks ORDER BY pos"))
        c.close()
        return r

    def box(sel):
        return s.ev(p, "(() => { const e = %s; const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })()" % sel)
    mark = lambda t: "[...document.querySelectorAll('#marks .mark')].find((e) => e.textContent.trim().endsWith('%s'))" % t
    row = lambda t: "[...document.querySelectorAll('#tabmenu .item')].find((e) => e.textContent.trim().endsWith('%s'))" % t

    def mouse(kind, x, y, down):
        return ("Input.dispatchMouseEvent", {"type": kind, "x": x, "y": y, "button": "left" if kind != "mouseMoved" else "none",
                                             "buttons": down, "clickCount": 0 if kind == "mouseMoved" else 1})

    def drag(a, b, fx=.5, fy=.5):
        A, B = box(a), box(b)
        x0, y0, x1, y1 = A[0] + A[2] / 2, A[1] + A[3] / 2, B[0] + B[2] * fx, B[1] + B[3] * fy
        s.cdp_call(p, mouse("mouseMoved", x0, y0, 0), mouse("mousePressed", x0, y0, 1),
                   *[mouse("mouseMoved", x0 + (x1 - x0) * i / 6, y0 + (y1 - y0) * i / 6, 1) for i in range(1, 7)],
                   mouse("mouseReleased", x1, y1, 0))
        time.sleep(.3)

    def click(sel):
        A = box(sel)
        x, y = A[0] + A[2] / 2, A[1] + A[3] / 2
        s.cdp_call(p, mouse("mouseMoved", x, y, 0), mouse("mousePressed", x, y, 1), mouse("mouseReleased", x, y, 0))
        time.sleep(.3)
    drag(mark("Aaa"), mark("Ddd"), fx=.9)
    s.check("закладка — в конец", order() == "Bbb Fo1/Fold Fo2/Fold Ccc Ddd Aaa", order())
    drag(mark("Fold"), mark("Bbb"), fx=.1)
    s.check("папка — в начало", order().startswith("Fo1/Fold Fo2/Fold Bbb"), order())
    drag(mark("Ccc"), mark("Fold"))
    s.check("закладка — в папку", "Ccc/Fold" in order(), order())
    click(mark("Fold"))
    s.check("щелчок открывает папку", s.ev(p, "!tabMenuEl.hidden && tabMenuEl.children.length === 3"))
    drag(row("Fo2"), mark("Bbb"), fx=.1)
    s.check("из папки — на панель", "Fo2 Bbb" in order(), order())
    click(mark("Fold"))
    click(mark("Fold"))
    s.check("второй щелчок закрывает папку", s.ev(p, "tabMenuEl.hidden"))
    click(mark("Bbb"))
    s.check("щелчок по закладке открывает её", s.page("/b?Bbb", 6))
    A = box(mark("Ddd"))
    x, y = A[0] + A[2] / 2, A[1] + A[3] / 2
    n = len(s.state()["tabs"])
    ctrl = lambda kind, down: (kind, {"type": down[0], "x": x, "y": y, "button": "left", "buttons": down[1], "clickCount": 1, "modifiers": 2})
    s.cdp_call(p, ctrl("Input.dispatchMouseEvent", ("mousePressed", 1)), ctrl("Input.dispatchMouseEvent", ("mouseReleased", 0)))
    s.check("Ctrl+щелчок — в новой вкладке, открытая та же", wait(lambda: len(s.state()["tabs"]) == n + 1, 4) and "Bbb" in s.state()["url"], s.state()["url"])
    after = order()
    s.close()
    s.start()
    s.check("после перезапуска порядок тот же", order() == after)


if __name__ == "__main__":
    main("panel", scenario)

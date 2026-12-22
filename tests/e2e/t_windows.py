"""Окна: ссылки из других программ не в приватное, приватная загрузка не на диск, вкладки не теряются."""
import time
from stand import main, wait, MAGIC_OPEN


def scenario(s):
    s.start(s.base + "/a")
    s.page("/a")
    s.cmd(cmd="privateWindow")
    wait(lambda: len(s.panels()) == 2)
    find = lambda private: next((p for p in s.panels() if bool(s.state(p).get("private")) == private), None)
    priv = wait(lambda: find(True))
    s.check("приватное окно открылось", priv)
    # последнее активное — приватное; ссылка из Telegram
    s.check("ссылку приняли", s.copydata(MAGIC_OPEN, s.base + "/b?tg") == 1)
    s.page("/b?tg")
    s.check("ссылка из другой программы — в обычном окне", wait(lambda: s.tab("/b?tg", find(False)), 5))
    s.check("и не в приватном", not s.tab("/b?tg", find(True)))
    # загрузка из приватного окна, пока работаем с обычным
    s.open("/a?priv", priv)
    page = s.page("/a?priv")
    s.cmd(find(False), cmd="focusPage")
    s.ev(page, "document.getElementById('f').click()", gesture=True)
    wait(lambda: any(d["state"] == "done" for d in s.state(find(False))["downloads"]), 10)
    time.sleep(0.5)
    try:
        saved = s.file("downloads.json")
    except OSError:
        saved = []
    s.check("приватная загрузка не записана на диск", not any("small.bin" in d["path"] for d in saved), saved)
    # закрыли обычное окно, осталось приватное
    normal = [h for h in s.windows()]
    before = {t["url"] for t in s.state(find(False))["tabs"]}
    s.cmd(find(False), cmd="winClose")
    wait(lambda: len(s.windows()) == 1)
    t = s.close()
    s.check("вышла", t is not None, t)
    saved = [t["url"] for w in s.file("session.json")["windows"] for t in w["tabs"]]
    s.check("вкладки обычного окна остались в сессии", before <= set(saved), (before, saved))
    s.check("приватных вкладок в сессии нет", not any("priv" in u for u in saved), saved)


if __name__ == "__main__":
    main("windows", scenario)

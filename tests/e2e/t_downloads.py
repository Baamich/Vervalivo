"""Загрузки: страница остаётся, вкладка ради файла закрывается сама (и не в том окне, где работают)."""
import os, time
from stand import main, wait


def scenario(s):
    s.start(s.base + "/a")
    page = s.page("/a")
    dl = lambda name: next((d for d in s.state()["downloads"] if d["name"].startswith(name)), {})
    s.ev(page, "document.getElementById('ft').click()", gesture=True)   # медленный, в новой вкладке, ~2 с
    s.check("загрузка в новой вкладке идёт", wait(lambda: dl("newtab").get("state") == "progress", 6))
    s.check("вкладок две, пока качается", len(s.state()["tabs"]) == 2, s.state()["tabs"])
    s.ev(page, "document.getElementById('f').click()", gesture=True)    # вторая, пока идёт первая
    s.check("вторая загрузка готова", wait(lambda: dl("small").get("state") == "done", 8), s.state()["downloads"])
    s.check("страница осталась, без «Нет сети»", s.ev(page, "document.querySelector('h1').textContent") == "A")
    s.check("первая готова", wait(lambda: dl("newtab").get("state") == "done", 10), dl("newtab"))
    s.check("файл цел", os.path.getsize(os.path.join(s.downloads, "newtab.bin")) == 600 * 1024)
    s.check("вкладка ради файла закрылась сама", wait(lambda: len(s.state()["tabs"]) == 1, 6), s.state()["tabs"])

    # то же в другом окне, а работают в первом
    s.cmd(cmd="newWindow")
    wait(lambda: len(s.panels()) == 2)
    second = wait(lambda: next(p for p in s.panels() if not s.tab("/a", p)))
    first = next(p for p in s.panels() if p != second)
    s.open("/a?w2", second)
    page2 = s.page("/a?w2")
    s.ev(page2, "document.getElementById('ft').click()", gesture=True)
    wait(lambda: len(s.state(second)["tabs"]) == 3, 6)
    s.cmd(first, cmd="focusPage")
    s.check("и в другом окне закрылась", wait(lambda: len(s.state(second)["tabs"]) == 2, 12), s.state(second)["tabs"])

    # файл удалили — список узнаёт, когда его открывают
    os.remove(os.path.join(s.downloads, "small.bin"))
    s.cmd(first, cmd="dlRefresh")
    s.check("удалённый файл помечен", wait(lambda: next(d for d in s.state(first)["downloads"] if d["name"].startswith("small"))["exists"] is False, 4))
    # пауза и продолжение
    s.ev(page, "const l = document.getElementById('f'); l.href = '/file?n=big.bin&k=3000&slow=1'; l.click()", gesture=True)
    # третий файл с одной страницы — браузер спрашивает
    s.check("вопрос про несколько файлов", wait(lambda: (s.state(first).get("ask") or {}).get("kinds") == ["downloads"], 5))
    s.cmd(first, cmd="permission", allow=True)
    big = wait(lambda: next((d for d in s.state(first)["downloads"] if d["name"].startswith("big") and d["state"] == "progress"), None), 6)
    s.cmd(first, cmd="dl", id=big["id"], action="pause")
    time.sleep(.5)
    get = lambda: next(d for d in s.state(first)["downloads"] if d["id"] == big["id"])
    a = get()
    time.sleep(1)
    s.check("пауза", get()["state"] == "paused" and get()["received"] == a["received"], get())
    s.cmd(first, cmd="dl", id=big["id"], action="cancel")
    s.check("отмена", wait(lambda: get()["state"] == "cancelled", 5), get())


if __name__ == "__main__":
    main("downloads", scenario)

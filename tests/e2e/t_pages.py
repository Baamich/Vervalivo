"""Свои страницы и повседневное: история, закладки, плитки, поиск, исходный код, вопросы сайтов, масштаб, приватное окно."""
import json, os, time
from stand import main, wait, PAGES

PAGES["/words"] = "<title>words</title><p>кот пёс кот</p><p>ещё кот</p>"
PAGES["/ask"] = "<title>ask</title><script>window.r='';window.go=()=>navigator.geolocation.getCurrentPosition(()=>r='да',(e)=>r='нет '+e.code)</script>"
HEAR = "window.got = {}; chrome.webview.addEventListener('message', (e) => Object.assign(got, e.data)); 1"


def scenario(s):
    post = lambda ws, **m: s.ev(ws, "chrome.webview.postMessage(%s); 1" % json.dumps(m))
    s.start(s.base + "/words")
    page = s.page("/words")
    # поиск по странице
    s.ev(s.panel(), "openFind(); findText.value = 'кот'; findText.dispatchEvent(new Event('input')); 1")
    s.check("поиск: три совпадения", wait(lambda: s.ev(s.panel(), "$('findCount').textContent") == "1/3", 4), s.ev(s.panel(), "$('findCount').textContent"))
    s.cmd(cmd="findNext")
    s.check("следующее", wait(lambda: s.ev(s.panel(), "$('findCount').textContent") == "2/3", 3), s.ev(s.panel(), "$('findCount').textContent"))
    s.ev(s.panel(), "closeFind(); 1")
    # исходный код
    s.cmd(cmd="menu", item="source")
    src = s.page("vervalivo://source")
    s.check("исходный код страницы", src and wait(lambda: "<p>кот пёс кот</p>" in s.ev(src, "document.body.textContent"), 4))
    # масштаб — всем вкладкам
    s.cmd(cmd="settings")
    st = s.page("vervalivo://settings")
    post(st, cmd="setSettings", values={"zoom": 150})
    s.check("масштаб 150 % — у открытых вкладок", wait(lambda: abs(s.ev(page, "devicePixelRatio") - 1.5) < .01, 4), s.ev(page, "devicePixelRatio"))
    s.cmd(cmd="zoomReset")
    s.check("сброс масштаба", wait(lambda: s.ev(page, "devicePixelRatio") == 1, 4))
    # язык на лету
    post(st, cmd="setSettings", values={"lang": "en"})
    s.check("язык панели — сразу", wait(lambda: s.ev(s.panel(), "$('spaceAdd').title") == "New space", 4), s.ev(s.panel(), "$('spaceAdd').title"))
    post(st, cmd="setSettings", values={"lang": "ru"})

    # закладка звездой, папка, страница закладок
    s.cmd(cmd="activate", id=s.tab("/words")["id"])
    wait(lambda: s.state()["url"].endswith("/words"), 3)
    s.cmd(cmd="bookmark")
    s.check("звезда — карточка закладки", wait(lambda: s.ev(s.panel(), "!bmEl.hidden"), 3))
    s.ev(s.panel(), "$('bmTitle').value = 'Слова'; $('bmFolder').value = 'Учёба'; closeBookmarkCard(true); 1")
    s.check("закладка в папке на панели", wait(lambda: s.ev(s.panel(), "marksEl.innerText.includes('Учёба')"), 3))
    s.cmd(cmd="menu", item="bookmarks")
    bm = s.page("vervalivo://bookmarks")
    s.check("страница закладок", wait(lambda: "Слова" in s.ev(bm, "document.body.innerText") and "Учёба" in s.ev(bm, "document.body.innerText"), 4))
    post(bm, cmd="bookmarkRemove", url=s.base + "/words")
    s.check("удалили — с панели ушла", wait(lambda: s.ev(s.panel(), "marksEl.hidden"), 3))

    # плитки новой вкладки
    s.cmd(cmd="newTab")
    nt = s.page("vervalivo://newtab")
    s.ev(nt, HEAR)
    post(nt, cmd="tileSave", tile={"title": "Моя", "url": s.base + "/b?tile"})
    s.check("плитка добавлена", wait(lambda: "Моя" in s.ev(nt, "document.body.innerText"), 4))
    tile = s.ev(nt, "got.tiles.find((t) => t.title === 'Моя').id")
    post(nt, cmd="tileSave", tile={"id": tile, "title": "Моя 2", "url": s.base + "/b?tile"})
    s.check("плитка изменена", wait(lambda: "Моя 2" in s.ev(nt, "document.body.innerText"), 4))
    post(nt, cmd="tileSave", tile={"title": "Плохая", "url": "javascript:alert(1)"})
    time.sleep(.4)
    s.check("плитка с javascript: не принята", "Плохая" not in s.ev(nt, "document.body.innerText"))

    # вопросы сайта
    s.open("/ask")
    ask = s.page("/ask")
    s.ev(ask, "go(); 1", gesture=True)
    s.check("вопрос о местоположении", wait(lambda: (s.state()["ask"] or {}).get("kinds") == ["location"], 4), s.state()["ask"])
    s.cmd(cmd="permission", allow=False)
    s.check("«Запретить» — отказ сайту", wait(lambda: s.ev(ask, "r") == "нет 1", 4), s.ev(ask, "r"))
    s.ev(ask, "r = ''; go(); 1", gesture=True)
    s.check("в другой раз спрашивает снова", wait(lambda: s.state()["ask"], 4))
    s.cmd(cmd="permission", allow=False, forever=True)
    wait(lambda: s.ev(ask, "r") == "нет 1", 4)
    s.ev(ask, "r = ''; go(); 1", gesture=True)
    s.check("«Запретить навсегда» — отказ без вопроса", wait(lambda: s.ev(ask, "r") == "нет 1", 4) and not s.state()["ask"])

    # приватное окно: ничего не помнит
    s.cmd(cmd="privateWindow")
    priv = wait(lambda: next(p for p in s.panels() if s.state(p).get("private")), 6)
    s.open("/b?secret", priv)
    sp = s.page("/b?secret")
    s.ev(sp, "document.cookie = 'k=1; max-age=9999'; 1")
    s.check("приватное окно не видит чужих cookie и наоборот", "k=1" not in s.ev(ask, "document.cookie"))
    normal = next(p for p in s.panels() if p != priv)
    s.cmd(normal, cmd="history")
    h = s.page("vervalivo://history")
    text = lambda: s.ev(h, "document.body.innerText")
    s.check("история: обычные есть, приватных нет", wait(lambda: "words" in text(), 4) and "secret" not in text())
    s.ev(h, HEAR)
    post(h, cmd="history", q="ask", offset=0, limit=50)
    s.check("поиск по истории", wait(lambda: [i["url"] for i in s.ev(h, "got.history.items")] == [s.base + "/ask"], 4), s.ev(h, "got.history"))
    post(h, cmd="historyRemove", url=s.base + "/ask")
    post(h, cmd="history", q="ask", offset=0, limit=50)
    s.check("удаление из истории", wait(lambda: s.ev(h, "got.history.items.length") == 0, 4))
    # чужая команда со своей страницы не проходит, с сайта — тем более
    post(h, cmd="passwords")
    s.ev(ask, "chrome.webview.postMessage({cmd: 'clearHistory'}); 1")
    time.sleep(.4)
    post(h, cmd="history", q="words", offset=0, limit=50)
    s.check("чужие команды не выполняются", wait(lambda: s.ev(h, "got.history.items.length") == 1, 4) and not s.ev(h, "'passwords' in got"))

    # пространство: удалить вместе с вкладками, основное остаётся
    s.cmd(normal, cmd="spaceAdd", name="Врем", icon="star", color="#4cc38a", sleep=1, discard=30)
    wait(lambda: len(s.state(normal)["spaces"]) == 2, 3)
    s.cmd(normal, cmd="spaceRemove", id=s.state(normal)["space"])
    s.check("пространство удалено, вкладки основного на месте", wait(lambda: len(s.state(normal)["spaces"]) == 1 and s.tab("/words", normal), 4))


if __name__ == "__main__":
    main("pages", scenario)

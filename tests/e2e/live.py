"""Настоящий интернет (в `run.py` не входит): `python live.py docs|video|resume|store|exts|daily|clip|look [папка для снимков]`."""
import os, sys, time
from stand import main, wait

OUT = sys.argv[2] if len(sys.argv) > 2 else "."
NO_COOKIES = ("(() => { const b = [...document.querySelectorAll('button')].find((b) => /Отклонить все|Reject all|Alle ablehnen/i"
              ".test(b.textContent + (b.ariaLabel || ''))); if (b) b.click(); return !!b; })()")


def docs(s):
    s.start("https://docs.google.com/document/d/1vervalivoNoSuchDocument000000000000000000000/edit")
    page = lambda: next((t["webSocketDebuggerUrl"] for t in s.targets() if "docs.google.com" in t["url"] and t["type"] == "page"), None)
    text = wait(lambda: len(s.ev(page(), "document.body.innerText").strip()) > 40 and s.ev(page(), "document.body.innerText"), 20)
    s.check("несуществующий документ — страница Google, не чёрная", text and "Обновить" != text.strip()[-8:], (text or "")[:120])
    s.shot(page(), os.path.join(OUT, "docs.png"))
    s.open("https://self-signed.badssl.com/")
    s.check("неверный сертификат сайта из интернета — предупреждение и «небезопасно»", wait(lambda: "Всё равно перейти (небезопасно)" in s.ev(next(
        t["webSocketDebuggerUrl"] for t in s.targets() if "badssl" in t["url"]), "document.body.innerText"), 15))
    s.open("https://www.wikipedia.org/")
    s.check("обычный сайт открывается", s.page("wikipedia.org", 15))
    s.open("https://no-such-site-vervalivo.invalid/")
    s.check("несуществующий сайт — своя страница", wait(lambda: "Сайт не найден" in s.ev(next(
        t["webSocketDebuggerUrl"] for t in s.targets() if ".invalid" in t["url"]), "document.body.innerText"), 15))


def video(s):
    s.start("https://www.youtube.com/watch?v=aqz-KE-bpKQ")
    page = s.page("youtube.com/watch", 25) or s.page("consent.youtube", 5)
    # окно cookie: отклонить лишнее
    wait(lambda: s.ev(page, NO_COOKIES, gesture=True), 10)
    time.sleep(3)
    page = s.page("youtube.com/watch", 15)
    s.ev(page, "const v = document.querySelector('video'); v.muted = true; v.play().then(() => 1, () => 0)", gesture=True)
    at = lambda: s.ev(page, "document.querySelector('video').currentTime")
    a = wait(at, 15) or 0
    time.sleep(4)
    b = at()
    s.check("YouTube играет", b - a > 2.5, (a, b))
    q = s.ev(page, "(() => { const q = document.querySelector('video').getVideoPlaybackQuality(); return [q.droppedVideoFrames, q.totalVideoFrames]; })()")
    s.check("потерянных кадров меньше 10 % (с первых секунд)", q[1] and q[0] / q[1] < .1, q)
    s.ev(page, "(document.querySelector('.ytp-fullscreen-button') || document.querySelector('video')).click()", gesture=True)
    s.check("во весь экран", wait(lambda: s.ev(page, "!!document.fullscreenElement && innerHeight === screen.height"), 6))
    s.shot(page, os.path.join(OUT, "youtube.png"))
    s.open("https://www.twitch.tv/directory")
    s.check("ушли на Twitch — панель на месте, Twitch открылся", s.page("twitch.tv", 20) and s.ev(s.page("twitch.tv"), "innerHeight < screen.height && !document.body.innerText.includes('Не удалось загрузить')"))


def resume(s):
    """Метка `t=` в адресе YouTube не возвращает ролик назад после перезапуска. Вход в аккаунт — поддельный."""
    s.extra = "--mute-audio"
    s.start("https://www.youtube.com/watch?v=aqz-KE-bpKQ&t=22s")
    page = s.page("youtube.com/watch", 25) or s.page("consent.youtube", 5)
    wait(lambda: s.ev(page, NO_COOKIES, gesture=True), 10)
    time.sleep(3)
    page = s.page("youtube.com/watch", 15)
    player = "document.querySelector('#movie_player')"
    at = lambda: s.ev(page, player + ".querySelector('video').currentTime")
    s.ev(page, player + ".querySelector('video').play().then(() => 1, () => 0)", gesture=True)
    s.check("метка из ссылки работает: начало с 22-й секунды", wait(lambda: 22 <= at() < 37, 10), at())
    s.ev(page, player + ".seekTo(300, true); 1", gesture=True)
    s.check("ролик играет дальше", wait(lambda: at() > 303, 15), at())
    s.check("без входа метка остаётся: YouTube места не помнит", "t=22s" in s.state()["url"], s.state()["url"])
    s.ev(page, "ytcfg.set('LOGGED_IN', true); 1")
    s.check("со входом метка ушла из адреса", wait(lambda: s.state()["url"].endswith("/watch?v=aqz-KE-bpKQ"), 5), s.state()["url"])
    a = at()
    time.sleep(3)
    s.check("ролик не прервался, «назад» не прибавилось", at() - a > 2 and not s.state()["back"], (a, at()))
    s.check("закрылась", s.close() is not None)
    s.main = s.launch()
    wait(s.panels, 15)
    s.check("после перезапуска вкладка без старой метки", wait(lambda: s.state()["tabs"], 10) and "t=" not in s.state()["tabs"][0]["url"], s.state()["tabs"])


def store(s):
    ubo = "ddkjiahejlhfcafbddmgiahcphecmpfh"
    s.start("https://chromewebstore.google.com/detail/" + ubo + "?hl=ru")
    page = lambda: next((t["webSocketDebuggerUrl"] for t in s.targets() if t["type"] == "page" and ("chromewebstore" in t["url"] or "consent" in t["url"])), None)
    wait(lambda: s.ev(page(), "document.readyState === 'complete'"), 20)
    wait(lambda: s.ev(page(), NO_COOKIES, gesture=True), 8)
    s.check("на странице магазина — кнопка «Установить»", wait(lambda: s.state().get("store") == ubo, 20))
    s.cmd(cmd="install")
    ask = wait(lambda: s.state().get("extAsk"), 40)
    s.check("карточка с разрешениями", ask and ask["allSites"], ask)
    s.shot(s.panel(), os.path.join(OUT, "extask.png"))
    s.cmd(cmd="extAsk", install=False)
    time.sleep(1)
    s.check("«Отмена» — не установилось", s.ev(s.panel(), "extList.length") == 0 and not os.path.exists(os.path.join(s.home, "Extensions", ubo)))
    s.cmd(cmd="install")
    wait(lambda: s.state().get("extAsk"), 40)
    s.cmd(cmd="extAsk", install=True)
    s.check("«Установить» — значок появился", wait(lambda: s.ev(s.panel(), "extList.length") == 1, 25))


def exts(s):
    """Копия папки расширений владельца (только сами расширения, без профиля и их данных)."""
    import json, shutil
    src = os.path.join(os.environ["LOCALAPPDATA"], "Vervalivo", "Extensions")
    dst = os.path.join(s.home, "Extensions")
    shutil.copytree(src, dst, ignore=shutil.ignore_patterns(".*"))
    names = [d for d in os.listdir(dst) if os.path.isfile(os.path.join(dst, d, "manifest.json"))]
    off = json.load(open(os.path.join(dst, "disabled.json"))) if os.path.exists(os.path.join(dst, "disabled.json")) else []
    want = len([n for n in names if n not in off])
    s.start(s.base + "/a")
    s.check("все включённые расширения встали (%d из %d)" % (want, len(names)), wait(lambda: s.ev(s.panel(), "extList.length") == want, 60),
            s.ev(s.panel(), "extList.map((x) => x.name)"))
    print("      ", s.ev(s.panel(), "extList.map((x) => x.name).join(', ')"))
    # при первой установке расширения открывают свои страницы «спасибо» — закрываем, как человек
    time.sleep(8)
    for x in s.state()["tabs"]:
        if not x["url"].endswith("/a"):
            s.cmd(cmd="close", id=x["id"])
    wait(lambda: len(s.state()["tabs"]) == 1, 5)
    s.check("закрылась", s.close() is not None)
    t = time.time()
    hits = s.site.hits.count("/a")
    s.main = s.launch()
    s.check("окно", wait(s.windows, 15, .02))
    win = time.time() - t
    wait(s.panels, 15, .05)
    panel = time.time() - t
    # вкладка прошлого раза спит: щелчок «Проснуться», как человек
    s.check("второй запуск: расширения на месте", wait(lambda: s.ev(s.panel(), "extList.length") == want, 20))
    s.check("лишних вкладок расширений нет", len(s.state()["tabs"]) == 1, [x["url"] for x in s.state()["tabs"]])
    s.cmd(cmd="reload")
    s.check("вкладка прошлого раза загрузилась", wait(lambda: s.site.hits.count("/a") > hits, 8, .02))
    page_at = time.time() - t
    ad = "fetch('https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js', {mode: 'no-cors'}).then(() => 'прошёл', () => 'заблокирован')"
    s.check("реклама режется", wait(lambda: s.ev(s.page("/a"), ad) == "заблокирован", 25, 1))
    print("       окно %.2f с, панель %.2f с, страница %.2f с" % (win, panel, page_at))
    s.cmd(go="https://www.youtube.com/watch?v=aqz-KE-bpKQ")
    page = s.page("youtube.com/watch", 25)
    wait(lambda: s.ev(page, NO_COOKIES, gesture=True), 8)
    time.sleep(4)
    page = s.page("youtube.com/watch", 15)
    s.check("SponsorBlock на YouTube", wait(lambda: s.ev(page, "!!document.querySelector('[id*=sponsor i], [class*=sponsorBlock i], [class*=sponsorSkip i]')"), 12))


def daily(s):
    """Перевод страницы и текста, PDF, вход по https, картинка с большого сайта."""
    s.start("https://en.wikipedia.org/wiki/Cat")
    page = s.page("wikipedia.org", 20)
    s.cmd(cmd="translatePage")
    s.check("страница переведена на русский", wait(lambda: s.ev(page, "/[а-яё]{4,} [а-яё]{3,}/i.test(document.querySelector('#mw-content-text p:not(.mw-empty-elt)').innerText)"), 25))
    s.cmd(cmd="translatePage")
    s.check("ещё раз — оригинал", wait(lambda: s.ev(page, "/cat .*(is|are)/i.test(document.querySelector('#mw-content-text p:not(.mw-empty-elt)').innerText)"), 10))
    s.cmd(cmd="translator")
    side = s.page("vervalivo://translate", 10)
    s.check("панель переводчика открылась, страница сузилась", side and wait(lambda: s.ev(page, "innerWidth") < s.ev(s.panel(), "innerWidth") - 300, 4))
    s.cmd(cmd="translator")
    s.open("https://www.w3.org/WAI/ER/tests/xhtml/testfiles/resources/pdf/dummy.pdf")
    s.check("PDF открылся вкладкой", wait(lambda: s.tab("dummy.pdf") and not s.tab("dummy.pdf")["loading"], 15) and not s.state()["downloads"])
    for url, name in (("https://www.reddit.com/", "Reddit"), ("https://vk.com/", "ВК"), ("https://discord.com/login", "Discord"), ("https://meet.google.com/", "Meet"), ("https://accounts.google.com/", "вход Google")):
        s.open(url)
        ws = wait(lambda: next(t["webSocketDebuggerUrl"] for t in s.targets() if t["type"] == "page" and url.split("/")[2].replace("www.", "").split(".")[-2] in t["url"] and t["webSocketDebuggerUrl"] != page), 15)
        s.check(name + " открывается", ws and wait(lambda: len(s.ev(ws, "document.body.innerText").strip()) > 30 and "Страница не открылась" not in s.ev(ws, "document.body.innerText"), 15))


def clip(s):
    """Окно «Создать клип» на Twitch не под чатом. Без входа его нет: ставим такое же в его контейнер."""
    s.extra = "--mute-audio"
    s.start("https://www.twitch.tv/directory/all")
    page = s.page("twitch.tv", 25)
    card = "document.querySelector('a[data-a-target=\"preview-card-image-link\"]')"
    wait(lambda: s.ev(page, "!!" + card), 20)
    s.ev(page, card + ".click(); 1", gesture=True)
    full = "document.querySelector('[data-a-target=player-fullscreen-button]')"
    s.check("трансляция открылась", wait(lambda: s.ev(page, "!!%s && [...document.querySelectorAll('video')].some((v) => v.videoWidth)" % full), 20))
    # 223573 — модуль Twitch со ссылкой на контейнер окна клипа; место и слой — как у самого окна
    s.check("контейнер окна клипа найден", wait(lambda: s.ev(page, """(() => {
      let load; self[Object.keys(self).find((k) => k.startsWith("webpackChunk"))].push([["vz" + Math.random()], {}, (r) => { load = r; }]);
      const box = load(223573).O.current;
      if (!box) return false;
      const d = document.createElement("div");
      d.id = "vz-clip"; d.className = "clip-editor-popup";
      d.style.cssText = "position:fixed; top:0; width:760px; height:700px; z-index:3000; background:#18181b";
      box.append(d);
      return true;
    })()"""), 10))
    # слева — над видео, справа — над чатом; чат при этом должен быть открыт
    seen = """(() => { const d = document.getElementById("vz-clip"); d.style.left = innerWidth - 760 + "px";
      const chat = document.querySelector(".right-column").getBoundingClientRect();
      return [chat.width > 300 && chat.right <= innerWidth + 1, ...[700, 330, 150].map((x) => document.elementFromPoint(innerWidth - x, 300) === d)].join(); })()"""
    good = "true,true,true,true"
    s.ev(page, "[...document.querySelectorAll('button')].find((b) => /alt\\+t/i.test(b.ariaLabel || '')).click(); 1", gesture=True)
    s.check("театр: окно клипа над чатом", wait(lambda: s.ev(page, seen) == good, 5), s.ev(page, seen))
    s.shot(page, os.path.join(OUT, "clip-theatre.png"))
    s.ev(page, full + ".click(); 1", gesture=True)
    wait(lambda: s.ev(page, "!!document.fullscreenElement"), 5)
    time.sleep(1)
    s.ev(page, "if (document.querySelector('.right-column--collapsed')) document.querySelector('[data-a-target=right-column__toggle-collapse-btn]').click(); 1", gesture=True)
    s.check("полный экран с чатом: окно клипа над чатом", wait(lambda: s.ev(page, seen) == good, 5), s.ev(page, seen))
    s.shot(page, os.path.join(OUT, "clip-full.png"))


def look(s):
    s.start(s.base + "/a")
    p = s.panel()
    for theme in ("dark", "light"):
        s.cmd(cmd="settings")
        page = s.page("vervalivo://settings")
        s.ev(page, "chrome.webview.postMessage({cmd: 'setSettings', values: {theme: '%s'}}); location.hash = 'about'; 1" % theme)
        time.sleep(1.2)
        s.cmd(go="vervalivo://settings/?%s#about" % theme)
        page = s.page("?" + theme) or page
        time.sleep(.8)
        s.shot(page, os.path.join(OUT, "settings-%s.png" % theme))
        s.ev(p, "showHung(); 1")
        time.sleep(.5)
        s.shot(p, os.path.join(OUT, "panel-%s.png" % theme))
        s.ev(p, "showCard(null); 1")
    s.check("снимки сделаны", True)


if __name__ == "__main__":
    main("live-" + sys.argv[1], globals()[sys.argv[1]], settings={"smartScreen": True})

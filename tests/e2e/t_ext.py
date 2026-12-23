"""Расширения (своё тестовое): закрытая им вкладка — карточка и «Открыть всё равно», свои страницы — вкладкой, выключенное остаётся выключенным."""
import json, os, time
from stand import main, wait


def scenario(s):
    d = os.path.join(s.home, "Extensions", "blocker")
    os.makedirs(d)
    json.dump({"manifest_version": 3, "name": "Blocker", "version": "1.0", "permissions": ["tabs", "webNavigation"],
               "host_permissions": ["<all_urls>"], "background": {"service_worker": "bg.js"},
               "action": {"default_popup": "p.html"}, "options_page": "o.html"}, open(os.path.join(d, "manifest.json"), "w"))
    open(os.path.join(d, "bg.js"), "w").write(
        "chrome.webNavigation.onCreatedNavigationTarget.addListener((e) => { if (e.url.includes('/hang?ad')) chrome.tabs.remove(e.tabId); });"
        "chrome.runtime.onMessage.addListener((m) => { if (m === 'open') chrome.tabs.create({ url: 'o.html?made' });"
        " if (m.ad) chrome.tabs.create({ url: m.ad }); });"
        "let made = 0; chrome.tabs.onCreated.addListener(() => made++); chrome.runtime.onMessage.addListener((m, _, answer) => { if (m === 'made') answer(made); });")
    open(os.path.join(d, "p.html"), "w").write("<body style='width:240px;height:120px'>popup<script src=p.js></script></body>")
    open(os.path.join(d, "p.js"), "w").write("window.go = async () => { await chrome.tabs.create({ url: 'o.html?popup' }); window.close(); };")
    open(os.path.join(d, "o.html"), "w").write("<title>options</title><script src=o.js></script>options")
    open(os.path.join(d, "o.js"), "w").write("window.go = () => chrome.runtime.sendMessage('open'); window.ad = (url) => chrome.runtime.sendMessage({ ad: url });"
        "window.count = () => { window.n = null; chrome.runtime.sendMessage('made').then((n) => { window.n = n; }); };")
    s.start(s.base + "/a")
    page = s.page("/a")
    ext = wait(lambda: s.ev(s.panel(), "extList.length && extList[0]"), 10)
    s.check("расширение встало", ext and ext["name"] == "Blocker", ext)
    time.sleep(1)
    s.ev(page, "const l = document.getElementById('l'); l.href = '/hang?ad&s=2'; l.click()", gesture=True)
    s.check("карточка: вкладку закрыло расширение",
            wait(lambda: s.ev(s.panel(), "!shutEl.hidden && shutEl.innerText.includes('закрылась')"), 8), s.state()["tabs"])
    s.ev(s.panel(), "document.getElementById('shutOpen').click()")
    s.check("«Открыть всё равно» — вкладка открылась и осталась", s.page("/hang?ad", 8) and s.tab("/hang?ad"))
    s.cmd(cmd="extOptions", id=ext["id"])
    opts = s.page("o.html", 6)
    s.check("параметры — вкладкой", opts and s.tab("o.html"))
    s.ev(opts, "ad('%s/b?s=ipmnt&ipm-campaign-id=1'); 1" % s.base)
    time.sleep(2)
    s.check("реклама расширения (кампания AdBlock) вкладкой не открылась, окна не осталось",
            not s.tab("ipm-campaign-id") and not any("ipm-campaign-id" in t["url"] for t in s.targets()), [t["url"] for t in s.state()["tabs"]])
    s.ev(page, "const m = document.getElementById('l'); m.href = '/b?ipm-campaign-id=2'; m.click()", gesture=True)
    s.check("такая же ссылка на сайте — открывается", wait(lambda: s.tab("ipm-campaign-id=2"), 6))
    s.ev(opts, "go(); 1")
    s.check("страница, которую расширение открыло само, — тоже вкладкой", wait(lambda: s.tab("o.html?made"), 8), [t["url"] for t in s.state()["tabs"]])
    s.cmd(cmd="extPopup", ext=ext["id"], right=900, bottom=64)
    s.check("окно кнопки открылось", wait(lambda: any("p.html" in t["url"] for t in s.targets()), 6))
    # вкладка из окна кнопки (так «Настройки» AdBlock): своего окна движок открывать не должен — на нём он падал
    made = lambda: (s.ev(opts, "count(); 1"), wait(lambda: s.ev(opts, "n !== null"), 3), s.ev(opts, "n"))[2]
    popup = s.page("p.html", 4)
    wait(lambda: s.ev(popup, "typeof go === 'function'"), 3)
    before = made()
    s.ev(popup, "setTimeout(go, 50); 1", gesture=True)
    s.check("вкладка из окна кнопки открылась", wait(lambda: s.tab("o.html?popup"), 6), [t["url"] for t in s.state()["tabs"]])
    time.sleep(0.5)
    after = made()
    s.check("и движок не открывал для неё своё окно", after - before == 1, (before, after))
    s.cmd(cmd="extPopup", ext=ext["id"], right=900, bottom=64)
    s.cmd(cmd="extOff", id=ext["id"])
    s.check("выключили — кнопки нет", wait(lambda: s.ev(s.panel(), "extList.length") == 0, 4))
    s.check("вышла", s.close() is not None)
    s.start()
    time.sleep(2)
    s.check("после перезапуска выключено", s.ev(s.panel(), "extList.length") == 0)
    s.cmd(cmd="settings")
    p = s.page("vervalivo://settings")
    s.ev(p, "window.got = null; chrome.webview.addEventListener('message', (e) => { if (e.data.extensions) window.got = e.data.extensions; });"
            "chrome.webview.postMessage({cmd: 'extEnable', id: '%s', on: true}); 1" % ext["id"])
    s.check("включили — кнопка на месте", wait(lambda: s.ev(s.panel(), "extList.length") == 1, 5))


if __name__ == "__main__":
    main("ext", scenario)

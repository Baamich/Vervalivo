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
        "chrome.runtime.onMessage.addListener((m) => { if (m === 'open') chrome.tabs.create({ url: 'o.html?made' }); });")
    open(os.path.join(d, "p.html"), "w").write("<body style='width:240px;height:120px'>popup</body>")
    open(os.path.join(d, "o.html"), "w").write("<title>options</title><script src=o.js></script>options")
    open(os.path.join(d, "o.js"), "w").write("window.go = () => chrome.runtime.sendMessage('open');")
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
    s.ev(opts, "go(); 1")
    s.check("страница, которую расширение открыло само, — тоже вкладкой", wait(lambda: s.tab("o.html?made"), 8), [t["url"] for t in s.state()["tabs"]])
    s.cmd(cmd="extPopup", ext=ext["id"], right=900, bottom=64)
    s.check("окно кнопки открылось", wait(lambda: any("p.html" in t["url"] for t in s.targets()), 6))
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

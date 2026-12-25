"""Кнопка VPN: свой прокси (с паролем, мёртвый, после перезапуска), VPN-расширение, WebRTC, приватное окно. Прокси и расширение — свои."""
import base64, http.server, json, os, shutil, threading, time
from stand import Server, main, wait

# сайт, которого без прокси нет: открылся — значит, шли через прокси (127.0.0.1 движок мимо прокси пускает всегда)
SITE = "http://inside.vervalivo-test.invalid"


def proxy(need=None):
    """Прокси, который сам отвечает за любой сайт; `need` — «имя:пароль»."""
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            if self.server.dead:  # и по уже открытому соединению не отвечает
                self.close_connection = True
                return
            want = need and "Basic " + base64.b64encode(need.encode()).decode()
            ok = not want or self.headers.get("Proxy-Authorization") == want
            closed = ok and "/closed" in self.path
            if ok:
                self.server.hits.append((self.path, self.headers.get("Authorization")))
            body = ("<title>via</title><h1>via proxy</h1>" + self.path).encode()
            self.send_response(407 if not ok else 401 if closed else 200)
            if not ok:
                self.send_header("Proxy-Authenticate", 'Basic realm="p"')
            if closed:
                self.send_header("WWW-Authenticate", 'Basic realm="site"')
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_CONNECT(self):
            self.server.hits.append(("CONNECT " + self.path, None))
            self.send_error(502)

        def log_message(self, *a):
            pass
    p = Server(("127.0.0.1", 0), Handler)
    p.hits, p.dead = [], False
    threading.Thread(target=p.serve_forever, daemon=True).start()
    return p


RTC = """(async () => { let n = 0; const p = new RTCPeerConnection(); p.createDataChannel('x');
  p.onicecandidate = (e) => { if (e.candidate && e.candidate.candidate) n++; };
  await p.setLocalDescription(await p.createOffer()); await new Promise((r) => setTimeout(r, 900)); p.close(); return n; })()"""


def scenario(s):
    ours, theirs = proxy("me:se cret"), proxy()
    d = os.path.join(s.home, "Extensions", "fakevpn")
    os.makedirs(d)
    json.dump({"manifest_version": 3, "name": "Fake VPN", "version": "1.0", "permissions": ["proxy"],
               "action": {"default_popup": "p.html"}}, open(os.path.join(d, "manifest.json"), "w"))
    open(os.path.join(d, "p.html"), "w").write("<body style='width:300px;height:200px'>connect")
    s.start(s.base + "/a")
    page = s.page("/a")
    ev = lambda js: s.ev(s.panel(), js)
    vpn = lambda: s.state()["vpn"]
    is_ = lambda state, sec=10: wait(lambda: vpn()["state"] == state, sec)
    click = lambda i: ev("document.getElementById('%s').click()" % i)
    card = lambda: ev("!document.getElementById('vpncard').hidden")

    def opens(path, seconds=8):
        s.open(SITE + path)
        def text():
            t = next(t for t in s.targets() if t["type"] == "page" and path in t["url"])
            return "via proxy" in s.ev(t["webSocketDebuggerUrl"], "document.body.innerText")
        return wait(text, seconds)

    def fill(**f):
        ev("(() => { document.querySelector('input[name=vpnUse][value=\"%s\"]').click(); const f = %s;"
           " for (const [k, v] of Object.entries(f)) { const e = document.getElementById(k); e.value = v; e.dispatchEvent(new Event('input', {bubbles: true})); } })()"
           % (f.pop("use", ""), json.dumps(f)))
        click("vpnGo")

    # --- свой прокси ---
    wait(lambda: ev("extList.length"), 10)
    s.check("кнопка видна и не горит", ev("!vpn.hidden && vpn.className === ''"))
    s.check("без VPN адреса WebRTC есть (проверка что-то проверяет)", s.ev(page, RTC) > 0)
    s.check("без VPN сайт за прокси не открывается", not opens("/none", 2))
    click("vpn")
    s.check("первый щелчок — настройки", wait(card, 5))
    s.check("галочка «без SmartScreen» есть и снята", ev("!vpnQuiet.checked && !vpnQuietRow.hidden"))
    s.check("в списке — расширение и свой прокси", ev("document.querySelectorAll('#vpnList label').length") == 2)
    fill(vpnScheme="http", vpnAddress="не адрес")
    s.check("плохой адрес — ошибка, карточка открыта", wait(lambda: ev("vpnState.classList.contains('bad')"), 3) and card() and vpn()["state"] == "off")
    fill(vpnScheme="http", vpnAddress="127.0.0.1:%d" % ours.server_port, vpnUser="me", vpnPassword="wrong")
    s.check("включился, карточка закрылась", is_("on") and wait(lambda: not card(), 3), vpn())
    s.open(SITE + "/wrong")
    s.check("неверный пароль — кнопка красная", is_("fail") and vpn()["why"] == "vpnRefused", vpn())
    s.cmd(cmd="vpnCard")
    wait(card, 5)
    fill(vpnAddress="127.0.0.1:%d" % ours.server_port, vpnUser="me", vpnPassword="se cret")
    s.check("верный — горит зелёным", is_("on") and wait(lambda: ev("vpn.className === 'on'"), 3), vpn())
    s.check("сайт открылся через прокси", opens("/one"))
    s.check("WebRTC адресов не выдаёт", s.ev(page, RTC) == 0)
    s.ev(s.page("/one"), "fetch('/closed').catch(() => 0); 1")
    s.check("сайт, спросивший пароль, пароля прокси не получил",
            wait(lambda: any("/closed" in p for p, _ in ours.hits), 5) and all(a is None for p, a in ours.hits), ours.hits)
    saved = open(os.path.join(s.home, "settings.json"), encoding="utf-8").read()
    raw = open(os.path.join(s.home, "proxy.dat"), "rb").read()
    s.check("пароль на диске только зашифрованным", "se cret" not in saved and b"se cret" not in raw)
    click("vpn")
    s.check("щелчок — выключился", is_("off") and wait(lambda: s.ev(page, RTC) > 0, 5), vpn())
    s.check("сайт за прокси больше не открывается", not opens("/off", 2))
    click("vpn")
    s.check("щелчок — включился без настроек", is_("on") and not card())

    s.cmd(cmd="translatePage")
    s.check("перевод страницы тоже идёт через свой прокси", wait(lambda: any("CONNECT translate.googleapis" in p for p, _ in ours.hits), 8))
    s.cmd(cmd="vpnCard")
    wait(card, 5)
    fill(vpnScheme="https")
    wait(lambda: not card(), 3)
    s.cmd(cmd="vpnCard")
    wait(card, 5)
    fill(vpnScheme="http")
    s.check("сменили только вид прокси — пароль остался", wait(lambda: not card(), 3) and is_("on") and opens("/kept"), vpn())

    # --- приватное окно и перезапуск ---
    s.cmd(cmd="privateWindow")
    private = wait(lambda: next((p for p in s.panels() if s.state(p)["private"]), None), 10)
    s.check("в приватном окне кнопка не зелёная и говорит почему",
            wait(lambda: s.ev(private, "vpn.className === 'wait' && vpn.title.includes('приватных')"), 5))
    s.check("вышла", s.close() is not None)
    # служебное расширение обновилось: ставится заново, и его прокси движок забыл
    with open(os.path.join(s.home, "VpnHelper", "common.js"), "a") as f:
        f.write("// old")
    s.start(SITE + "/again")
    s.check("после обновления и перезапуска первая же страница — через прокси, с паролем",
            wait(lambda: any("/again" in p for p, _ in ours.hits), 10) and is_("on"), (vpn(), ours.hits[-3:]))

    # --- прокси умер ---
    ours.dead = True
    ours.shutdown()
    ours.server_close()
    s.open(SITE + "/dead")
    s.check("прокси не отвечает — кнопка красная", is_("fail", 12) and vpn()["why"] == "vpnDead", vpn())

    # --- расширение ---
    s.cmd(cmd="vpnCard")
    wait(card, 5)
    fill(use="fakevpn")
    s.check("расширение включено, но не подключено — не зелёная", is_("wait"), vpn())
    popup = wait(lambda: next((t["webSocketDebuggerUrl"] for t in s.targets() if t["url"].endswith("/p.html")), None), 8)
    s.check("окно расширения открылось само", popup)
    wait(lambda: s.ev(popup, "!!chrome.proxy"), 5)
    s.ev(popup, "chrome.proxy.settings.set({value: {mode: 'fixed_servers', rules: {singleProxy: {host: '127.0.0.1', port: %d}}}}).then(() => 1)" % theirs.server_port)
    s.check("подключили в нём — загорелась сама", is_("on"), vpn())
    s.check("сайт — через VPN расширения", opens("/ext") and any("/ext" in p for p, _ in theirs.hits))
    s.check("WebRTC закрыт и с расширением", s.ev(s.page("/ext"), RTC) == 0)
    s.ev(popup, "chrome.proxy.settings.clear({}).then(() => 1)") if popup in [t["webSocketDebuggerUrl"] for t in s.targets()] else None
    if vpn()["state"] == "on":  # окно расширения закрылось: открыть снова
        ev("openVpnPopup()")
        popup = wait(lambda: next((t["webSocketDebuggerUrl"] for t in s.targets() if t["url"].endswith("/p.html")), None), 8)
        wait(lambda: s.ev(popup, "!!chrome.proxy"), 5)
        s.ev(popup, "chrome.proxy.settings.clear({}).then(() => 1)")
    s.check("VPN расширения отвалился — красная", is_("fail") and vpn()["why"] == "vpnLost", vpn())
    s.ev(popup, "chrome.proxy.settings.set({value: {mode: 'fixed_servers', rules: {singleProxy: {host: '127.0.0.1', port: %d}}}}).then(() => 1)" % theirs.server_port)
    s.check("вернулся — снова зелёная", is_("on"), vpn())
    click("vpn")
    s.check("щелчок — расширение выключено", is_("off") and wait(lambda: ev("extList.length") == 0, 5), vpn())
    s.check("и сайт через него не идёт", not opens("/ext-off", 2) and not any("/ext-off" in p for p, _ in theirs.hits))
    click("vpn")
    s.check("щелчок — снова подключён", is_("on") and opens("/ext-on"), vpn())
    ext = ev("extList[0].id")
    s.cmd(cmd="extOff", id=ext)
    s.check("выключили расширение из его меню — кнопка погасла", is_("off"), vpn())
    s.check("вышла", s.close() is not None)
    shutil.rmtree(d)
    s.start(s.base + "/a")
    time.sleep(1)
    click("vpn")
    s.check("расширения больше нет — щелчок открывает настройки", wait(card, 5), vpn())


if __name__ == "__main__":
    main("vpn", scenario)

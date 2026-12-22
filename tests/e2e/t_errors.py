"""Ошибки: своя страница только там, где сайт не ответил; «Стоп» и «Обновить» до первой загрузки; окна входа."""
import os, ssl, threading, time
from stand import main, wait, Server, Site, ROOT, PAGES

PAGES["/pop"] = ("<title>pop</title><a id=in onclick=\"w=window.open('/closer','','width=400,height=300')\">login</a>")
PAGES["/closer"] = "<title>closer</title><script>setTimeout(() => close(), 700)</script>"


def scenario(s):
    s.start(s.base + "/a")
    s.page("/a")
    # закрытый порт — своя страница ошибки
    s.open("http://127.0.0.1:9/")
    text = lambda part: s.ev(next(t["webSocketDebuggerUrl"] for t in s.targets() if part in t["url"] and t["type"] == "page"),
                             "document.body.innerText")
    s.check("сайт не ответил — своя страница", wait(lambda: "127.0.0.1" in text("127.0.0.1:9/") and "Обновить" in text("127.0.0.1:9/"), 8))
    # ответ с кодом — страница сайта
    s.open("/404")
    s.check("404 — страница сайта, не наша", wait(lambda: text("/404").strip() == "/404", 6))
    # медленный сайт: «Стоп», адрес остаётся, «Обновить» открывает
    s.open("/hang?s=3")
    wait(lambda: s.state()["loading"] and "/hang" in s.state()["url"], 4)
    s.cmd(cmd="stop")
    s.check("«Стоп»: адрес на месте, не грузится", wait(lambda: not s.state()["loading"] and "/hang" in s.state()["url"], 4), s.state()["url"])
    s.cmd(cmd="reload")
    s.check("«Обновить» открывает сайт", s.page("/hang?s=3", 8))
    # окно входа закрылось само — карточки «вкладка закрылась» нет
    s.open("/pop")
    s.ev(s.page("/pop"), "document.getElementById('in').click()", gesture=True)
    s.check("окно входа открылось вкладкой", wait(lambda: s.tab("/closer"), 5))
    s.check("и закрылось само", wait(lambda: not s.tab("/closer"), 5))
    time.sleep(.5)
    s.check("карточки про расширение нет", s.ev(s.panel(), "shutEl.hidden"))
    # сайт не открывает страницы браузера
    r = s.ev(s.page("/pop"), "String(window.open('vervalivo://passwords'))", gesture=True)
    s.check("сайт не открывает vervalivo://", r == "null" and not s.tab("vervalivo://passwords"), r)
    # самоподписанный сертификат на localhost
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    import datetime
    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, "localhost")])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
            .serial_number(1).not_valid_before(now).not_valid_after(now + datetime.timedelta(days=2)).sign(key, hashes.SHA256()))
    pem = os.path.join(s.home, "c.pem")
    with open(pem, "wb") as f:
        f.write(cert.public_bytes(serialization.Encoding.PEM))
        f.write(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    srv = Server(("127.0.0.1", 0), Site)
    srv.hits = []
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(pem)
    srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    at = "https://localhost:%d/b" % srv.server_port
    s.open(at)
    s.check("неверный сертификат — предупреждение", wait(lambda: "Всё равно перейти" in text("localhost:%d" % srv.server_port), 8))
    s.ev(next(t["webSocketDebuggerUrl"] for t in s.targets() if at in t["url"]),
         "[...document.querySelectorAll('button, a')].find((b) => b.textContent.includes('Всё равно перейти')).click()", gesture=True)
    s.check("«Всё равно перейти» открывает", wait(lambda: text("localhost:%d" % srv.server_port).strip() == "B", 6))


if __name__ == "__main__":
    main("errors", scenario)

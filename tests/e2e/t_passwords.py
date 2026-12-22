"""Пароли: карточка после крестика возвращается, сохранённое предлагается и подставляется, на диске не видно."""
import os, time
from stand import main, wait

FILL = """(() => { const [u, p] = document.querySelectorAll('input'); u.focus(); u.value = 'tester'; p.focus();
p.value = 'local-test-1'; p.dispatchEvent(new Event('change', {bubbles: true})); return 1; })()"""


def scenario(s):
    s.start(s.base + "/login?0")

    def sign_in(n):
        page = s.page("/login?%d" % n)
        s.ev(page, "document.querySelectorAll('input')[0].focus()")
        time.sleep(.5)
        s.ev(page, FILL)
        s.ev(page, "document.querySelector('button').click()", gesture=True)
        return wait(lambda: s.state().get("pwOffer"), 5)
    s.check("предлагает сохранить", (sign_in(0) or {}).get("username") == "tester", s.state().get("pwOffer"))
    s.cmd(cmd="pwSave", action="dismiss")
    s.check("крестик убирает карточку", wait(lambda: not s.state().get("pwOffer"), 3))
    s.cmd(go=s.base + "/login?1")
    s.check("при следующем входе — снова", sign_in(1))
    s.cmd(cmd="pwSave", action="save")
    wait(lambda: os.path.exists(os.path.join(s.home, "passwords.dat")), 3)
    raw = open(os.path.join(s.home, "passwords.dat"), "rb").read()
    s.check("на диске пароль не читается", b"local-test-1" not in raw and b"tester" not in raw)
    s.cmd(go=s.base + "/login?2")
    page = s.page("/login?2")
    s.ev(page, "document.querySelectorAll('input')[0].focus()")
    s.check("список у поля", wait(lambda: s.ev(s.panel(), "!pwPickEl.hidden && pwPickEl.innerText.includes('tester')"), 5))
    s.ev(s.panel(), "[...pwPickEl.querySelectorAll('.item')].pop().dispatchEvent(new PointerEvent('pointerdown', {button: 0})); 1")
    s.check("подставил имя и пароль",
            wait(lambda: s.ev(page, "[...document.querySelectorAll('input')].map((i) => i.value.length).join()") == "6,12", 4))
    s.open("/login?3")
    s.page("/login?3")
    s.cmd(cmd="close", id=s.tab("/login?3")["id"])


if __name__ == "__main__":
    main("passwords", scenario)

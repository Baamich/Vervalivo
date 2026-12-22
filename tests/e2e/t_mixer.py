"""Микшер громкости: строка Vervalivo с запуска, звук страницы — в той же строке, громкость переживает перезапуск."""
import json, os, subprocess, time
from stand import main, wait

HERE = os.path.dirname(os.path.abspath(__file__))


def look(s, volume=None):
    cmd = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "sessions.ps1"), "-Root", str(s.main.pid)]
    out = subprocess.run(cmd + (["-SetVolume", str(volume)] if volume is not None else []), capture_output=True, text=True)
    return json.loads(out.stdout) if out.stdout.strip() else {"sessions": [], "error": out.stderr[-300:]}


def scenario(s):
    s.start(s.base + "/a")
    time.sleep(1.5)
    r = look(s)
    own = [x for x in r["sessions"] if x["own"]]
    s.check("без звука — уже в микшере, со своим именем и значком", len(own) == 1 and own[0]["name"] == "Vervalivo" and own[0]["icon"], r)
    s.check("пакет Vervalivo: Диспетчер задач соберёт одной строкой", r.get("package", "").startswith("Vervalivo_"), r.get("package"))
    look(s, .37)
    s.open("/tone")
    s.ev(s.page("/tone"), "loud().then(() => 1)", gesture=True)
    page = wait(lambda: [x for x in look(s)["sessions"] if not x["own"] and x["state"] == 1], 12, .5) or []
    s.check("звук страницы — в той же строке, не «Microsoft Edge WebView2»",
            page and all(x["group"] == own[0]["group"] and x["name"] == "Vervalivo" for x in page), page)
    s.check("громкость человека — и у звука страницы", page and all(abs(x["volume"] - .37) < .02 for x in page), page)
    s.close()
    s.start()
    time.sleep(1.5)
    own = [x for x in look(s)["sessions"] if x["own"]]
    s.check("после перезапуска громкость та же", own and abs(own[0]["volume"] - .37) < .02, own)


if __name__ == "__main__":
    main("mixer", scenario, env={"VERVALIVO_TEST_TAB_CAPTURE": "1"})

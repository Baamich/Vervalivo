"""Сессия: перезапуск, убийство процесса, группы и пространства, второй запуск, ни одного процесса после выхода."""
import ctypes, time
from stand import main, wait, k32


def urls(s):
    return sorted(t["url"].replace(s.base, "") for t in s.state()["tabs"])


def scenario(s):
    s.start(s.base + "/a")
    s.page("/a")
    s.open("/b?1", background=True)
    s.open("/b?2", background=True)
    wait(lambda: len(urls(s)) == 3)
    s.cmd(cmd="tabAction", id=s.tab("/b?1")["id"], action="newGroup")
    g = wait(lambda: s.state()["groups"] and s.state()["groups"][0]["id"])
    s.cmd(cmd="group", group=g, name="Работа", color="blue")
    s.cmd(cmd="tabAction", id=s.tab("/b?2")["id"], action="pin")
    s.check("группа и закрепление", wait(lambda: s.tab("/b?2")["pinned"] and s.state()["groups"][0]["name"] == "Работа", 3))
    # второй запуск отдаёт адрес первому
    t = time.time()
    p = s.launch(s.base + "/b?second")
    s.check("второй запуск вышел сразу", k32.WaitForSingleObject(p.handle, 5000) == 0, time.time() - t)
    s.check("его адрес — вкладкой", s.page("/b?second", 5))
    before = urls(s)
    took = s.close()
    s.check("выход быстрее 5 с", took is not None and took < 5, took)
    s.check("движок закрылся", "движок закрылся" in s.log(), s.log()[-200:])
    time.sleep(1)
    s.check("ни одного процесса WebView2 не осталось", s.tree() == [], s.tree())

    t = time.time()
    s.start()
    s.check("вкладки на месте", wait(lambda: urls(s) == before, 8), (urls(s), before))
    st = s.state()
    s.check("группа и закрепление на месте", st["groups"] and st["groups"][0]["name"] == "Работа" and s.tab("/b?2")["pinned"], st["groups"])
    # убили посреди работы: сессия пишется раз в 30 с
    s.cmd(cmd="close", id=s.tab("/b?second")["id"])
    path = "session.json"
    wait(lambda: not any("second" in t["url"] for w in s.file(path)["windows"] for t in w["tabs"]), 33, 0.5)
    left = urls(s)
    k32.TerminateProcess(s.main.handle, 9)
    k32.WaitForSingleObject(s.main.handle, 5000)
    s.start()
    s.check("после убийства вкладки на месте", wait(lambda: urls(s) == left, 8), (urls(s), left))


if __name__ == "__main__":
    main("session", scenario)

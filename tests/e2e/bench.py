"""Замер двух сборок парами, одновременно и на одинаковой нагрузке: `python bench.py старая.exe новая.exe [случай…]`.
Память — личный рабочий набор (как в Диспетчере задач) и commit всего дерева, процессор — доля одного ядра."""
import statistics, sys, threading, time
import psutil
from stand import Stand, wait, u32

HOLD = 20


def tree(s):
    root = psutil.Process(s.main.pid)
    return [root] + root.children(recursive=True)


def measure(s, seconds):
    ps = tree(s)
    cpu = lambda: sum(sum(p.cpu_times()[:2]) for p in ps if p.is_running())
    own = lambda: sum(ps[0].cpu_times()[:2])
    a, o, t = cpu(), own(), time.time()
    time.sleep(seconds)
    dt = time.time() - t
    b, o2 = cpu(), own()
    uss = commit = 0
    for p in tree(s):
        try:
            uss += p.memory_full_info().uss
            commit += p.memory_info().private
        except psutil.Error:
            pass
    return {"проц.": len(ps), "память": uss / 2**20, "commit": commit / 2**20,
            "ЦП %": 100 * (b - a) / dt, "ЦП vervalivo %": 100 * (o2 - o) / dt}


def titles(s):
    """20 вкладок, у одной фоновой заголовок меняется 5 раз в секунду."""
    for i in range(18):
        s.open("/b?%d" % i, background=True)
    s.open("/title?ms=200", background=True)
    time.sleep(6)
    return measure(s, HOLD)


def minimized(s):
    """Окно с анимированной страницей свёрнуто (так же — под игрой): память через 35 с."""
    s.cmd(go=s.base + "/anim")
    s.page("/anim")
    time.sleep(3)
    u32.ShowWindow(s.windows()[0], 6)
    time.sleep(36)
    return measure(s, 5)


def idle(s):
    """Одна страница, покой."""
    time.sleep(8)
    return measure(s, HOLD)


CASES = {f.__name__: f for f in (titles, minimized, idle)}

if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    exes = sys.argv[1:3]
    for case in sys.argv[3:] or CASES:
        out = {}

        def one(i):
            s = Stand("bench-%s-%d" % (case, i), exe=exes[i])
            try:
                s.start(s.base + "/a")
                out[i] = CASES[case](s)
            finally:
                s.done()
        ts = [threading.Thread(target=one, args=(i,)) for i in (0, 1)]
        [t.start() for t in ts]
        [t.join() for t in ts]
        print("%s — %s" % (case, CASES[case].__doc__))
        for k in out[0]:
            print("   %-16s %8.1f -> %8.1f" % (k, out[0][k], out[1][k]))

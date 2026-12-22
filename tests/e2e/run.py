"""Все сценарии (или названные: `python run.py windows sleep`), по нескольку одновременно.
Другая сборка: VZ_EXE=путь. Итог — сколько проверок не прошло."""
import glob, os, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
PARALLEL = int(os.environ.get("VZ_PARALLEL", 3))  # каждый — свой движок WebView2: больше трёх мешают друг другу

names = sys.argv[1:] or [os.path.basename(p)[2:-3] for p in sorted(glob.glob(os.path.join(HERE, "t_*.py")))]


def run(name):
    p = subprocess.run([sys.executable, os.path.join(HERE, "t_%s.py" % name)], capture_output=True, timeout=240)
    return name, p.returncode, (p.stdout + p.stderr).decode("utf-8", "replace")


sys.stdout.reconfigure(encoding="utf-8")
t, bad = time.time(), 0
with ThreadPoolExecutor(PARALLEL) as pool:
    for name, code, out in pool.map(run, names):
        bad += bool(code)
        print("=== %s %s\n%s" % (name, "ok" if not code else "FAIL", out), flush=True)
print("сценариев %d, с ошибками %d, %.0f с" % (len(names), bad, time.time() - t))
sys.exit(bad)

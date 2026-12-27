"""Установщик без окна в папку, где уже лежит чужое, и удаление: своё убрано, чужое цело, папка без чужого
исчезает. До 0.3.1 удаление стирало всю папку (`rmdir /s /q`): путь «D:\\Игры», вписанный руками, — и игр нет.
Ярлыки и реестр — в проверочных местах (`VERVALIVO_SETUP_TEST`). Другой установщик: VZ_SETUP=путь."""
import os, shutil, subprocess, sys, tempfile, time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
STUB = os.environ.get("VZ_SETUP", os.path.join(ROOT, r"target\test\release\vervalivo-setup.exe"))
WORK = os.path.join(tempfile.gettempdir(), "vervalivo-e2e-setup-%d" % os.getpid())
ENV = dict(os.environ, VERVALIVO_SETUP_TEST="1")
bad = 0


def check(what, ok, info=""):
    global bad
    bad += not ok
    print("%s %s %s" % ("ok  " if ok else "FAIL", what, "" if ok else info))


def run(*args):
    # из другой папки: рабочую папку процесса Windows удалить не даёт
    return subprocess.run(args, env=ENV, cwd=WORK, timeout=60).returncode


def gone(path, seconds=15):
    end = time.time() + seconds
    while os.path.exists(path) and time.time() < end:
        time.sleep(0.2)
    return not os.path.exists(path)


def cycle(setup, folder, foreign):
    exe, uninstall = os.path.join(folder, "vervalivo.exe"), os.path.join(folder, "uninstall.exe")
    if foreign:
        os.makedirs(os.path.join(folder, "Сохранения"))
        for f in foreign:
            open(os.path.join(folder, f), "w").close()
    # второй раз — поверх, как при обновлении установщиком
    check("установка", run(setup, "--silent", "--dir", folder) == 0 and run(setup, "--silent", "--dir", folder) == 0)
    check("браузер и удаление на месте", os.path.isfile(exe) and os.path.isfile(uninstall))
    check("удаление", run(uninstall, "--uninstall", "--silent") == 0)
    check("удаление убрало себя", gone(uninstall))
    check("браузера нет", not os.path.exists(exe))
    if foreign:
        time.sleep(1)  # папку прежняя сборка стирала сразу после себя
        left = sorted(os.listdir(folder)) if os.path.isdir(folder) else []
        check("чужое цело, своего нет", left == ["Сохранения", "игра.txt"], left)
        check("чужое в подпапке цело", os.path.isfile(os.path.join(folder, foreign[1])))
    else:
        check("пустая папка убрана", gone(folder), os.path.isdir(folder) and os.listdir(folder))


sys.stdout.reconfigure(encoding="utf-8")
os.makedirs(WORK)
try:
    setup = os.path.join(WORK, "setup.exe")
    with open(STUB, "rb") as f:
        stub = f.read()
    # вместо браузера — сам установщик: ярлык Windows делает только на настоящий exe
    with open(setup, "wb") as out:
        out.write(stub + stub + len(stub).to_bytes(8, "little") + b"VRVLPAYL")
    cycle(setup, os.path.join(WORK, "Игры & софт"), ["игра.txt", r"Сохранения\1.sav"])
    cycle(setup, os.path.join(WORK, "Vervalivo"), [])
finally:
    shutil.rmtree(WORK, ignore_errors=True)
sys.exit(bad)

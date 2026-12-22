"""Стенд Vervalivo: своя копия на своём невидимом рабочем столе, своя папка данных, свой порт CDP.

На экране владельца ничего не появляется, его рабочий браузер и профиль не трогаются. Сценарии
независимы: у каждого свои стол, папка и порт, поэтому `run.py` гоняет их одновременно.

Нужно: `pip install websockets pillow`, сборка `CARGO_TARGET_DIR=target/test cargo build --release`.
"""
import atexit
import ctypes
import ctypes.wintypes as wt
import http.server
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request

from websockets.sync.client import connect

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
EXE = os.environ.get("VZ_EXE", os.path.join(ROOT, r"target\test\release\vervalivo.exe"))
# normpath: с «/» в пути папки загрузок WebView2 обрывает загрузки
WORK = os.path.normpath(os.environ.get("VZ_WORK", os.path.join(tempfile.gettempdir(), "vervalivo-e2e")))

k32 = ctypes.WinDLL("kernel32", use_last_error=True)
u32 = ctypes.WinDLL("user32", use_last_error=True)
u32.CreateDesktopW.restype = wt.HANDLE
u32.GetThreadDesktop.restype = wt.HANDLE
u32.CreateDesktopW.argtypes = [wt.LPCWSTR, wt.LPCWSTR, ctypes.c_void_p, wt.DWORD, wt.DWORD, ctypes.c_void_p]
u32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u32.SendMessageTimeoutW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, ctypes.c_void_p, wt.UINT, wt.UINT,
                                    ctypes.POINTER(ctypes.c_size_t)]
k32.OpenProcess.restype = wt.HANDLE
k32.WaitForSingleObject.argtypes = [wt.HANDLE, wt.DWORD]
k32.TerminateProcess.argtypes = [wt.HANDLE, wt.UINT]
ENUM = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)

MAGIC_OPEN, MAGIC_EFIRRA = 0x565A4F31, 0x565A4F32


class STARTUPINFO(ctypes.Structure):
    _fields_ = [("cb", wt.DWORD), ("r1", wt.LPWSTR), ("lpDesktop", wt.LPWSTR), ("title", wt.LPWSTR),
                ("x", wt.DWORD), ("y", wt.DWORD), ("w", wt.DWORD), ("h", wt.DWORD), ("cx", wt.DWORD),
                ("cy", wt.DWORD), ("fill", wt.DWORD), ("flags", wt.DWORD), ("show", wt.WORD),
                ("r2", wt.WORD), ("r3", ctypes.c_void_p), ("stdin", wt.HANDLE), ("stdout", wt.HANDLE),
                ("stderr", wt.HANDLE)]


class PROCESS(ctypes.Structure):
    _fields_ = [("handle", wt.HANDLE), ("thread", wt.HANDLE), ("pid", wt.DWORD), ("tid", wt.DWORD)]


class COPYDATA(ctypes.Structure):
    _fields_ = [("dwData", ctypes.c_size_t), ("cbData", wt.DWORD), ("lpData", ctypes.c_void_p)]


# ---------- свои страницы: сеть для проверок не нужна ----------

# /tone: -68 дБ — человек не слышит, а Chromium уже считает «вкладка звучит» (порог -72 дБ; с флагом
# --mute-audio не считает вовсе)
PAGES = {
    "/a": "<title>A</title><h1>A</h1><a id=l href=/b target=_blank>b</a><a id=f href=/file?n=small.bin&k=20>file</a>"
          "<a id=ft href=/file?n=newtab.bin&k=600&slow=1 target=_blank>file in a new tab</a>",
    "/b": "<title>B</title><h1>B</h1>",
    "/fs": "<title>FS</title><video id=v style='width:300px;height:200px;background:#246'></video>",
    "/title": "<title>T0</title><script>let n=0;setInterval(()=>document.title='T'+(++n),+(new URLSearchParams(location.search).get('ms')||200))</script>",
    "/tone": "<title>tone</title><script>const c=new AudioContext(),o=c.createOscillator(),g=c.createGain();"
             "g.gain.value=0.0004;o.connect(g);g.connect(c.destination);o.start();"
             "window.quiet=()=>c.suspend();window.loud=()=>c.resume();"
             "setInterval(()=>{if(!window.stop&&c.state!=='running')c.resume()},300)</script>",
    "/login": "<title>login</title><form action=/b><input name=username autocomplete=username>"
              "<input name=password type=password><button>go</button></form>",
    "/anim": "<title>anim</title><style>@keyframes r{to{transform:rotate(1turn)}}i{display:inline-block;width:20px;"
             "height:20px;margin:4px;background:#48c;animation:r 1s linear infinite}</style><script>"
             "document.write('<i></i>'.repeat(300))</script>",
}


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        q = dict(urllib.parse.parse_qsl(url.query))
        self.server.hits.append(self.path)
        if url.path == "/file":
            size = int(q.get("k", 1)) * 1024
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", 'attachment; filename="%s"' % q.get("n", "x.bin"))
            self.send_header("Content-Length", str(size))
            self.end_headers()
            step = 32 * 1024
            try:
                for at in range(0, size, step):
                    self.wfile.write(b"v" * min(step, size - at))
                    if q.get("slow"):
                        time.sleep(0.12)
            except OSError:
                pass
            return
        if url.path == "/hang":
            time.sleep(float(q.get("s", 5)))
        status = 404 if url.path == "/404" else 200
        body = PAGES.get(url.path, "<title>%s</title><h1>%s</h1>" % (url.path, url.path))
        body = ("<!doctype html><meta charset=utf-8>" + body).encode("utf-8")
        try:
            self.send_response(status)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except OSError:
            pass

    def log_message(self, *a):
        pass


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, *a):
        pass


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait(what, seconds=15, step=0.1):
    """Ждать правдивого значения; ошибки по дороге (страница ещё не та) не важны."""
    end = time.time() + seconds
    while True:
        try:
            value = what()
        except Exception:
            value = None
        if value or time.time() > end:
            return value
        time.sleep(step)


class Stand:
    def __init__(self, name, settings=None, exe=EXE, cdp=True, env=None, extra="", screen=False):
        self.name, self.exe, self.cdp = name, exe, cdp
        self.home = os.path.join(WORK, name)
        shutil.rmtree(self.home, ignore_errors=True)
        os.makedirs(self.home)
        self.downloads = os.path.join(self.home, "dl")
        os.makedirs(self.downloads)
        values = {"lang": "ru", "search": "google", "autoUpdate": False, "extUpdates": False,
                  "downloadDir": self.downloads}
        values.update(settings or {})
        json.dump(values, open(os.path.join(self.home, "settings.json"), "w"))
        self.port = free_port()
        self.desk_name = "vz-%s-%d" % (name, os.getpid())
        self.screen = screen  # на экране владельца: только для проверок с настоящими клавишами и мышью
        if screen:
            self.desk_name, self.desk = "default", u32.GetThreadDesktop(k32.GetCurrentThreadId())
        else:
            self.desk = u32.CreateDesktopW(self.desk_name, None, None, 0, 0x10000000, None)
        assert self.desk, ctypes.get_last_error()
        self.env, self.extra = env or {}, extra
        self.site = Server(("127.0.0.1", 0), Site)
        self.site.hits = []
        threading.Thread(target=self.site.serve_forever, daemon=True).start()
        self.base = "http://127.0.0.1:%d" % self.site.server_port
        self.main = None
        self.results = []
        self.closed = False
        atexit.register(self.done)  # сценарий упал — своя копия всё равно закроется

    # ---------- процесс ----------

    def launch(self, *args, stderr=None):
        si = STARTUPINFO()
        si.cb = ctypes.sizeof(si)
        si.lpDesktop = self.desk_name
        if stderr:
            si.flags, si.stderr, si.stdout = 0x100, stderr, stderr
        env = dict(os.environ, VERVALIVO_HOME=self.home, **self.env)
        flags = ["--remote-debugging-port=%d" % self.port] if self.cdp else []
        if self.extra:
            flags.append(self.extra)
        if flags:
            env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = " ".join(flags)
        block = "".join("%s=%s\0" % kv for kv in env.items()) + "\0"
        p = PROCESS()
        cmd = subprocess.list2cmdline([self.exe, *args])
        ok = k32.CreateProcessW(None, ctypes.create_unicode_buffer(cmd), None, None, bool(stderr), 0x400,
                                ctypes.create_unicode_buffer(block), None, ctypes.byref(si), ctypes.byref(p))
        assert ok, ctypes.get_last_error()
        return p

    def start(self, *args, stderr=None):
        self.main = self.launch(*args, stderr=stderr)
        assert wait(self.windows, 20), "окно не появилось: " + self.log()
        if self.cdp:
            assert wait(self.panels, 20), "панель не появилась: " + self.log()
        return self

    def alive(self):
        return k32.WaitForSingleObject(self.main.handle, 0) != 0

    def windows(self):
        found = []

        def each(h, _):
            name = ctypes.create_unicode_buffer(80)
            u32.GetClassNameW(h, name, 80)
            pid = wt.DWORD()
            u32.GetWindowThreadProcessId(h, ctypes.byref(pid))
            # на экране владельца рядом бывает его рабочая копия: берём окна только своего процесса
            if (name.value.startswith("VervalivoWindow") and u32.IsWindowVisible(h)
                    and not (self.screen and self.main and pid.value != self.main.pid)):
                found.append(h)
            return True
        u32.EnumDesktopWindows(wt.HANDLE(self.desk), ENUM(each), 0)
        return found

    def close(self, seconds=20):
        """Закрыть крестиком все окна; сколько секунд шёл выход, None — не вышла."""
        t = time.time()
        for h in self.windows():
            u32.PostMessageW(h, 0x0010, 0, 0)
        gone = k32.WaitForSingleObject(self.main.handle, seconds * 1000) == 0
        return round(time.time() - t, 2) if gone else None

    def tree(self):
        """Процессы WebView2 этой папки данных (по командной строке)."""
        script = ("Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | "
                  "Where-Object { $_.CommandLine -like '*%s*' } | ForEach-Object { $_.ProcessId }" % self.name)
        out = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True)
        return [int(x) for x in out.stdout.split()]

    def log(self):
        try:
            return open(os.path.join(self.home, "vervalivo.log"), encoding="utf-8").read()
        except OSError:
            return ""

    def file(self, name):
        return json.load(open(os.path.join(self.home, name), encoding="utf-8"))

    def done(self):
        """Убрать своё: только процесс, который запустили сами, и его папку."""
        if self.closed:
            return
        self.closed = True
        if self.main and self.alive():
            if self.close(12) is None:
                k32.TerminateProcess(self.main.handle, 9)
        self.site.shutdown()
        if not self.screen:
            u32.CloseDesktop(wt.HANDLE(self.desk))
        if not os.environ.get("VZ_KEEP"):
            for _ in range(10):
                shutil.rmtree(self.home, ignore_errors=True)
                if not os.path.exists(self.home):
                    break
                time.sleep(0.3)

    # ---------- сообщения окну ----------

    def copydata(self, magic, text, window=None):
        data = text.encode("utf-16-le")
        buf = ctypes.create_string_buffer(data, len(data))
        cds = COPYDATA(magic, len(data), ctypes.cast(buf, ctypes.c_void_p))
        res = ctypes.c_size_t()
        # окно чужого рабочего стола доступно только потоку этого стола
        out = []

        def go():
            u32.SetThreadDesktop(wt.HANDLE(self.desk))
            h = window or self.windows()[0]
            u32.SendMessageTimeoutW(h, 0x004A, 0, ctypes.byref(cds), 2, 5000, ctypes.byref(res))
            out.append(res.value)
        th = threading.Thread(target=go)
        th.start()
        th.join()
        return out[0]

    def efirra(self, **command):
        return self.copydata(MAGIC_EFIRRA, json.dumps(command))

    # ---------- CDP ----------

    def targets(self):
        with urllib.request.urlopen("http://127.0.0.1:%d/json/list" % self.port, timeout=3) as r:
            return json.load(r)

    def ev(self, ws, js, gesture=False):
        with connect(ws, max_size=None, open_timeout=5) as c:
            c.send(json.dumps({"id": 1, "method": "Runtime.evaluate", "params": {
                "expression": js, "returnByValue": True, "awaitPromise": True, "userGesture": gesture}}))
            while True:
                m = json.loads(c.recv(timeout=15))
                if m.get("id") == 1:
                    r = m.get("result", {})
                    if "exceptionDetails" in r:
                        raise RuntimeError(r["exceptionDetails"].get("exception", {}).get("description", "?")[:300])
                    return r.get("result", {}).get("value")

    def cdp_call(self, ws, *calls):
        """Несколько команд CDP подряд в одном подключении."""
        out = []
        with connect(ws, max_size=None, open_timeout=5) as c:
            for i, (method, params) in enumerate(calls, 1):
                c.send(json.dumps({"id": i, "method": method, "params": params}))
                while True:
                    m = json.loads(c.recv(timeout=15))
                    if m.get("id") == i:
                        out.append(m.get("result", m.get("error")))
                        break
        return out

    def panels(self):
        """Панели всех окон (своя страница с data:-адресом)."""
        out = []
        for t in self.targets():
            if t.get("type") == "page" and t.get("url", "").startswith("data:") and t.get("webSocketDebuggerUrl"):
                if self.ev(t["webSocketDebuggerUrl"], "typeof state === 'object' && !!document.getElementById('capask')"):
                    out.append(t["webSocketDebuggerUrl"])
        return out

    def panel(self):
        return self.panels()[0]

    def state(self, panel=None):
        return self.ev(panel or self.panel(), "state")

    def cmd(self, panel=None, **msg):
        self.ev(panel or self.panel(), "send(%s)" % json.dumps(msg))

    def page(self, part, seconds=10):
        """Адрес отладки загруженной страницы, в адресе которой есть `part`."""
        def find():
            ws = next((t["webSocketDebuggerUrl"] for t in self.targets()
                       if t.get("type") == "page" and part in t.get("url", "")
                       and not t["url"].startswith("data:")), None)
            return ws if ws and self.ev(ws, "document.readyState === 'complete' && location.href.includes(%s)" % json.dumps(part)) else None
        return wait(find, seconds)

    def open(self, path, panel=None, background=False):
        self.cmd(panel, cmd="openTab", url=self.base + path if path.startswith("/") else path, background=background)

    def tab(self, part, panel=None):
        return next((t for t in self.state(panel)["tabs"] if part in t["url"]), None)

    def shot(self, ws, path):
        """Снимок страницы или панели (через CDP, на экране ничего нет)."""
        import base64
        data = self.cdp_call(ws, ("Page.captureScreenshot", {"format": "png"}))[0]["data"]
        with open(path, "wb") as f:
            f.write(base64.b64decode(data))

    # ---------- итог ----------

    def check(self, what, ok, info=""):
        self.results.append((what, bool(ok)))
        print(("  ok   " if ok else "  FAIL ") + what + ("" if ok or info == "" else "  <- %s" % (info,)), flush=True)
        return ok


def main(name, scenario, **options):
    """Один сценарий: `scenario(stand)`; код выхода — сколько проверок не прошло."""
    sys.stdout.reconfigure(encoding="utf-8")
    t = time.time()
    s = Stand(name, **options)
    try:
        scenario(s)
    except Exception as e:
        s.check("сценарий дошёл до конца", False, "%s: %s | %s" % (type(e).__name__, e, s.log()[-400:]))
    finally:
        s.done()
    bad = [w for w, ok in s.results if not ok]
    print("%s: %d из %d, %.0f с" % (name, len(s.results) - len(bad), len(s.results), time.time() - t), flush=True)
    sys.exit(len(bad))

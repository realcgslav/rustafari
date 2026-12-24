#!/usr/bin/env python3
"""When a page becomes visible and when it is loaded: Rustafari and Chromium, in turns, in browsers that already run.

Usage: milestones.py [-n REPEATS] [-p PROGRAM] [--ours] URL...
Every run starts with an empty cache. Times are in milliseconds from the start of the navigation:
  first     the first frame with content (Chromium: first-contentful-paint)
  parsed    the whole document is in the tree (`readyState` becomes `interactive`)
  loaded    the `load` event
"""
import argparse, base64, json, os, re, shutil, socket, statistics, struct, subprocess, sys, tempfile, time, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NAMES = ["first", "parsed", "loaded"]


def rustafari(program, url):
    with tempfile.TemporaryDirectory() as data:
        env = dict(os.environ, RUSTAFARI_TRACE="1", RUSTAFARI_DATA=data, RUSTAFARI_DOWNLOADS=data)
        p = subprocess.run([program, "--steruj", "1280x800"], input=f"open {url}\nwait\n", text=True, capture_output=True, env=env, timeout=60)
    at = {}
    for line in p.stderr.splitlines():
        m = re.match(r"\s*([\d.]+)\s+(?:[\d.]+ )?\s*(open|first content|document interactive|document complete)", line)
        if m and (m[2] == "open" or m[2] not in at):
            at[m[2]] = float(m[1])
            if m[2] == "open":
                at = {"open": at["open"]}
    return [at[k] - at["open"] for k in ("first content", "document interactive", "document complete")]


class Tab:
    """Just enough of WebSocket and the DevTools protocol."""

    def __init__(self, address):
        host, path = address.removeprefix("ws://").split("/", 1)
        name, port = host.split(":")
        self.sock = socket.create_connection((name, int(port)), timeout=30)
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall(f"GET /{path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
        self.file = self.sock.makefile("rb")
        while self.file.readline().strip():
            pass
        self.id = 0

    def call(self, method, **params):
        self.id += 1
        data = json.dumps({"id": self.id, "method": method, "params": params}).encode()
        size = struct.pack("!BBH", 0x81, 0x80 | 126, len(data))
        self.sock.sendall(size + bytes(4) + data)
        while True:
            n = self.file.read(2)[1] & 127
            if n > 125:
                n = int.from_bytes(self.file.read(2 if n == 126 else 8), "big")
            m = json.loads(self.file.read(n))
            if m.get("id") == self.id:
                return m.get("result", {})


ASK = """(() => { const n = performance.getEntriesByType('navigation')[0], p = performance.getEntriesByName('first-contentful-paint')[0];
return n && n.loadEventStart && p && location.href != 'about:blank' ? JSON.stringify([p.startTime, n.domInteractive, n.loadEventStart]) : '' })()"""


def chromium(_, url):
    # Flatpak shares only chosen directories with the program.
    base = Path.home() / ".var/app/org.chromium.Chromium/cache"
    base.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=base, ignore_cleanup_errors=True) as profile:
        command = ["flatpak", "run", "org.chromium.Chromium", "--headless=new", f"--user-data-dir={profile}", "--disable-gpu", "--no-first-run", "--disable-extensions", "--disable-sync", "--window-size=1280,887", "--remote-debugging-port=0", "about:blank"]
        p = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        tab = None
        try:
            port = next(m[1] for m in (re.search(r"ws://[^:]+:(\d+)/", l) for l in p.stderr) if m)
            pages = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json"))
            tab = Tab(next(t["webSocketDebuggerUrl"] for t in pages if t["type"] == "page"))
            time.sleep(1)
            tab.call("Page.navigate", url=url)
            end = time.monotonic() + 40
            while time.monotonic() < end:
                time.sleep(0.2)
                value = tab.call("Runtime.evaluate", expression=ASK).get("result", {}).get("value")
                if value:
                    return json.loads(value)
            raise TimeoutError(url)
        finally:
            if tab:
                tab.call("Browser.close")
            else:
                p.terminate()
            p.wait(10)


a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
a.add_argument("-n", type=int, default=5)
a.add_argument("-p", action="append", help="a program to measure; may be repeated to compare builds")
a.add_argument("--ours", action="store_true", help="without Chromium")
a.add_argument("url", nargs="+")
a = a.parse_args()
programs = a.p or [str(ROOT / "target/release/rustafari")]
runs = [(p if len(programs) > 1 else "Rustafari", rustafari, p) for p in programs]
if not a.ours and shutil.which("flatpak"):
    runs.append(("Chromium", chromium, None))
for url in a.url:
    found = {name: [] for name, _, _ in runs}
    for _ in range(a.n):
        for name, measure, program in runs:
            try:
                found[name].append(measure(program, url))
            except (KeyError, OSError, subprocess.TimeoutExpired, StopIteration) as e:
                print(f"  {name}: {type(e).__name__} {e}", file=sys.stderr)
    print(url, flush=True)
    for name, r in found.items():
        cells = [f"{n} {statistics.median(v):5.0f} ({min(v):.0f}-{max(v):.0f})" for n, v in zip(NAMES, zip(*r))]
        print(f"  {name[-40:]:12} {'   '.join(cells) or 'no result'}   {len(r)} of {a.n} runs")

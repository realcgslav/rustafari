#!/usr/bin/env python3
"""Browsers in a real window: what they use at rest, and how they follow two fingers on a touchpad.

Usage: window.py [-n ROUNDS] [--settle S] [--rest S] [--times K] [--ride S] [--speed PX] [--profile DIR] [--log DIR] URL PROGRAM...
The windows open on a hidden screen (`mutter --headless`), never on the reader's. A PROGRAM with "chrom" in its name gets
Chromium's options. Each start gets an empty profile, or a copy of --profile.
--log keeps what each program wrote: its Wayland messages and, with RUSTAFARI_TRACE=1, our own trace among them. Programs take turns, in another order each round.
  rest   processor use of the program with all its children, the busiest threads, and pictures sent to the screen per second.
         A page may go on loading for a minute, so --times K gives K such stretches in a row
  ride   fingers that move PX pixels 60 times a second, down and then up. "gap" is the time between two pictures, and "wait"
         the time from a movement to the next picture. Both come from the program's own Wayland messages.
The numbers depend on what else the computer does, so the idle part of the processor is given with each of them.
"""
import argparse, collections, os, re, shutil, subprocess, sys, tempfile, time

NAME = "org.gnome.Mutter.RemoteDesktop"
HZ = os.sysconf("SC_CLK_TCK")
SCREEN = f"rustafari-window-{os.getpid()}"
LIFTED, FINGER = 1, 4
# Without the services of the desktop, which would start here a second time.
BUS = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"""


class Fingers:
    """The touchpad of the hidden screen."""

    def __init__(self):
        from gi.repository import Gio, GLib
        self.bus, self.gio, self.glib = Gio.bus_get_sync(Gio.BusType.SESSION), Gio, GLib
        self.session = None

    def taken(self):
        path = "org.freedesktop.DBus"
        ask = self.glib.Variant("(s)", (NAME,))
        return self.bus.call_sync(path, "/org/freedesktop/DBus", path, "NameHasOwner", ask, None, 0, 5000, None).unpack()[0]

    def call(self, path, face, name, args=None):
        return self.bus.call_sync(NAME, path, face, name, args, None, 0, 5000, None)

    def start(self):
        self.session = self.call("/" + NAME.replace(".", "/"), NAME, "CreateSession").unpack()[0]
        self.send("Start")
        # A screen has no pointer before the first movement.
        self.place()

    def send(self, name, kind=None, *args):
        self.call(self.session, NAME + ".Session", name, self.glib.Variant(kind, args) if kind else None)

    def place(self):
        """The mouse starts in some corner, so it goes to the top left one first."""
        self.send("NotifyPointerMotionRelative", "(dd)", -5000.0, -5000.0)
        self.send("NotifyPointerMotionRelative", "(dd)", 600.0, 500.0)

    def slide(self, dy, seconds):
        start = time.monotonic()
        for i in range(int(seconds * 60)):
            time.sleep(max(0.0, start + i / 60 - time.monotonic()))
            self.send("NotifyPointerAxis", "(ddu)", 0.0, float(dy), FINGER)
        self.send("NotifyPointerAxis", "(ddu)", 0.0, 0.0, FINGER | LIFTED)


def stat(path):
    text = open(path + "/stat").read()
    fields = text[text.rindex(")") + 2:].split()
    return text[text.index("(") + 1:text.rindex(")")], int(fields[1]), (int(fields[11]) + int(fields[12])) / HZ


def threads(root):
    """Processor time of every thread of the program and of its children."""
    kids, out, todo = collections.defaultdict(list), {}, [root]
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            kids[stat("/proc/" + p)[1]].append(int(p))
        except OSError:
            pass
    for p in todo:
        todo += kids[p]
        try:
            for t in os.listdir(f"/proc/{p}/task"):
                name, _, spent = stat(f"/proc/{p}/task/{t}")
                out[p, t, name] = spent
        except OSError:
            pass
    return out


def machine():
    v = [int(x) for x in open("/proc/stat").readline().split()[1:9]]
    return v[3] + v[4], sum(v)


def idle(before):
    now = machine()
    return 100 * (now[0] - before[0]) / max(1, now[1] - before[1])


def messages(path):
    """Moments in ms of the pictures and of the fingers' movements in the log of Wayland messages."""
    shown, moved = [], []
    for line in open(path, errors="replace"):
        # Older libraries write milliseconds, newer ones the time of day.
        m = re.match(r"\[\s*(?:(\d+):(\d+):)?([\d.]+)\]", line)
        if not m:
            continue
        at = (int(m[1]) * 3600 + int(m[2]) * 60 + float(m[3])) * 1000 if m[1] else float(m[3])
        if re.search(r"-> .*wl_surface[#@]\d+\.commit", line):
            shown.append(at)
        # A program with two objects for one pointer hears about everything twice.
        elif re.search(r"wl_pointer[#@]\d+\.axis\(", line) and (not moved or at - moved[-1] > 2):
            moved.append(at)
    return shown, moved


def told(v):
    v = sorted(v)
    at = lambda part: v[min(len(v) - 1, int(len(v) * part))]
    return f"median {at(.5):.1f}, 95% {at(.95):.1f}, worst {v[-1]:.1f} ms" if v else "nothing"


def visit(program, a, fingers, room):
    # Chromium's children go on writing for a while after it ends, so nobody gets a folder that was used before.
    room = tempfile.mkdtemp(dir=room)
    data, log = room + "/data", room + "/log"
    shutil.copytree(a.profile, data) if a.profile and "chrom" not in program else os.mkdir(data)
    env = dict(os.environ, WAYLAND_DISPLAY=SCREEN, WAYLAND_DEBUG="1", RUSTAFARI_DATA=data, RUSTAFARI_DOWNLOADS=data)
    env.pop("DISPLAY", None)
    options = ["--ozone-platform=wayland", "--user-data-dir=" + data, "--password-store=basic", "--no-first-run",
               "--no-default-browser-check", "--start-maximized"] if "chrom" in program else []
    out = []
    with open(log, "w") as f:
        p = subprocess.Popen([program, *options, a.url], env=env, stdout=subprocess.DEVNULL, stderr=f)
    try:
        time.sleep(a.settle)
        for k in range(int(a.times) if a.rest else 0):
            old, then, pictures = threads(p.pid), machine(), len(messages(log)[0])
            time.sleep(a.rest)
            used = {k: v - old.get(k, 0) for k, v in threads(p.pid).items()}
            top = sorted(used.items(), key=lambda x: -x[1])[:4]
            each = ", ".join(f"{k[2]} {100 * v / a.rest:.1f}%" for k, v in top if v > 0)
            rate = (len(messages(log)[0]) - pictures) / a.rest
            since = a.settle + k * a.rest
            out.append(f"rest from {since:.0f} s: {100 * sum(used.values()) / a.rest:.1f}% of a core ({each}), "
                       f"{rate:.0f} pictures/s, machine idle {idle(then):.0f}%")
        if a.ride:
            fingers.place()
            time.sleep(.5)
            old, then, (pictures, moves) = threads(p.pid), machine(), map(len, messages(log))
            fingers.slide(a.speed, a.ride / 2)
            fingers.slide(-a.speed, a.ride / 2)
            spent = sum(v - old.get(k, 0) for k, v in threads(p.pid).items()) / a.ride
            free = idle(then)
            time.sleep(1)
            shown, moved = messages(log)
            shown, moved = shown[pictures:], moved[moves:]
            seen = [t for t in shown if moved and moved[0] <= t <= moved[-1] + 100]
            # The first gap begins with the first movement: a browser that doesn't start at all has one, too.
            gaps = [b - a for a, b in zip(moved[:1] + seen, seen)]
            waits = [next(s for s in seen if s >= m) - m for m in moved if seen and m <= seen[-1]]
            late = sum(g > 20 for g in gaps)
            out.append(f"ride: {len(moved)} movements, gap {told(gaps)}, {late} of {len(gaps)} over 20 ms; wait {told(waits)}; "
                       f"{100 * spent:.0f}% of a core, machine idle {free:.0f}%")
        if p.poll() is not None:
            out.append(f"THE PROGRAM ENDED with {p.returncode}")
    finally:
        p.terminate()
        try:
            p.wait(5)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
        if a.log:
            os.makedirs(a.log, exist_ok=True)
            shutil.copy(log, os.path.join(a.log, os.path.basename(program)))
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("-n", type=int, default=1)
    for name, start in [("settle", 10), ("rest", 20), ("times", 1), ("ride", 0), ("speed", 15)]:
        p.add_argument("--" + name, type=float, default=start)
    p.add_argument("--profile")
    p.add_argument("--log")
    p.add_argument("url")
    p.add_argument("programs", nargs="+")
    a = p.parse_args()
    if "RUSTAFARI_OWN_BUS" not in os.environ:
        # On the reader's bus the fingers would move the reader's own windows.
        os.environ["RUSTAFARI_OWN_BUS"] = "1"
        with tempfile.NamedTemporaryFile("w", suffix=".conf") as f:
            f.write(BUS)
            f.flush()
            sys.exit(subprocess.run(["dbus-run-session", "--config-file=" + f.name, "--", sys.executable, *sys.argv]).returncode)
    fingers = Fingers()
    if fingers.taken():
        sys.exit("Somebody's screen is on this bus already.")
    options = ["--headless", "--wayland", "--no-x11", "--virtual-monitor", "1280x860", "--wayland-display", SCREEN]
    screen = subprocess.Popen(["mutter", *options], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        time.sleep(3)
        fingers.start()
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as room:
            for r in range(a.n):
                k = r % len(a.programs)
                for program in a.programs[k:] + a.programs[:k]:
                    for line in visit(program, a, fingers, room):
                        print(f"{r + 1} {os.path.basename(program)}: {line}", flush=True)
    finally:
        screen.terminate()
        screen.wait()


main()

#!/usr/bin/env python3
"""Czas i pamięć: Rustafari i inne przeglądarki na tych samych stronach, na przemian, na tym samym komputerze.

Użycie: porownanie.py KATALOG_ROBOCZY [powtórzenia] ADRES...
Każda przeglądarka działa bez okna, z nowym profilem i bez JavaScriptu, bo nasz jeszcze nie działa na stronach,
i zapisuje zrzut 1280x800. Pamięć to największa suma PSS całego drzewa procesów, próbkowana co 10 ms.
Czas samego sandboxa Flatpaka mierzymy osobno i odejmujemy. Przebieg krótszy niż 20 próbek nie ma wyniku pamięci,
bo szczyt mógł wypaść między próbkami.
"""
import json, os, shutil, statistics, subprocess, sys, time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORK = Path(sys.argv[1]).resolve()
args = sys.argv[2:]
REPEATS = int(args.pop(0)) if args[0].isdigit() else 5


def tree(pid):
    """Proces i wszyscy jego potomkowie."""
    children = {}
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            parent = int(open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[1])
        except OSError:
            continue
        children.setdefault(parent, []).append(int(p))
    out, todo = [], [pid]
    while todo:
        p = todo.pop()
        out.append(p)
        todo += children.get(p, [])
    return out


def pss(pid):
    try:
        lines = open(f"/proc/{pid}/smaps_rollup").read().splitlines()
    except OSError:
        return 0
    return next((int(l.split()[1]) for l in lines if l.startswith("Pss:")), 0)


def run(command):
    start = time.perf_counter()
    p = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    peak = samples = 0
    while p.poll() is None and time.perf_counter() - start < 60:
        peak = max(peak, sum(map(pss, tree(p.pid))))
        samples += 1
        time.sleep(0.01)
    if p.returncode is None:
        p.kill()
    return time.perf_counter() - start, peak / 1024 if samples >= 20 else float("nan"), p.returncode


def rustafari(url, shot, _):
    return [ROOT / "target/release/rustafari", "--shot", url, shot, "1280", "800"]


def chromium(url, shot, profile):
    (profile / "Default").mkdir(parents=True)
    (profile / "Default/Preferences").write_text(json.dumps({"profile": {"default_content_setting_values": {"javascript": 2}}}))
    return ["flatpak", "run", f"--filesystem={WORK}", "org.chromium.Chromium", "--headless=new", f"--user-data-dir={profile}",
            "--disable-gpu", "--hide-scrollbars", "--no-first-run", "--disable-extensions", "--disable-sync",
            "--window-size=1280,887", f"--screenshot={shot}", url]


def firefox(url, shot, profile):
    profile.mkdir(parents=True)
    (profile / "user.js").write_text('user_pref("javascript.enabled", false);\nuser_pref("app.update.enabled", false);\n')
    return ["firefox", "--no-remote", "--profile", profile, "--headless", "--window-size=1280,800", "--screenshot", shot, url]


browsers = {"Rustafari": rustafari}
if shutil.which("flatpak") and subprocess.run(["flatpak", "info", "org.chromium.Chromium"], capture_output=True).returncode == 0:
    browsers["Chromium"] = chromium
if shutil.which("firefox"):
    browsers["Firefox"] = firefox
sandbox = 0
if "Chromium" in browsers:
    sandbox = statistics.median(run(["flatpak", "run", "--command=true", "org.chromium.Chromium"])[0] for _ in range(5))
    print(f"sam sandbox Flatpaka: {sandbox:.2f} s, odjęty od czasu Chromium")

for url in args:
    results = {name: [] for name in browsers}
    for i in range(REPEATS):
        for name, command in browsers.items():
            profile, shot = WORK / f"profil-{name}", WORK / f"{name}.png"
            shutil.rmtree(profile, ignore_errors=True)
            shot.unlink(missing_ok=True)
            seconds, memory, code = run(command(url, shot, profile))
            if code == 0 and shot.exists():
                results[name].append((seconds - (sandbox if name == "Chromium" else 0), memory))
            shutil.rmtree(profile, ignore_errors=True)
    print(url)
    for name, r in results.items():
        if r:
            t, m = (statistics.median(x) for x in zip(*r))
            print(f"  {name:10} {t:6.2f} s  {"   brak" if m != m else f"{m:4.0f} MB"}  ({len(r)} z {REPEATS} prób)")
        else:
            print(f"  {name:10} brak wyniku")

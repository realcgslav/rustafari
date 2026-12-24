#!/usr/bin/env python3
"""Instrukcje procesora, czas i szczyt pamięci programu. Liczba instrukcji prawie nie zależy od obciążenia komputera.

licznik.py [-n POWTÓRZENIA] PROGRAM [ARGUMENTY...]
Podaje najmniejszy wynik z powtórzeń. Pomija pracę jądra systemu. Działa tylko na Linuksie.
"""
import ctypes, os, struct, sys

ENABLE_ON_EXEC, INHERIT, DISABLED, NO_KERNEL, NO_HV = 1 << 12, 1 << 1, 1, 1 << 5, 1 << 6
SYSCALL = {"x86_64": 298, "aarch64": 241}[os.uname().machine]


def counters(pid):
    """Procesor z dwoma rodzajami rdzeni ma osobny licznik dla każdego."""
    kinds = []
    for name in ("cpu_core", "cpu_atom"):
        try:
            kinds.append(int(open(f"/sys/bus/event_source/devices/{name}/type").read()))
        except OSError:
            pass
    libc = ctypes.CDLL(None, use_errno=True)
    for kind in kinds or [0]:
        attr = struct.pack("IIQQQQQ", 0, 112, kind << 32 | 1, 0, 0, 0, DISABLED | INHERIT | NO_KERNEL | NO_HV | ENABLE_ON_EXEC).ljust(112, b"\0")
        fd = libc.syscall(SYSCALL, attr, pid, -1, -1, 0)
        if fd < 0:
            raise OSError(ctypes.get_errno(), "perf_event_open: sprawdź /proc/sys/kernel/perf_event_paranoid (najwyżej 2)")
        yield fd


def measure(args):
    ready, go = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(go)
        os.read(ready, 1)
        null = os.open(os.devnull, os.O_WRONLY)
        os.dup2(null, 1), os.dup2(null, 2)
        os.execvp(args[0], args)
    os.close(ready)
    fds = list(counters(pid))
    os.close(go)
    _, status, used = os.wait4(pid, 0)
    if status:
        sys.exit(f"program zakończył się błędem {os.waitstatus_to_exitcode(status)}")
    total = sum(struct.unpack("Q", os.read(fd, 8))[0] for fd in fds)
    for fd in fds:
        os.close(fd)
    return total / 1e6, used.ru_utime + used.ru_stime, used.ru_maxrss / 1024


args = sys.argv[1:]
times = 3
if args[:1] == ["-n"]:
    times, args = int(args[1]), args[2:]
if not args:
    sys.exit(__doc__)
found = [measure(args) for _ in range(times)]
print("%.1f mln instrukcji, %.3f s procesora, %.1f MB" % tuple(map(min, zip(*found))))

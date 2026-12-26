#!/usr/bin/env python3
"""Removes what builds have left behind: tidy.py [--dry] [HOURS]

Cargo never deletes an old version of our crates, and each worktree has its own build folder, so a day of work left 90 GB.
Of everything built from the same crate this keeps the newest two versions, and all that was touched in the last HOURS (3).
Dependencies stay. At worst a crate is built once more. Works on all worktrees except those where cargo is running: a round of
tests needs also what it built long before."""
import collections, os, re, shutil, subprocess, sys, time

args = sys.argv[1:]
dry = "--dry" in args
hours = float(next((a for a in args if a != "--dry"), 3))
keep = 2
here = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["git", "-C", here, "worktree", "list", "--porcelain"], capture_output=True, text=True, check=True).stdout
trees = [line[9:] for line in out.splitlines() if line.startswith("worktree ")]


def measure(top):
    """When anything in it was last written, how much it takes, and the names of what was built."""
    last, size, names = os.lstat(top).st_mtime, 0, set()
    for folder, _, files in os.walk(top):
        for f in files:
            try:
                s = os.lstat(os.path.join(folder, f))
            except FileNotFoundError:
                continue
            last, size = max(last, s.st_mtime), size + s.st_blocks * 512 // s.st_nlink
            if folder.endswith("/out"):
                names.add(re.sub(r"-[0-9a-f]{16}", "", f))
    return last, size, names


def folders(path):
    return [e.path for e in os.scandir(path) if e.is_dir(follow_symlinks=False)] if os.path.isdir(path) else []



def busy():
    """The folders in which a cargo is running (Linux only)."""
    found = set()
    for p in os.listdir("/proc") if os.path.isdir("/proc/self") else []:
        try:
            if p.isdigit() and open(f"/proc/{p}/comm").read() in ("cargo\n", "rustc\n"):
                found.add(os.readlink(f"/proc/{p}/cwd"))
        except OSError:
            continue
    return found


working = busy()
total = 0
for tree in trees:
    # Other worktrees may lie inside the main one.
    if any(max((t for t in trees if (w + "/").startswith(t + "/")), key=len, default="") == tree for w in working):
        continue
    freed = 0
    for profile in folders(f"{tree}/target/build-dir"):
        groups = collections.defaultdict(list)
        for d in folders(f"{profile}/incremental"):
            groups[os.path.basename(d).rsplit("-", 1)[0]].append((*measure(d)[:2], d))
        for crate in folders(f"{profile}/build"):
            if re.match(r"rf-|rustafari$", os.path.basename(crate)):
                for d in folders(crate):
                    last, size, names = measure(d)
                    groups[crate, frozenset(names)].append((last, size, d))
        for versions in groups.values():
            for last, size, d in sorted(versions, reverse=True)[keep:]:
                if time.time() - last > hours * 3600:
                    freed += size
                    if not dry:
                        shutil.rmtree(d, ignore_errors=True)
    total += freed
    if freed > 1e8:
        print(f"{freed / 1e9:5.1f} GB  {tree}")
print(f"{total / 1e9:5.1f} GB {'could be freed' if dry else 'freed'}")

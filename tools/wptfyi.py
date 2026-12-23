#!/usr/bin/env python3
"""Porównuje nasze wyniki testów WPT z publicznymi wynikami Chrome i Firefoksa z wpt.fyi.

    tools/wptfyi.py KATALOG wyniki.tsv...

Pliki TSV zapisuje przykład `reftest`. Podsumowania z wpt.fyi (po ok. 14 MB) zostają w KATALOGU, więc pobierają się raz.
Uwaga: Chrome i Firefoksa testuje oficjalna infrastruktura WPT, a nas nasz własny `reftest` z podobną tolerancją.
Liczymy tylko testy, które mają wynik we wszystkich trzech. Testy ze skryptami i te, w których nic nie widać, liczą się nam jako porażki.
"""
import collections, gzip, json, pathlib, sys, urllib.request

API = "https://wpt.fyi/api/runs?product={}&label=stable&max-count=1"


def get(url):
    return urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "wpt-compare"}), timeout=90).read()


def results(at, product):
    file = at / f"{product}.json.gz"
    info = at / f"run-{product}.json"
    if not file.exists():
        info.write_bytes(get(API.format(product)))
        file.write_bytes(get(json.loads(info.read_bytes())[0]["results_url"]))
    data = file.read_bytes()
    run = json.loads(info.read_bytes())[0]
    return run["browser_version"], json.loads(gzip.decompress(data) if data[:2] == b"\x1f\x8b" else data)


def main():
    at = pathlib.Path(sys.argv[1])
    at.mkdir(parents=True, exist_ok=True)
    others = [results(at, p) for p in ("chrome", "firefox")]
    # Test bez podtestów ma `c = [0, 0]` i stan `P`.
    passed = lambda v: v["s"] in "PO" and v["c"][0] == v["c"][1]
    table = collections.defaultdict(lambda: [0] * 4)
    ahead, behind = [], []
    for line in (l for f in sys.argv[2:] for l in open(f, encoding="utf-8")):
        outcome, path = line.rstrip("\n").split("\t")
        found = [data.get("/" + path) for _, data in others]
        if None in found:
            continue
        good = [outcome == "dobry", *map(passed, found)]
        for key in ("/".join(path.split("/")[:2]), "RAZEM"):
            row = table[key]
            row[0] += 1
            for i, g in enumerate(good):
                row[i + 1] += g
        if good[0] and not all(good[1:]):
            ahead.append(path)
        elif not good[0] and all(good[1:]):
            behind.append(f"{outcome}\t{path}")
    print(f"{'dział':28} {'testy':>6} {'Rustafari':>10} {'Chrome ' + others[0][0].split('.')[0]:>11} {'Firefox ' + others[1][0].split('.')[0]:>12}")
    for key, (n, *good) in sorted(table.items()):
        print(f"{key:28} {n:6} {100 * good[0] / n:9.1f}% {100 * good[1] / n:10.1f}% {100 * good[2] / n:11.1f}%")
    print(f"\nPrzechodzimy, a Chrome albo Firefox nie: {len(ahead)}. Oba przechodzą, a my nie: {len(behind)}.")
    (at / "przewaga.txt").write_text("\n".join(ahead) + "\n")
    (at / "braki.txt").write_text("\n".join(behind) + "\n")


main()

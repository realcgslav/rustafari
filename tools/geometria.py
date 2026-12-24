#!/usr/bin/env python3
"""Porównuje położenie elementów strony z Chromium.

geometria.py KATALOG_ROBOCZY ADRES [ADRES...]

Obie przeglądarki dostają ten sam HTML bez skryptów, z lokalnego serwera, który resztę plików
pobiera z prawdziwego i zapamiętuje. Strona widzi więc wszystko pod jednym adresem i jej fonty działają. Element jest zgodny, gdy żaden wymiar
nie różni się o więcej niż 1 px. „Własny błąd” to zły rozmiar albo złe położenie względem
rodzica i poprzednika. KOLEJNO=1 wypisuje błędy w kolejności na stronie, ILE=n zmienia ich liczbę. Od własnych błędów warto zaczynać, bo jedno przesunięcie rusza całą resztę. Wymaga Chromium (Flatpak albo CHROMIUM=polecenie).
"""
import collections, hashlib, http.server, json, os, pathlib, re, shlex, shutil, subprocess, sys, tempfile, threading, urllib.parse, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
SIZE = (1280, 800)
FRAME = 87  # Tyle wysokości okna Chromium odlicza na swój pasek, którego bez okna i tak nie widać.
MEASURE = """<style data-rf=1>::-webkit-scrollbar{width:0;height:0}</style><script>addEventListener('load',()=>{let all=[...document.querySelectorAll('*')].filter(e=>!(e.dataset||{}).rf&&e.localName!='template'&&!e.parentElement?.closest('svg')),
at=new Map(all.map((e,i)=>[e,i])),out=all.map(e=>{let r=e.checkVisibility()?e.getBoundingClientRect():new DOMRect(),p=e.previousElementSibling;
return [e.localName,(e.id?'#'+e.id:'')+(typeof e.className=='string'?e.className.trim().split(/\\s+/).filter(Boolean).slice(0,3).map(c=>'.'+c).join(''):''),
+r.x.toFixed(2),+(r.y+scrollY).toFixed(2),+r.width.toFixed(2),+r.height.toFixed(2),at.get(e.parentElement)??-1,p?at.get(p)??-1:-1,e.childElementCount?'':e.textContent.trim().slice(0,24)]});
let t=document.createElement('textarea');t.textContent=JSON.stringify(out);t.id='rf-out';
document.documentElement.replaceChildren(t)})</script>""".replace("<script>", "<script data-rf=1>")


def fetch(url):
    # Prawdziwy znacznik: niektóre serwery odmawiają nieznanym programom.
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (X11; Linux x86_64)", "Accept": "text/html,*/*"})
    with urllib.request.urlopen(req, timeout=20) as r:
        return r.read(), r.headers.get("Content-Type") or "application/octet-stream", r.url


def https(text):
    """Adresy `//serwer/…` dziedziczą protokół strony, a lokalny serwer mówi zwykłym HTTP."""
    return re.sub(r"(?<=[\s\"'(,=])//(?=[\w-]+\.[a-z])", "https://", text)


def snapshot(url, to):
    html, kind, final = fetch(url)
    charset = re.search(r"charset=([\w-]+)", kind)
    html = html.decode(charset[1] if charset else "utf-8", "replace")
    html = re.sub(r"<script\b.*?</script\s*>|</?noscript[^>]*>", "", html, flags=re.S | re.I)
    # Ładowanie leniwe zależy od przewijania, a zasady bezpieczeństwa blokowałyby pomiar.
    html = re.sub(r"\sloading=(\"lazy\"|'lazy'|lazy)|<meta[^>]*content-security-policy[^>]*>", "", html, flags=re.I)
    to.with_suffix(".html").write_text(https(html))
    to.with_suffix(".adres").write_text(final)


def serve(to):
    """Udaje serwer strony. Zwraca jej lokalny adres."""
    page = urllib.parse.urlsplit(to.with_suffix(".adres").read_text())
    files = to.with_suffix(".pliki")
    files.mkdir(exist_ok=True)

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            measured = self.path.endswith("rf-pomiar")
            if measured or urllib.parse.urlsplit(self.path).path == page.path:
                body, kind = to.with_suffix(".html").read_text() + MEASURE * measured, "text/html; charset=utf-8"
                return self.reply(200, body.encode(), kind)
            at = files / hashlib.sha1(self.path.encode()).hexdigest()
            try:
                if not at.exists():
                    body, kind, _ = fetch(f"{page.scheme}://{page.netloc}{self.path}")
                    if "text/css" in kind:
                        body = https(body.decode("utf-8", "replace")).encode()
                    part = at.with_suffix(f".{threading.get_ident()}")
                    part.write_bytes(kind.encode() + b"\n" + body)
                    part.replace(at)
                kind, body = at.read_bytes().split(b"\n", 1)
                self.reply(200, body, kind.decode())
            except OSError:
                self.reply(404, b"", "text/plain")

        def reply(self, code, body, kind):
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}{page.path or '/'}"


def same_fonts(work):
    """Ogólne nazwy fontów prowadzą w Chromium tam, gdzie w naszym silniku. Inaczej porównujemy fonty, a nie układ."""
    ours = {"monospace": "Liberation Mono", "Courier": "Liberation Mono", "Times": "Liberation Serif", "Helvetica": "Liberation Sans"}
    rules = "".join(f'<match target="pattern"><test name="family" qual="first"><string>{a}</string></test>'
                    f'<edit name="family" mode="prepend" binding="strong"><string>{b}</string></edit></match>' for a, b in ours.items())
    conf = work / "fonts.conf"
    conf.write_text(f'<?xml version="1.0"?><!DOCTYPE fontconfig SYSTEM "fonts.dtd"><fontconfig>{rules}'
                    '<include ignore_missing="yes">/etc/fonts/fonts.conf</include></fontconfig>')
    return conf


def chromium(url, work):
    profile = tempfile.mkdtemp(prefix="profil-", dir=work)
    cmd = os.environ.get("CHROMIUM") or f"flatpak run --filesystem={shlex.quote(str(work))} --env=FONTCONFIG_FILE={shlex.quote(str(same_fonts(work)))} org.chromium.Chromium"
    flags = ["--headless=new", f"--user-data-dir={profile}", "--disable-gpu", "--hide-scrollbars", "--no-first-run", "--disable-extensions",
             "--disable-sync", "--force-device-scale-factor=1", f"--window-size={SIZE[0]},{SIZE[1] + FRAME}", "--virtual-time-budget=15000", "--dump-dom", url]
    try:
        out = subprocess.run(shlex.split(cmd) + flags, capture_output=True, text=True, timeout=50).stdout
    finally:
        shutil.rmtree(profile, ignore_errors=True)
    found = re.search(r'id="rf-out">(.*?)</textarea>', out, re.S)
    if not found:
        raise RuntimeError("Chromium nie oddał pomiaru")
    return json.loads(found[1].replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))


def ours(url):
    out = subprocess.run([ROOT / "target" / os.environ.get("PROFIL", "release") / "examples/geometry", url, *map(str, SIZE)], capture_output=True, text=True, timeout=60, check=True).stdout
    return [(p[0], [float(v) for v in p[1:]] if len(p) == 5 else None) for p in map(str.split, out.splitlines())]


def compare(name, theirs, mine):
    # Drzewa powinny być takie same. Gdy nie są, porównujemy tylko wspólny początek.
    same = next((i for i, (a, b) in enumerate(zip(theirs, mine)) if a[0] != b[0]), min(len(theirs), len(mine)))
    good, clean, seen, own = 0, 0, 0, collections.defaultdict(list)
    off = lambda i: None if i < 0 or mine[i][1] is None else [m - t for m, t in zip(mine[i][1], theirs[i][2:6])]
    for i in range(same):
        tag, sel, x, y, w, h, parent, prev, _ = theirs[i]
        if w * h == 0 or tag in ("html", "body", "br", "wbr"):
            continue
        seen += 1
        d = off(i)
        if d is None:
            own[tag + sel, "brak"].append(i)
            continue
        p, q = off(parent) or [0] * 4, off(prev)
        move = [d[0] - p[0], d[1] - (q[1] + q[3] if q and abs(theirs[prev][3] - y) > 2 else p[1])]
        good += max(map(abs, d)) <= 1
        clean += max(map(abs, move + d[2:])) <= 1
        for what, v in zip(("x", "y", "szer", "wys"), move + d[2:]):
            if abs(v) > 1:
                own[tag + sel, what].append((round(v, 1), i))
    print(f"\n{name}: na miejscu {100 * good / max(seen, 1):.1f}%, bez własnego błędu {100 * clean / max(seen, 1):.1f}% z {seen}" + ("" if same == len(theirs) == len(mine) else f", drzewa różnią się od elementu {same} ({len(theirs)} i {len(mine)})"))
    first = lambda kv: kv[1][0] if kv[0][1] == "brak" else kv[1][0][1]
    order = first if os.environ.get("KOLEJNO") else lambda kv: -len(kv[1])
    for (sel, what), v in sorted(own.items(), key=order)[:int(os.environ.get("ILE", 18))]:
        i = v[0] if what == "brak" else v[0][1]
        print(f"  {len(v):5} {sel[:70]:70} {what:4} {'' if what == 'brak' else v[0][0]:>8}  Chromium {theirs[i][2:6]} my {mine[i][1]} {theirs[i][8]}")
    return good, clean, seen


def main():
    work = pathlib.Path(sys.argv[1]).resolve()
    work.mkdir(parents=True, exist_ok=True)
    total = [0, 0, 0]

    def one(url):
        name = re.sub(r"\W+", "-", url.split("//", 1)[-1]).strip("-")[:60]
        if not (work / f"{name}.adres").exists():
            snapshot(url, work / name)
        at = serve(work / name)
        cache = work / f"{name}.json"
        if not cache.exists():
            cache.write_text(json.dumps(chromium(at + "?rf-pomiar", work)))
        return name, json.loads(cache.read_text()), ours(at)

    from concurrent.futures import ThreadPoolExecutor
    with ThreadPoolExecutor(4) as pool:
        for url, job in [(u, pool.submit(one, u)) for u in sys.argv[2:]]:
            try:
                total = [a + b for a, b in zip(total, compare(*job.result()))]
            except Exception as e:
                print(f"\n{url}: błąd: {e}")
    good, clean, seen = total
    print(f"\nRAZEM: na miejscu {100 * good / max(seen, 1):.1f}%, bez własnego błędu {100 * clean / max(seen, 1):.1f}% z {seen}")


main()

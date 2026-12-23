"""Buduje src/unicode.bin z plików Unicode Character Database.

Użycie: python3 -I tools/unicode.py KATALOG_Z_UCD src/unicode.bin
Potrzebne pliki są wymienione niżej w wywołaniach `rows`. Wersja danych: 17.0.0.

Format: liczba wpisów, a dla każdego długość i nazwa, długość i dane.
Liczby to LEB128. Zbiory zapisujemy jako naprzemienne odstępy i długości.
"""
import sys, collections

src, dst = sys.argv[1], sys.argv[2]

def rows(name):
    for line in open(f"{src}/{name}", encoding="utf-8"):
        line = line.split("#")[0].strip()
        if line:
            yield [f.strip() for f in line.split(";")]

def cps(s):
    a, _, b = s.partition("..")
    return range(int(a, 16), int(b or a, 16) + 1)

def leb(n):
    out = bytearray()
    while n > 127:
        out.append(n & 127 | 128)
        n >>= 7
    out.append(n)
    return bytes(out)

def enc_set(s):
    out, prev, run = bytearray(), 0, None
    for c in sorted(s) + [None]:
        if run and c == run[1] + 1:
            run[1] = c
            continue
        if run:
            out += leb(run[0] - prev) + leb(run[1] - run[0])
            prev = run[1] + 1
        run = [c, c]
    return bytes(out)

ALL = 0x110000
gc, ccc, decomp, first = ["Cn"] * ALL, {}, {}, None
for f in rows("UnicodeData.txt"):
    c = int(f[0], 16)
    if f[1].endswith("First>"):
        first = c
        continue
    for x in range(first if f[1].endswith("Last>") else c, c + 1):
        gc[x] = f[2]
    first = None
    if f[3] != "0":
        ccc[c] = int(f[3])
    if f[5]:
        compat = f[5].startswith("<")
        decomp[c] = (compat, [int(x, 16) for x in f[5].split() if not x.startswith("<")])

sets = {}
alias, valias = {}, collections.defaultdict(dict)
for f in rows("PropertyAliases.txt"):
    for n in f:
        alias[n] = f
for f in rows("PropertyValueAliases.txt"):
    for n in f[1:]:
        valias[f[0]][n] = f[1:]

by_gc = collections.defaultdict(set)
for c, g in enumerate(gc):
    by_gc[g].add(c)
    by_gc[g[0]].add(c)
    if g in ("Lu", "Ll", "Lt"):
        by_gc["LC"].add(c)
for g, s in by_gc.items():
    sets["gc=" + "|".join(dict.fromkeys(valias["gc"][g]))] = s

scripts = collections.defaultdict(set)
for f in rows("Scripts.txt"):
    scripts[valias["sc"][f[1]][0]].update(cps(f[0]))
known = set().union(*scripts.values())
scripts["Zzzz"] = set(range(ALL)) - known
scx = {k: set(v) for k, v in scripts.items()}
for f in rows("ScriptExtensions.txt"):
    r = set(cps(f[0]))
    for k in ("Zyyy", "Zinh"):
        scx[k] -= r
    for x in f[1].split():
        scx[x] |= r
for k, s in scripts.items():
    names = "|".join(dict.fromkeys(valias["sc"][k]))
    sets["sc=" + names] = s
    if scx[k] != s:
        sets["scx=" + names] = scx[k]

WANTED = """ASCII ASCII_Hex_Digit Alphabetic Any Assigned Bidi_Control Bidi_Mirrored Case_Ignorable Cased
Changes_When_Casefolded Changes_When_Casemapped Changes_When_Lowercased Changes_When_NFKC_Casefolded
Changes_When_Titlecased Changes_When_Uppercased Dash Default_Ignorable_Code_Point Deprecated Diacritic Emoji
Emoji_Component Emoji_Modifier Emoji_Modifier_Base Emoji_Presentation Extended_Pictographic Extender
Grapheme_Base Grapheme_Extend Hex_Digit IDS_Binary_Operator IDS_Trinary_Operator ID_Continue ID_Start
Ideographic Join_Control Logical_Order_Exception Lowercase Math Noncharacter_Code_Point Pattern_Syntax
Pattern_White_Space Quotation_Mark Radical Regional_Indicator Sentence_Terminal Soft_Dotted
Terminal_Punctuation Unified_Ideograph Uppercase Variation_Selector White_Space XID_Continue XID_Start""".split()
binary = collections.defaultdict(set)
for name in ("DerivedCoreProperties.txt", "PropList.txt", "DerivedNormalizationProps.txt", "emoji-data.txt",
             "DerivedBinaryProperties.txt"):
    for f in rows(name):
        if len(f) == 2 and f[1] in alias:
            binary[alias[f[1]][1]].update(cps(f[0]))
binary["ASCII"] = set(range(128))
binary["Any"] = set(range(ALL))
binary["Assigned"] = set(range(ALL)) - by_gc["Cn"]
for n in WANTED:
    assert binary[n], n
    sets["|".join(dict.fromkeys([n] + alias.get(n, [])))] = binary[n]

out = {k: enc_set(v) for k, v in sets.items()}

# Proste zwijanie wielkości liter: odstęp i zakodowana zygzakiem różnica.
fold, prev = bytearray(), 0
for f in rows("CaseFolding.txt"):
    if f[1] in "CS":
        c, d = int(f[0], 16), int(f[2], 16)
        x = d - c
        fold += leb(c - prev) + leb(x * 2 if x >= 0 else -x * 2 - 1)
        prev = c
out["fold"] = bytes(fold)

# Rozkłady: odstęp, długość*2+zgodnościowy, znaki. Klasy łączenia: odstęp, klasa.
excl = {c for f in rows("DerivedNormalizationProps.txt") if f[1] == "Full_Composition_Exclusion" for c in cps(f[0])}
d, prev = bytearray(), 0
for c in sorted(decomp):
    compat, seq = decomp[c]
    d += leb(c - prev) + leb(len(seq) * 4 + (c in excl) * 2 + compat) + b"".join(map(leb, seq))
    prev = c
out["decomp"] = bytes(d)
d, prev = bytearray(), 0
for c in sorted(ccc):
    d += leb(c - prev) + leb(ccc[c])
    prev = c
out["ccc"] = bytes(d)

# Właściwości ciągów (flaga v w wyrażeniach regularnych).
seqs = collections.defaultdict(list)
for name in ("emoji-sequences.txt", "emoji-zwj-sequences.txt"):
    for f in rows(name):
        items = [[c] for c in cps(f[0])] if ".." in f[0] else [[int(x, 16) for x in f[0].split()]]
        seqs[f[1]] += items
        seqs["RGI_Emoji"] += items
for k, items in seqs.items():
    if k == "RGI_Emoji":
        continue  # suma pozostałych, składana w Ruście
    out["str=" + k] = b"".join(leb(len(s)) + b"".join(map(leb, s)) for s in items)

blob = leb(len(out)) + b"".join(leb(len(k)) + k.encode() + leb(len(v)) + v for k, v in out.items())
open(dst, "wb").write(blob)
print(len(blob), len(out), {k: len(v) for k, v in out.items() if len(v) > 3000})

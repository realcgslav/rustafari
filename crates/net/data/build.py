"""Tworzy public_suffix.txt: python -I build.py public_suffix_list.dat > public_suffix.txt

Źródło: https://publicsuffix.org/list/public_suffix_list.dat
Zostają same reguły, zapisane jak w adresach (punycode) i posortowane bajtami, żeby szukać połowieniem.
"""
import sys

rules = set()
for line in open(sys.argv[1], encoding="utf-8"):
    rule = line.split("//")[0].strip()
    # Pojedynczych końcówek typu „com” nie zapisujemy: każda jest publiczna z definicji.
    if "." in rule:
        rules.add(".".join(p if p.isascii() else p.encode("idna").decode() for p in rule.split(".")).lower())
sys.stdout.write("\n".join(sorted(rules)))

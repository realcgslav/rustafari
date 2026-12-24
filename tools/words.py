#!/usr/bin/env python3
"""Packs word lists of languages written without spaces into crates/text/words.

    tools/words.py DIRECTORY_WITH_THE_LISTS

The sources are thaidict.txt, laodict.txt, khmerdict.txt and burmesedict.txt from ICU
(icu4c/source/data/brkitr/dictionaries). A file holds sorted words. A word is the number of its first
letters taken over from the word before, then the other letters: 32 and the distance from the start
of the Unicode block. Every 16th word is written in full, so a search can start there. Everything is
compressed with brotli.
"""
import pathlib, subprocess, sys

FILES = {'thai': 0xE00, 'lao': 0xE80, 'khmer': 0x1780, 'burmese': 0x1000}
OUT = pathlib.Path(__file__).parent.parent / 'crates/text/words'

for name, base in FILES.items():
    lines = (pathlib.Path(sys.argv[1]) / f'{name}dict.txt').read_text(encoding='utf-8-sig').splitlines()
    words = {line.split('#')[0].split('\t')[0].strip() for line in lines}
    words = sorted(w for w in words if w and all(base <= ord(c) < base + 0x80 for c in w))
    out, last = bytearray(), ''
    for i, w in enumerate(words):
        same = 0
        while i % 16 and same < min(len(last), len(w), 31) and last[same] == w[same]:
            same += 1
        out.append(same)
        out += bytes(32 + ord(c) - base for c in w[same:])
        last = w
    packed = subprocess.run(['brotli', '-q', '11', '-w', '24', '-c'], input=bytes(out), stdout=subprocess.PIPE, check=True).stdout
    (OUT / f'{name}.br').write_bytes(packed)
    print(name, len(words), len(out), len(packed))

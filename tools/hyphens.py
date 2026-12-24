#!/usr/bin/env python3
"""Turns TeX hyphenation patterns into the files in crates/text/hyphens.

    tools/hyphens.py DIRECTORY_WITH_TEX_FILES

The sources come from https://github.com/hyphenation/tex-hyphen (hyph-utf8/patterns/tex).
A file holds the fewest letters before and after a hyphen in the first line, then patterns sorted
by their letters, compressed with brotli.
"""
import pathlib, re, subprocess, sys

FILES = {'en': 'en-us', 'de': 'de-1996', 'pl': 'pl', 'fr': 'fr', 'es': 'es', 'it': 'it', 'pt': 'pt', 'nl': 'nl'}
OUT = pathlib.Path(__file__).parent.parent / 'crates/text/hyphens'
letters = lambda p: re.sub('[0-9]', '', p)

for lang, name in FILES.items():
    text = (pathlib.Path(sys.argv[1]) / f'hyph-{name}.tex').read_text()
    mins = re.search(r'typesetting:\s*%\s*left:\s*(\d)\s*%\s*right:\s*(\d)', text).groups()
    body = re.sub('%.*', '', text)
    block = lambda kind: ' '.join(re.findall(r'\\' + kind + r'\s*\{([^}]*)\}', body)).split()
    found = {letters(p): p for p in block('patterns')}
    for word in block('hyphenation'):
        # An exception is a pattern for the whole word which outweighs all the others.
        shut = re.sub('(?<=[^-])(?=[^-])', '8', word).replace('-', '9')
        found[f'.{letters(shut)}.'] = f'.{shut}.'
    lines = [' '.join(mins)] + sorted(found.values(), key=lambda p: letters(p).encode())
    raw = '\n'.join(lines).encode()
    packed = subprocess.run(['brotli', '-q', '11', '-w', '24', '-c'], input=raw, stdout=subprocess.PIPE, check=True).stdout
    (OUT / f'{lang}.br').write_bytes(packed)
    print(lang, len(found), len(raw), len(packed))

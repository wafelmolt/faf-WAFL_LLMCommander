#!/usr/bin/env python3
"""Distribution classique : retire le code debug (bissection, bancs, sonde memoire) des .lua d'un dossier.

Marqueurs (commentaires Lua) :
  --#DEBUG-BEGIN ... --#DEBUG-END   bloc supprime
  ... --#DEBUG                      fin de ligne : ligne supprimee
  --#CLASSIC <code>                 ligne decommentee (remplacement du code retire)
Usage : tools/strip_debug.py <dossier_du_mod>   (modifie sur place ; echoue si un marqueur est mal apparie)
"""
import pathlib
import re
import sys

root = pathlib.Path(sys.argv[1])
n = 0
for f in sorted(root.rglob('*.lua')):
    text = f.read_text(encoding='utf-8')
    if '--#' not in text:
        continue
    out, skip = [], False
    for line in text.split('\n'):
        tag = line.strip()
        if tag == '--#DEBUG-BEGIN':
            assert not skip, f'{f}: BEGIN imbrique'
            skip = True
        elif tag == '--#DEBUG-END':
            assert skip, f'{f}: END sans BEGIN'
            skip = False
        elif skip or line.endswith('--#DEBUG'):
            pass
        else:
            out.append(re.sub(r'^(\s*)--#CLASSIC ', r'\1', line))
    assert not skip, f'{f}: BEGIN sans END'
    f.write_text('\n'.join(out), encoding='utf-8')
    n += 1
    print(f'{f}: debug retire')
if '--#' in ''.join(p.read_text(encoding='utf-8') for p in root.rglob('*.lua')):
    sys.exit('marqueur restant')

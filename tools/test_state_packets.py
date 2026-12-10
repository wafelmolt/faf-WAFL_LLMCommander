#!/usr/bin/env python3
"""Relit la sortie de test_state_packets.lua : chaque paquet reconstruit doit egaler l'etat attendu qui le suit.
Usage : lua50 tools/test_state_packets.lua mod/WAFL_LLMCommander/lua/Json.lua | python3 tools/test_state_packets.py"""
import json
import sys

from wafl_decode import wafllm_json

got, n = None, 0
for line in sys.stdin:
    if line.startswith('ATTENDU '):
        want = json.loads(line[8:])
        if got is None:
            sys.exit('paquet non reconstruit avant ' + line[:60])
        got = json.loads(got)
        got.pop('k')
        for key in ('armies', 'intel'):  # le Lua ecrit les cartes, le decodeur rend des listes triees
            want[key] = [x for _, x in sorted(want[key].items(), key=lambda kv: int(kv[0]))]
        if got != want:
            sys.exit(f'ECART etat {n}:\n{got}\n{want}')
        n += 1
    else:
        got = wafllm_json(line)
print(f'{n} etats reconstruits : OK')

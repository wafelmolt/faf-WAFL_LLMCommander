#!/usr/bin/env python3
"""Décode les lignes `WAFLLLM Z<lettres>` (base 52, voir mod/.../lua/Json.lua) d'un log de partie.

Usage : wafl_decode.py log... > log décodé (les lignes `WAFLLLM {json}` ou autres sont recopiées telles quelles).
Importable : wafllm_json(ligne) -> str JSON ou None.
"""
import sys

_ALPHA = {c: i for i, c in enumerate('ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz')}
TAG = 'WAFLLLM '


def decode_letters(letters):
    if len(letters) % 5:
        raise ValueError('longueur non multiple de 5')
    out = bytearray()
    for i in range(0, len(letters), 5):
        v = 0
        for c in letters[i:i + 5]:
            v = v * 52 + _ALPHA[c]
        out += bytes((v >> 16 & 255, v >> 8 & 255, v & 255))
    return out.rstrip(b'\0').decode('utf-8')


def wafllm_json(line):
    """JSON de la ligne (ancien `WAFLLLM {` ou nouveau `WAFLLLM Z`), None si ce n'est pas une ligne du mod."""
    i = line.find(TAG)
    if i < 0:
        return None
    payload = line[i + len(TAG):].strip()
    if payload.startswith('Z'):
        try:
            return decode_letters(payload[1:])
        except (KeyError, ValueError):
            return None
    return payload if payload.startswith('{') else None


if __name__ == '__main__':
    for path in sys.argv[1:]:
        with open(path, encoding='utf-8', errors='replace') as f:
            for line in f:
                j = wafllm_json(line)
                sys.stdout.write(line[:line.find(TAG)] + TAG + j + '\n' if j is not None and line.find(TAG) >= 0 else line)

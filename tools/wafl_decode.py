#!/usr/bin/env python3
"""Décode les lignes `WAFLLLM Z<lettres>` (base 52, voir mod/.../lua/Json.lua) d'un log de partie, et reconstruit les états des
paquets `WAFLLLM Y…` (complet / delta, LZ optionnel : même format et mêmes règles que bridge/src/packet.rs).

Usage : wafl_decode.py log... > log décodé (les lignes `WAFLLLM {json}` ou autres sont recopiées telles quelles).
Importable : wafllm_json(ligne) -> str JSON ou None.
"""
import json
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
    return bytes(out).rstrip(b'\0')


def lz_decode(b):
    out, i = bytearray(), 0
    while i < len(b):
        t = b[i]
        i += 1
        if t < 128:
            out += b[i:i + t + 1]
            i += t + 1
        else:
            off = b[i] * 256 + b[i + 1]
            i += 2
            if not 0 < off <= len(out):
                raise ValueError('décalage LZ hors tampon')
            for _ in range(t - 125):
                out.append(out[-off])
    return bytes(out)


def apply_patch(base, patch):
    if not isinstance(patch, dict):
        return patch
    if '~a' in patch:
        for k, v in patch.items():
            if k != '~a' and isinstance(base, list) and 0 < int(k) <= len(base):
                base[int(k) - 1] = apply_patch(base[int(k) - 1], v)
        return base
    if '~' not in patch:
        return patch
    base = base if isinstance(base, dict) else {}
    for k in patch['~']:
        base.pop(k, None)
    for k, v in patch.items():
        if k != '~':
            base[k] = apply_patch(base.get(k), v)
    return base


class Rebuilder:
    """Reconstruit l'état complet à partir des paquets Y (état courant = None tant qu'un trou n'est pas comblé)."""

    def __init__(self):
        self.state, self.seq = None, 0

    def handle(self, payload):
        a = _ALPHA
        seq = a[payload[2]] * 52 + a[payload[3]]
        body = decode_letters(payload[4:])
        if payload[1] == 'L':
            body = lz_decode(body)
        v = json.loads(body)
        if payload[0] == 'D':
            if self.state is None or seq != (self.seq + 1) % 2704:
                self.state = None
                return None
            self.state = apply_patch(self.state, v)
        else:
            self.state = v
        self.seq = seq
        out = dict(self.state)
        for key in ('armies', 'intel'):
            if isinstance(out.get(key), dict):
                out[key] = [x for _, x in sorted(out[key].items(), key=lambda kv: int(kv[0]))]
        out['k'] = 'state'
        return json.dumps(out, ensure_ascii=False, separators=(',', ':'))


_REBUILDER = Rebuilder()


def wafllm_json(line):
    """JSON de la ligne (ancien `WAFLLLM {` ou nouveau `WAFLLLM Z`), None si ce n'est pas une ligne du mod."""
    i = line.find(TAG)
    if i < 0:
        return None
    payload = line[i + len(TAG):].strip()
    if payload.startswith('Z'):
        try:
            return decode_letters(payload[1:]).decode('utf-8')
        except (KeyError, ValueError):
            return None
    if payload.startswith('Y'):
        try:
            return _REBUILDER.handle(payload[1:])
        except (KeyError, ValueError, IndexError):
            return None
    return payload if payload.startswith('{') else None


if __name__ == '__main__':
    for path in sys.argv[1:]:
        with open(path, encoding='utf-8', errors='replace') as f:
            for line in f:
                j = wafllm_json(line)
                sys.stdout.write(line[:line.find(TAG)] + TAG + j + '\n' if j is not None and line.find(TAG) >= 0 else line)

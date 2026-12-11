#!/usr/bin/env python3
"""Calibrage hors jeu des rapports de force (issue #66, étape 1 : aucune décision modifiée).

Rejoue un ou plusieurs logs de partie [WAFL] LLM Commander. Pour chaque relevé de puissance
(champ `power` de l'état, une mesure toutes les 15 s) il calcule les rapports de force
(effectifs, linéaire, quadratique, mélange par la confiance c, simulation d'Euler), puis compare leur
signe et leur rang au résultat observé : bilan des pertes en masse dans les 3 min suivantes
(compteur « kmass » : pertes d'un camp = masse tuée par l'autre).

Sans champ `power` (logs d'avant la 0.2.0), seule la base de comparaison « effectifs » est calculée
d'après les comptes d'unités de l'état.

Usage :
  python3 tools/power_calibrate.py ~/.faforever/logs/game_*.log [--fenetre 180] [--min-pertes 1000]
  python3 tools/power_calibrate.py --selftest
"""
import argparse
import importlib.util
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
TICKS = 10


def load_audit():
    spec = importlib.util.spec_from_file_location('wafl_audit', os.path.join(HERE, 'audit.py'))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


# ---------------------------------------------------------------- lois (même formules que LLMPower.lua)

def linear(c):
    return c['hp'] * c['dps'] / c['n'] if c['n'] > 0 else 0.0


def quadratic(c):
    return math.sqrt(max(c['hp'] * c['dps'], 0.0))


def scale(c, conf, floor=0.1):
    k = 1 / max(conf, floor)
    return {'n': c['n'] * k, 'hp': c['hp'] * k, 'dps': c['dps'] * k}


def ratios(a, b, conf):
    """{lin, quad, mix} avec a / b, ou None si un camp est vide."""
    if a['n'] <= 0 or b['n'] <= 0:
        return None
    la, lb, qa, qb = linear(a), linear(b), quadratic(a), quadratic(b)
    if min(la, lb, qa, qb) <= 0:
        return None
    w = min(max(conf, 0.0), 1.0)
    lin, quad = la / lb, qa / qb
    return {'lin': lin, 'quad': quad, 'mix': math.exp((1 - w) * math.log(lin) + w * math.log(quad)),
            'count': a['n'] / b['n']}


def euler(a, b, law, horizon=180.0, dt=1.0):
    """Simulation d'Euler d'un combat à outrance entre deux groupes (hp, dps, n).
    quad : tous les survivants tirent sur tout l'adversaire ; lin : les tireurs en surnombre
    n'ont pas de cible distincte (DPS efficace limité par le nombre de cibles).
    Renvoie (fraction de PV perdue par A, par B) sur `horizon` secondes."""
    ha, hb = a['hp'], b['hp']
    if ha <= 0 or hb <= 0:
        return None
    pa, pb = ha, hb
    t = 0.0
    while t < horizon and pa > 0 and pb > 0:
        fa, fb = pa / ha, pb / hb
        ea = a['dps'] * fa
        eb = b['dps'] * fb
        if law == 'lin':
            na, nb = a['n'] * fa, b['n'] * fb
            ea *= min(1.0, nb / max(na, 1e-9))
            eb *= min(1.0, na / max(nb, 1e-9))
        pa = max(pa - eb * dt, 0.0)
        pb = max(pb - ea * dt, 0.0)
        t += dt
    return 1 - pa / ha, 1 - pb / hb


def euler_ratio(a, b, conf):
    """Rapport « pertes de B / pertes de A » prédit, mélangé lin / quad par la confiance."""
    out = {}
    for law in ('lin', 'quad'):
        r = euler(a, b, law)
        if r is None:
            return None
        out[law] = math.log((r[1] + 0.05) / (r[0] + 0.05))
    w = min(max(conf, 0.0), 1.0)
    return math.exp((1 - w) * out['lin'] + w * out['quad'])


# ---------------------------------------------------------------- relevés

def team_key(g, ai):
    return tuple(sorted(g.team(ai)))


def samples(g, window, min_loss):
    """(tick, ai, prédicteurs {nom: ln rapport}, y) pour chaque relevé exploitable."""
    out = []
    seen = set()
    for tick, armies, intel in g.states:
        for t in intel:
            ai = t.get('army')
            key = (team_key(g, ai), tick)
            if key in seen:
                continue
            seen.add(key)
            t1 = tick + window * TICKS
            if t1 > g.last_tick:
                continue
            a, b = g.state_at(tick), g.state_at(t1)
            if not a or not b:
                continue
            team = set(g.team(ai))
            old = {x['i']: x.get('kmass', 0) for x in a[1]}
            def k(st, mine):
                return sum(max(0, x.get('kmass', 0) - old.get(x['i'], 0)) for x in st[1] if (x['i'] in team) == mine)
            ours, theirs = k(b, False), k(b, True)    # pertes de notre camp, de l'adversaire
            if ours + theirs < min_loss:
                continue
            y = math.log((theirs + 200) / (ours + 200))
            pred = predictors(t, armies, ai)
            if pred:
                out.append((tick, ai, pred, y))
    return out


def predictors(t, armies, ai):
    pw = t.get('power')
    pred = {}
    if not pw:
        # base « effectifs » d'après les comptes de l'état (logs d'avant la mesure de puissance)
        team = {x['i']: x for x in armies if 'allies' in x}
        mine = [x for x in armies if x['i'] == ai or x['i'] in (team.get(ai, {}).get('allies') or [])]
        own = sum(x.get('land', 0) + x.get('air', 0) + x.get('naval', 0) for x in mine)
        en = sum(e.get('land', 0) + e.get('air', 0) + e.get('naval', 0) + e.get('exp', 0) for e in t.get('enemies', []))
        if own > 0 and en > 0:
            pred['effectifs'] = math.log(own / en)
        return pred
    c = pw.get('c') or {}
    ws, rs = [], {n: [] for n in ('count', 'lin', 'quad', 'mix', 'euler', 'quad_vu')}
    for cls in ('sol', 'air'):
        a, b = pw['own'][cls], pw['en'][cls]
        if a['n'] <= 0 or b['n'] <= 0:
            continue
        conf = c.get(cls, 1.0)
        est = scale(b, conf)
        r = ratios(a, est, conf)
        rv = ratios(a, b, conf)
        if not r:
            continue
        w = a['hp'] + est['hp']
        ws.append(w)
        for n in ('count', 'lin', 'quad', 'mix'):
            rs[n].append(math.log(r[n]))
        rs['quad_vu'].append(math.log(rv['quad']))
        e = euler_ratio(a, est, conf)
        rs['euler'].append(math.log(e) if e else 0.0)
    if not ws:
        return pred
    for n, v in rs.items():
        if len(v) == len(ws):
            pred[n] = sum(x * w for x, w in zip(v, ws)) / sum(ws)
    return pred


# ---------------------------------------------------------------- statistiques

def ranks(v):
    order = sorted(range(len(v)), key=lambda i: v[i])
    r = [0.0] * len(v)
    i = 0
    while i < len(order):
        j = i
        while j + 1 < len(order) and v[order[j + 1]] == v[order[i]]:
            j += 1
        for k in range(i, j + 1):
            r[order[k]] = (i + j) / 2
        i = j + 1
    return r


def spearman(x, y):
    if len(x) < 3:
        return None
    rx, ry = ranks(x), ranks(y)
    mx, my = sum(rx) / len(rx), sum(ry) / len(ry)
    num = sum((a - mx) * (b - my) for a, b in zip(rx, ry))
    den = math.sqrt(sum((a - mx) ** 2 for a in rx) * sum((b - my) ** 2 for b in ry))
    return num / den if den else None


def report(rows):
    names = sorted({n for _, _, p, _ in rows for n in p})
    print(f'{len(rows)} fenêtres exploitables')
    print(f'{"prédicteur":<12}{"n":>5}{"rho":>8}{"signe juste":>13}')
    best = None
    for n in names:
        xs = [(p[n], y) for _, _, p, y in rows if n in p]
        rho = spearman([x for x, _ in xs], [y for _, y in xs])
        hit = sum(1 for x, y in xs if (x > 0) == (y > 0)) / len(xs)
        print(f'{n:<12}{len(xs):>5}{(f"{rho:+.2f}" if rho is not None else "  n/a"):>8}{hit:>12.0%}')
        if rho is not None and n != 'effectifs' and n != 'count' and (best is None or rho > best[1]):
            best = (n, rho)
    if best:
        print(f'Meilleur rang : {best[0]} (rho {best[1]:+.2f}). À confirmer sur 2-3 parties avant tout changement de décision.')


def selftest():
    sym = {'n': 10, 'hp': 2000, 'dps': 200}
    r = euler(sym, sym, 'quad')
    assert abs(r[0] - r[1]) < 1e-9, r
    big = {'n': 10, 'hp': 4000, 'dps': 400}
    small = {'n': 40, 'hp': 4000, 'dps': 400}      # même PV et DPS totaux, 4x plus d'unités
    q = euler(big, small, 'quad')
    l = euler(big, small, 'lin')
    assert q[0] == q[1] or abs(q[0] - q[1]) < 1e-9     # quadratique : seuls les totaux comptent
    assert l[0] < l[1], l                          # linéaire : le surnombre (40 contre 10) gaspille du DPS, le groupe de 10 gagne
    assert ratios(big, small, 1.0)['count'] == 0.25
    assert euler_ratio(big, small, 1.0) is not None
    ws = ranks([3, 1, 2, 2])
    assert ws == [3.0, 0.0, 1.5, 1.5], ws
    assert abs(spearman([1, 2, 3, 4], [10, 20, 30, 40]) - 1) < 1e-9
    assert abs(spearman([1, 2, 3, 4], [4, 3, 2, 1]) + 1) < 1e-9
    pw = {'c': {'sol': 0.5, 'air': 1.0},
          'own': {'sol': {'n': 10, 'hp': 2000, 'dps': 200}, 'air': {'n': 0, 'hp': 0, 'dps': 0}},
          'en': {'sol': {'n': 10, 'hp': 1000, 'dps': 100}, 'air': {'n': 0, 'hp': 0, 'dps': 0}}}
    pr = predictors({'power': pw}, [], 1)
    assert pr['mix'] > 0 and pr['euler'] > 0, pr
    print('OK')


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('logs', nargs='*')
    ap.add_argument('--fenetre', type=int, default=180, help='secondes de pertes mesurées après le relevé')
    ap.add_argument('--min-pertes', type=int, default=1000, help='masse échangée minimale pour garder la fenêtre')
    ap.add_argument('--selftest', action='store_true')
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if not a.logs:
        ap.error('donner au moins un log de partie')
    audit = load_audit()
    rows = []
    for p in a.logs:
        g = audit.Game(p)
        s = samples(g, a.fenetre, a.min_pertes)
        has = sum(1 for _, _, pr, _ in s if 'mix' in pr)
        print(f'{os.path.basename(p)} : {len(g.states)} relevés, {len(s)} fenêtres, dont {has} avec puissance')
        rows += s
    if not rows:
        print('Aucune fenêtre exploitable.')
        return 1
    report(rows)
    return 0


if __name__ == '__main__':
    sys.exit(main())

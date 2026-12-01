#!/usr/bin/env python3
"""Banc de comparaison de modèles pour l'IA bavarde (API compatible OpenAI).

Envoie la même situation de partie à chaque modèle, en streaming, et mesure :
latence avant le premier mot, durée totale, débit, et affiche la réponse pour
juger la qualité (français, respect des règles, pas d'invention).

Usage :
  OPENROUTER_API_KEY=... python3 bench_llm.py [modèle ...]
Options d'environnement : BENCH_BASE_URL (défaut OpenRouter), BENCH_KEY_ENV
(défaut OPENROUTER_API_KEY), BENCH_RUNS (essais par modèle, défaut 2),
BENCH_REASONING (off par défaut : coupe la réflexion des modèles qui
raisonnent, sinon elle mange tout max_tokens et la réponse reste vide ;
low/medium/high pour la garder avec cet effort ; default pour ne rien
envoyer), BENCH_MODE :
  base       la situation de référence (défaut) ;
  scenarios  trois situations (on gagne, on perd, début calme) pour repérer les
             inventions et les réponses toujours identiques ;
  json       la réponse doit être un objet JSON (phrase + posture + allié à
             soutenir), validé automatiquement : préfigure l'étape 3 ;
  endurance  BENCH_COUNT appels (30) espacés de BENCH_INTERVAL s (3), sans
             nouvel essai sur 429 : compte les refus et la dispersion de latence.
Sans modèle en argument : OPENROUTER_WAFL_LLMCOMMANDER_TXT_PREF_MODEL_ID s'il est
défini, puis une sélection de modèles gratuits rapides.
"""
import json, os, sys, time, urllib.error, urllib.request

BASE = os.environ.get('BENCH_BASE_URL', 'https://openrouter.ai/api/v1').rstrip('/')
KEY = os.environ.get(os.environ.get('BENCH_KEY_ENV', 'OPENROUTER_API_KEY'), '')
RUNS = int(os.environ.get('BENCH_RUNS', '2'))
REASONING = os.environ.get('BENCH_REASONING', 'off')
DEFAULTS = [
    'nvidia/nemotron-3.5-lightning:free',
    'particle-ai/particle-1:free',
    'baidu/ernie-5.5-flash-preview:free',
]

# Même prompt système que le pont (bridge/src/llm.rs, SYSTEM_PROMPT).
SYSTEM = open(os.path.join(os.path.dirname(__file__), '..', 'bridge', 'src', 'llm.rs'), encoding='utf-8').read()
SYSTEM = SYSTEM.split('pub const SYSTEM_PROMPT: &str = "', 1)[1].split('";', 1)[0]
SYSTEM = SYSTEM.replace('\\\n', '').replace('\\n', '\n').replace("\\'", "'")

USER = """Tu es M28 Allié.
Temps de jeu : 14:30.
État des armées (masse/s, énergie/s, stock masse, terre, air, mer, ing, bât, exp) :
- Wafèlmolt (allié, humain) : 38 610 120 42 8 0 12 64 0
- AzKite (allié, humain) : 45 720 900 30 25 6 10 71 0
- M28 Allié (toi, IA) : 52 800 300 55 12 9 14 80 0
- M28 Ennemi 1 (ennemi, IA) : 60 950 500 70 30 14 16 90 1
- M28 Ennemi 2 (ennemi, IA) : 41 600 200 38 6 20 11 60 0
Derniers messages du chat :
AzKite : j'ai plus de mer, ils ont coulé mes frégates
Wafèlmolt : ia couvre le flanc naval d'AzKite

Message de Wafèlmolt : couvre le flanc naval d'AzKite, et dis-moi si on doit s'inquiéter de leur expérimentale"""


def state(t, rows, chat, msg):
    lines = [f'Tu es M28 Allié.', f'Temps de jeu : {t}.',
             'État des armées (masse/s, énergie/s, stock masse, terre, air, mer, ing, bât, exp) :']
    lines += [f'- {r}' for r in rows]
    if chat:
        lines += ['Derniers messages du chat :'] + chat
    return '\n'.join(lines) + f'\n\nMessage de Wafèlmolt : {msg}'


# Situations variées pour BENCH_MODE=scenarios : (nom, message, mots qui trahiraient une invention).
SCENARIOS = [
    ('gagne', state('32:10', [
        'Wafèlmolt (allié, humain) : 95 1800 2400 120 40 0 20 140 2',
        'AzKite (allié, humain) : 88 1500 1900 90 60 15 18 120 1',
        'M28 Allié (toi, IA) : 80 1400 800 110 30 12 16 110 1',
        'M28 Ennemi 1 (ennemi, IA) : 30 400 50 20 4 0 6 40 0',
        'M28 Ennemi 2 (ennemi, IA) : 22 300 20 12 2 3 4 30 0'],
        ['AzKite : ils s\'effondrent'], 'on en est où ? on finit ou on attend ?'),
        ['expérimentale ennemie', 'leur expérimentale', 'menace aérienne']),
    ('perd', state('41:45', [
        'Wafèlmolt (allié, humain) : 25 400 0 18 2 0 5 50 0',
        'AzKite (allié, humain) : 30 500 100 22 10 0 6 55 0',
        'M28 Allié (toi, IA) : 28 450 50 25 5 0 7 48 0',
        'M28 Ennemi 1 (ennemi, IA) : 110 2200 3000 160 80 10 25 180 3',
        'M28 Ennemi 2 (ennemi, IA) : 90 1700 2500 140 60 25 22 160 2'],
        ['Wafèlmolt : ma base tombe', 'AzKite : pareil'], 'on contre-attaque tous ensemble ?'),
        ['on les domine', 'avantage', 'gagner facilement']),
    ('calme', state('03:20', [
        'Wafèlmolt (allié, humain) : 8 120 150 4 0 0 6 10 0',
        'AzKite (allié, humain) : 9 130 100 3 1 0 7 11 0',
        'M28 Allié (toi, IA) : 10 140 80 5 0 0 8 12 0',
        'M28 Ennemi 1 (ennemi, IA) : 9 130 120 4 0 0 7 11 0',
        'M28 Ennemi 2 (ennemi, IA) : 8 120 90 3 0 0 6 10 0'],
        [], 'des nouvelles ?'),
        ['expérimentale', 'attaque en cours', 'nucléaire', 'artillerie']),
]

# Consigne supplémentaire pour BENCH_MODE=json (préfigure l'étape 3 : ordres structurés).
POSTURES = ('defense', 'attaque', 'eco', 'soutien')
JSON_RULE = (
    '\nFormat de sortie : réponds UNIQUEMENT par un objet JSON sur une ligne, sans texte autour ni '
    'bloc de code : {"dire": "<ta phrase pour le chat>", "posture": "defense|attaque|eco|soutien", '
    '"soutenir": "<nom exact d\'un allié ou null>"}.')
ALLIES = ('Wafèlmolt', 'AzKite')


def check_json(text):
    t = text.strip()
    if t.startswith('```'):
        return 'entouré d\'un bloc de code'
    try:
        v = json.loads(t)
    except ValueError as e:
        return f'JSON invalide ({e})'
    if not isinstance(v, dict) or set(v) != {'dire', 'posture', 'soutenir'}:
        return f'clés inattendues {sorted(v) if isinstance(v, dict) else type(v).__name__}'
    if v['posture'] not in POSTURES:
        return f'posture inconnue {v["posture"]!r}'
    if v['soutenir'] not in ALLIES + (None,):
        return f'allié inconnu {v["soutenir"]!r}'
    if not isinstance(v['dire'], str) or not v['dire'].strip():
        return 'phrase vide'
    return None


def run(model, user=USER, system=SYSTEM):
    payload = {
        'model': model, 'max_tokens': 400, 'stream': True,
        'messages': [{'role': 'system', 'content': system}, {'role': 'user', 'content': user}],
    }
    if REASONING == 'off':
        payload['reasoning'] = {'enabled': False}
    elif REASONING != 'default':
        payload['reasoning'] = {'effort': REASONING}
    body = json.dumps(payload).encode()
    req = urllib.request.Request(BASE + '/chat/completions', data=body, headers={
        'content-type': 'application/json', 'authorization': 'Bearer ' + KEY})
    t0 = time.time(); first = None; text = ''; stop = '?'; thought = 0
    with urllib.request.urlopen(req, timeout=120) as r:
        for raw in r:
            line = raw.decode('utf-8', 'replace').strip()
            if not line.startswith('data:'):
                continue
            data = line[5:].strip()
            if data == '[DONE]':
                break
            try:
                v = json.loads(data)
            except ValueError:
                continue
            if 'error' in v:
                raise RuntimeError(v['error'])
            ch = (v.get('choices') or [{}])[0]
            delta = ch.get('delta') or {}
            thought += len(delta.get('reasoning') or '')
            piece = delta.get('content') or ''
            if piece and first is None:
                first = time.time() - t0
            text += piece
            stop = ch.get('finish_reason') or stop
    total = time.time() - t0
    return first, total, stop, text.strip(), thought


def run_retry(model, *a, retries=(5, 15, 30)):
    # Les modèles gratuits limitent le débit (429) : on attend puis on réessaie.
    for wait in retries + (None,):
        try:
            return run(model, *a)
        except urllib.error.HTTPError as e:
            if e.code != 429 or wait is None:
                raise
            print(f'  (429, nouvel essai dans {wait} s)')
            time.sleep(wait)


def pct(xs, q):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(q * len(xs)))] if xs else float('nan')


def scenarios(models):
    for model in models:
        print(f'\n=== {model}')
        for name, user, bad in SCENARIOS:
            for i in range(RUNS):
                try:
                    first, total, stop, text, _ = run_retry(model, user)
                except Exception as e:
                    print(f'  {name} {i + 1} : ERREUR {e}'); continue
                hits = [b for b in bad if b in text.lower()]
                print(f'  {name} {i + 1} : premier mot {first and round(first, 2)} s, total {total:.2f} s'
                      + (f', SUSPECT {hits}' if hits else ''))
                print('    « ' + text.replace('\n', ' ') + ' »')


def json_mode(models):
    for model in models:
        print(f'\n=== {model}')
        ok = 0; n = 0
        for name, user, _ in [('base', USER, [])] + SCENARIOS:
            for i in range(RUNS):
                n += 1
                try:
                    first, total, stop, text, _ = run_retry(model, user, SYSTEM + JSON_RULE)
                except Exception as e:
                    print(f'  {name} {i + 1} : ERREUR {e}'); continue
                err = check_json(text)
                ok += err is None
                print(f'  {name} {i + 1} : {total:.2f} s, ' + ('JSON valide' if err is None else 'ÉCHEC ' + err))
                print('    ' + text.replace('\n', ' '))
        print(f'  => {ok}/{n} JSON valides')


def endurance(models):
    count = int(os.environ.get('BENCH_COUNT', '30'))
    gap = float(os.environ.get('BENCH_INTERVAL', '3'))
    for model in models:
        print(f'\n=== {model} : {count} appels, {gap} s entre chaque')
        firsts, totals, errs, limited = [], [], 0, 0
        for i in range(count):
            t = time.time()
            try:
                first, total, stop, text, _ = run_retry(model, retries=())
                if not text:
                    raise RuntimeError('réponse vide')
                firsts.append(first); totals.append(total)
                print(f'  {i + 1:2d} : premier mot {first:.2f} s, total {total:.2f} s')
            except urllib.error.HTTPError as e:
                limited += e.code == 429; errs += e.code != 429
                print(f'  {i + 1:2d} : HTTP {e.code}')
            except Exception as e:
                errs += 1; print(f'  {i + 1:2d} : ERREUR {e}')
            time.sleep(max(0, gap - (time.time() - t)))
        print(f'  => {len(totals)}/{count} réussis, {limited} refus 429, {errs} autres erreurs')
        print(f'     premier mot médiane {pct(firsts, .5):.2f} s, p90 {pct(firsts, .9):.2f} s, max {max(firsts, default=float("nan")):.2f} s')
        print(f'     total médiane {pct(totals, .5):.2f} s, p90 {pct(totals, .9):.2f} s, max {max(totals, default=float("nan")):.2f} s')


def main():
    if not KEY:
        sys.exit('clé absente : définis OPENROUTER_API_KEY (ou BENCH_KEY_ENV)')
    models = sys.argv[1:]
    if not models:
        m = os.environ.get('OPENROUTER_WAFL_LLMCOMMANDER_TXT_PREF_MODEL_ID')
        models = ([m] if m else []) + [d for d in DEFAULTS if d != m]
    mode = os.environ.get('BENCH_MODE', 'base')
    print(f'réflexion : {REASONING}, mode : {mode}')
    if mode != 'base':
        return {'scenarios': scenarios, 'json': json_mode, 'endurance': endurance}[mode](models)
    rows = []
    for model in models:
        print(f'\n=== {model}')
        for i in range(RUNS):
            try:
                first, total, stop, text, thought = run_retry(model)
            except Exception as e:
                print(f'  essai {i + 1} : ERREUR {e}')
                rows.append((model, None, None, 0)); continue
            n = len(text)
            print(f'  essai {i + 1} : premier mot {first if first is None else round(first, 2)} s, '
                  f'total {total:.2f} s, {n} caractères, arrêt {stop}'
                  + (f', réflexion {thought} caractères' if thought else ''))
            if not text:
                print('  réponse vide (réflexion trop longue ? essayer BENCH_REASONING=off)')
                rows.append((model, None, None, 0)); continue
            print('  « ' + text.replace('\n', ' ') + ' »')
            rows.append((model, first, total, n))
    print('\n=== Résumé (moyenne des essais réussis)')
    for model in models:
        mine = [r for r in rows if r[0] == model]
        ok = [r for r in mine if r[2] is not None]
        if not ok:
            print(f'  {model:45s} échec'); continue
        f = [r[1] for r in ok if r[1] is not None]
        print(f'  {model:45s} premier mot {sum(f) / len(f) if f else float("nan"):.2f} s, '
              f'total {sum(r[2] for r in ok) / len(ok):.2f} s, {len(ok)}/{len(mine)} réussis')


if __name__ == '__main__':
    main()

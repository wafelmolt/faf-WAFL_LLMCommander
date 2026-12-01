#!/usr/bin/env python3
"""Banc de comparaison de modèles pour l'IA bavarde (API compatible OpenAI).

Envoie la même situation de partie à chaque modèle, en streaming, et mesure :
latence avant le premier mot, durée totale, débit, et affiche la réponse pour
juger la qualité (français, respect des règles, pas d'invention).

Usage :
  OPENROUTER_API_KEY=... python3 bench_llm.py [modèle ...]
Options d'environnement : BENCH_BASE_URL (défaut OpenRouter), BENCH_KEY_ENV
(défaut OPENROUTER_API_KEY), BENCH_RUNS (essais par modèle, défaut 2).
Sans modèle en argument : OPENROUTER_WAFL_LLMCOMMANDER_TXT_MODEL_ID s'il est
défini, puis une sélection de modèles gratuits rapides.
"""
import json, os, sys, time, urllib.request

BASE = os.environ.get('BENCH_BASE_URL', 'https://openrouter.ai/api/v1').rstrip('/')
KEY = os.environ.get(os.environ.get('BENCH_KEY_ENV', 'OPENROUTER_API_KEY'), '')
RUNS = int(os.environ.get('BENCH_RUNS', '2'))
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
- Thibaud (allié, humain) : 38 610 120 42 8 0 12 64 0
- AzKite (allié, humain) : 45 720 900 30 25 6 10 71 0
- M28 Allié (toi, IA) : 52 800 300 55 12 9 14 80 0
- M28 Ennemi 1 (ennemi, IA) : 60 950 500 70 30 14 16 90 1
- M28 Ennemi 2 (ennemi, IA) : 41 600 200 38 6 20 11 60 0
Derniers messages du chat :
AzKite : j'ai plus de mer, ils ont coulé mes frégates
Thibaud : ia couvre le flanc naval d'AzKite

Message de Thibaud : couvre le flanc naval d'AzKite, et dis-moi si on doit s'inquiéter de leur expérimentale"""


def run(model):
    body = json.dumps({
        'model': model, 'max_tokens': 400, 'stream': True,
        'messages': [{'role': 'system', 'content': SYSTEM}, {'role': 'user', 'content': USER}],
    }).encode()
    req = urllib.request.Request(BASE + '/chat/completions', data=body, headers={
        'content-type': 'application/json', 'authorization': 'Bearer ' + KEY})
    t0 = time.time(); first = None; text = ''; stop = '?'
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
            piece = (ch.get('delta') or {}).get('content') or ''
            if piece and first is None:
                first = time.time() - t0
            text += piece
            stop = ch.get('finish_reason') or stop
    total = time.time() - t0
    return first, total, stop, text.strip()


def main():
    if not KEY:
        sys.exit('clé absente : définis OPENROUTER_API_KEY (ou BENCH_KEY_ENV)')
    models = sys.argv[1:]
    if not models:
        m = os.environ.get('OPENROUTER_WAFL_LLMCOMMANDER_TXT_MODEL_ID')
        models = ([m] if m else []) + [d for d in DEFAULTS if d != m]
    rows = []
    for model in models:
        print(f'\n=== {model}')
        for i in range(RUNS):
            try:
                first, total, stop, text = run(model)
            except Exception as e:
                print(f'  essai {i + 1} : ERREUR {e}')
                rows.append((model, None, None, 0)); continue
            n = len(text)
            print(f'  essai {i + 1} : premier mot {first if first is None else round(first, 2)} s, '
                  f'total {total:.2f} s, {n} caractères, arrêt {stop}')
            print('  « ' + text.replace('\n', ' ') + ' »')
            rows.append((model, first, total, n))
    print('\n=== Résumé (moyenne des essais réussis)')
    for model in models:
        ok = [r for r in rows if r[0] == model and r[2] is not None]
        if not ok:
            print(f'  {model:45s} échec'); continue
        f = [r[1] for r in ok if r[1] is not None]
        print(f'  {model:45s} premier mot {sum(f) / len(f) if f else float("nan"):.2f} s, '
              f'total {sum(r[2] for r in ok) / len(ok):.2f} s')


if __name__ == '__main__':
    main()

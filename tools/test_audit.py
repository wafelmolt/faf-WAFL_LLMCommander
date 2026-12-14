#!/usr/bin/env python3
"""Test hors jeu de tools/audit.py sur un log synthétique (0.3) : modèle par IA, erreurs HTTP par modèle,
allies d'une armée morte, replis terre/air/général, garde éco, cibles virtuelles. Aucun log réel.

Usage : python3 tools/test_audit.py   (XML validé contre tools/audit-1.1.xsd si xmllint est installé)
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
NS = '{urn:wafl:llmcommander:audit:1}'


def state(tick, dead_ai=False):
    # armée 2 morte en fin de partie : le sim n'envoie plus ni allies ni llm (`if s.dead then return s end`)
    arm = [{'i': 1, 'nick': 'Humain', 'human': True, 'allies': [3], 'kmass': 0},
           {'i': 2, 'nick': 'IA2 (AI: Gong Adaptive)', 'allies': [4], 'llm': 'google/gemini-3.5-flash-lite', 'kmass': tick},
           {'i': 3, 'nick': 'IA3', 'allies': [1], 'llm': 'x/y', 'kmass': 0},
           {'i': 4, 'nick': 'IA4 (AI: Gong Adaptive)', 'allies': [2], 'llm': 'anthropic/claude-haiku-5-5', 'kmass': 0}]
    if dead_ai:
        arm[1] = {'i': 2, 'nick': arm[1]['nick'], 'dead': True}
    return {'k': 'state', 'tick': tick, 'armies': arm,
            'intel': [{'army': 2, 'enemies': [], 'zones': [], 'near': []}, {'army': 4, 'enemies': [], 'zones': [], 'near': []}]}


def lever(tick, army, typ, arg, ok=True, why=''):
    return {'k': 'lever', 'tick': tick, 'army': army, 'type': typ, 'arg': arg, 'ok': ok, 'why': why}


GAME = [state(100), state(3000), state(6000, dead_ai=True),
        lever(1000, 4, 'retreat', 'start'), lever(1100, 4, 'posture', 'TURTLE'), lever(1100, 4, 'eco', 'guard'),
        lever(2000, 4, 'retreat', 'end', why='fin'), lever(2100, 2, 'retreat', 'start', ok=False, why='centre ou base inconnus')]

BRIDGE = """[WAFL] pont LLM v0.3.0 — auteur Wafèlmolt
=== lancement du pont ===
[pont] === partie : /x/game_999.log ===
[llm] IA2 (AI: Gong Adaptive) [Gemini 3.5 Flash-Lite] réfléchit…
[llm] erreur : HTTP 400 : Reasoning is mandatory for this endpoint and cannot be disabled.
[llm] fini (error) : premier texte - ms, total 300 ms
[llm] IA2 (AI: Gong Adaptive) [Gemini 3.5 Flash-Lite] réfléchit… (alerte automatique)
[llm] erreur : HTTP 400 : Reasoning is mandatory for this endpoint and cannot be disabled.
[llm] fini (error) : premier texte - ms, total 310 ms
[llm] IA4 (AI: Gong Adaptive) [Haiku 5.5] réfléchit…
[llm] serveur occupé (HTTP 429), nouvel essai dans 2000 ms
[llm] fini (tool_calls) : premier texte 900 ms, total 1500 ms, fournisseur Claude Platform on AWS / anthropic/claude-haiku-5.5
[llm] IA4 (AI: Gong Adaptive) [Haiku 5.5] réfléchit… (point stratégique)
[llm] IA2 (AI: Gong Adaptive) [Gemini 3.5 Flash-Lite] réfléchit… (point stratégique)
[llm] fini (tool_calls) : premier texte 600 ms, total 700 ms, fournisseur Google / google/gemini-3.5-flash-lite
[llm] fini (tool_calls) : premier texte 3000 ms, total 3100 ms, fournisseur Claude Platform on AWS / anthropic/claude-haiku-5.5
[appel] IA4 (AI: Gong Adaptive) [Haiku 5.5] demande t=120 in=5121 out=80 cout=0.000912
[appel] IA2 (AI: Gong Adaptive) [Gemini 3.5 Flash-Lite] point t=300 in=6372 out=40 cout=?
[repli] IA4 (AI: Gong Adaptive) groupe Z3 en déficit : R 0.70 < seuil 1.00 (sortie 1.30), 12 unités contre ≈ 25 estimées
[repli] IA4 (AI: Gong Adaptive) groupe Z3 : repli (LLM), R 0.70 < 1.00, sortie à 1.30, plafond 300 s, centre (10, 20) rayon 30
[repli] IA4 (AI: Gong Adaptive) groupe Z3 : fin (force reconstituée)
[repli] IA4 (AI: Gong Adaptive) groupe aérien CHASSE-Z1 en déficit : R 0.50 < seuil 1.00 (sortie 1.30), 6 unités contre ≈ 9 anti-air estimés
[repli] IA4 (AI: Gong Adaptive) groupe CHASSE-Z1 : repli (sans LLM), R 0.50 < 1.00, sortie à 1.30, plafond 200 s, centre (1, 2) rayon 50
[repli] IA4 (AI: Gong Adaptive) groupe aérien CHASSE-Z1 : fin (groupe disparu)
[repli] IA4 (AI: Gong Adaptive) repli général (sans LLM) : 55 % des unités en déficit, seuil d'entrée 45 %, de sortie 30 %
[repli] IA4 (AI: Gong Adaptive) repli général : fin (forces reconstituées)
[repli] IA4 (AI: Gong Adaptive) groupe Z3 formé : 12 unités (10, 20)
[repli] IA4 (AI: Gong Adaptive) groupe aérien CHASSE-Z1 fusion : 8 unités (1, 2), 2 unités absorbées
[repli] t=1234 IA4 (AI: Gong Adaptive) groupe Z3 disparu : 9 unités (10, 20), successeur Z4
[repli] t=1300 IA4 (AI: Gong Adaptive) groupe aérien FRAPPE-C disparu : 5 unités (3, 4), sans successeur
[vue] IA4 (AI: Gong Adaptive) → frapper le blob 7 : refusé (blob 7 absent du dernier relevé d'équipe (disparu ou plus vu) ; à la place : zone SE (3 mobile(s) vus : terre 3, air 0, mer 0))
[vue] IA4 (AI: Gong Adaptive) éclairage de la zone E : part vue de l'air 20 % < seuil 45 %
[vue] IA4 (AI: Gong Adaptive) éclairage de la zone E : fin (part vue rétablie)
[cible] équipe 1 cible 7 Blob (433, 65) valeur 72312 : Confirmed
[cible] équipe 1 cible 7 Blob (433, 65) valeur 72312 : Destroyed
=== arrêt du pont ===
"""


def main():
    d = tempfile.mkdtemp()
    try:
        game, bridge, out = (os.path.join(d, n) for n in ('game_999.log', 'bridge.log', 'audit.xml'))
        with open(game, 'w', encoding='utf-8') as f:
            for v in GAME:
                f.write('INFO: WAFLLLM ' + json.dumps(v) + '\n')
        with open(bridge, 'w', encoding='utf-8') as f:
            f.write(BRIDGE)
        subprocess.run([sys.executable, os.path.join(HERE, 'audit.py'), game, '--bridge', bridge, '-o', out], check=True)
        if shutil.which('xmllint'):
            subprocess.run(['xmllint', '--noout', '--schema', os.path.join(HERE, 'audit-1.1.xsd'), out], check=True)
        r = ET.parse(out).getroot()
        arm = {a.get('i'): a for a in r.iter(NS + 'armee')}
        assert arm['2'].get('allies') == '4' and arm['4'].get('allies') == '2', 'allies de l\'armée morte perdus'
        assert arm['2'].get('modele') == 'Gemini 3.5 Flash-Lite' and arm['4'].get('modele') == 'Haiku 5.5', arm['2'].attrib
        mods = {m.get('nom'): m for m in r.iter(NS + 'modele')}
        g = mods['Gemini 3.5 Flash-Lite']
        assert (g.get('appels'), g.get('reussites'), g.get('erreursHttp')) == ('3', '1', '2'), g.attrib
        assert g.get('fournisseur') == 'Google', g.attrib   # pas de fournisseur d'un autre modèle
        assert g.find(NS + 'erreur').get('code') == '400' and g.find(NS + 'erreur').get('n') == '2'
        h = mods['Haiku 5.5']
        assert (h.get('appels'), h.get('reussites'), h.get('erreursHttp'), h.get('fournisseur')) == ('2', '2', '0', 'Claude Platform on AWS'), h.attrib   # fini chevauchés : pas de réussite > appels
        sp = list(r.iter(NS + 'coutAppel'))
        assert [(x.get('modele'), x.get('type'), x.get('t'), x.get('entree'), x.get('cout')) for x in sp] == [
            ('Haiku 5.5', 'demande', '120', '5121', '0.000912'), ('Gemini 3.5 Flash-Lite', 'point', '300', '6372', None)], [x.attrib for x in sp]
        bil = {b.get('nature'): b for b in r.iter(NS + 'bilan')}
        assert (bil['terre'].get('entrees'), bil['terre'].get('ordres'), bil['terre'].get('viaLLM'), bil['terre'].get('finForce')) == ('1', '1', '1', '1')
        assert (bil['air'].get('entrees'), bil['air'].get('sansLLM'), bil['air'].get('finDisparu')) == ('1', '1', '1')
        assert bil['general'].get('ordres') == '1' and bil['general'].get('finForce') == '1', bil['general'].attrib
        rp = r.find(NS + 'replis')
        assert (rp.get('retreatOk'), rp.get('retreatRefuse'), rp.get('ecoGuard'), rp.get('turtle')) == ('1', '1', '1', '1'), rp.attrib
        ev = {(e.get('evt'), e.get('nature')): e for e in r.iter(NS + 'evenement')}
        assert ev[('formation', 'terre')].get('n') == '12' and ev[('disparition', 'terre')].get('n') == '9', ev.keys()
        assert ev[('disparition', 'terre')].get('s') == '1234' and ev[('disparition', 'terre')].get('raison') == 'successeur Z4'
        assert ev[('disparition', 'air')].get('raison') == 'sans successeur', ev[('disparition', 'air')].attrib
        assert ev[('fusion', 'air')].get('raison') == '2 unités absorbées' and ev[('fusion', 'air')].get('groupe') == 'CHASSE-Z1'
        codes = {c.get('code') for c in r.iter(NS + 'constat')}
        assert {'erreurs_http', 'repli_bilan', 'repli_groupe_perdu', 'repli_refuse_par_le_jeu', 'cibles_virtuelles', 'cibles_perimees'} <= codes, codes
        ci = r.find(NS + 'cibles')
        assert ci.get('changements') == '2' and ci.find(NS + 'cible').get('etat') == 'Destroyed'
        print('audit: OK')
    finally:
        shutil.rmtree(d)


if __name__ == '__main__':
    main()

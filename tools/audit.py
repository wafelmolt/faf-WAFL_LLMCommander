#!/usr/bin/env python3
"""Audit qualité d'une partie [WAFL] LLM Commander, sans appel au LLM.

Croise le log du jeu (lignes WAFLLLM, relevés « Session time / Game time / Heap ») et, si on
le donne, le journal du pont (~/.local/state/wafl-llm/bridge.log). Sortie XML par défaut,
conforme à tools/audit-1.1.xsd ; --format text pour un résumé lisible.

Usage :
  python3 tools/audit.py ~/.faforever/logs/game_28209120.log \\
      --bridge ~/.local/state/wafl-llm/bridge.log -o audit-28209120.xml

Le journal du pont s'allonge de partie en partie : seule la section de la partie auditée est lue.
Pour n'envoyer que cette portion : --bridge-out bridge-28209120.log (écrit l'extrait).
"""
import argparse
import datetime
import json
import os
import re
import statistics
import sys
import xml.etree.ElementTree as ET

from wafl_decode import wafllm_json

SCHEMA_VERSION = '1.1'
NS = 'urn:wafl:llmcommander:audit:1'
TICKS = 10                      # ticks de simulation par seconde de jeu
REPLY_WINDOW = 30 * TICKS       # délai max pour compter une réponse à un joueur
GIFT_WINDOW = 15 * TICKS        # un don annoncé doit partir dans ce délai
LOSS_WINDOW = 180 * TICKS       # fenêtre de mesure des pertes autour d'un ordre
GAP_MIN = 480 * TICKS           # 8 min sans ordre appliqué = creux
WEAK_ZONE = 1                   # frappe vers une zone où l'on voit au plus 1 ennemi mobile
THREAT_MIN = 8                  # ennemis mobiles près d'une base = menace (comme le pont)
CATS = ('land', 'air', 'naval', 'exp', 'eng', 'struct')
CAT_FR = {'land': 'terre', 'air': 'air', 'naval': 'mer', 'exp': 'exp', 'eng': 'ing', 'struct': 'bât'}
# mot cité par l'IA → catégorie de l'état
WORD_CAT = {
    'terre': 'land', 'chars': 'land', 'char': 'land', 'unités terrestres': 'land', 'terrestres': 'land',
    'air': 'air', 'avions': 'air', 'aériens': 'air', 'aviation': 'air',
    'mer': 'naval', 'navires': 'naval', 'bateaux': 'naval', 'naval': 'naval', 'navals': 'naval',
    'exp': 'exp', 'expérimentales': 'exp', 'expérimentaux': 'exp',
    'ing': 'eng', 'ingénieurs': 'eng', 'bât': 'struct', 'bâtiments': 'struct',
}
# annonce d'un don, à la première personne (« je t'envoie », « je lui donne », « je renvoie »)
GIFT = re.compile(r"\b(je |j')(te |t'|lui |vous |leur )?(r?envoi|r?envoie|donne|transf|verse)\w*"
                  r"[^.:;]{0,30}?(masse|énergie|energie|recherche|ressource)", re.I)
# l'IA dit faire (ou propose de faire) une action qu'elle n'a pas
MISSING_LEVERS = [
    (re.compile(r"\b(je me replie|je recule|repliez|je rentre à la base)", re.I), 'repli'),
    (re.compile(r"\b(je construis|je bâtis|je pose|je vais construire)", re.I), 'construction'),
]
# phrase niée ou qui dit franchement que l'IA ne peut pas : pas une promesse
NEGATION = re.compile(r"\b(ne|n')\s*(\w+\s+){0,2}(pas|plus|jamais)\b|impossible|pas de levier", re.I)
SENTENCE = re.compile(r'(?<=[.!?;])\s+')
ADDRESS = ('!ia', '@ia', 'ia,', 'ia:', 'ia ', '!ai', '@ai', 'ai,', 'ai:', 'ai ')
META = re.compile(r"demande (?:claire|explicite)|explicitement|sans (?:approbation|demande claire)|phrase de contexte|"
                  r"\b\w+ (?:demande|signale|m'autorise|me propose)\b.{0,60}\b(?:donc|:)", re.I)
ENGLISH = re.compile(r"\b(?:the|you|your|I|we|can't|cannot|units?|base)\b")
FRENCH = re.compile(r"[éèàùçê]|\b(je|tu|le|la|les|de|des|en|et|on|nous|ton|ta|zone)\b", re.I)


def hms(s):
    h, m, sec = (int(x) for x in s.split(':'))
    return h * 3600 + m * 60 + sec


def mb(s):
    s = s.strip()
    n = float(s[:-1])
    return n * 1024 if s.endswith('G') else n if s.endswith('M') else n / 1024


def clock(tick):
    s = int(tick) // TICKS
    return f'{s // 3600}:{s % 3600 // 60:02d}:{s % 60:02d}'


class Game:
    def __init__(self, path):
        self.path = path
        self.states = []        # (tick, armies, intel)
        self.chat = []
        self.levers = []
        self.signals = []
        self.acu_states = []    # relevés d'ACU (k='acu')
        self.acu_deaths = []    # morts d'ACU (k='acu_death')
        self.sent = self.acks = self.errors = self.bad = 0
        self.ack_lat = []
        self.samples = []       # (session_s, game_s, heap_mb)
        self.mod_version = None  # ligne « [WAFL] LLM Commander mod X » du sim
        self.jsonstats = None   # dernier JsonStats du client (stats de fin par armée)
        sent_at = {}
        tick = 0
        with open(path, encoding='utf-8', errors='replace') as f:
            for line in f:
                if '[WAFL] LLM Commander mod ' in line and not self.mod_version:
                    self.mod_version = line.split('[WAFL] LLM Commander mod ', 1)[1].strip().split()[0]
                if 'JsonStats' in line and '{' in line:
                    try:
                        self.jsonstats = json.loads(line[line.index('{'):]).get('stats')
                    except ValueError:
                        pass
                    continue
                if 'Session time:' in line:
                    m = re.search(r'Session time: (\S+)\s+Game time: (\S+)\s+Heap: (\S+) / (\S+)', line)
                    if m:
                        self.samples.append((hms(m[1]), hms(m[2]), mb(m[3])))
                    continue
                raw = wafllm_json(line)
                if raw is None:
                    continue
                try:
                    v = json.loads(raw)
                except ValueError:
                    continue
                tick = v.get('tick', tick)
                k = v.get('k')
                if k == 'state' and v.get('armies'):
                    self.states.append((tick, v['armies'], v.get('intel') or []))
                elif k == 'chat':
                    self.chat.append(v)
                elif k == 'lever':
                    self.levers.append(v)
                elif k == 'signal':
                    self.signals.append(v)
                elif k == 'acu':
                    self.acu_states.append(v)
                elif k == 'acu_death':
                    self.acu_deaths.append(v)
                elif k == 'sent':
                    self.sent += 1
                    sent_at[v.get('seq')] = tick
                elif k == 'ack':
                    self.acks += 1
                    if v.get('seq') in sent_at:
                        self.ack_lat.append(tick - sent_at[v['seq']])
                elif k == 'err':
                    self.errors += 1
                elif k == 'bad_batch':
                    self.bad += 1
        self.armies = self.states[-1][1] if self.states else []
        # une armée morte n'a plus ni allies ni llm dans ses relevés (le sim s'arrête à `dead`) : on garde
        # la dernière valeur connue (game_28250491 : l'équipe des armées 2 et 4 sortait vide de l'audit)
        self.known = {}
        for _, armies, _ in self.states:
            for a in armies:
                k = self.known.setdefault(a['i'], {})
                for f in ('allies', 'llm', 'lt'):
                    if f in a:
                        k[f] = a[f]
        self.armies = [{**self.known.get(a['i'], {}), **a} for a in self.armies]
        self.nick = {a['i']: a.get('nick', '?') for a in self.armies}
        self.by_nick = {a.get('nick'): a['i'] for a in self.armies}
        self.llm_ais = sorted({t['army'] for _, _, intel in self.states for t in intel if 'army' in t})
        self.last_tick = max([tick] + [s[0] for s in self.states])

    def state_at(self, tick):
        """Dernier relevé à ou avant ce tick."""
        best = None
        for s in self.states:
            if s[0] > tick:
                break
            best = s
        return best or (self.states[0] if self.states else None)

    def allies_of(self, ai):
        a = next((x for x in self.armies if x['i'] == ai), None)
        return list(a.get('allies') or []) if a else []

    def team(self, ai):
        return [ai] + self.allies_of(ai)


def cut_bridge(path, game_path):
    """Portion du journal du pont (cumulatif entre parties) qui concerne cette partie.

    Renvoie (en-tête de la session du pont, lignes de la partie). La partie commence à
    « [pont] === partie : …game_N.log === » et s'arrête à la prochaine ligne « === » (autre partie,
    arrêt ou relance du pont). L'en-tête (lancement + réglages) sert de provenance. Sans
    identifiant de partie dans le nom du log, tout le journal est gardé."""
    gid = re.search(r'game_(\d+)', os.path.basename(game_path))
    head, lines, keep = [], [], gid is None
    with open(path, encoding='utf-8', errors='replace') as f:
        for line in f:
            line = line.rstrip('\n')
            if re.match(r'(\[pont\] )?=== ', line):
                if 'lancement du pont' in line:
                    head = [line]
                keep = gid is not None and '=== partie :' in line and \
                    re.search(r'game_%s\.log' % gid[1], line) is not None
                continue
            if keep:
                lines.append(line)
            elif gid is not None and head and not lines:
                head.append(line)   # réglages affichés au lancement, avant la 1re partie
    return head, lines


def model_stats(b, label):
    """Compteurs d'un modèle du pool (label tel que loggué par le pont ; '' = journal d'avant la 0.3)."""
    return b['models'].setdefault(label, {'calls': 0, 'ok': 0, 'retries': 0, 'http': {}, 'providers': set()})


# lignes `[repli]` du pont (bridge/src/main.rs, retreat.rs). Nature : terre, air, général.
RE_REPLI = [
    ('deficit', re.compile(r'(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) en déficit : R (?P<r>[\d.]+) < seuil (?P<seuil>[\d.]+) '
                           r'\(sortie (?P<sortie>[\d.]+)\), (?P<n>\d+) unités contre ≈ (?P<est>[\d.]+)')),
    ('sorti', re.compile(r'(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) sorti du déficit')),
    ('fin', re.compile(r'(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) : fin \((?P<raison>.+)\)$')),
    ('ordre', re.compile(r'(?P<nick>.+?) groupe (?P<id>\S+) : repli \((?P<via>[^)]+)\), R (?P<r>[\d.]+) < (?P<seuil>[\d.]+), '
                         r'sortie à (?P<sortie>[\d.]+)')),
    ('formation', re.compile(r'(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) formé : (?P<n>\d+) unités')),
    ('fusion', re.compile(r'(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) fusion : (?P<n>\d+) unités \(.*?\), (?P<raison>\d+ unités absorbées)')),
    ('disparition', re.compile(r'(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) disparu : (?P<n>\d+) unités \(.*?\)(?:, (?P<raison>successeur \S+|sans successeur))?')),
    ('general_ordre', re.compile(r'(?P<nick>.+?) repli général \((?P<via>[^)]+)\) : (?P<part>\d+) % des unités en déficit')),
    ('general_fin', re.compile(r'(?P<nick>.+?) repli général : fin \((?P<raison>.+)\)$')),
]


def parse_repli(line):
    """Une ligne `[repli] …` du pont → événement structuré, ou None. Les groupes aériens sont reconnus au mot
    « aérien » ou au préfixe CHASSE-/FRAPPE- (la ligne de départ ne dit pas « aérien »)."""
    body = line[len('[repli]'):].strip()
    mt = re.match(r't=(\d+) ', body)
    if mt:
        body = body[mt.end():]
    for evt, rx in RE_REPLI:
        m = rx.match(body)
        if m:
            d = m.groupdict()
            gid = d.get('id') or ''
            air = bool(d.get('air')) or gid.upper().startswith(('CHASSE-', 'FRAPPE-'))
            return {'evt': evt, 'nature': 'general' if evt.startswith('general') else 'air' if air else 'terre',
                    'nick': d['nick'], 'groupe': gid, **({'t': mt[1]} if mt else {}),
                    **{k: v for k, v in d.items() if k in ('r', 'seuil', 'sortie', 'raison', 'via', 'part', 'n', 'est') and v}}
    return None


def parse_target(line):
    """Registre de cibles virtuelles (#118, observation seule) : `[cible] équipe N cible ID …`. Le format du
    reste de la ligne n'est pas figé : on garde le texte et, comme état, le mot après le dernier « : »
    (`… Blob (432, 61) valeur 72312 : Confirmed`)."""
    m = re.match(r'\[cible\] équipe (\d+) cible (\S+)\s*(.*)$', line)
    if not m:
        return None
    rest = m[3].strip()
    etat = rest.rsplit(' : ', 1)[-1].strip() if ' : ' in rest else ''
    return {'equipe': int(m[1]), 'id': m[2], 'detail': rest[:200], 'etat': etat.split()[0] if etat else ''}


def bridge_banner(path):
    """Version, commit et branche du pont (derniere banniere `[WAFL] pont LLM v...` du journal)."""
    out = {}
    try:
        with open(path, encoding='utf-8', errors='replace') as f:
            for l in f:
                m = re.search(r'\[WAFL\] pont LLM v(\S+)(?: \(commit (\S+), branche (.+?)\))?', l)
                if m:
                    out = {'versionPont': m[1], **({'commit': m[2], 'branche': m[3]} if m[2] else {})}
    except OSError:
        pass
    return out


def _norm(s):
    return re.sub(r'[^a-z0-9]', '', s.lower())


def pop_call(pending, provider, models):
    """Retire de la file l'appel que ce « fini » termine ; renvoie (modèle, (type, réflexion)).
    Le fournisseur est « Nom / vendeur/id-du-modèle » : le label du pool (« Haiku 5.5 ») en est une partie une
    fois normalisé (« haiku55 » dans « claudehaiku55 »). Sans fournisseur ou ambigu : le plus ancien en cours."""
    if not pending:
        return '', None
    if provider and '/' in provider:
        tail = _norm(provider.rsplit('/', 1)[-1])
        hit = {lab for lab, _ in pending if lab and tail and (_norm(lab) in tail or tail in _norm(lab))}
        if len(hit) == 1:
            i = next(i for i, (lab, _) in enumerate(pending) if lab in hit)
            return pending.pop(i)
    return pending.pop(0)


def parse_bridge(path, game_path):
    """Section du journal du pont qui concerne cette partie."""
    lines = cut_bridge(path, game_path)[1]
    b = {'calls': {}, 'ras': 0, 'said': [], 'removed': 0, 'r429': 0, 'cost': 0.0, 'first_ms': [],
         'total_ms': [], 'refused_tags': [], 'alerts': 0, 'lines': len(lines),
         'lat': {}, 'spend': [], 'providers': {}, 'retreats': [], 'models': {}, 'ia_model': {}, 'targets': [], 'sights': [],
         'banner': bridge_banner(path)}
    cur, prompt, model = None, None, ''  # dernier appel lancé : (type, réflexion) ; jetons du prompt estimés ; modèle
    # Les appels des IA se chevauchent (modèles de vitesses différentes) : « fini » n'est PAS celui du dernier
    # « réfléchit… ». On garde la file des appels en cours et on rattache chaque « fini » au modèle de son
    # fournisseur (« Fournisseur / vendeur/modèle-id »), sinon au plus ancien appel en cours.
    pending, pend_err = [], None   # [(modèle, (type, réflexion))] ; erreur vue, attendant son « fini (error) »
    for l in lines:
        m = re.match(r'\[llm\] (.+?)(?: \[([^\]]+)\])? réfléchit…(?: \((.+)\))?$', l)
        if m:
            label = m[3] or ''
            # 0.3 : « [llm] PSEUDO [modèle] réfléchit… » ; avant, pas de modèle (un seul pour toute la partie)
            model = m[2] or ''
            md = model_stats(b, model)
            md['calls'] += 1
            if model:
                b['ia_model'].setdefault(m[1], set()).add(model)
            kind = ('alerte' if label.startswith('alerte') else 'point' if label.startswith('point')
                    else 'signal' if label.startswith('signal') else 'fait' if label.startswith('haut fait')
                    else 'demande')
            b['calls'][kind] = b['calls'].get(kind, 0) + 1
            cur, prompt = (kind, 'réflexion' in label), None
            pending.append((model, cur))
            b['lat'].setdefault(cur, {'first': [], 'prompt': [], 'billed': []})
            continue
        m = re.match(r'\[jetons\] prompt ≈(\d+)', l)
        if m:
            prompt = int(m[1])
            continue
        m = re.match(r'\[jetons\] facturés : (\d+) en entrée', l)
        if m:
            if cur:
                b['lat'][cur]['billed'].append(int(m[1]))
            continue
        m = re.match(r'\[llm\] fini \((.*?)\) : premier texte (\S+) ms, total (\d+) ms(?:, fournisseur (.+))?$', l)
        if m:
            fmodel, fcur = pop_call(pending, m[4], b['models'])
            if fcur:
                cur = fcur   # « [jetons] facturés » suit tout de suite ce « fini »
            st = model_stats(b, fmodel)
            if m[1] == 'error':
                code, msg = pend_err or ('autre', '')
                slot = st['http'].setdefault(code, {'n': 0, 'msg': ''})
                slot['n'] += 1
                slot['msg'] = slot['msg'] or msg
                if code == '429':
                    b['r429'] += 1
            else:
                st['ok'] += 1
            pend_err = None
            if m[4]:
                st['providers'].add(m[4].split(' / ')[0])
            if m[2] != '-':
                b['first_ms'].append(int(m[2]))
                if fcur:
                    b['lat'][fcur]['first'].append(int(m[2]))
                    if prompt:
                        b['lat'][fcur]['prompt'].append(prompt)
            if m[4]:
                b['providers'][m[4]] = b['providers'].get(m[4], 0) + 1
            b['total_ms'].append(int(m[3]))
            continue
        m = re.match(r'\[appel\] (.+?) \[(.*?)\] (\S+) t=(\d+) in=(\d+) out=(\d+) cout=(\S+)$', l)
        if m:
            b['spend'].append(m.groups())
            continue
        m = re.match(r'\[llm\] coût ([\d.]+) \$', l)
        if m:
            b['cost'] += float(m[1])
            continue
        if re.match(r'\[llm\] .+ : RAS$', l):
            b['ras'] += 1
        elif 'promesse de don retirée' in l:
            b['removed'] += 1
        elif l.startswith('[llm] erreur :'):
            # erreur finale d'un appel (après les éventuels réessais) : « HTTP 400 : message »
            # le pont l'écrit juste avant le « fini (error) » du même appel : on l'y rattache
            e = re.match(r'\[llm\] erreur : (?:quota journalier atteint \()?(?:HTTP (\d+)\)?\s*:?\s*)?(.*)$', l)
            pend_err = (e[1] or 'autre', e[2].strip()[:140])
        elif 'HTTP 429' in l:
            b['r429'] += 1
            model_stats(b, pending[0][0] if pending else model)['retries'] += 1
        elif l.startswith('[llm] serveur occupé (HTTP'):
            model_stats(b, pending[0][0] if pending else model)['retries'] += 1
        elif l.startswith('[alerte]'):
            b['alerts'] += 1
        elif l.startswith('[repli]'):
            b['retreats'].append(l[len('[repli]'):].strip())
        elif l.startswith('[vue]'):
            b['sights'].append(l[len('[vue]'):].strip())
        elif l.startswith('[cible]'):
            t = parse_target(l)
            if t:
                b['targets'].append(t)
        elif 'balise [[' in l and 'refusée' in l:
            b['refused_tags'].append(l.split('refusée :', 1)[-1].strip())
        else:
            # « [llm] PSEUDO : phrase » ; le pseudo peut contenir des parenthèses (« X (AI: Gong Adaptive) »),
            # mais « PSEUDO (promesse…|coupé…|point stratégique, en attente) : » n'est pas une phrase dite
            m = re.match(r'\[llm\] (.+?) : (.+)$', l)
            if m and not re.search(r'\((?:point|promesse|coupé|alerte|signal)[^()]*\)$', m[1]):
                b['said'].append(m[2])
    return b


class Audit:
    def __init__(self, g, bridge):
        self.g, self.b = g, bridge
        self.findings = []
        self.target_list, self.target_last, self.target_flips = [], {}, {}

    def find(self, level, code, tick, text):
        self.findings.append((level, code, tick, text))

    def is_ours(self, msg):
        """Message dit par le LLM (et non une réplique scriptée de DLAI ou une ligne du jeu)."""
        text = msg.get('text', '')
        if self.b is not None:
            return any(text.strip() == s.strip() for s in self.b['said'])
        return not text.startswith(('(', '[')) and bool(FRENCH.search(text))

    # --- dialogue -------------------------------------------------------------
    def dialogue(self):
        g = self.g
        ai_nicks = {g.nick.get(i) for i in g.llm_ais}
        ours = [m for m in g.chat if m.get('ai') and m.get('from') in ai_nicks and self.is_ours(m)]
        self.ours = ours
        requests = []
        for m in g.chat:
            t = m.get('text', '').strip()
            if m.get('ai') or not t.lower().startswith(ADDRESS):
                continue
            reply = next((r for r in g.chat if r.get('ai') and r.get('from') in ai_nicks
                          and m['tick'] < r['tick'] <= m['tick'] + REPLY_WINDOW), None)
            requests.append((m, reply))
            if reply is None:
                self.find('moyenne', 'demande_sans_reponse', m['tick'], f"« {t[:80]} » de {m.get('from')} sans réponse en 30 s")
        signals = []
        for s in g.signals:
            reply = next((r for r in ours if s['tick'] < r['tick'] <= s['tick'] + REPLY_WINDOW), None)
            signals.append((s, reply))
        return requests, signals

    def style(self):
        """Ton : commentaires sur ses propres règles, 3e personne, réponses en anglais (partie du 02/12)."""
        n_meta = n_en = 0
        for m in self.ours:
            text = m['text']
            if META.search(text) or re.match(rf"\s*{re.escape(m.get('from', '').split(' (')[0])}\b", text):
                n_meta += 1
                self.find('moyenne', 'style_meta', m['tick'], f"« {text[:120]} » : commente ses règles ou parle de soi à la 3e personne")
            elif ENGLISH.search(text) and not FRENCH.search(text):
                n_en += 1
                self.find('moyenne', 'style_anglais', m['tick'], f"« {text[:120]} » : réponse en anglais")
        return n_meta, n_en

    def coherence(self):
        g = self.g
        gives = [l for l in g.levers if l.get('type') == 'give' and l.get('ok')]
        for m in self.ours:
            t = m['tick']
            ai = g.by_nick.get(m.get('from'))
            for text in SENTENCE.split(m['text']):
                if NEGATION.search(text):
                    continue
                if GIFT.search(text):
                    if not any(l.get('army') == ai and abs(l['tick'] - t) <= GIFT_WINDOW for l in gives):
                        self.find('haute', 'don_promis_non_fait', t, f"« {text[:120]} » : aucun don parti")
                for rx, lever in MISSING_LEVERS:
                    if rx.search(text):
                        self.find('moyenne', 'levier_inexistant', t, f"« {text[:120]} » : pas de levier « {lever} »")
                        break
            self.check_numbers(ai, m)

    def check_numbers(self, ai, m):
        """Chaque « N catégorie » cité doit se retrouver dans l'état (nous, équipe ou ennemis vus)."""
        st = self.g.state_at(m['tick'])
        if not st or ai is None:
            return
        _, armies, intel = st
        team = self.g.team(ai)
        mine = next((a for a in armies if a['i'] == ai), {})
        seen = next((x for x in intel if x.get('army') == ai), {})
        for n, word in re.findall(r"(\d[\d  ]*)\s+(unités terrestres|[a-zéèêâû]+)", m['text'].lower()):
            cat = WORD_CAT.get(word)
            if not cat:
                continue
            n = int(re.sub(r'\D', '', n))
            cands = [mine.get(cat, 0), sum(a.get(cat, 0) for a in armies if a['i'] in team),
                     sum(e.get(cat, 0) for e in seen.get('enemies', []))]
            cands += [z.get(cat, 0) for z in seen.get('zones', [])]
            if not any(abs(n - c) <= max(2, 0.3 * c) for c in cands):
                self.find('moyenne', 'chiffre_non_retrouve', m['tick'],
                          f"« {n} {word} » cité ; état : à elle {cands[0]}, équipe {cands[1]}, ennemis vus {cands[2]}")

    # --- tactique -------------------------------------------------------------
    def zone_enemies(self, ai, zone, tick):
        st = self.g.state_at(tick)
        if not st:
            return None
        seen = next((x for x in st[2] if x.get('army') == ai), {})
        z = next((z for z in seen.get('zones', []) if z.get('z') == zone), None)
        return z.get('mob', 0) if z else 0

    def losses(self, ai, t0, t1):
        """(pertes de notre camp, pertes du camp adverse) en masse entre deux ticks.
        Les pertes d'un camp = masse tuée par l'autre camp (compteur « kmass » de chaque armée)."""
        a, b = self.g.state_at(t0), self.g.state_at(t1)
        if not a or not b:
            return None
        team = set(self.g.team(ai))
        old = {x['i']: x.get('kmass', 0) for x in a[1]}
        def k(st, mine):
            # par armée, sans valeur négative : le compteur peut reculer (armée morte, relevé incomplet)
            return sum(max(0, x.get('kmass', 0) - old.get(x['i'], 0)) for x in st[1] if (x['i'] in team) == mine)
        return (k(b, False), k(b, True))

    def gaps(self):
        """Creux : plus de GAP_MIN ticks sans ordre appliqué (du début au 1er ordre, entre deux, et jusqu'à la fin)."""
        g, out = self.g, []
        for ai in g.llm_ais:
            ticks = sorted(l['tick'] for l in g.levers if l.get('type') == 'order' and l.get('ok') and l['army'] == ai)
            marks = [0] + ticks + [g.last_tick]
            for t0, t1 in zip(marks, marks[1:]):
                if t1 - t0 >= GAP_MIN:
                    loss = self.losses(ai, t0, t1)
                    out.append((ai, t0, t1, loss))
                    ls = f" ; pertes masse nous {loss[0]}, adversaire {loss[1]}" if loss else ''
                    # creux subi : ACU mort avant la fin du creux, ou ordres tentes mais refuses par le jeu
                    dead = min((d['tick'] for d in g.acu_deaths if d.get('army') == ai and d['tick'] <= t1), default=None)
                    refused = sum(1 for l in g.levers if l.get('type') == 'order' and not l.get('ok') and l['army'] == ai and t0 <= l['tick'] <= t1)
                    if dead is not None:
                        ls += f" ; ACU mort à {clock(dead)} (creux subi, pas une panne du pilote)"
                    if refused:
                        ls += f" ; {refused} ordre(s) refusé(s) par le jeu"
                    self.find('info' if dead is not None else 'moyenne', 'creux_ordres', t0,
                              f"{g.nick.get(ai)} : {(t1 - t0) // TICKS // 60} min sans ordre ({clock(t0)} → {clock(t1)}){ls}")
        return out

    def tactics(self):
        g = self.g
        orders = []
        for l in g.levers:
            if l.get('type') != 'order' or not l.get('ok'):
                continue
            zone = l.get('target')
            if not zone or zone.isdigit() or zone.startswith('b'):
                base = int(str(zone).lstrip('b')) if zone and str(zone).lstrip('b').isdigit() else None
                zone = next((a.get('home') for a in g.armies if a['i'] == base), None)
            if not zone:
                continue
            ai = l['army']
            n = [self.zone_enemies(ai, zone, l['tick'] + d * TICKS) for d in (0, 60, 120)]
            t = l['tick']
            after = self.losses(ai, t, min(t + LOSS_WINDOW, g.last_tick))
            before = self.losses(ai, max(t - LOSS_WINDOW, 0), t)
            orders.append((l, zone, n, after, before))
            if l.get('arg') == 'strike' and n[0] is not None and n[0] <= WEAK_ZONE:
                self.find('moyenne', 'frappe_zone_faible', t,
                          f"frappe vers {zone} avec {n[0]} ennemi(s) mobile(s) vu(s) : cible mal choisie ou renseignement absent")
        # menaces : épisodes où une base a ≥ THREAT_MIN ennemis proches
        self.gap_list = self.gaps()
        threats, open_ep = [], {}
        for tick, _, intel in g.states:
            for t in intel:
                if not isinstance(t, dict):
                    continue
                for nb in t.get('near', []):
                    if not isinstance(nb, dict):
                        continue  # entrée vide encodée en liste [null, ...] par le Lua
                    key = (t.get('army'), nb.get('army'))
                    n = nb.get('n', 0)
                    if n >= THREAT_MIN:
                        ep = open_ep.setdefault(key, {'start': tick, 'peak': 0, 'zone': nb.get('zone'), 'end': tick})
                        ep['peak'] = max(ep['peak'], n)
                        ep['end'] = tick
                    elif key in open_ep:
                        threats.append((key, open_ep.pop(key)))
        threats += list(open_ep.items())
        out = []
        for (ai, base), ep in threats:
            react = 'aucune'
            for l in g.levers:
                if l.get('army') == ai and ep['start'] - 5 * TICKS <= l['tick'] <= ep['start'] + 60 * TICKS:
                    if l.get('type') == 'order' and l.get('ok'):
                        react = 'ordre'
                        break
                    if l.get('type') == 'mark':
                        react = 'alerte'
            out.append((ai, base, ep, react))
            if react == 'aucune' and ep['peak'] >= 2 * THREAT_MIN:
                self.find('moyenne', 'menace_sans_reaction', ep['start'],
                          f"jusqu'à {ep['peak']} ennemis près de la base de {g.nick.get(base)} sans ordre ni alerte de {g.nick.get(ai)}")
        return orders, out

    # --- stratégie et renseignement -------------------------------------------
    def forces(self, ai, tick):
        """(nous, ennemis vus, ennemis réels) par catégorie au relevé le plus proche."""
        st = self.g.state_at(tick)
        if not st:
            return None
        _, armies, intel = st
        team = self.g.team(ai)
        seen = next((x for x in intel if x.get('army') == ai), {})
        enemies = [a for a in armies if a['i'] not in team and not a.get('dead')]
        return {c: (sum(a.get(c, 0) for a in armies if a['i'] in team),
                    sum(e.get(c, 0) for e in seen.get('enemies', [])),
                    sum(a.get(c, 0) for a in enemies)) for c in CATS}

    def strategy(self):
        out = []
        for l in self.g.levers:
            if l.get('type') in ('focus', 'posture') and l.get('ok'):
                out.append((l, self.forces(l['army'], l['tick']), self.forces(l['army'], l['tick'] + 180 * TICKS)))
        return out

    def intel_quality(self):
        """Part des forces ennemies réelles que l'équipe voyait, moyenne sur la partie."""
        res = {}
        for ai in self.g.llm_ais:
            acc = {c: [] for c in CATS}
            for tick, _, _ in self.g.states[::12]:   # un relevé par minute
                f = self.forces(ai, tick)
                for c in CATS:
                    if f and f[c][2] >= 10:   # trop peu d'ennemis : part sans signification
                        acc[c].append(min(1.0, f[c][1] / f[c][2]))
            res[ai] = {c: (statistics.mean(v) if v else None) for c, v in acc.items()}
            low = [CAT_FR[c] for c in ('land', 'air', 'naval') if res[ai][c] is not None and res[ai][c] < 0.25]
            if low:
                self.find('info', 'renseignement_faible', 0,
                          f"{self.g.nick.get(ai)} voyait moins d'un quart des forces ennemies en : {', '.join(low)}")
        return res

    # --- performances ---------------------------------------------------------
    def performance(self):
        s = self.g.samples
        if not s:
            return None
        # les pauses (temps de jeu figé entre deux relevés) ne sont pas de la lenteur : on les retire
        # du temps de session (game_28232936 : 6,5 min de pause lues comme 0,36x)
        adj, paused, prev = [], 0, None
        for sess, game, heap in s:
            if prev is not None and game <= prev[1] and sess > prev[0]:
                paused += sess - prev[0]
            adj.append((sess - paused, game, heap))
            prev = (sess, game)
        self.paused = paused
        rows, last = [], None
        for sess, game, heap in adj:
            if last is None or game - last[1] >= 300:
                if last is not None and sess > last[0]:
                    rows.append((game, (game - last[1]) / (sess - last[0]), heap))
                last = (sess, game, heap)
        heap_final, heap_max = s[-1][2], max(x[2] for x in s)
        end = 'plantage_memoire_probable' if heap_final >= 1350 else 'inconnue'
        if end != 'inconnue':
            self.find('haute', 'plantage_memoire', s[-1][1] * TICKS,
                      f"log arrêté à {clock(s[-1][1] * TICKS)} avec un heap de {heap_final:.0f} Mo")
        slow = [r for r in rows if r[1] < 0.5]
        if slow:
            self.find('moyenne', 'jeu_lent', slow[0][0] * TICKS, f"vitesse sous 0,5x dès {clock(slow[0][0] * TICKS)}")
        return {'rows': rows, 'heap_final': heap_final, 'heap_max': heap_max, 'end': end, 'duration': s[-1][1]}

    # --- économie comparée (cause de faiblesse n°1 de game_28232936) --------------
    def economy(self):
        g = self.g
        for ai in g.llm_ais:
            mine, theirs = [], []
            for tick, armies, _ in g.states:
                if tick < 6000 or tick > 15000:      # 10 à 25 min : l'économie a eu le temps de se différencier
                    continue
                me = next((a for a in armies if a['i'] == ai), None)
                if not me:
                    continue
                mine.append(me.get('m_in', 0))
                allies = g.allies_of(ai)
                foes = [a.get('m_in', 0) for a in armies if not a.get('human') and a['i'] != ai and a['i'] not in allies]
                if foes:
                    theirs.append(sum(foes) / len(foes))
            if len(mine) >= 20 and theirs:
                m, t = sum(mine) / len(mine), sum(theirs) / len(theirs)
                if t > 0 and m < 0.5 * t:
                    self.find('haute', 'economie_faible', 6000,
                              f"{g.nick.get(ai)} : revenu de masse moyen {m:.0f}/s entre 10 et 25 min, soit {100*m/t:.0f} % "
                              f"de celui des IA ennemies ({t:.0f}/s)")
        for st in g.jsonstats or []:
            nick = st.get('name')
            ai = g.by_nick.get(nick)
            if ai is None or ai not in g.llm_ais:
                continue
            u = st.get('units') or {}
            eng = u.get('engineer') or {}
            if (eng.get('built') or 0) >= 10 and (eng.get('lost') or 0) >= 0.6 * eng['built']:
                self.find('moyenne', 'ingenieurs_perdus', 0,
                          f"{nick} : {eng['lost']} ingénieurs perdus sur {eng['built']} construits")
            t2 = (u.get('tech2') or {}).get('built', 0) + (u.get('tech3') or {}).get('built', 0)
            foe_t2 = [((x.get('units') or {}).get('tech2') or {}).get('built', 0) for x in g.jsonstats
                      if x.get('type') == 'AI' and g.by_nick.get(x.get('name')) not in (None, ai)
                      and g.by_nick.get(x.get('name')) not in g.allies_of(ai)]
            if t2 == 0 and foe_t2 and max(foe_t2) >= 10:
                self.find('haute', 'tech_bloquee', 0,
                          f"{nick} : aucune unité T2/T3 construite (ennemis : {max(foe_t2)} T2) — économie et recherche bloquées")

    def comparison(self):
        """Test A/B : une ligne par armée IA (pilotée par LLM Commander oui/non) : revenu de masse
        moyen 10-25 min, effectif mobile final, masse ennemie détruite, minute de mort."""
        g, rows = self.g, []
        for x in g.armies:
            if x.get('human'):
                continue
            i = x['i']
            inc = [a.get('m_in', 0) for t, arm, _ in g.states if 6000 <= t <= 15000
                   for a in arm if a['i'] == i]
            died = next((t for t, arm, _ in g.states for a in arm if a['i'] == i and a.get('dead')), None)
            rows.append({'i': i, 'nick': x.get('nick', '?'), 'piloted': i in g.llm_ais,
                         'team': sorted(g.team(i)),
                         'm_in': sum(inc) / len(inc) if inc else None,
                         'units': sum(x.get(c, 0) for c in ('land', 'air', 'naval', 'exp')),
                         'kmass': x.get('kmass'), 'died': died})
        return rows

    def acus(self):
        """Valeur des ACU (issue #67, mesure seule) : dernier relevé de chaque ACU (améliorations, coût,
        valeur tactique, S = racine(PV x DPS)) et chaque mort avec le bilan de l'explosion."""
        g = self.g
        last = {}
        for v in g.acu_states:
            last[v.get('e')] = v
        unknown = sorted({n for v in last.values() for n in (v.get('unknown') or [])})
        if unknown:
            self.find('info', 'acu_amelioration_inconnue', 0,
                      'améliorations d\'ACU sans classe dans ACU_CLASSES (coefficient par défaut) : ' + ', '.join(unknown))
        for d in g.acu_deaths:
            who = d.get('nick') or g.nick.get(d.get('army'), '?')
            blast, loss = d.get('blast', 0), d.get('value_loss', 0)
            if d.get('net', 0) < 0:
                self.find('moyenne', 'acu_perte_deficitaire', d.get('tick', 0),
                          f"ACU de {who} mort ({d.get('bp')}, {len(d.get('enh') or [])} amélioration(s), PV {d.get('hp_frac')} % au dernier relevé) : "
                          f"explosion estimée {blast} de masse contre une valeur de perte de {loss}, bilan {d.get('net')}"
                          f"{' (victoire par ACU)' if d.get('critical') else ''}")
        return list(last.values()), list(g.acu_deaths)

    # --- modèles et erreurs HTTP (0.3 : un modèle par IA) ---------------------------
    def models(self):
        """Appels, réussites et erreurs HTTP par modèle du pool. Une erreur 400 qui se répète sur un modèle
        est un réglage refusé (ex. « Reasoning is mandatory » : Gemini Flash-Lite, DeepSeek V4 Flash), pas un
        incident passager ; le 429 est un refus de débit, déjà compté à part (refus429)."""
        out = []
        for label, st in sorted((self.b or {}).get('models', {}).items()):
            errs = {c: v for c, v in st['http'].items() if c != '429'}
            n_err = sum(v['n'] for v in errs.values())
            out.append((label, st, n_err))
            if not n_err:
                continue
            ratio = n_err / max(1, st['ok'] + n_err)
            detail = '; '.join(f"{v['n']}× HTTP {c}" + (f" « {v['msg']} »" if v['msg'] else '') for c, v in sorted(errs.items()))
            self.find('haute' if n_err >= 3 or ratio >= 0.25 else 'moyenne', 'erreurs_http', 0,
                      f"{label or 'modèle inconnu'} : {n_err} erreur(s) HTTP pour {st['ok']} réussite(s) : {detail}")
        return out

    # --- replis par groupe, repli général, garde éco (0.3 : #107 terre, #112 air, #109 général, #116 éco) ---
    def replis(self):
        """Bilan par nature (terre, air, général) des lignes `[repli]` du pont, croisé avec les leviers du sim.
        Le journal du pont n'a pas de tick : l'ordre des événements est celui du journal, la mesure des pertes
        passe par les leviers `retreat` du jeu (qui ont un tick)."""
        evs = [e for e in (parse_repli('[repli] ' + l) for l in (self.b or {}).get('retreats', [])) if e]
        for e in evs:
            e['ia'] = self.g.by_nick.get(e['nick'])
        bil = {}
        for nat in ('terre', 'air', 'general'):
            mine = [e for e in evs if e['nature'] == nat]
            ends = [e.get('raison', '') for e in mine if e['evt'] in ('fin', 'general_fin')]
            tally = lambda *keys: sum(1 for r in ends if any(k in r for k in keys))
            bil[nat] = {
                'entrees': sum(1 for e in mine if e['evt'] == 'deficit'),
                'sortis': sum(1 for e in mine if e['evt'] == 'sorti'),
                'ordres': sum(1 for e in mine if e['evt'] in ('ordre', 'general_ordre')),
                'viaLLM': sum(1 for e in mine if e.get('via') == 'LLM'),
                'sansLLM': sum(1 for e in mine if e.get('via') == 'sans LLM'),
                'fins': len(ends),
                'finForce': tally('reconstitu'), 'finMenace': tally('menace'), 'finBilan': tally('bilan'),
                'finPlafond': tally('plafond'), 'finDisparu': tally('disparu'),
            }
        # côté jeu : leviers retreat (start/end), posture TURTLE/NORMAL et eco guard/normal
        lv = [l for l in self.g.levers if l.get('type') in ('retreat', 'posture', 'eco')]
        sim = {'retreatOk': 0, 'retreatRefuse': 0, 'ecoGuard': 0, 'ecoGuardRefuse': 0, 'turtle': 0, 'normal': 0}
        self.retreat_sim = []
        for l in lv:
            ok = bool(l.get('ok'))
            if l['type'] == 'retreat' and l.get('arg') == 'start':
                sim['retreatOk' if ok else 'retreatRefuse'] += 1
                t = l['tick']
                after = self.losses(l['army'], t, min(t + LOSS_WINDOW, self.g.last_tick))
                before = self.losses(l['army'], max(t - LOSS_WINDOW, 0), t)
                self.retreat_sim.append((l, after, before))
            elif l['type'] == 'eco' and l.get('arg') == 'guard':
                sim['ecoGuard' if ok else 'ecoGuardRefuse'] += 1
            elif l['type'] == 'posture' and l.get('arg') in ('TURTLE', 'NORMAL'):
                sim['turtle' if l['arg'] == 'TURTLE' else 'normal'] += ok
        self.repli_events, self.repli_bilan, self.repli_sim = evs, bil, sim
        # verdict lisible : le test à passer pour débloquer les groupes d'attaque (terre ET air)
        for nat, b in bil.items():
            if not b['entrees'] and not b['ordres']:
                if nat != 'general':
                    self.find('info', 'repli_non_vu', 0, f"repli {nat} : aucun groupe en déficit pendant la partie (rien à juger)")
                continue
            if b['entrees'] and not b['ordres']:
                self.find('moyenne', 'repli_non_declenche', 0,
                          f"repli {nat} : {b['entrees']} entrée(s) en déficit mais aucun repli ordonné (ni par le LLM, ni sans LLM)")
            if b['fins']:
                good = b['finForce'] + b['finMenace'] + b['finBilan']
                msg = (f"repli {nat} : {b['ordres']} ordre(s) ({b['viaLLM']} par le LLM, {b['sansLLM']} sans LLM), {b['fins']} fin(s) : "
                       f"{b['finForce']} force reconstituée, {b['finMenace']} menace levée, {b['finBilan']} bilan renversé, "
                       f"{b['finPlafond']} plafond de sécurité, {b['finDisparu']} groupe disparu")
                bad = b['finPlafond'] + b['finDisparu']
                self.find('moyenne' if bad > good else 'info', 'repli_bilan', 0, msg)
                if b['finDisparu'] and b['finDisparu'] >= max(1, b['fins'] // 2):
                    self.find('moyenne', 'repli_groupe_perdu', 0,
                              f"repli {nat} : {b['finDisparu']} groupe(s) sur {b['fins']} ont disparu pendant le repli (replis trop tardifs ou repli ordonné vers la mort)")
        if sim['retreatRefuse']:
            self.find('moyenne', 'repli_refuse_par_le_jeu', 0,
                      f"{sim['retreatRefuse']} ordre(s) de repli refusé(s) par le sim sur {sim['retreatOk'] + sim['retreatRefuse']} (voir leviers, raison)")
        ordered = sum(b['ordres'] for b in bil.values())
        if ordered and self.b is not None and not sim['retreatOk'] and not sim['retreatRefuse']:
            self.find('haute', 'repli_sans_levier', 0,
                      f"{ordered} repli(s) ordonné(s) par le pont mais aucun levier « retreat » vu côté sim : lot perdu ou mod 0.2")

    # --- registre de cibles virtuelles (#118, observation seule) ----------------------
    def cibles(self):
        """Une ligne `[cible]` par changement d'état. « Destroyed » = disparue du relevé depuis 2 relevés, pas
        détruite prouvée : on ne la compte jamais comme une perte vérifiée."""
        t = (self.b or {}).get('targets', [])
        self.target_list = t
        if not t:
            return
        last, flips = {}, {}
        for x in t:
            k = (x['equipe'], x['id'])
            last[k] = x
            flips[k] = flips.get(k, 0) + 1
        gone = sum(1 for x in last.values() if x['etat'].lower().startswith('destroy'))
        self.find('info', 'cibles_virtuelles', 0,
                  f"{len(t)} changement(s) d'état, {len(last)} cible(s) vue(s) sur {len({e for e, _ in last})} équipe(s), "
                  f"{gone} finissant à « Destroyed » (disparue du relevé, destruction non prouvée)")
        self.target_last, self.target_flips = last, flips

    # --- fraîcheur des cibles et éclairage automatique (lignes `[vue]` du pont) ------------
    def vues(self):
        """Frappes refusées par le pont parce que la cible n'est plus vue (« → … : refusé (… ») et éclairages
        automatiques (« éclairage de la zone Z » puis « : fin (raison) »)."""
        v = (self.b or {}).get('sights', [])
        refused = [x for x in v if '→' in x and ': refusé (' in x]
        starts = [x for x in v if 'éclairage de la zone' in x and 'part vue' in x]
        ends = [x for x in v if 'éclairage de la zone' in x and ': fin (' in x]
        if not v:
            return
        reasons = {}
        for x in ends:
            r = x.rsplit(': fin (', 1)[-1].rstrip(')')
            reasons[r] = reasons.get(r, 0) + 1
        self.find('info', 'cibles_perimees', 0,
                  f"{len(refused)} frappe(s) refusée(s) par le pont (cible plus vue), {len(starts)} éclairage(s) automatique(s) "
                  f"({', '.join(f'{n} {r}' for r, n in sorted(reasons.items())) or 'aucun terminé'})")
        self.sight_refused = refused

    def run(self):
        self.requests, self.signals = self.dialogue()
        self.coherence()
        self.n_meta, self.n_en = self.style()
        self.orders, self.threats = self.tactics()
        self.decisions = self.strategy()
        self.intel = self.intel_quality()
        self.perf = self.performance()
        self.economy()
        self.acu_list, self.acu_dead = self.acus()
        self.model_rows = self.models()
        self.replis()
        self.cibles()
        self.vues()
        g = self.g
        if g.errors:
            self.find('haute', 'erreur_lua', 0, f'{g.errors} erreur(s) Lua du mod')
        for l in g.levers:
            if not l.get('ok') and not l.get('quiet'):
                self.find('info', 'levier_refuse', l['tick'], f"{l.get('type')} {l.get('arg') or ''} : {l.get('why')}")
        if self.b and self.b['removed']:
            self.find('info', 'promesse_retiree', 0, f"{self.b['removed']} promesse(s) de don retirée(s) par le pont")


# --- sorties --------------------------------------------------------------------
def fmt(x, nd=2):
    return '' if x is None else (f'{x:.{nd}f}' if isinstance(x, float) else str(x))


def army_model(a, x):
    """Modèle qui pilote une armée : label du pont (0.3, `[llm] PSEUDO [modèle] réfléchit…`), sinon le choix du
    lobby tel que le sim le relève (`llm`, absent si l'armée n'est pas pilotée ou morte avant le 1er relevé)."""
    if x['i'] not in a.g.llm_ais:
        return ''
    labels = sorted((a.b or {}).get('ia_model', {}).get(x.get('nick'), ()))
    if labels:
        return ' | '.join(labels)
    return x['llm'] if isinstance(x.get('llm'), str) else ''


def to_xml(a):
    g, b = a.g, a.b
    ET.register_namespace('', NS)
    q = lambda t: f'{{{NS}}}{t}'
    gid = re.search(r'game_(\d+)', os.path.basename(g.path))
    root = ET.Element(q('audit'), {
        'schemaVersion': SCHEMA_VERSION, 'partie': gid[1] if gid else os.path.basename(g.path),
        'genere': datetime.datetime.now().astimezone().isoformat(timespec='seconds')})
    ET.SubElement(root, q('source'), {'log': os.path.basename(g.path), 'pont': 'oui' if b else 'non',
                                      **{k: v for k, v in {'versionMod': g.mod_version, **(b or {}).get('banner', {})}.items() if v}})
    arm = ET.SubElement(root, q('armees'))
    for x in g.armies:
        mod = army_model(a, x)
        ET.SubElement(arm, q('armee'), {'i': str(x['i']), 'nom': x.get('nick', '?'),
                                         'humain': str(bool(x.get('human'))).lower(),
                                         'llm': str(x['i'] in g.llm_ais).lower(),
                                         'allies': ' '.join(str(i) for i in x.get('allies', [])),
                                         **({'modele': mod} if mod else {})})
    if a.perf:
        p = a.perf
        pe = ET.SubElement(root, q('performance'), {'duree': str(p['duration']), 'heapFinal': f"{p['heap_final']:.0f}",
                                                    'heapMax': f"{p['heap_max']:.0f}", 'fin': p['end']})
        for game, speed, heap in p['rows']:
            ET.SubElement(pe, q('echantillon'), {'jeu': str(game), 'vitesse': f'{speed:.2f}', 'heap': f'{heap:.0f}'})
    lat = statistics.mean(g.ack_lat) / TICKS if g.ack_lat else None
    ET.SubElement(root, q('pont'), {'lots': str(g.sent), 'appliques': str(g.acks), 'refuses': str(g.bad),
                                     'erreursLua': str(g.errors), **({'latenceMoyenne': f'{lat:.1f}'} if lat is not None else {})})
    if b:
        le = ET.SubElement(root, q('llm'), {
            'appels': str(sum(b['calls'].values())), 'ras': str(b['ras']), 'promessesRetirees': str(b['removed']),
            'refus429': str(b['r429']), 'cout': f"{b['cost']:.4f}",
            **({'premierTexteMedian': str(int(statistics.median(b['first_ms'])))} if b['first_ms'] else {})})
        if b['providers']:
            le.set('fournisseur', ' | '.join(f'{k} ×{n}' for k, n in sorted(b['providers'].items())))
        for k, n in sorted(b['calls'].items()):
            for refl in (False, True):
                st = b['lat'].get((k, refl))
                if not st:
                    continue
                at = {'type': k, 'n': str(len(st['first']) or n)}
                if refl:
                    at['reflexion'] = 'true'
                if st['first']:
                    at['premierTexteMedian'] = str(int(statistics.median(st['first'])))
                    at['premierTexteMax'] = str(max(st['first']))
                if st['prompt']:
                    at['jetonsPromptMedian'] = str(int(statistics.median(st['prompt'])))
                if st['billed']:
                    at['jetonsEntreeMedian'] = str(int(statistics.median(st['billed'])))
                ET.SubElement(le, q('appel'), at)
        for ia, mod, kind, t, tin, tout, cost in b['spend']:
            ET.SubElement(le, q('coutAppel'), {
                'ia': ia, 'modele': mod, 'type': kind, 't': t, 'entree': tin, 'sortie': tout,
                **({'cout': cost} if cost != '?' else {})})
        for label, st, n_err in a.model_rows:
            me = ET.SubElement(le, q('modele'), {'nom': label, 'appels': str(st['calls']), 'reussites': str(st['ok']),
                                                 'erreursHttp': str(n_err), 'reessais': str(st['retries'])})
            if st['providers']:
                me.set('fournisseur', ' | '.join(sorted(st['providers'])))
            for code, v in sorted(st['http'].items()):
                ET.SubElement(me, q('erreur'), {'code': code, 'n': str(v['n'])}).text = v['msg']
    lv = ET.SubElement(root, q('leviers'), {'marqueurs': str(sum(1 for l in g.levers if l.get('quiet')))})
    for l in g.levers:
        if l.get('quiet'):
            continue
        attrs = {'t': str(l['tick']), 'ia': str(l.get('army')), 'type': str(l.get('type')),
                 'arg': str(l.get('arg') or ''), 'cible': str(l.get('target') or ''),
                 'ok': str(bool(l.get('ok'))).lower(), 'raison': str(l.get('why') or '')}
        if l.get('group'):
            attrs['groupe'] = str(l['group'])
        ET.SubElement(lv, q('levier'), attrs)
    dl = ET.SubElement(root, q('dialogue'), {'messagesIA': str(len(a.ours))})
    for m, r in a.requests:
        e = ET.SubElement(dl, q('demande'), {'t': str(m['tick']), 'joueur': m.get('from', '?'),
                                             'repondu': str(r is not None).lower(),
                                             **({'delai': f"{(r['tick'] - m['tick']) / TICKS:.1f}"} if r else {})})
        e.text = m.get('text', '')
        if r:
            ET.SubElement(e, q('reponse')).text = r.get('text', '')
    for s, r in a.signals:
        ET.SubElement(dl, q('signal'), {'t': str(s['tick']), 'joueur': g.nick.get(s.get('army'), '?'),
                                        'type': s.get('type', ''), 'zone': s.get('zone', ''),
                                        'commente': str(r is not None).lower()})
    tc = ET.SubElement(root, q('tactique'))
    for l, zone, n, after, before in a.orders:
        at = {'t': str(l['tick']), 'ia': str(l['army']), 'type': str(l.get('arg')), 'zone': zone,
              'ennemisAvant': fmt(n[0]), 'ennemis60s': fmt(n[1]), 'ennemis120s': fmt(n[2]),
              'faible': str(l.get('arg') == 'strike' and n[0] is not None and n[0] <= WEAK_ZONE).lower()}
        if after:
            at.update(pertesNous=str(after[0]), pertesAdversaire=str(after[1]))
        if before:
            at.update(pertesNousAvant=str(before[0]), pertesAdversaireAvant=str(before[1]))
        ET.SubElement(tc, q('ordre'), at)
    for ai, t0, t1, loss in a.gap_list:
        at = {'ia': str(ai), 'debut': str(t0), 'fin': str(t1), 'duree': str((t1 - t0) // TICKS)}
        if loss:
            at.update(pertesNous=str(loss[0]), pertesAdversaire=str(loss[1]))
        ET.SubElement(tc, q('creux'), at)
    for ai, base, ep, react in a.threats:
        ET.SubElement(tc, q('menace'), {'debut': str(ep['start']), 'fin': str(ep['end']), 'ia': str(ai), 'base': str(base),
                                        'zone': str(ep.get('zone') or ''), 'pic': str(ep['peak']), 'reaction': react})
    sg = ET.SubElement(root, q('strategie'))
    for l, before, after in a.decisions:
        d = ET.SubElement(sg, q('decision'), {'t': str(l['tick']), 'ia': str(l['army']), 'type': l['type'],
                                              'valeur': str(l.get('arg') or '')})
        for c in CATS:
            if before:
                ET.SubElement(d, q('force'), {'categorie': c, 'nous': str(before[c][0]), 'ennemisVus': str(before[c][1]),
                                              'ennemisReels': str(before[c][2]),
                                              **({'nousApres3min': str(after[c][0]),
                                                  'ennemisReelsApres3min': str(after[c][2])} if after else {})})
    rs = ET.SubElement(root, q('renseignement'))
    for ai, cats in a.intel.items():
        e = ET.SubElement(rs, q('ia'), {'i': str(ai)})
        for c, v in cats.items():
            if v is not None:
                ET.SubElement(e, q('vu'), {'categorie': c, 'part': f'{v:.2f}'})
    if a.acu_list or a.acu_dead:
        ac = ET.SubElement(root, q('acus'))
        for v in a.acu_list:
            e = ET.SubElement(ac, q('acu'), {
                'e': str(v.get('e')), 'ia': str(v.get('army')), 'nom': str(v.get('nick') or g.nick.get(v.get('army'), '?')),
                'blueprint': str(v.get('bp')), 'legacy': str(bool(v.get('legacy'))).lower(),
                'coutAmeliorations': str(v.get('cost', 0)), 'valeurTactique': str(v.get('tact', 0)),
                'pv': str(v.get('hp', 0)), 'pvMax': str(v.get('maxhp', 0)), 'dps': str(v.get('dps', 0)),
                's': str(v.get('s', 0)), 'valeurPerte': str(v.get('value_loss', 0)),
                'victoire': str(v.get('victory') or ''), 't': str(v.get('tick', 0))})
            for en in v.get('enh') or []:
                ET.SubElement(e, q('amelioration'), {'nom': str(en.get('n')), 'masse': str(en.get('m', 0)),
                                                     'classe': str(en.get('c'))})
        for d in a.acu_dead:
            ET.SubElement(ac, q('mort'), {
                't': str(d.get('tick', 0)), 'ia': str(d.get('army')), 'nom': str(d.get('nick') or '?'),
                'blueprint': str(d.get('bp')), 'legacy': str(bool(d.get('legacy'))).lower(),
                'ameliorations': str(len(d.get('enh') or [])), 'coutAmeliorations': str(d.get('cost', 0)),
                's': str(d.get('s', 0)), 'pvPourcent': fmt(d.get('hp_frac')), 'zone': str(d.get('zone') or ''),
                'valeurPerte': str(d.get('value_loss', 0)), 'critique': str(bool(d.get('critical'))).lower(),
                'detruiteFenetre': str(d.get('own_delta', 0)), 'rythmeNormal': str(d.get('base', 0)),
                'explosion': str(d.get('blast', 0)), 'bilan': str(d.get('net', 0)),
                'ennemisProches': str(d.get('foes_n', 0)), 'masseEnnemisProches': str(d.get('foes_mass', 0)),
                'poussee': str(bool(d.get('push'))).lower(), 'detection': str(d.get('how') or '')})
    if b and (a.repli_events or any(v for v in a.repli_sim.values())):
        rp = ET.SubElement(root, q('replis'), {k: str(v) for k, v in a.repli_sim.items()})
        for nat, bl in a.repli_bilan.items():
            ET.SubElement(rp, q('bilan'), {'nature': nat, **{k: str(v) for k, v in bl.items()}})
        for e in a.repli_events:
            ET.SubElement(rp, q('evenement'), {
                'nature': e['nature'], 'evt': e['evt'], 'nom': e['nick'], 'groupe': e['groupe'],
                **({'ia': str(e['ia'])} if e.get('ia') else {}),
                **({'s': e['t']} if 't' in e else {}),
                **{k: e[k] for k in ('r', 'seuil', 'sortie', 'via', 'raison', 'part', 'n', 'est') if k in e}})
        for l, after, before in a.retreat_sim:
            at = {'t': str(l['tick']), 'ia': str(l['army']), 'ok': str(bool(l.get('ok'))).lower(), 'raison': str(l.get('why') or '')}
            if after:
                at.update(pertesNous=str(after[0]), pertesAdversaire=str(after[1]))
            if before:
                at.update(pertesNousAvant=str(before[0]), pertesAdversaireAvant=str(before[1]))
            ET.SubElement(rp, q('repliSim'), at)
    if a.target_list:
        ci = ET.SubElement(root, q('cibles'), {'changements': str(len(a.target_list)), 'cibles': str(len(a.target_last))})
        for (eq, tid), x in sorted(a.target_last.items()):
            ET.SubElement(ci, q('cible'), {'equipe': str(eq), 'id': tid, 'etat': x['etat'],
                                           'changements': str(a.target_flips[(eq, tid)])}).text = x['detail']
    cs = ET.SubElement(root, q('constats'))
    order = {'haute': 0, 'moyenne': 1, 'info': 2}
    for level, code, tick, text in sorted(a.findings, key=lambda f: (order[f[0]], f[2])):
        ET.SubElement(cs, q('constat'), {'gravite': level, 'code': code, 't': str(tick)}).text = text
    ET.indent(root)
    return ET.tostring(root, encoding='unicode', xml_declaration=True) + '\n'


def to_text(a):
    g, b, out = a.g, a.b, []
    w = out.append
    w(f'Audit {os.path.basename(g.path)} (schéma {SCHEMA_VERSION})')
    if a.perf:
        p = a.perf
        w(f"Durée {clock(p['duration'] * TICKS)}, heap final {p['heap_final']:.0f} Mo (max {p['heap_max']:.0f}), fin : {p['end']}")
        w('Vitesse : ' + ', '.join(f"{clock(t * TICKS)[:-3]} {s:.2f}x" for t, s, _ in p['rows']))
    w(f'Pont : {g.sent} lots, {g.acks} appliqués, {g.errors} erreur(s) Lua')
    if b:
        w(f"LLM : {sum(b['calls'].values())} appels {b['calls']}, {b['ras']} RAS, {b['cost']:.4f} $, "
          f"{b['removed']} promesse(s) retirée(s), {b['r429']} refus 429")
    for label, st, n_err in a.model_rows:
        w(f"  modèle {label or '?'} : {st['calls']} appels, {st['ok']} réussites, {n_err} erreur(s) HTTP"
          + ''.join(f", {v['n']}× {c}" for c, v in sorted(st['http'].items())) + f", {st['retries']} réessai(s)")
    for nat, bl in a.repli_bilan.items():
        if bl['entrees'] or bl['ordres']:
            w(f"Repli {nat} : {bl['entrees']} entrée(s) en déficit, {bl['ordres']} ordre(s), {bl['fins']} fin(s) "
              f"(force {bl['finForce']}, menace {bl['finMenace']}, bilan {bl['finBilan']}, plafond {bl['finPlafond']}, disparu {bl['finDisparu']})")
    if a.target_list:
        w(f"Cibles virtuelles : {len(a.target_list)} changement(s), {len(a.target_last)} cible(s)")
    ok = sum(1 for l in g.levers if l.get('ok') and not l.get('quiet'))
    w(f"Leviers : {ok} appliqués, {sum(1 for l in g.levers if not l.get('ok') and not l.get('quiet'))} refusés, "
      f"{sum(1 for l in g.levers if l.get('quiet'))} marqueurs")
    w(f"Dialogue : {len(a.ours)} messages de l'IA, {sum(1 for _, r in a.requests if r)}/{len(a.requests)} demandes "
      f"répondues, {sum(1 for _, r in a.signals if r)}/{len(a.signals)} signaux commentés")
    w(f"Style : {a.n_meta} message(s) qui commentent ses règles ou parlent à la 3e personne, {a.n_en} en anglais")
    w(f"Tactique : {len(a.orders)} ordres, {len(a.threats)} menaces "
      f"({sum(1 for t in a.threats if t[3] == 'aucune')} sans réaction)")
    for l, zone, n, after, before in a.orders:
        lo = f", pertes masse 3 min après : nous {after[0]} / adversaire {after[1]}" if after else ''
        w(f"  ordre {clock(l['tick'])} {l.get('arg')} → {zone} (ennemis vus {fmt(n[0])}){lo}")
    for ai, t0, t1, _ in a.gap_list:
        w(f"  creux : {g.nick.get(ai)} {clock(t0)} → {clock(t1)}")
    for ai, cats in a.intel.items():
        if all(v is None for v in cats.values()):
            continue
        w(f"Renseignement {g.nick.get(ai)} : " + ', '.join(f'{CAT_FR[c]} {v:.0%}' for c, v in cats.items() if v is not None))
    for v in a.acu_list:
        w(f"ACU {v.get('nick')} ({v.get('bp')}{', Legacy' if v.get('legacy') else ''}) : "
          f"{len(v.get('enh') or [])} amélioration(s) coût {v.get('cost')} valeur tactique {v.get('tact')}, "
          f"S {v.get('s')} (PV {v.get('maxhp')}, DPS {v.get('dps')}), valeur de perte {v.get('value_loss')}"
          + (' : ' + ', '.join(f"{e['n']}[{e['c']}]" for e in v['enh']) if v.get('enh') else ''))
    for d in a.acu_dead:
        w(f"  mort d'ACU {clock(d.get('tick', 0))} {d.get('nick')} : explosion {d.get('blast')} (détruit {d.get('own_delta')}, "
          f"rythme normal {d.get('base')}) contre valeur {d.get('value_loss')}, bilan {d.get('net')}, "
          f"PV {d.get('hp_frac')} %, ennemis à 40 : {d.get('foes_n')}")
    rows = a.comparison()
    if rows and {r['piloted'] for r in rows} == {True, False}:
        w('Comparaison A/B (IA pilotée par LLM Commander oui/non) :')
        for r in rows:
            w(f"  {r['nick']:<14} pilotée {'oui' if r['piloted'] else 'non'}  masse/s 10-25 min "
              f"{fmt(r['m_in'], 0)}  unités finales {r['units']}  masse ennemie détruite {fmt(r['kmass'], 0)}  "
              f"{'morte à ' + clock(r['died']) if r['died'] is not None else 'survit'}")
    w('Constats :')
    for level, code, tick, text in a.findings:
        w(f'  [{level}] {clock(tick)} {code} : {text}')
    return '\n'.join(out) + '\n'


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('log', help='log du jeu (game_NNN.log)')
    ap.add_argument('--bridge', help='journal du pont (bridge.log), facultatif')
    ap.add_argument('--bridge-out', metavar='FICHIER',
                    help="écrit seulement la portion du journal du pont qui concerne cette partie "
                         "(à envoyer à la place de tout l'historique) ; sans --bridge, lit "
                         "~/.local/state/wafl-llm/bridge.log")
    ap.add_argument('--format', choices=('xml', 'text'), default='xml')
    ap.add_argument('-o', '--output', help='fichier de sortie (sinon la sortie standard)')
    args = ap.parse_args()
    if args.bridge_out:
        src = args.bridge or os.path.expanduser('~/.local/state/wafl-llm/bridge.log')
        head, part = cut_bridge(src, args.log)
        if not part:
            sys.exit(f'aucune section de cette partie dans {src}')
        with open(args.bridge_out, 'w', encoding='utf-8') as f:
            f.write('\n'.join(head + [f'=== partie : {args.log} (extrait) ==='] + part) + '\n')
        print(f'journal du pont coupé : {len(part)} ligne(s) -> {args.bridge_out}', file=sys.stderr)
    g = Game(args.log)
    if not g.states:
        sys.exit("aucun relevé WAFLLLM dans ce log : le mod n'était pas actif ?")
    b = parse_bridge(args.bridge, args.log) if args.bridge else None
    a = Audit(g, b)
    a.run()
    text = to_xml(a) if args.format == 'xml' else to_text(a)
    if args.output:
        with open(args.output, 'w', encoding='utf-8') as f:
            f.write(text)
    else:
        sys.stdout.write(text)


if __name__ == '__main__':
    main()

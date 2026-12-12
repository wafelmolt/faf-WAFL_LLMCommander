#!/usr/bin/env python3
"""Faux serveur LLM local pour tester le pont sans clé API.
Répond en streaming SSE au format OpenAI (/chat/completions) ou Anthropic
(/messages). Usage : python3 mock_llm.py [port]  (défaut 8765)
MOCK_429=N : refuse les N premières requêtes en HTTP 429 (test des nouveaux essais).
MOCK_DAILY=1 : refuse tout en 429 « quota journalier » (comme OpenRouter gratuit).
MOCK_SHOW_PROMPT=1 : affiche le message utilisateur reçu.
Réponses avec balises de leviers selon le message : point stratégique, alerte,
« défends », « donne », « frappe », « tortue » (pour tester l'étape 3)."""
import json, os, re, sys, time
from http.server import BaseHTTPRequestHandler, HTTPServer

REPLY = "Bien reçu, je garde un œil sur la mer. Ton flanc nord me paraît léger, renforce-le avec de l'anti-air."

def reply_for(prompt):
    last = prompt.strip().split('\n')[-1].lower()
    if last.startswith('signal') or last.startswith('ordre dlai'):
        # promesse de don sans balise : le pont doit la retirer
        return "Vu, rien de repéré en zone NE pour l'instant. Je t'envoie 500 de masse pour suivre."
    if 'fais ton point stratégique' in last:
        return "Je passe en économie, mon revenu est trop bas. [[eco prioritaire 4]] [[acu avancer 3]] [[production air 4]] [[rechercher pv_acu]]"
    if 'alerte automatique' in last:
        return "Attention, grosse attaque au sud-ouest, j'envoie mon groupe. [[defendre base]]"
    if 'défends' in last:
        return "J'arrive en zone SO, ils sont nombreux. J'envoie tout mon groupe. Troisième phrase de trop. [[defendre SO]]"
    if 'donne' in last:
        return "Je t'envoie 300 de masse. [[donner masse 300]]"
    if 'frappe' in last:
        return "Je frappe leurs extracteurs au nord-est. [[frapper NE]] [[frapper XX]]"
    if 'tortue' in last:
        return "Je me mets en défense pour 3 minutes. [[posture tortue 3]]"
    return REPLY

REFUSE = [int(os.environ.get('MOCK_429', '0'))]

def tag_to_tool(tag):
    """Balise [[...]] du faux LLM → appel d'outil équivalent (quand le pont envoie des outils)."""
    w = tag.split()
    if w[0] in ('defendre', 'tenir', 'frapper'):
        return 'ordre', {'action': w[0], 'zone': w[1]}
    if w[0] == 'donner':
        a = {'ressource': w[1]}
        if len(w) > 2: a['montant'] = int(w[2])
        return 'don', a
    if w[0] == 'production':
        return 'production', {'orientation': w[1], 'minutes': int(w[2])}
    if w[0] == 'posture':
        return 'posture', {'posture': w[1], 'minutes': int(w[2])}
    if w[0] == 'eco':
        return 'eco', {'mode': w[1], 'minutes': int(w[2])}
    if w[0] == 'acu':
        return 'acu', {'mode': w[1], 'minutes': int(w[2])}
    if w[0] == 'rechercher':
        return 'recherche', {'cible': w[1]}
    return w[0], {}


class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['content-length'])))
        msgs = body.get('messages', [])
        sys.stderr.write(f"[mock] {self.path} modèle={body.get('model')} auth={'oui' if self.headers.get('authorization') or self.headers.get('x-api-key') else 'non'}\n")
        if os.environ.get('MOCK_DAILY'):
            sys.stderr.write("[mock] → 429 quota journalier\n")
            self.send_response(429); self.end_headers()
            self.wfile.write(b'{"error":{"message":"Rate limit exceeded: free-models-per-day.","code":429}}'); return
        if REFUSE[0] > 0:
            REFUSE[0] -= 1
            sys.stderr.write("[mock] → 429\n")
            self.send_response(429); self.send_header('retry-after', '1'); self.end_headers()
            self.wfile.write(b'{"error":{"message":"rate limited"}}'); return
        m = re.search(r"personnage de ([\w-]+)", msgs[-1]['content'] if msgs else '')
        if m:
            sys.stderr.write(f"[mock] personnage de {m.group(1)}\n")
        if os.environ.get('MOCK_SHOW_PROMPT'):
            sys.stderr.write("[mock] prompt :\n" + msgs[-1]['content'] + "\n")
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.end_headers()
        reply = reply_for(msgs[-1]['content'] if msgs else '')
        calls = []
        tool_names = {(t.get('function') or t).get('name') for t in body.get('tools', [])}
        if tool_names:
            # outils proposés : les balises deviennent des appels d'outils
            for tag in re.findall(r'\[\[(.*?)\]\]', reply):
                calls.append(tag_to_tool(tag))
            reply = re.sub(r'\s*\[\[.*?\]\]', '', reply)
            if 'dire' in tool_names and reply.strip() and reply.strip() != 'RAS' and not os.environ.get('MOCK_FREE_TEXT'):
                # le chat passe par l'outil dire ; un peu de réflexion libre reste en texte
                calls.insert(0, ('dire', {'texte': reply.strip()}))
                reply = 'Je réfléchis.'
            sys.stderr.write(f"[mock] outils proposés : {sorted(tool_names)} ; appels : {calls}\n")
        if body.get('reasoning') or (body.get('thinking') or {}).get('type') == 'adaptive':
            sys.stderr.write("[mock] réflexion demandée\n")
        words = reply.split(' ')
        anthropic = self.path.endswith('/messages')
        if anthropic:
            self.wfile.write(b'data: {"type":"message_start","message":{"usage":{"input_tokens":1500,"output_tokens":1}}}\n\n')
        def send(obj):
            self.wfile.write(f"data: {json.dumps(obj, ensure_ascii=False)}\n\n".encode()); self.wfile.flush()
        for w in words:
            time.sleep(0.05)
            t = w + ' '
            send({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": t}} if anthropic
                 else {"choices": [{"delta": {"content": t}, "finish_reason": None}]})
        for n, (name, args) in enumerate(calls):
            a = json.dumps(args, ensure_ascii=False)
            if anthropic:
                send({"type": "content_block_start", "index": n + 1, "content_block": {"type": "tool_use", "id": f"t{n}", "name": name, "input": {}}})
                send({"type": "content_block_delta", "index": n + 1, "delta": {"type": "input_json_delta", "partial_json": a[:5]}})
                send({"type": "content_block_delta", "index": n + 1, "delta": {"type": "input_json_delta", "partial_json": a[5:]}})
                send({"type": "content_block_stop", "index": n + 1})
            else:
                send({"choices": [{"delta": {"tool_calls": [{"index": n, "id": f"t{n}", "type": "function", "function": {"name": name, "arguments": a[:5]}}]}, "finish_reason": None}]})
                send({"choices": [{"delta": {"tool_calls": [{"index": n, "function": {"arguments": a[5:]}}]}, "finish_reason": None}]})
        # jetons facturés (et coût, comme OpenRouter) en fin de flux
        if anthropic:
            send({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 40}})
        else:
            send({"choices": [{"delta": {}, "finish_reason": "stop"}]})
            send({"choices": [], "usage": {"prompt_tokens": 1500, "completion_tokens": 40, "cost": 0.00017}})
            self.wfile.write(b"data: [DONE]\n\n")

HTTPServer(('127.0.0.1', int(sys.argv[1]) if len(sys.argv) > 1 else 8765), H).serve_forever()

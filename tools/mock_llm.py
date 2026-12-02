#!/usr/bin/env python3
"""Faux serveur LLM local pour tester le pont sans clé API.
Répond en streaming SSE au format OpenAI (/chat/completions) ou Anthropic
(/messages). Usage : python3 mock_llm.py [port]  (défaut 8765)
MOCK_429=N : refuse les N premières requêtes en HTTP 429 (test des nouveaux essais).
MOCK_DAILY=1 : refuse tout en 429 « quota journalier » (comme OpenRouter gratuit).
MOCK_SHOW_PROMPT=1 : affiche le message utilisateur reçu.
Réponses avec balises de leviers selon le message : point stratégique, alerte,
« défends », « donne », « frappe », « tortue » (pour tester l'étape 3)."""
import json, os, sys, time
from http.server import BaseHTTPRequestHandler, HTTPServer

REPLY = "Bien reçu, je garde un œil sur la mer. Ton flanc nord me paraît léger, renforce-le avec de l'anti-air."

def reply_for(prompt):
    last = prompt.strip().split('\n')[-1].lower()
    if last.startswith('signal'):
        # promesse de don sans balise : le pont doit la retirer
        return "Vu, rien de repéré en zone NE pour l'instant. Je t'envoie 500 de masse pour suivre."
    if 'fais ton point stratégique' in last:
        return "Je passe en production air, leur aviation grossit au centre. [[production air 4]]"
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
        if os.environ.get('MOCK_SHOW_PROMPT'):
            sys.stderr.write("[mock] prompt :\n" + msgs[-1]['content'] + "\n")
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.end_headers()
        words = reply_for(msgs[-1]['content'] if msgs else '').split(' ')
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
        # jetons facturés (et coût, comme OpenRouter) en fin de flux
        if anthropic:
            send({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 40}})
        else:
            send({"choices": [{"delta": {}, "finish_reason": "stop"}]})
            send({"choices": [], "usage": {"prompt_tokens": 1500, "completion_tokens": 40, "cost": 0.00017}})
            self.wfile.write(b"data: [DONE]\n\n")

HTTPServer(('127.0.0.1', int(sys.argv[1]) if len(sys.argv) > 1 else 8765), H).serve_forever()

#!/usr/bin/env python3
"""Faux serveur LLM local pour tester le pont sans clé API.
Répond en streaming SSE au format OpenAI (/chat/completions) ou Anthropic
(/messages). Usage : python3 mock_llm.py [port]  (défaut 8765)"""
import json, sys, time
from http.server import BaseHTTPRequestHandler, HTTPServer

REPLY = "Bien reçu, je garde un œil sur la mer. Ton flanc nord me paraît léger, renforce-le avec de l'anti-air."

class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['content-length'])))
        sys.stderr.write(f"[mock] {self.path} modèle={body.get('model')} auth={'oui' if self.headers.get('authorization') or self.headers.get('x-api-key') else 'non'}\n")
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.end_headers()
        words = REPLY.split(' ')
        anthropic = self.path.endswith('/messages')
        def send(obj):
            self.wfile.write(f"data: {json.dumps(obj, ensure_ascii=False)}\n\n".encode()); self.wfile.flush()
        for w in words:
            time.sleep(0.05)
            t = w + ' '
            send({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": t}} if anthropic
                 else {"choices": [{"delta": {"content": t}, "finish_reason": None}]})
        if anthropic:
            send({"type": "message_delta", "delta": {"stop_reason": "end_turn"}})
        else:
            send({"choices": [{"delta": {}, "finish_reason": "stop"}]})
            self.wfile.write(b"data: [DONE]\n\n")

HTTPServer(('127.0.0.1', int(sys.argv[1]) if len(sys.argv) > 1 else 8765), H).serve_forever()

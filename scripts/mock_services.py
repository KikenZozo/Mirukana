#!/usr/bin/env python3
"""Local stand-ins for the two third-party services, for the end-to-end test (127.0.0.1:7002):
  POST /            -> AniList GraphQL (one title)
  GET  /dict/manifest.json, /dict/jmdict.json -> the project's dictionary asset (tiny jmdict-simplified file)
  GET  /mappings?... -> the AniList->Kitsu id mapping service (no counterpart)
Used with IMMERSION_ANILIST_ENDPOINT, IMMERSION_DICT_MANIFEST_URL and IMMERSION_ID_MAP_ENDPOINT. Nothing here ships with the app."""
import hashlib, json
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT = 7002
W = lambda i, kanji, kana, pos, gloss: {"id": str(i), "kanji": [{"common": True, "text": kanji}] if kanji else [],
    "kana": [{"common": True, "text": kana}], "sense": [{"partOfSpeech": pos, "gloss": [{"lang": "eng", "text": gloss}]}]}
DICT = json.dumps({"version": "mock", "languages": ["eng"], "words": [
    W(1, "日本語", "にほんご", ["n"], "Japanese (language)"), W(2, "字幕", "じまく", ["n"], "subtitles"),
    W(3, None, "これ", ["pn"], "this"), W(4, None, "は", ["prt"], "topic marker"), W(5, None, "の", ["prt"], "possessive"),
    W(6, None, "です", ["aux-v"], "to be")]}, ensure_ascii=False).encode()
SHA = hashlib.sha256(DICT).hexdigest()
MEDIA = {"id": 1, "title": {"romaji": "E2E demo", "english": "E2E demo", "native": "テスト"}, "coverImage": {"large": ""},
         "description": "Mock title for the end-to-end test.", "genres": ["Drama"], "tags": [], "seasonYear": 2024,
         "format": "TV", "episodes": 12, "averageScore": 80}


class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass

    def _send(self, body, ctype="application/json"):
        self.send_response(200); self.send_header("Content-Type", ctype); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        self._send(json.dumps({"data": {"Page": {"media": [MEDIA]}}}).encode())

    def do_GET(self):
        if self.path == "/dict/manifest.json":
            self._send(json.dumps({"version": "2027-01-01", "url": f"http://127.0.0.1:{PORT}/dict/jmdict.json", "sha256": SHA,
                                   "size_bytes": len(DICT), "license": "CC BY-SA 4.0", "languages": ["eng"]}).encode())
        elif self.path.startswith("/mappings"):
            self._send(json.dumps({"data": []}).encode())  # id mapping service: no counterpart for this title
        elif self.path == "/dict/jmdict.json":
            self._send(DICT)
        else:
            self.send_error(404)


HTTPServer(("127.0.0.1", PORT), H).serve_forever()

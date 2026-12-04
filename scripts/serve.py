"""Serve only the browser assets and the demo sources on loopback."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
FILES = {
    "/": ("web/index.html", "text/html; charset=utf-8"),
    "/style.css": ("web/style.css", "text/css; charset=utf-8"),
    "/app.js": ("web/app.js", "text/javascript; charset=utf-8"),
    "/media.js": ("web/media.js", "text/javascript; charset=utf-8"),
    "/spliceworks.wasm": ("web/spliceworks.wasm", "application/wasm"),
    "/fixtures/clip-a.mkv": ("fixtures/clip-a.mkv", "video/x-matroska"),
    "/fixtures/clip-b.mkv": ("fixtures/clip-b.mkv", "video/x-matroska"),
}


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        asset = FILES.get(self.path)
        if asset is None:
            self.send_error(404)
            return
        file, content_type = asset
        candidate = ROOT / file
        if not candidate.is_file():
            self.send_error(404)
            return
        body = candidate.read_bytes()
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 4173
    with ThreadingHTTPServer(("127.0.0.1", port), Handler) as server:
        print(f"SpliceWorks is available at http://127.0.0.1:{port}", flush=True)
        server.serve_forever()

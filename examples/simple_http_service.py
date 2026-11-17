#!/usr/bin/env python3
"""A tiny HTTP service using only Python's standard library.

Run with: python3 examples/simple_http_service.py
Try:      curl http://localhost:8000/
          curl http://localhost:8000/health
          curl http://localhost:8000/hello?name=Sam
"""

from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from urllib.parse import parse_qs, urlsplit


class Handler(BaseHTTPRequestHandler):
    def _send(self, status, body, content_type):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        request = urlsplit(self.path)
        if request.path == "/health":
            body = json.dumps({"status": "ok"}).encode("utf-8") + b"\n"
            content_type = "application/json; charset=utf-8"
        elif request.path == "/":
            body = b"Hello from a simple Python HTTP service!\n"
            content_type = "text/plain; charset=utf-8"
        elif request.path == "/hello":
            name = parse_qs(request.query).get("name", ["world"])[0]
            body = f"Hello, {name}!\n".encode("utf-8")
            content_type = "text/plain; charset=utf-8"
        else:
            body = b"Not found\n"
            content_type = "text/plain; charset=utf-8"
            self._send(404, body, content_type)
            return

        self._send(200, body, content_type)


if __name__ == "__main__":
    server = HTTPServer(("127.0.0.1", 8000), Handler)
    print("Serving on http://127.0.0.1:8000 (Ctrl+C to stop)")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print("\nStopping server")
    finally:
        server.server_close()

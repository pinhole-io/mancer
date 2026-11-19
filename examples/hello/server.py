#!/usr/bin/env python3
"""HTTP server that answers with hello world.

The process listens on 127.0.0.1.
The port comes from the PORT environment variable.
A missing PORT uses 8000.
"""

import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

HOST = "127.0.0.1"
HELLO = b"Hello, world\n"
NOT_FOUND = b"Not found\n"


class Handler(BaseHTTPRequestHandler):
    def do_GET(self) -> None:
        path = urlsplit(self.path).path
        if path != "/":
            self._send(404, NOT_FOUND)
            return
        self._send(200, HELLO)

    def _send(self, status: int, body: bytes) -> None:
        self.send_response(status)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Server(ThreadingHTTPServer):
    """Loopback HTTP server. Request threads do not keep the process alive."""

    daemon_threads = True
    allow_reuse_address = True


def port_from_env() -> int:
    raw = os.environ.get("PORT", "8000")
    try:
        port = int(raw)
    except ValueError as error:
        raise SystemExit("PORT must be an integer") from error
    if not 1 <= port <= 65535:
        raise SystemExit("PORT must be from 1 to 65535")
    return port


def main() -> None:
    port = port_from_env()
    try:
        httpd = Server((HOST, port), Handler)
    except OSError as error:
        raise SystemExit(f"hello cannot listen on {HOST}:{port}: {error}") from error
    print(f"hello listening on http://{HOST}:{port}/", flush=True)
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        httpd.server_close()


if __name__ == "__main__":
    main()

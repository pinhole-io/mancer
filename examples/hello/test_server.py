import os
import threading
import unittest
from http.client import HTTPConnection

import server


class HelloServerTest(unittest.TestCase):
    def test_root_returns_hello_world(self) -> None:
        status, body = request("/")
        self.assertEqual(status, 200)
        self.assertEqual(body, b"Hello, world\n")

    def test_a_query_string_still_returns_hello_world(self) -> None:
        status, body = request("/?name=Sam")
        self.assertEqual(status, 200)
        self.assertEqual(body, b"Hello, world\n")

    def test_other_paths_are_not_found(self) -> None:
        status, body = request("/health")
        self.assertEqual(status, 404)
        self.assertEqual(body, b"Not found\n")

    def test_a_missing_port_defaults_to_8000(self) -> None:
        with patched_port(None):
            self.assertEqual(server.port_from_env(), 8000)

    def test_a_bad_port_is_rejected(self) -> None:
        with patched_port("nope"):
            with self.assertRaises(SystemExit):
                server.port_from_env()
        with patched_port("0"):
            with self.assertRaises(SystemExit):
                server.port_from_env()


def request(path: str) -> tuple[int, bytes]:
    httpd = server.Server((server.HOST, 0), server.Handler)
    thread = threading.Thread(target=httpd.serve_forever, daemon=True)
    thread.start()
    try:
        connection = HTTPConnection(server.HOST, httpd.server_address[1], timeout=2)
        connection.request("GET", path)
        response = connection.getresponse()
        body = response.read()
        status = response.status
        connection.close()
        return status, body
    finally:
        httpd.shutdown()
        thread.join(timeout=2)
        httpd.server_close()


class patched_port:
    def __init__(self, value: str | None) -> None:
        self.value = value
        self.previous = os.environ.get("PORT")

    def __enter__(self) -> None:
        if self.value is None:
            os.environ.pop("PORT", None)
        else:
            os.environ["PORT"] = self.value

    def __exit__(self, *_args: object) -> None:
        if self.previous is None:
            os.environ.pop("PORT", None)
        else:
            os.environ["PORT"] = self.previous


if __name__ == "__main__":
    unittest.main()

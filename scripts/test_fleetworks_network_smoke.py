"""Offline unit tests for loopback bind-collision retry in network and SurrealDB smoke runners."""

import contextlib
import io
import json
from pathlib import Path
import socket
import stat
import sys
import tempfile
import unittest
from unittest import mock

import fleetworks_network_smoke as network_smoke
import test_surreal


class NetworkSmokeBindRetryTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()

    def _write_fake_nlp_binary(self, *, fail_non_bind=False):
        binary = self.root / "fake-argos-api-host.py"
        binary.write_text(
            f"""#!{sys.executable}
import http.server
import json
import os
import sys

args = sys.argv[1:]
port = int(args[args.index("--port") + 1])
if {fail_non_bind!r}:
    sys.stderr.write("fatal: missing required configuration key\\n")
    sys.stderr.flush()
    sys.exit(2)

expected_token = os.environ["FLEETWORKS_INTERNAL_TOKEN"]
expected_host = os.environ["FLEETWORKS_NLP_ALLOWED_HOSTS"]

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def do_GET(self):
        if self.headers.get("Authorization") != f"Bearer {{expected_token}}":
            self.send_response(401)
            self.end_headers()
            return
        if self.headers.get("Host") != expected_host:
            self.send_response(403)
            self.end_headers()
            return
        body = json.dumps({{"service": "fleetworks-nlp", "api_version": 1, "ready": True}}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

class Server(http.server.HTTPServer):
    allow_reuse_address = False

try:
    server = Server(("127.0.0.1", port), Handler)
except OSError as error:
    sys.stderr.write(f"failed to bind 127.0.0.1:{{port}}: {{error}} (os error 98)\\n")
    sys.stderr.flush()
    sys.exit(1)

server.serve_forever()
""",
            encoding="utf-8",
        )
        binary.chmod(stat.S_IRWXU)
        return binary

    def _write_fake_surreal_binary(self, *, fail_non_bind=False):
        binary = self.root / "fake-surreal.py"
        binary.write_text(
            f"""#!{sys.executable}
import signal
import socket
import sys
import time

if sys.argv[1:2] == ["version"]:
    print("3.3.4 for linux on x86_64")
    sys.exit(0)

if {fail_non_bind!r}:
    sys.stderr.write("error: corrupt rocksdb manifest\\n")
    sys.stderr.flush()
    sys.exit(2)

bind_addr = sys.argv[sys.argv.index("--bind") + 1]
host, port_text = bind_addr.rsplit(":", 1)
port = int(port_text)

listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
try:
    listener.bind((host, port))
    listener.listen(5)
except OSError as error:
    sys.stderr.write(f"Failed to bind {{bind_addr}}: {{error}} (os error 48)\\n")
    sys.stderr.flush()
    sys.exit(1)

print("Started rocksdb kvs store", flush=True)
print("Sync mode: every transaction commit", flush=True)
print(f"Listening on {{bind_addr}}", flush=True)

running = True
def stop(_sig, _frame):
    global running
    running = False

signal.signal(signal.SIGTERM, stop)
listener.settimeout(0.1)
while running:
    try:
        conn, _ = listener.accept()
        conn.close()
    except socket.timeout:
        pass
listener.close()
""",
            encoding="utf-8",
        )
        binary.chmod(stat.S_IRWXU)
        return binary

    def test_bind_collision_markers_detect_linux_and_macos_errors(self):
        for sample in (
            "Error: Address already in use (os error 98)",
            "failed to listen: os error 48",
            "bind failed: ADDRESS ALREADY IN USE",
        ):
            with self.subTest(sample=sample):
                self.assertTrue(network_smoke.is_bind_collision_log(sample))
                self.assertTrue(test_surreal.is_bind_collision_log(sample))
        for non_bind in ("", "missing required secret", "permission denied (os error 13)"):
            with self.subTest(non_bind=non_bind):
                self.assertFalse(network_smoke.is_bind_collision_log(non_bind))
                self.assertFalse(test_surreal.is_bind_collision_log(non_bind))

    def test_confirmed_bind_collision_retries_with_fresh_ports_and_succeeds(self):
        binary = self._write_fake_nlp_binary()
        with socket.socket() as blocker:
            blocker.bind(("127.0.0.1", 0))
            blocker.listen(1)
            occupied_port = blocker.getsockname()[1]
            fresh_port = network_smoke.free_ports(1)[0]
            seen_ports = []

            def scripted_ports(count):
                self.assertEqual(count, 1)
                chosen = occupied_port if not seen_ports else fresh_port
                seen_ports.append(chosen)
                return [chosen]

            with (
                mock.patch.object(network_smoke, "free_ports", side_effect=scripted_ports),
                contextlib.redirect_stdout(io.StringIO()),
            ):
                network_smoke.exercise_nlp(self.root, binary)
            self.assertEqual(seen_ports, [occupied_port, fresh_port])

    def test_non_bind_startup_failure_fails_immediately_without_retry(self):
        binary = self._write_fake_nlp_binary(fail_non_bind=True)
        attempts = []

        def tracked_ports(count):
            ports = network_smoke.free_ports(count)
            attempts.append(ports)
            return ports

        orig_free_ports = network_smoke.free_ports
        with mock.patch.object(network_smoke, "free_ports", side_effect=lambda c: attempts.append(c) or orig_free_ports(c)):
            with self.assertRaisesRegex(RuntimeError, "service exited with 2") as ctx:
                network_smoke.exercise_nlp(self.root, binary)
        self.assertNotIsInstance(ctx.exception, network_smoke.BindCollisionError)
        self.assertEqual(len(attempts), 1)

    def test_exceeding_max_attempts_raises_bind_collision_cleanly(self):
        attempts = 0

        def always_collides():
            nonlocal attempts
            attempts += 1
            raise network_smoke.BindCollisionError(f"collision {attempts}")

        with self.assertRaisesRegex(network_smoke.BindCollisionError, "collision 3"):
            network_smoke.run_with_bind_retry(always_collides, max_attempts=3)
        self.assertEqual(attempts, 3)

    def test_wait_for_raises_bind_collision_only_when_log_confirms_it(self):
        bind_log = self.root / "bind.log"
        bind_log.write_text("Address already in use (os error 98)\n", encoding="utf-8")
        other_log = self.root / "other.log"
        other_log.write_text("invalid TLS configuration\n", encoding="utf-8")

        exited = mock.Mock()
        exited.poll.return_value = 1
        exited.returncode = 1

        with self.assertRaises(network_smoke.BindCollisionError):
            network_smoke.wait_for(exited, 12345, "/health", log_path=bind_log)

        with self.assertRaises(RuntimeError) as ctx:
            network_smoke.wait_for(exited, 12345, "/health", log_path=other_log)
        self.assertNotIsInstance(ctx.exception, network_smoke.BindCollisionError)

    def test_surreal_smoke_retries_bind_collision_and_fails_fast_on_other_errors(self):
        binary = self._write_fake_surreal_binary()
        with socket.socket() as blocker:
            blocker.bind(("127.0.0.1", 0))
            blocker.listen(1)
            occupied_port = blocker.getsockname()[1]
            fresh_port = test_surreal.free_port()
            seen = []

            def scripted_port():
                chosen = occupied_port if not seen else fresh_port
                seen.append(chosen)
                return chosen

            with (
                mock.patch.object(test_surreal, "free_port", side_effect=scripted_port),
                contextlib.redirect_stdout(io.StringIO()),
            ):
                test_surreal.smoke(binary, "3.3.4", max_attempts=3)
            self.assertEqual(seen, [occupied_port, fresh_port])

            # Exhausting max_attempts on a permanently occupied port exits cleanly.
            exhausted = []
            with mock.patch.object(test_surreal, "free_port", side_effect=lambda: exhausted.append(occupied_port) or occupied_port):
                with self.assertRaises(SystemExit) as ctx:
                    test_surreal.smoke(binary, "3.3.4", max_attempts=2)
            self.assertIn("os error 48", str(ctx.exception))
            self.assertEqual(len(exhausted), 2)

        bad_binary = self._write_fake_surreal_binary(fail_non_bind=True)
        non_bind_calls = []
        orig_free_port = test_surreal.free_port
        with mock.patch.object(test_surreal, "free_port", side_effect=lambda: non_bind_calls.append(1) or orig_free_port()):
            with self.assertRaises(SystemExit) as ctx:
                test_surreal.smoke(bad_binary, "3.3.4", max_attempts=3)
        self.assertIn("corrupt rocksdb manifest", str(ctx.exception))
        self.assertEqual(len(non_bind_calls), 1)


if __name__ == "__main__":
    unittest.main()

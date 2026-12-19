"""Exercise the published CLI against ephemeral TCP peers, not hardware."""
from pathlib import Path
import socket
import subprocess
import sys
import unittest
from concurrent.futures import ThreadPoolExecutor

CLI = Path(__file__).with_name("rtt_bridge.py")


class BridgeTest(unittest.TestCase):
    def run_cli(self, *args):
        return subprocess.run(
            [sys.executable, str(CLI), *args], capture_output=True, timeout=8, check=False
        )

    def test_raw_binary_early_eof_and_fresh_connection(self):
        with socket.socket() as server, ThreadPoolExecutor(max_workers=1) as pool:
            server.bind(("127.0.0.1", 0))
            server.settimeout(4)
            server.listen()

            def serve():
                with server.accept()[0] as first:
                    first.settimeout(4)
                    with first.makefile("rb") as stream:
                        self.assertEqual(stream.read(3), b"\x00\xff\x0d")
                    first.sendall(b"\xff\x00")
                with server.accept()[0] as second:
                    second.settimeout(4)
                    second.sendall(b"\x0a\x00\xff")
                    second.shutdown(socket.SHUT_WR)
                    self.assertEqual(second.recv(16), b"")

            fixture = pool.submit(serve)
            port = str(server.getsockname()[1])
            result = self.run_cli("--port", port, "--bytes", "4", "--send-hex", "00 ff 0d")
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn(b"early EOF (2/4 bytes)", result.stderr)
            self.assertEqual(bytes.fromhex(result.stdout.decode()), b"\xff\x00")

            result = self.run_cli("--port", port, "--bytes", "3")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(bytes.fromhex(result.stdout.decode()), b"\x0a\x00\xff")
            fixture.result()

    def test_silent_bridge_returns_timeout(self):
        with socket.socket() as server, ThreadPoolExecutor(max_workers=1) as pool:
            server.bind(("127.0.0.1", 0))
            server.settimeout(4)
            server.listen()

            def serve():
                with server.accept()[0] as peer:
                    peer.settimeout(4)
                    self.assertEqual(peer.recv(16), b"")

            fixture = pool.submit(serve)
            result = self.run_cli("--port", str(server.getsockname()[1]), "--timeout", "0.5")
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertEqual(result.stdout, b"")
            self.assertIn(b"RTT bridge:", result.stderr)
            fixture.result()

    def test_invalid_destination_and_bounds_are_rejected_before_connecting(self):
        for args in (("--host", "192.0.2.1"), ("--timeout", "nan"), ("--bytes", "0"), ("--port", "65536")):
            with self.subTest(args=args):
                result = self.run_cli(*args)
                self.assertEqual(result.returncode, 2)
                self.assertIn(b"error:", result.stderr)


if __name__ == "__main__":
    unittest.main()

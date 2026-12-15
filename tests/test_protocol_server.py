import socket
import subprocess
import sys
import unittest
from pathlib import Path

import protocol_server as server


class ProtocolServerTests(unittest.TestCase):
    def test_automation_responses_and_tick(self):
        peer = server.Peer("automation")
        self.assertEqual(peer.feed(b"AT\r"), [b"OK\r\n"])
        self.assertEqual(peer.feed(b"\nPING\r\nECHO hello\nPONG\r"), [b"PONG\r\n", b"hello\r\n"])
        self.assertEqual(peer.tick(), b"TRIGGER\r\n")

    def test_gh3220_fragmented_registers_and_isolation(self):
        peer = server.Peer("gh3220")
        write = server.gh3220_packet(3, bytes.fromhex("01 01 12 34 ab cd"))
        read = server.gh3220_packet(3, bytes.fromhex("00 01 12 34"))
        self.assertEqual(peer.feed(b"noise" + write[:2]), [])
        self.assertEqual(peer.feed(write[2:] + read), [
            write, server.gh3220_packet(3, bytes.fromhex("00 01 12 34 ab cd"))])
        self.assertEqual(server.Peer("gh3220").feed(read), [
            server.gh3220_packet(3, bytes.fromhex("00 01 12 34 00 00"))])
        self.assertEqual(peer.feed(read[:-1] + bytes([read[-1] ^ 1])), [])
        self.assertEqual(len(peer.feed(read)), 1)

    def test_ghrpc_fragmented_version_and_wrong_checksum(self):
        peer = server.Peer("ghrpc")
        key = b"GH3X_GetVersion"
        packet = server.ghrpc_packet(key, None, b"\x59\x00")
        response = server.ghrpc_packet(key, None, b"\x5d\x03V01")
        for split in range(len(packet) + 1):
            candidate = server.Peer("ghrpc")
            self.assertEqual(candidate.feed(packet[:split]) + candidate.feed(packet[split:]), [response])
        self.assertEqual(peer.feed(packet[:-1] + bytes([packet[-1] ^ 1]) + packet), [response])

    def test_gh_streams_start_and_stop(self):
        gh = server.Peer("gh3220")
        self.assertEqual(gh.tick(), b"")
        payload = bytes.fromhex("00 00 00 02 00 00 00")
        self.assertEqual(gh.feed(server.gh3220_packet(12, payload)), [server.gh3220_packet(12, b"\1")])
        self.assertEqual(gh.tick(), b"")
        self.assertEqual(gh.feed(server.gh3220_packet(16, b"\0" + payload[3:])),
                         [server.gh3220_packet(16, b"\0")])
        self.assertEqual(gh.feed(server.gh3220_packet(12, payload)), [server.gh3220_packet(12, b"\0")])
        self.assertEqual(gh.feed(server.gh3220_packet(0x25, b"\0")),
                         [server.gh3220_packet(0x25, bytes.fromhex("01 00 00 00 02"))])
        gh_frame = gh.tick()
        self.assertEqual(gh_frame[:13], bytes.fromhex("aa 11 0b 1f 01 05 00 00 00 11 00 17 00"))
        self.assertEqual(gh_frame[-1], server.gh3220_crc(gh_frame[:-1]))
        self.assertNotEqual(gh.tick(), gh_frame)
        gh.feed(server.gh3220_packet(12, b"\1" + payload[1:]))
        self.assertEqual(gh.tick(), b"")
        self.assertEqual(gh.feed(server.gh3220_packet(0x25, b"\0")),
                         [server.gh3220_packet(0x25, bytes.fromhex("01 00 00 00 00"))])

        rpc = server.Peer("ghrpc")
        self.assertEqual(rpc.tick(), b"")
        key = b"GH3X_SwFunctionCmd"
        params = bytes.fromhex("29 02 00 00 00 59 00")
        self.assertEqual(rpc.feed(server.ghrpc_packet(key, 1, params)), [
            server.ghrpc_packet(key, None, bytes.fromhex("19 02 19 01"))])
        # Exact unsigned-u8 array. G header 0x105, raw=[1000,2000],
        # ACC=[0,0,0], frame index 0, function 1 (zigzag varints).
        self.assertEqual(rpc.tick(), bytes.fromhex(
            "aa 11 11 80 47 5d 0d 8a 04 04 d0 0f a0 1f 06 00 00 00 00 02 69"
        ))
        rpc.feed(server.ghrpc_packet(key, 2, params[:-1] + b"\1"))
        self.assertEqual(rpc.tick(), b"")

    def test_default_waveforms_move_and_resync(self):
        for name in server.STREAMS:
            with self.subTest(name=name):
                peer = server.Peer(name)
                self.assertNotEqual(peer.tick(), peer.tick())
        peer = server.Peer("justfloat")
        self.assertEqual(peer.start(), bytes.fromhex("00 00 80 7F"))
        self.assertEqual(peer.tick()[-4:], bytes.fromhex("00 00 80 7F"))

    def test_serial_style_fragmented_reads(self):
        # Simulate fragmented serial reads in the same transport loop as TCP.
        reads = iter([b"AT\r", b"\n", b"", None])
        writes = []
        server.serve_peer(server.Peer("automation"), lambda: next(reads), writes.append, 0, 0)
        self.assertEqual(writes, [b"OK\r\n"])

    def test_automation_local_tcp(self):
        with subprocess.Popen(
            [sys.executable, "-B", str(Path(server.__file__)), "--protocol", "automation", "--tcp", "0"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        ) as process:
            try:
                port = int(process.stdout.readline().strip().rsplit(":", 1)[1])
                with socket.create_connection(("127.0.0.1", port), timeout=2) as client:
                    client.sendall(b"PI")
                    client.sendall(b"NG\r\n")
                    with client.makefile("rb") as reader:
                        self.assertEqual(reader.readline(), b"PONG\r\n")
                with socket.create_connection(("127.0.0.1", port), timeout=2) as client:
                    client.sendall(b"AT\r\n")
                    with client.makefile("rb") as reader:
                        self.assertEqual(reader.readline(), b"OK\r\n")
            finally:
                process.terminate()
                process.communicate(timeout=3)


if __name__ == "__main__":
    unittest.main()

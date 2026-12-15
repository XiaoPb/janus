"""Independent Janus protocol peer for manual local end-to-end checks."""

import argparse
import math
import socket
import struct
import time

SYNC = b"\xaa\x11"
FLOAT_END = b"\x00\x00\x80\x7f"
STREAMS = {
    "plain", "delimited", "regex", "json-lines",
    "wave-text", "wave-regex", "justfloat", "wave-binary",
}


def gh3220_crc(data):
    crc = 0xFF
    for value in data:
        crc ^= value
        for _ in range(8):
            crc = ((crc << 1) ^ (7 if crc & 128 else 0)) & 255
    return crc


def gh3220_packet(op, payload):
    body = SYNC + bytes([op, len(payload)]) + payload
    return body + bytes([gh3220_crc(body)])


def ghrpc_packet(key, invoke, params):
    if len(key) == 1 and invoke is None:
        body = b"\x80" + key
    else:
        body = bytes([0x9E if invoke is None else 0xDE, len(key)]) + key
    if invoke is not None:
        body += bytes([invoke])
    body += params
    return SYNC + bytes([len(body)]) + body + bytes([sum(body) & 255])


class Peer:
    def __init__(self, protocol):
        self.protocol = protocol
        self.pending = bytearray()
        self.regs = {}
        self.staged = None
        self.mode = None
        self.configured_mask = 0
        self.active_mask = 0
        self.mpt = 0
        self.step = 0

    def start(self):
        return FLOAT_END if self.protocol == "justfloat" else b""

    def tick(self):
        i = self.step
        x = round(math.sin(i * 0.2) * 100)
        samples = {
            "automation": lambda: b"TRIGGER\r\n",
            "plain": lambda: f"{x}\n".encode(),
            "delimited": lambda: f"{x},{i % 250},{100 - x},fixture\n".encode(),
            "regex": lambda: f"T={x / 10:.1f},test\n".encode(),
            "json-lines": lambda: f'{{"a":{{"b":{x}}},"index":{i}}}\n'.encode(),
            "wave-text": lambda: f"ADC={1023 + x} temp={x / 10:.1f}\n".encode(),
            "wave-regex": lambda: f"T={x / 10:.1f}C H={45 + i % 20}%\n".encode(),
            "justfloat": lambda: struct.pack("<fff", x, i % 250, 100 - x) + FLOAT_END,
            "wave-binary": lambda: b"\xaa\x55" + struct.pack("<hhHf", x, -x, i % 65536, x / 10),
            "gh3220": lambda: self.gh3220_sample(i, x),
            "ghrpc": lambda: self.ghrpc_sample(i, x),
        }
        result = samples[self.protocol]() if self.protocol in samples else b""
        if result:
            self.step += 1
        return result

    def gh3220_sample(self, i, x):
        frames = bytearray()
        # Layout from crates/janus-protocols/src/gh3220/samples.rs.
        for function in range(32):
            if self.active_mask & (1 << function):
                record = bytes([i % 256]) + struct.pack(">hhh", x, -x, i % 512)
                record += struct.pack(">IIII", 1000 + x, 2000 - x, 0, 0)
                payload = bytes([function, 5, 0, 0, 0, 0x11, 0, len(record)]) + record
                frames.extend(gh3220_packet(0x0B, payload))
        return bytes(frames)

    def ghrpc_sample(self, i, x):
        frames = bytearray()
        for function in range(32):
            if self.active_mask & (1 << function):
                encoded = bytearray()
                # Zigzag/varint G record: raw (2), ACC (3), frame count, function ID.
                for value in (0x105, 2, 1000 + x, 2000 - x, 3, x, -x, i % 512, i % 2**31, function):
                    n = 2 * value if value >= 0 else -2 * value - 1
                    while n > 127:
                        encoded.append((n & 127) | 128)
                        n >>= 7
                    encoded.append(n)
                frames.extend(ghrpc_packet(b"G", None, bytes([0x5D, len(encoded)]) + encoded))
        return bytes(frames)

    def feed(self, data):
        if self.protocol in STREAMS:
            return []
        if self.protocol == "automation":
            self.pending.extend(data)
            replies = []
            while True:
                ends = [self.pending.find(sep) for sep in (b"\r", b"\n")]
                end = min((i for i in ends if i >= 0), default=-1)
                if end < 0:
                    break
                command = bytes(self.pending[:end])
                del self.pending[:end + 1]
                if len(command) > 4096:
                    continue
                if command == b"AT":
                    replies.append(b"OK\r\n")
                elif command == b"PING":
                    replies.append(b"PONG\r\n")
                elif command.startswith(b"ECHO ") and len(command) <= 4096:
                    replies.append(command[5:] + b"\r\n")
            if len(self.pending) > 4096:
                self.pending.clear()
            return replies
        self.pending.extend(data)
        replies = []
        while True:
            start = self.pending.find(SYNC)
            if start < 0:
                self.pending[:] = b"\xaa" if self.pending.endswith(b"\xaa") else b""
                break
            del self.pending[:start]
            if len(self.pending) < 4:
                break
            n = (5 + self.pending[3]) if self.protocol == "gh3220" else (4 + self.pending[2])
            if len(self.pending) < n:
                break
            frame = bytes(self.pending[:n])
            checksum = gh3220_crc(frame[:-1]) if self.protocol == "gh3220" else sum(frame[3:-1]) & 255
            if frame[-1] != checksum:
                del self.pending[0]
                continue
            del self.pending[:n]
            if self.protocol == "gh3220":
                reply = self.gh3220_reply(frame[2], frame[4:-1])
                if reply is not None:
                    replies.append(gh3220_packet(frame[2], reply))
            else:
                reply = self.ghrpc_reply(frame[3:-1])
                if reply:
                    replies.append(reply)
        return replies

    def gh3220_reply(self, op, p):
        if op == 0x19 and len(p) == 1:
            return p + b"\x03V01"
        if op == 0xA0:
            return b"\xe9"
        if op == 0x25:
            return b"\x01" + struct.pack(">I", self.active_mask)
        if op == 0xA2 and p == b"\x01":
            return b"\x01\x02\x07\x09\x00\x00"
        if op == 0x03 and len(p) >= 4 and 1 <= p[1] <= 125:
            count, base = p[1], int.from_bytes(p[2:4], "big")
            keys = [(base + 2 * i) & 0xFFFF for i in range(count)]
            if p[0] == 0 and len(p) == 4:
                return p + struct.pack(f">{count}H", *(self.regs.get(key, 0) for key in keys))
            if p[0] == 1 and len(p) == 4 + count * 2:
                self.regs.update(zip(keys, struct.unpack(f">{count}H", p[4:])))
                return p
        if op == 0xA1 and p and len(p) % 4 == 0:
            self.regs.update(struct.iter_unpack(">HH", p))
            return b"\x00"
        if op == 0x10 and len(p) == 5:
            if p[0] > 6:
                return b"\x01"
            self.mode = p[0]
            self.configured_mask = int.from_bytes(p[1:], "little")
            return b"\x00"
        if op == 0x10 and p in (b"\x07", b"\x03"):
            # Separate factory enter/exit shape, not sampling configuration.
            return b"\x00"
        if op == 0x0C and len(p) == 7 and p[0] in (0, 1):
            mask = int.from_bytes(p[3:], "little")
            if not mask:
                return b"\x01"
            if p[0] == 0:
                if self.mode is None or mask & ~self.configured_mask:
                    return b"\x01"
                self.active_mask |= mask
            else:
                self.active_mask &= ~mask
            return b"\x00"
        if op == 5 and p and len(p) == 1 + p[0]:
            return p[:p[0]]
        if op == 0x26 and len(p) == 2:
            return b""
        if op in (0x12, 0x13, 0x17, 0x1C) and len(p) == {0x12: 2, 0x13: 2, 0x17: 1, 0x1C: 7}[op]:
            return b"\x00"
        if op == 0x80 and len(p) == 1:
            self.mpt = p[0]
            return b"\x00"
        if op == 0x81 and len(p) == 1:
            return bytes([self.mpt, 1, 10, 12])
        if op == 0x82 and len(p) == 1:
            self.mpt = 0
            return b"\x00"
        if op == 0x83 and len(p) == 1:
            return bytes([self.mpt, bool(self.mpt)])
        return None

    def ghrpc_reply(self, body):
        if len(body) < 4 or body[0] not in (0x9E, 0xDE) or not 2 <= body[1] <= 31:
            return None
        key_end = 2 + body[1]
        end = key_end + (body[0] == 0xDE)
        if end > len(body):
            return None
        key, p = body[2:key_end], body[end:]
        invoke = body[key_end] if end > key_end else None
        if invoke is None:
            if key == b"GH3X_GetVersion" and len(p) == 2 and p[0] == 0x59:
                return ghrpc_packet(key, None, b"\x5d\x03V01")
            if key == b"get_chip_link_status" and p == b"\x59\x00":
                return ghrpc_packet(key, None, b"\x5e\x01\x01")
            if key == b"F_GetMode" and p == b"\x59\x01":
                return ghrpc_packet(key, None, b"\x65\x01" + struct.pack("<H", self.mode if self.mode is not None else 3))
            if key == b"GH3X_RegsReadCmd" and len(p) == 8 and p[0] == 0x21 and p[3] == 0x6A:
                start, count = int.from_bytes(p[1:3], "little"), int.from_bytes(p[4:], "little")
                if 1 <= count <= 100:
                    words = (self.regs.get((start + 2 * i) & 0xFFFF, 0) for i in range(count))
                    params = bytes([0x65, count]) + struct.pack(f"<{count}H", *words)
                    return ghrpc_packet(key, None, params)
            return None
        def secure(ok):
            return ghrpc_packet(key, None, bytes([25, 2 if ok else 3, 25, invoke]))
        if key in (b"GH3X_RegsWriteCmd", b"GH3X_RegsListWriteCmd"):
            if len(p) < 6 or p[0] != 0x65 or p[1] * 2 != len(p) - 2 or p[1] % 2:
                return secure(False)
            pairs = list(struct.iter_unpack("<HH", p[2:]))
            if key == b"GH3X_RegsWriteCmd":
                self.regs.update(pairs)
            elif self.staged is not None and len(self.staged) + len(pairs) <= 300:
                self.staged.extend(pairs)
            else:
                return secure(False)
            return secure(True)
        if key == b"download_config":
            if p == b"\x59\x00" and self.staged is None:
                self.staged = []
                return secure(True)
            if p == b"\x59\x01" and self.staged:
                self.regs.update(self.staged)
                self.staged = None
                return secure(True)
            return secure(False)
        if key in (b"GHSetWorkModeCmd", b"F_SetMode") and len(p) == 2 and p[0] == 89:
            self.mode = p[1]
            return secure(True)
        if key == b"GH3X_ChipCtrl" and len(p) == 2 and p[0] == 89:
            return secure(True)
        if key == b"GH3X_SwFunctionCmd" and len(p) == 7 and (p[0], p[5]) == (41, 89) and p[6] in (0, 1):
            mask = int.from_bytes(p[1:5], "little")
            if p[6] == 0:
                self.active_mask |= mask
            else:
                self.active_mask &= ~mask
            return secure(True)
        if key == b"GH3X_RegBitFieldWriteCmd" and len(p) == 10 and (p[0], p[3], p[5], p[7]) == (33, 25, 25, 97):
            addr, value = int.from_bytes(p[1:3], "little"), int.from_bytes(p[8:10], "little")
            low, high = p[4], p[6]
            if not 0 <= low <= high < 16 or value >= 1 << (high - low + 1):
                return secure(False)
            mask = ((1 << (high - low + 1)) - 1) << low
            self.regs[addr] = (self.regs.get(addr, 0) & ~mask) | (value << low)
            return secure(True)
        return None


def serve_peer(peer, read, write, interval, count):
    start = peer.start()
    if start:
        write(start)
    sent = 0
    due = time.monotonic() + interval
    while True:
        now = time.monotonic()
        if interval and now >= due and (not count or sent < count):
            frame = peer.tick()
            if frame:
                write(frame)
                sent += 1
            due = now + interval
        data = read()
        if data is None:
            return
        for reply in peer.feed(data):
            write(reply)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--protocol", required=True, choices=sorted(STREAMS | {"gh3220", "ghrpc", "automation"}))
    transport = parser.add_mutually_exclusive_group(required=True)
    transport.add_argument("--tcp", type=int, metavar="PORT", help="Listen on 127.0.0.1; 0 selects a free port")
    transport.add_argument("--serial", metavar="PORT", help="Open explicit serial device via pyserial")
    parser.add_argument("--baud", type=int, default=115200)
    parser.add_argument("--interval-ms", type=int, help="0 disables periodic data")
    parser.add_argument("--count", type=int, default=0, help="Stop periodic output after N samples (0 unlimited)")
    args = parser.parse_args()
    if args.tcp is not None and not 0 <= args.tcp <= 65535:
        parser.error("TCP port must be 0–65535")
    ms = args.interval_ms
    if ms is None:
        ms = 0 if args.protocol == "automation" else 40
    if ms < 0 or (0 < ms < 10) or args.count < 0 or args.baud <= 0:
        parser.error("interval must be 0 or at least 10 ms, count nonnegative, baud positive")
    interval = ms / 1000
    try:
        if args.tcp is not None:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
                listener.bind(("127.0.0.1", args.tcp))
                listener.listen(1)
                print(f"Listening on 127.0.0.1:{listener.getsockname()[1]}", flush=True)
                while True:
                    client, _ = listener.accept()
                    with client:
                        client.settimeout(min(0.1, interval or 0.1))
                        def read():
                            try:
                                return client.recv(4096) or None
                            except TimeoutError:
                                return b""
                        try:
                            serve_peer(Peer(args.protocol), read, client.sendall, interval, args.count)
                        except OSError:
                            pass  # Peer closed/stalled; accept a fresh session.
        else:
            try:
                import serial
            except ImportError:
                parser.error("serial mode requires pyserial (python -m pip install pyserial)")
            with serial.Serial(args.serial, args.baud, timeout=min(0.1, interval or 0.1), write_timeout=1) as port:
                print(f"Opened {args.serial} at {args.baud}", flush=True)
                def read():
                    return port.read(min(4096, port.in_waiting) or 1)
                def write(data):
                    if port.write(data) != len(data):
                        raise OSError("incomplete serial write")
                serve_peer(Peer(args.protocol), read, write, interval, args.count)
    except KeyboardInterrupt:
        return
    except OSError as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()

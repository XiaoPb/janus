"""Two bounded, loopback-only TCP peers for manual Janus engineering UI tests.

These are synthetic responses, not the firmware simulator. Each listener accepts
one connection. The GH3036 peer is a passive TEST1 source. The GH3220 peer
publishes 0B until MPT entry, then accepts only the MCU six-item sequence.
"""
import argparse
import socket
import threading
import time
from concurrent.futures import ThreadPoolExecutor


def packet(op, payload):
    raw = bytes([0xAA, 0x11, op, len(payload)]) + bytes(payload)
    crc = 255
    for byte in raw:
        crc ^= byte
        for _ in range(8):
            crc = ((crc << 1) ^ (7 if crc & 128 else 0)) & 255
    return raw + bytes([crc])


def rpc_sample(index):
    # One synthetic optical channel on RPC ID 6, as in the App TCP fixture.
    n = index % 6
    body = bytes([0x9A, 71, 0x5D, 19, 198, 7, 2, 192 + 2*n, 154, 12, 2,
                  208 + 2*n, 15, 2, 130, 132, 128, 1, 0, n*20, 0, 2*n, 12])
    return bytes([170, 17, len(body)]) + body + bytes([sum(body) & 255])


def listener(port):
    sock = socket.socket()
    sock.bind(("127.0.0.1", port))
    sock.listen(1)
    return sock


def serve(name, server, end, stop):
    server.settimeout(1)
    while time.monotonic() < end and not stop.is_set():
        try:
            peer, _ = server.accept()
            break
        except socket.timeout:
            continue
    else:
        return
    print(name, "connected", flush=True)
    with peer:
        peer.settimeout(0.05)
        pending = bytearray()
        mpt = False
        item = None
        frames = 0
        next_send = time.monotonic()
        try:
            while time.monotonic() < end and not stop.is_set():
                now = time.monotonic()
                if not mpt and now >= next_send:
                    data = rpc_sample(frames) if name == "GH3036" else packet(
                        11, [0, 4, 0, 0, 0, 1, 0, 10, 1, 0, 129, 0, 0, 1, 12, 1, 0, 0])
                    peer.sendall(data)
                    frames += 1
                    next_send = now + 0.1
                try:
                    chunk = peer.recv(256)
                except socket.timeout:
                    continue
                if not chunk:
                    break
                if name != "GH3220":
                    raise ValueError("unexpected write to passive peer")
                pending.extend(chunk)
                while len(pending) >= 6:
                    raw = bytes(pending[:6])
                    del pending[:6]
                    op, arg = raw[2], raw[4]
                    if raw != packet(op, [arg]):
                        raise ValueError("unexpected request layout or CRC")
                    reply = [0]
                    if op == 16 and arg == 7 and not mpt:
                        mpt = True
                    elif not mpt:
                        raise ValueError("not in MPT")
                    elif op == 16 and arg == 3:
                        mpt, item = False, None
                    elif op == 128 and arg < 6 and item is None:
                        item = arg
                    elif op == 131 and arg == 0:
                        reply = [255, 0]
                    elif op == 129 and arg == 0 and item is not None:
                        count = [1, 16, 4, 24, 24, 24][item]
                        reply = [item, count] + [1, 0] * count
                        item = None
                    elif op == 130 and arg == 0:
                        item = None
                    else:
                        raise ValueError("unsupported MPT request")
                    response = packet(op, reply)
                    print(name, "RX", raw.hex(), "TX", response.hex(), flush=True)
                    peer.sendall(response)
        except (ConnectionResetError, BrokenPipeError, ConnectionAbortedError):
            pass
        finally:
            print(name, "closed", frames, "samples sent", "mpt", mpt, flush=True)
        if pending or mpt:
            raise ValueError("incomplete command or unconfirmed MPT exit")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mpt-port", type=int, default=0)
    parser.add_argument("--rpc-port", type=int, default=0)
    args = parser.parse_args()
    stop = threading.Event()
    end = time.monotonic() + 900
    with listener(args.mpt_port) as mpt, listener(args.rpc_port) as rpc, ThreadPoolExecutor(2) as pool:
        print("GH3220", mpt.getsockname(), "GH3036", rpc.getsockname(), flush=True)
        tasks = [pool.submit(serve, name, sock, end, stop)
                 for name, sock in [("GH3220", mpt), ("GH3036", rpc)]]
        try:
            for task in tasks:
                task.result()
        finally:
            stop.set()

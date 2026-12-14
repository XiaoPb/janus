"""MQTT 3.1.1 TLS loopback fixture (Python 3.10+, cryptography).

Run: python scripts/tests/mqtt_tls_loopback.py --self-test
Or use --seconds 300, read first JSON line for host, port, ca; create an
empty STOP file beside ca to exit early. No credentials, persistence, or WAN.
Only exact single-topic QoS 0 subscriptions and non-retained QoS 0 publishes.
"""
import argparse
import asyncio
import hashlib
import ipaddress
import json
import ssl
import tempfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

HOST = "127.0.0.1"
LIMIT = 1024 * 1024


def server_context(folder):
    now = datetime.now(timezone.utc)
    root = ec.generate_private_key(ec.SECP256R1())
    leaf = ec.generate_private_key(ec.SECP256R1())
    issuer = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Janus temporary test CA")])

    def certificate(key, name, is_ca):
        builder = (x509.CertificateBuilder().subject_name(name).issuer_name(issuer)
                   .serial_number(x509.random_serial_number()).public_key(key.public_key())
                   .not_valid_before(now - timedelta(minutes=2))
                   .not_valid_after(now + timedelta(hours=1))
                   .add_extension(x509.BasicConstraints(ca=is_ca, path_length=None), True)
                   .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), False)
                   .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(root.public_key()), False)
                   .add_extension(x509.KeyUsage(True, False, False, False, False, is_ca,
                                                is_ca, None, None), True))
        if not is_ca:
            builder = (builder.add_extension(x509.SubjectAlternativeName([
                x509.IPAddress(ipaddress.ip_address(HOST)), x509.DNSName("localhost")]), False)
                .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), False))
        return builder.sign(root, hashes.SHA256()).public_bytes(serialization.Encoding.PEM)

    (folder / "ca.pem").write_bytes(certificate(root, issuer, True))
    chain = folder / "server.pem"
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "localhost")])
    chain.write_bytes(certificate(leaf, name, False) + leaf.private_bytes(
        serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(chain)
    chain.unlink()
    return context


def field(data):
    return len(data).to_bytes(2, "big") + data


def packet(kind, body):
    size = len(body)
    header = bytearray([kind])
    while size >= 128:
        header.append(128 | (size % 128))
        size //= 128
    header.append(size)
    return bytes(header) + body


async def read_packet(reader):
    kind = (await reader.readexactly(1))[0]
    size = 0
    for offset in range(0, 28, 7):
        digit = (await reader.readexactly(1))[0]
        size += (digit & 127) << offset
        if size > LIMIT:
            break
        if digit < 128:
            return kind, await reader.readexactly(size)
    raise ValueError("invalid packet size")


def take_field(body):
    size = int.from_bytes(body[:2], "big")
    if not size or size + 2 > len(body):
        raise ValueError("invalid field")
    return body[2:size + 2], body[size + 2:]


def exact(topic):
    return not any(c in topic.decode("utf8") for c in "+#\0")


class Broker:
    def __init__(self):
        self.clients = {}

    async def handle(self, reader, writer):
        try:
            kind, hello = await read_packet(reader)
            if kind != 16 or hello[:8] != field(b"MQTT") + bytes([4, 2]):
                return
            client_id, tail = take_field(hello[10:])
            if tail or client_id in self.clients or len(self.clients) >= 8:
                return
            topics = set()
            self.clients[client_id] = (writer, topics)
            writer.write(packet(32, bytes(2)))
            while True:
                kind, body = await read_packet(reader)
                if kind == 130:
                    topic, qos = take_field(body[2:])
                    ok = exact(topic) and qos == bytes(1) and len(topics) < 128
                    if ok:
                        topics.add(topic)
                    writer.write(packet(144, body[:2] + bytes([0 if ok else 128])))
                    print("SUBACK", ok, flush=True)
                elif kind == 48:
                    topic, payload = take_field(body)
                    if not exact(topic):
                        return
                    targets = [w for w, ts in self.clients.values() if topic in ts]
                    for target in targets:
                        target.write(packet(48, body))
                        await asyncio.wait_for(target.drain(), 3)
                    print("PUBLISH", len(payload), hashlib.sha256(payload).hexdigest(),
                          "deliveries", len(targets), flush=True)
                elif kind == 192 and not body:
                    writer.write(packet(208, b""))
                else:
                    return
                await writer.drain()
        except (ValueError, asyncio.IncompleteReadError, ConnectionError, asyncio.TimeoutError):
            pass
        finally:
            for key, (w, _) in list(self.clients.items()):
                if w is writer:
                    del self.clients[key]
            writer.close()


async def check(port, ca):
    ctx = ssl.create_default_context(cafile=str(ca))
    topic = field(b"janus/test")
    payload = "Janus 测试消息".encode() + bytes(range(256))
    clients = []
    try:
        for name in (b"JanusRx", b"JanusTx"):
            reader, writer = await asyncio.open_connection(HOST, port, ssl=ctx)
            clients.append((reader, writer))
            writer.write(packet(16, field(b"MQTT") + bytes([4, 2, 0, 30]) + field(name)))
            if await read_packet(reader) != (32, bytes(2)):
                raise RuntimeError("CONNACK failed")
        (rx, subscriber), (_, publisher) = clients
        subscriber.write(packet(130, bytes([0, 1]) + topic + bytes(1)))
        if await read_packet(rx) != (144, bytes([0, 1, 0])):
            raise RuntimeError("SUBACK failed")
        publisher.write(packet(48, field(b"other") + b"not subscribed"))
        publisher.write(packet(48, topic + payload))
        if await read_packet(rx) != (48, topic + payload):
            raise RuntimeError("message mismatch")
        print("OK: TLS, two clients, exact topic and UTF-8 + binary matched")
    finally:
        for _, writer in clients:
            writer.write(packet(224, b""))
            writer.close()
            await writer.wait_closed()


async def main(args):
    base = Path(__file__).resolve().parents[2] / "target" / "mqttx-tls-fixture"
    base.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=base) as tmp:
        folder = Path(tmp)
        ca = folder / "ca.pem"
        broker = Broker()
        async with await asyncio.start_server(broker.handle, HOST, args.port,
                                              ssl=server_context(folder), ssl_handshake_timeout=5) as server:
            port = server.sockets[0].getsockname()[1]
            print(json.dumps(dict(host=HOST, port=port, ca=str(ca))), flush=True)
            if args.self_test:
                await asyncio.wait_for(check(port, ca), 10)
            else:
                for _ in range(args.seconds * 4):
                    if (folder / "STOP").exists():
                        break
                    await asyncio.sleep(0.25)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=120)
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if not 1 <= args.seconds <= 1800 or not 0 <= args.port <= 65535:
        parser.error("invalid duration or port")
    asyncio.run(main(args))

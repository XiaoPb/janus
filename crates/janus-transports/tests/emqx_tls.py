"""Single-use test relay. Only the supplied PEM is trusted; no OS changes."""
import concurrent.futures
import select
import socket
import ssl
import sys
import time

HOST = "broker.emqx.io"
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
ctx.load_verify_locations(cafile=sys.argv[1])
deadline = time.monotonic() + 20


def remaining():
    return max(0.01, min(5, deadline - time.monotonic()))


def forward(local):
    with local, socket.create_connection((HOST, 8883), timeout=remaining()) as tcp:
        with ctx.wrap_socket(tcp, server_hostname=HOST) as tls:
            print("CA + hostname verified:", tls.version(), file=sys.stderr)
            local.settimeout(remaining())
            while time.monotonic() < deadline:
                ready = [tls] if tls.pending() else select.select([local, tls], [], [], remaining())[0]
                for source in ready:
                    data = source.recv(16384)
                    if not data:
                        return
                    (tls if source is local else local).sendall(data)
            raise TimeoutError("relay exceeded time budget")


with socket.socket() as server, concurrent.futures.ThreadPoolExecutor(2) as pool:
    server.bind(("127.0.0.1", 0))
    server.listen(2)
    server.settimeout(7)
    print(server.getsockname()[1], flush=True)
    workers = [pool.submit(forward, server.accept()[0]) for _ in range(2)]
    server.close()
    for worker in workers:
        worker.result()

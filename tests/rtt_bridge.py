"""Opt-in raw channel-0 smoke client for the local SEGGER RTT bridge."""
import argparse
import ipaddress
import socket
import sys
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", default="127.0.0.1", type=ipaddress.ip_address)
    parser.add_argument("--port", default=19021, type=int, metavar="PORT")
    parser.add_argument("--bytes", default=256, type=int, metavar="COUNT")
    parser.add_argument("--timeout", default=5.0, type=float, metavar="SECONDS")
    parser.add_argument("--send-hex", type=bytes.fromhex, default=b"", metavar="HEX")
    args = parser.parse_args()
    if not args.host.is_loopback or "%" in str(args.host):
        parser.error("host must be an unscoped numeric loopback address")
    if not 1 <= args.port <= 65535:
        parser.error("port must be between 1 and 65535")
    if not 1 <= args.bytes <= 1024 * 1024 or not 0 < args.timeout <= 60:
        parser.error("expected 1..1048576 bytes and timeout in (0, 60] seconds")
    if len(args.send_hex) > 4096:
        parser.error("send payload must not exceed 4096 bytes")

    deadline = time.monotonic() + args.timeout

    def remaining():
        duration = deadline - time.monotonic()
        if duration <= 0:
            raise TimeoutError("deadline reached")
        return duration

    try:
        family = socket.AF_INET if args.host.version == 4 else socket.AF_INET6
        with socket.socket(family, socket.SOCK_STREAM) as stream:
            stream.settimeout(remaining())
            stream.connect((str(args.host), args.port))
            if args.send_hex:
                stream.settimeout(remaining())
                stream.sendall(args.send_hex)
            pending = args.bytes
            while pending:
                stream.settimeout(remaining())
                data = stream.recv(min(pending, 4096))
                if not data:
                    break
                sys.stdout.buffer.write(data.hex(" ").encode("ascii") + b"\n")
                sys.stdout.buffer.flush()
                pending -= len(data)
    except OSError as error:
        print(f"RTT bridge: {error}", file=sys.stderr)
        return 1
    if pending:
        print(f"RTT bridge: early EOF ({args.bytes - pending}/{args.bytes} bytes)", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())

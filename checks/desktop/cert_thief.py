"""Someone who has a replaced certificate and its key, in the server's place (client-cert.sh).

cert_thief.py PORT CERT KEY SHA256: serves TLS on 127.0.0.1:PORT with CERT and KEY, takes any
token on GET /client/link, and names the certificate SHA256 as the next one with a key and a
signature of its own making. Prints `listening`, then `request PATH` for each request it reads.
"""

import base64
import hashlib
import json
import os
import socket
import ssl
import sys

GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def named(sha256: str) -> bytes:
    """The text frame that names `sha256`."""
    text = json.dumps(
        {
            "certificate": {
                "sha256": sha256,
                "key": base64.b64encode(os.urandom(32)).decode(),
                "signature": base64.b64encode(os.urandom(64)).decode(),
            }
        }
    ).encode()
    return bytes([0x81, 126]) + len(text).to_bytes(2, "big") + text


def serve(tls: ssl.SSLSocket, sha256: str) -> None:
    head = b""
    while b"\r\n\r\n" not in head:
        got = tls.recv(4096)
        if not got:
            return
        head += got
    lines = head.decode("latin-1").split("\r\n")
    print("request", lines[0].split(" ")[1], flush=True)
    key = next(h.split(": ", 1)[1] for h in lines if h.lower().startswith("sec-websocket-key"))
    accept = base64.b64encode(hashlib.sha1((key + GUID).encode()).digest()).decode()
    tls.sendall(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
        f"Sec-WebSocket-Accept: {accept}\r\n\r\n".encode()
        + named(sha256)
    )
    while tls.recv(4096):
        pass


def main() -> None:
    port, cert, key, sha256 = sys.argv[1:]
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    context.set_alpn_protocols(["http/1.1"])
    with socket.create_server(("127.0.0.1", int(port))) as server:
        print("listening", flush=True)
        while True:
            conn, _ = server.accept()
            try:
                with context.wrap_socket(conn, server_side=True) as tls:
                    serve(tls, sha256)
            except (OSError, ssl.SSLError) as e:
                print("ended:", e, flush=True)


main()

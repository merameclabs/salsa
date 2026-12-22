#!/usr/bin/env python3
"""Gate 52: a PoP key file and its public JWK, for the embed endpoint's black-box check.

    python3 -I jwk.py KEY_FILE

Makes KEY_FILE (a P-256 private key in PKCS#8 PEM, mode 0600, as `salsa-dev ticket connect --key`
reads it) when it doesn't exist, and prints its public JWK: {"kty": "EC", "crv": "P-256", "x", "y"}.
"""

from __future__ import annotations

import base64
import json
import os
import sys

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric import ec


def b64(n: int) -> str:
    return base64.urlsafe_b64encode(n.to_bytes(32, "big")).rstrip(b"=").decode()


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: python3 -I jwk.py KEY_FILE", file=sys.stderr)
        return 2
    path = sys.argv[1]
    if not os.path.exists(path):
        key = ec.generate_private_key(ec.SECP256R1())
        pem = key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                serialization.NoEncryption())
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "wb") as f:
            f.write(pem)
    with open(path, "rb") as f:
        key = serialization.load_pem_private_key(f.read(), password=None)
    if not isinstance(key, ec.EllipticCurvePrivateKey) or key.curve.name != "secp256r1":
        print(f"{path} isn't a P-256 private key", file=sys.stderr)
        return 1
    pub = key.public_key().public_numbers()
    print(json.dumps({"kty": "EC", "crv": "P-256", "x": b64(pub.x), "y": b64(pub.y)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())

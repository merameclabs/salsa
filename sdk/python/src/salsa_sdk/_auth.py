"""The agent file, the principal's key, and the JWTs it signs.

- **Which file** ([`locate`]): the argument, else a non-empty `$SALSA_AGENT_FILE`, else
  `dev-agent.json` in the state directory: the argument, else a non-empty `$SALSA_STATE_DIR`, else
  `salsa serve`'s default (`$XDG_STATE_HOME/salsa`, else `~/.local/state/salsa`), as `salsa exec`
  finds it.
- **The file** ([`load`]): JSON with exactly `url`, `principal`, `key_file` and an optional
  `ca_file`; relative paths are relative to the file's directory. The key is a P-256 PKCS#8 PEM
  file that no one else may read or write.
- **Signatures:** ES256 as JWS wants it, the raw 64-byte `r‖s`.

Nothing here logs, and no message, exception or `repr` holds the key, a token or a proof.
"""

from __future__ import annotations

import base64
import hashlib
import ipaddress
import json
import os
import secrets
import stat
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature

from ._errors import SalsaError

AGENT_FILE_ENV = "SALSA_AGENT_FILE"
STATE_DIR_ENV = "SALSA_STATE_DIR"
DEV_AGENT_FILE = "dev-agent.json"
ASSERTION_TYPE = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"
ASSERTION_LIFETIME_S = 60
AGENT_FILE_KEYS = {"url", "principal", "key_file", "ca_file"}


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def new_jti() -> str:
    """22 characters: 16 random bytes, base64url without padding, as the server makes them."""
    return b64url(secrets.token_bytes(16))


def ath(token: str) -> str:
    """A proof's `ath`: the access token's SHA-256, base64url without padding."""
    return b64url(hashlib.sha256(token.encode("ascii")).digest())


def default_state_dir() -> Path:
    """`salsa serve`'s default state directory."""
    xdg = os.environ.get("XDG_STATE_HOME")
    if xdg:
        return Path(xdg) / "salsa"
    home = os.environ.get("HOME")
    if not home:
        raise SalsaError("agent_file", "neither XDG_STATE_HOME nor HOME is set")
    return Path(home) / ".local" / "state" / "salsa"


def locate(
    agent_file: str | os.PathLike[str] | None, state_dir: str | os.PathLike[str] | None
) -> tuple[Path, bool]:
    """The agent file to read, and whether it is `--dev`'s `dev-agent.json`."""
    if agent_file is not None:
        return Path(agent_file), False
    env = os.environ.get(AGENT_FILE_ENV)
    if env:
        return Path(env), False
    if state_dir is not None:
        return Path(state_dir) / DEV_AGENT_FILE, True
    env = os.environ.get(STATE_DIR_ENV)
    if env:
        return Path(env) / DEV_AGENT_FILE, True
    return default_state_dir() / DEV_AGENT_FILE, True


@dataclass(frozen=True)
class Server:
    """Where the server is: `url` is its scheme, authority and path, without a trailing `/`."""

    url: str
    authority: str
    host: str
    port: int
    base_path: str


def parse_server(url: str) -> Server:
    """`https://HOST[:PORT]`, with an optional path, and no query, fragment or userinfo. `http://`
    is taken for this machine alone (`localhost`, or a loopback address), where the quick start
    serves it: a token never crosses a network in the clear."""
    problem = (
        f"the server URL {url!r} must be https://HOST[:PORT], with an optional path (http:// "
        "only for this machine: localhost or 127.0.0.1)"
    )
    scheme, _, rest = url.partition("://")
    if scheme not in ("https", "http"):
        raise ValueError(problem)
    if any(c in rest for c in "?#@"):
        raise ValueError(problem)
    authority = rest.split("/", 1)[0]
    if not authority:
        raise ValueError(problem)
    host, sep, port = authority.rpartition(":")
    if not sep or port.endswith("]"):
        host, port = authority, "443" if scheme == "https" else "80"
    if host.startswith("[") and host.endswith("]"):
        host = host[1:-1]
    if not port.isdigit() or not 0 < int(port) < 65536:
        raise ValueError(f"the server URL's port {port!r} isn't a number")
    if not host:
        raise ValueError(f"the server URL has no host: {authority!r}")
    if scheme == "http" and not _loopback(host):
        raise ValueError(problem)
    base_path = rest[len(authority) :].rstrip("/")
    return Server(f"{scheme}://{authority}{base_path}", authority, host, int(port), base_path)


def _loopback(host: str) -> bool:
    if host == "localhost":
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


class Key:
    """A principal's P-256 private key. Its `repr` shows only the public key's thumbprint."""

    __slots__ = ("_key", "jwk")

    def __init__(self, key: ec.EllipticCurvePrivateKey) -> None:
        self._key = key
        numbers = key.public_key().public_numbers()
        self.jwk: dict[str, str] = {
            "kty": "EC",
            "crv": "P-256",
            "x": b64url(numbers.x.to_bytes(32, "big")),
            "y": b64url(numbers.y.to_bytes(32, "big")),
        }

    def __repr__(self) -> str:
        canonical = json.dumps(
            {k: self.jwk[k] for k in ("crv", "kty", "x", "y")}, separators=(",", ":")
        )
        return f"Key(thumbprint={b64url(hashlib.sha256(canonical.encode()).digest())})"

    def sign(self, header: dict[str, Any], claims: dict[str, Any]) -> str:
        """A compact JWS, ES256, its signature the raw 64-byte `r‖s`."""
        signing_input = (
            b64url(json.dumps(header, separators=(",", ":")).encode())
            + "."
            + b64url(json.dumps(claims, separators=(",", ":")).encode())
        )
        der = self._key.sign(signing_input.encode("ascii"), ec.ECDSA(hashes.SHA256()))
        r, s = decode_dss_signature(der)
        return signing_input + "." + b64url(r.to_bytes(32, "big") + s.to_bytes(32, "big"))

    def assertion(self, principal: str, endpoint: str, now: int | None = None) -> str:
        """A client assertion for the token endpoint `endpoint`."""
        now = int(time.time()) if now is None else now
        return self.sign(
            {"alg": "ES256", "typ": "JWT"},
            {
                "iss": principal,
                "sub": principal,
                "aud": endpoint,
                "iat": now,
                "exp": now + ASSERTION_LIFETIME_S,
                "jti": new_jti(),
            },
        )

    def proof(self, method: str, url: str, token: str | None = None, now: int | None = None) -> str:
        """A DPoP proof (RFC 9449) for one request: `htu` is `url` without its query or fragment,
        and at a resource `ath` binds the access token."""
        now = int(time.time()) if now is None else now
        htu = url.split("#", 1)[0].split("?", 1)[0]
        claims: dict[str, Any] = {"jti": new_jti(), "htm": method.upper(), "htu": htu, "iat": now}
        if token is not None:
            claims["ath"] = ath(token)
        return self.sign({"typ": "dpop+jwt", "alg": "ES256", "jwk": self.jwk}, claims)


def read_key(path: Path) -> Key:
    """The key in `path`, refusing a file with any group or other permission bit."""
    try:
        with open(path, "rb") as f:
            mode = os.fstat(f.fileno()).st_mode
            if mode & 0o077:
                raise SalsaError(
                    "agent_file",
                    f"{path} is readable or writable by others (mode "
                    f"{stat.S_IMODE(mode):03o}); run chmod 600 {path}",
                )
            pem = f.read()
    except OSError as e:
        raise SalsaError("agent_file", f"reading {path}: {e.strerror or e}") from None
    if b"-----BEGIN PRIVATE KEY-----" not in pem:
        raise SalsaError(
            "agent_file",
            f"reading {path}: it isn't a PKCS#8 PEM file (-----BEGIN PRIVATE KEY-----)",
        )
    try:
        key = serialization.load_pem_private_key(pem, password=None)
    except (ValueError, TypeError):
        raise SalsaError("agent_file", f"reading {path}: it isn't a P-256 private key") from None
    if not isinstance(key, ec.EllipticCurvePrivateKey) or not isinstance(key.curve, ec.SECP256R1):
        raise SalsaError("agent_file", f"reading {path}: it isn't a P-256 private key")
    return Key(key)


@dataclass(frozen=True)
class AgentFile:
    """An agent file, read and checked. Its `repr` leaves the key out."""

    path: Path
    server: Server
    principal: str
    key_file: Path
    ca_file: Path | None
    key: Key = field(repr=False)


def load(path: Path, dev: bool = False, url: str | None = None) -> AgentFile:
    """Reads the agent file `path` and its key; `url` overrides its `url`."""

    def bad(problem: str) -> SalsaError:
        message = f"reading {path}: {problem}"
        if dev:
            message += (
                "; is salsa serve --dev running with this state directory? Outside --dev, pass "
                "agent_file or set SALSA_AGENT_FILE"
            )
        return SalsaError("agent_file", message)

    try:
        raw = path.read_bytes()
    except OSError as e:
        raise bad(e.strerror or str(e)) from None
    try:
        doc = json.loads(raw)
    except ValueError as e:
        raise bad(f"it isn't JSON ({e})") from None
    if not isinstance(doc, dict):
        raise bad("it isn't a JSON object")
    unknown = sorted(set(doc) - AGENT_FILE_KEYS)
    if unknown:
        raise bad(
            f"unknown field {unknown[0]!r}, expected one of url, principal, key_file, ca_file"
        )
    for name in ("url", "principal", "key_file"):
        if name not in doc:
            raise bad(f"missing field {name!r}")
        if not isinstance(doc[name], str):
            raise bad(f"{name} isn't a string")
    ca = doc.get("ca_file")
    if ca is not None and not isinstance(ca, str):
        raise bad("ca_file isn't a string")
    try:
        server = parse_server(url if url is not None else doc["url"])
    except ValueError as e:
        raise bad(str(e)) from None
    base = path.parent
    key_file = base / doc["key_file"]
    ca_file = base / ca if ca is not None else None
    if ca_file is not None and not ca_file.is_file():
        raise SalsaError("agent_file", f"reading {ca_file}: no such file")
    return AgentFile(path, server, doc["principal"], key_file, ca_file, read_key(key_file))

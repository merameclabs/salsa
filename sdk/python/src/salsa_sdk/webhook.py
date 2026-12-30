"""What a `[[webhook]]` of Salsa's config sends your program: a message signed as Standard Webhooks
has it (standardwebhooks.com)."""

from __future__ import annotations

import base64
import binascii
import hashlib
import hmac
import json
import time
from collections.abc import Mapping
from typing import Any

from ._errors import SalsaError

PREFIX = "whsec_"


def read_webhook(
    body: bytes, headers: Mapping[str, str], secret: str, *, tolerance_s: float = 300
) -> dict[str, Any]:
    """The message in a request to your webhook's address: `{"type", "timestamp", "data"}`.

    `body` is the request's bytes as they came, `headers` its headers, and `secret` what the
    `secret_file` of Salsa's config holds (`whsec_…`). Raises `SalsaError` `bad_signature`, for
    which answer 401, when Salsa didn't send it or it is older than `tolerance_s`. A message may
    come twice: `webhook-id` is the same each time.
    """
    named = {name.lower(): value for name, value in headers.items()}
    try:
        key = base64.b64decode(secret.strip().removeprefix(PREFIX), validate=True)
    except binascii.Error:
        raise SalsaError("invalid_request", "the secret isn't whsec_ and base64") from None
    id_, at = named.get("webhook-id", ""), named.get("webhook-timestamp", "")
    signed = hmac.new(key, f"{id_}.{at}.".encode() + body, hashlib.sha256).digest()
    expected = b"v1," + base64.b64encode(signed)
    given = named.get("webhook-signature", "").encode().split()
    # Every one is compared, in a time that doesn't tell which byte differs.
    good = [hmac.compare_digest(expected, one) for one in given]
    if not key or not any(good):
        raise SalsaError("bad_signature", "the message isn't signed with this secret", status=401)
    # The signature covers the time, so it is Salsa's own: a number.
    if abs(time.time() - int(at)) > tolerance_s:
        raise SalsaError("bad_signature", "the message's time is too far from now", status=401)
    message: dict[str, Any] = json.loads(body)
    return message

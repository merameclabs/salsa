"""A webhook's message, read as Salsa signs it (the TypeScript SDK's src/webhook.test.ts, case for
case)."""

from __future__ import annotations

import pytest

import salsa_sdk.webhook
from salsa_sdk import SalsaError, read_webhook

SECRET = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw"
BODY = b'{"test": 2432232314}'
AT = 1614265330
# As crates/salsa-ledger/src/webhooks_tests.rs has it.
HEADERS = {
    "Webhook-Id": "msg_p5jXN8AQM9LWM0D4loKWxJek",
    "Webhook-Timestamp": str(AT),
    "Webhook-Signature": "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=",
}


@pytest.fixture(autouse=True)
def now(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(salsa_sdk.webhook.time, "time", lambda: float(AT + 5))


def test_a_message_salsa_signed_is_read() -> None:
    assert read_webhook(BODY, HEADERS, SECRET + "\n") == {"test": 2432232314}
    # Another signature beside it: a secret being changed.
    signatures = "v1,AAAA " + HEADERS["Webhook-Signature"]
    more = {**HEADERS, "Webhook-Signature": signatures}
    assert read_webhook(BODY, more, SECRET) == {"test": 2432232314}


@pytest.mark.parametrize(
    ("body", "headers"),
    [
        (BODY + b" ", HEADERS),
        (BODY, {**HEADERS, "Webhook-Id": "msg_2"}),
        (BODY, {**HEADERS, "Webhook-Timestamp": str(AT + 1)}),
        (BODY, {**HEADERS, "Webhook-Signature": "v1,AAAA"}),
        (BODY, {}),
    ],
)
def test_one_it_didnt_sign_is_refused(body: bytes, headers: dict[str, str]) -> None:
    with pytest.raises(SalsaError) as e:
        read_webhook(body, headers, SECRET)
    assert (e.value.code, e.value.status) == ("bad_signature", 401)


def test_an_old_one_is_refused(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(salsa_sdk.webhook.time, "time", lambda: float(AT + 301))
    with pytest.raises(SalsaError, match="too far from now"):
        read_webhook(BODY, HEADERS, SECRET)
    assert read_webhook(BODY, HEADERS, SECRET, tolerance_s=600) == {"test": 2432232314}


@pytest.mark.parametrize("secret", ["whsec_not base64!", "whsec_\u00e9", "whsec_abc"])
def test_a_secret_that_isnt_base64_is_said_so(secret: str) -> None:
    with pytest.raises(SalsaError) as e:
        read_webhook(BODY, HEADERS, secret)
    assert e.value.code == "invalid_request"

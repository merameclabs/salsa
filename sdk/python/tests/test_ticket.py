"""A page's ticket request as Salsa takes it (the TypeScript SDK's src/ticket.test.ts, case for
case)."""

from __future__ import annotations

from typing import Any

import pytest

from salsa_sdk import SalsaError
from salsa_sdk.ticket import ticket_body

JWK = {"kty": "EC", "crv": "P-256", "x": "x", "y": "y"}


def body(request: object, role: str | None = None) -> Any:
    return ticket_body(request, "alice@example.com", ["desk-1"], ["s-1"], role)


def test_each_request_becomes_its_body() -> None:
    who = {"user": "alice@example.com", "jwk": JWK}
    assert body({"kind": "open", "target": "desk-1", "jwk": JWK}) == {"target": "desk-1", **who}
    resume = {"kind": "resume", "session": "s-2", "viewer": "v-1", "jwk": JWK}
    assert body(resume) == {"resume": "s-2", "viewer": "v-1", **who}
    join = {"kind": "join", "session": "s-1", "jwk": JWK}
    assert body(join, "ops") == {"view": "s-1", "role": "ops", **who}


def test_a_session_its_user_may_take_over_is_watched_with_control() -> None:
    def taking(request: object) -> Any:
        return ticket_body(request, "alice@example.com", [], [], None, ["s-3"])

    who = {"user": "alice@example.com", "jwk": JWK, "control": True}
    assert taking({"kind": "join", "session": "s-3", "jwk": JWK}) == {"view": "s-3", **who}
    resume = {"kind": "resume", "session": "s-3", "viewer": "v-1", "jwk": JWK}
    assert taking(resume) == {"resume": "s-3", "viewer": "v-1", **who}
    with pytest.raises(SalsaError, match="no such session"):
        taking({"kind": "join", "session": "s-1", "jwk": JWK})


@pytest.mark.parametrize(
    ("request_", "code"),
    [
        ({"kind": "open", "target": "desk-2", "jwk": JWK}, "forbidden"),
        ({"kind": "open", "jwk": JWK}, "forbidden"),
        ({"kind": "join", "session": "s-2", "jwk": JWK}, "forbidden"),
        ({"kind": "view"}, "invalid_request"),
        (None, "invalid_request"),
    ],
)
def test_what_the_page_does_not_offer_is_refused(request_: object, code: str) -> None:
    with pytest.raises(SalsaError) as e:
        body(request_)
    assert e.value.code == code

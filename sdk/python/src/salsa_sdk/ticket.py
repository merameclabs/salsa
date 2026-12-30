"""A page's ticket request as Salsa takes it (`embed_ticket`): what an embedder's backend does
between the two, in one place."""

from __future__ import annotations

from collections.abc import Collection
from typing import Any, cast

from ._errors import SalsaError
from .api import EmbedTicketRequest


def ticket_body(
    request: object,
    user: str,
    targets: Collection[str],
    watch: Collection[str],
    role: str | None,
    take_over: Collection[str] = (),
) -> EmbedTicketRequest:
    """`request`, a page's `TicketRequest` (@salsa/client), as `embed_ticket`'s body; or
    `forbidden` for what the arguments don't allow, and `invalid_request` for what isn't one."""
    asked: dict[str, Any] = request if isinstance(request, dict) else {}
    kind, target, session = asked.get("kind"), asked.get("target"), asked.get("session")
    body: dict[str, Any]
    if kind == "open":
        if target not in targets:
            raise SalsaError("forbidden", f"no target {target} that this page offers", status=403)
        body = {"target": target}
    elif kind == "resume":
        # Salsa holds a resume to the user whose open made the session.
        body = {"resume": session, "viewer": asked.get("viewer")}
        if session in take_over:
            body["control"] = True
    elif kind == "join":
        if session not in watch and session not in take_over:
            raise SalsaError("forbidden", "no such session that this page offers", status=403)
        body = {"view": session}
        if session in take_over:
            body["control"] = True
    else:
        raise SalsaError(
            "invalid_request", "the body isn't a TicketRequest of @salsa/client's", status=400
        )
    body |= {"user": user, "jwk": asked.get("jwk")}
    if role is not None:
        body["role"] = role
    return cast("EmbedTicketRequest", body)

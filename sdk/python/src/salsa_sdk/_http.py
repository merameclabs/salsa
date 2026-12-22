"""The transport: HTTPS to `salsa serve` as the agent file's principal,
with an access token and a fresh DPoP proof on every request.

- **Tokens:** `POST URL/oauth/token` (the client credentials grant, a client assertion and a
  proof). A token is reused until 60 s before it expires. Each token request reads the agent file
  and its key again, since a restarted `salsa serve --dev` writes a new key.
- **A 401:** with `invalid_token`, a new token and the request sent once more with a new proof;
  any other 401, or a second one, raises `SalsaError` (a 401 means nothing ran).
- **TLS:** the agent file's `ca_file` as the only trust anchors, else the system's.
- **`http_seconds`:** the wall time spent inside HTTP requests to the server, token requests
  included.

No log record, exception or `repr` holds the key, a token or a proof: errors raised here are
built outside the `except` that caught the transport's, so they carry no request.
"""

from __future__ import annotations

import email.utils
import json as jsonlib
import re
import ssl
import time
from typing import Any

import httpx

from ._auth import ASSERTION_TYPE, AgentFile, load
from ._errors import SalsaError

# A token is renewed this long before it expires.
TOKEN_MARGIN_S = 60.0
CONNECT_TIMEOUT_S = 10.0
# An access token as a header can carry it: visible ASCII, no space (RFC 6750's b64token, wider).
TOKEN_SHAPE = re.compile(r"[\x21-\x7e]{1,4096}")


def retry_after(value: str | None) -> float | None:
    """`Retry-After`'s seconds (a number, or an HTTP date)."""
    if not value:
        return None
    value = value.strip()
    try:
        return max(0.0, float(value))
    except ValueError:
        pass
    try:
        when = email.utils.parsedate_to_datetime(value)
    except (TypeError, ValueError):
        return None
    return max(0.0, when.timestamp() - time.time())


def one_line(text: str, limit: int = 300) -> str:
    text = " ".join(text.split())
    return text if len(text) <= limit else text[:limit] + "…"


def rest_error(response: httpx.Response) -> SalsaError:
    """A non-2xx REST answer as a `SalsaError`: the envelope's code, message and retryable, or
    problem details' code, detail and retryable, with `data` the error
    object (problem details' `errors` among its members)."""
    after = retry_after(response.headers.get("retry-after"))
    try:
        body = response.json()
    except ValueError:
        body = None
    error = body.get("error") if isinstance(body, dict) else None
    if isinstance(error, dict) and isinstance(error.get("code"), str):
        return SalsaError(
            error["code"],
            str(error.get("message", "")),
            status=response.status_code,
            retryable=bool(error.get("retryable", False)),
            retry_after=after,
            data=error,
        )
    if (
        isinstance(body, dict)
        and isinstance(body.get("code"), str)
        and isinstance(body.get("status"), int)
        and "detail" in body
    ):
        return SalsaError(
            body["code"],
            str(body.get("detail", "")),
            status=response.status_code,
            retryable=bool(body.get("retryable", False)),
            retry_after=after,
            data=body,
        )
    return SalsaError(
        "http_error",
        f"HTTP {response.status_code}: {one_line(response.text, 200)}",
        status=response.status_code,
        retry_after=after,
    )


class Transport:
    """HTTPS to the server, with tokens and proofs. Not thread-safe."""

    def __init__(
        self,
        agent: AgentFile,
        *,
        dev: bool = False,
        url: str | None = None,
        timeout_s: float = 60.0,
        transport: httpx.BaseTransport | None = None,
    ) -> None:
        self.server = agent.server
        self._agent = agent
        self._dev = dev
        self._url = url
        self._token: str | None = None
        self._token_until = 0.0
        self.http_seconds = 0.0
        verify: ssl.SSLContext
        if agent.ca_file is not None:
            # Exactly the agent file's certificates: cafile alone loads no system roots.
            verify = ssl.create_default_context(cafile=str(agent.ca_file))
        else:
            verify = ssl.create_default_context()
        self._client = httpx.Client(
            timeout=httpx.Timeout(timeout_s, connect=CONNECT_TIMEOUT_S),
            verify=verify,
            transport=transport,
            follow_redirects=False,
        )

    def __repr__(self) -> str:
        return f"Transport(url={self.server.url!r}, principal={self._agent.principal!r})"

    def close(self) -> None:
        self._client.close()

    # -- tokens ---------------------------------------------------------------------------------

    def _send(self, request: httpx.Request, timeout_s: float | None) -> httpx.Response:
        if timeout_s is not None:
            request.extensions["timeout"] = httpx.Timeout(
                timeout_s, connect=CONNECT_TIMEOUT_S
            ).as_dict()
        start = time.perf_counter()
        failure: str | None = None
        try:
            response = self._client.send(request)
            response.read()
        except httpx.TimeoutException:
            failure = f"salsa serve at {self.server.url} didn't answer in time"
        except httpx.LocalProtocolError as e:
            # Raised while writing the request: its message can quote a header (the token).
            failure = (
                f"can't send a request to salsa serve at {self.server.url}: " + type(e).__name__
            )
        except httpx.HTTPError as e:
            failure = f"can't reach salsa serve at {self.server.url}: {type(e).__name__}: {e}"
        finally:
            self.http_seconds += time.perf_counter() - start
        if failure is not None:
            # Raised here, outside the except, so the error holds no request (and no headers).
            raise SalsaError("unreachable", one_line(failure), retryable=True)
        return response

    def _fetch_token(self) -> None:
        # The file and the key again: a restarted --dev server has a new key.
        self._agent = load(self._agent.path, self._dev, self._url)
        endpoint = f"{self.server.url}/oauth/token"
        now = int(time.time())
        form = {
            "grant_type": "client_credentials",
            "client_assertion_type": ASSERTION_TYPE,
            "client_assertion": self._agent.key.assertion(self._agent.principal, endpoint, now),
        }
        request = self._client.build_request(
            "POST",
            endpoint,
            data=form,
            headers={"DPoP": self._agent.key.proof("POST", endpoint, None, now)},
        )
        response = self._send(request, None)
        try:
            body = response.json()
        except ValueError:
            body = None
        if response.status_code == 200 and isinstance(body, dict):
            token = body.get("access_token")
            if isinstance(token, str) and not TOKEN_SHAPE.fullmatch(token):
                # Never quoted: a header would refuse it, and its message would hold it.
                raise SalsaError(
                    "unauthenticated",
                    "the token endpoint's access_token isn't 1 to 4,096 visible ASCII characters",
                    status=200,
                )
            if isinstance(token, str) and body.get("token_type") == "DPoP":
                expires = body.get("expires_in")
                life = float(expires) if isinstance(expires, (int, float)) else 600.0
                self._token = token
                self._token_until = time.monotonic() + life - TOKEN_MARGIN_S
                return
            raise SalsaError(
                "unauthenticated",
                "the token endpoint's answer has no DPoP access_token",
                status=200,
            )
        if isinstance(body, dict) and isinstance(body.get("error"), str):
            raise SalsaError(
                body["error"],
                one_line(str(body.get("error_description", ""))),
                status=response.status_code,
                data={k: v for k, v in body.items() if k in ("error", "error_description")},
            )
        raise SalsaError(
            "unauthenticated",
            f"the token request failed: HTTP {response.status_code}: "
            f"{one_line(response.text, 200)}",
            status=response.status_code,
        )

    def token(self) -> str:
        if self._token is None or time.monotonic() >= self._token_until:
            self._fetch_token()
        assert self._token is not None
        return self._token

    # -- requests -------------------------------------------------------------------------------

    def request(
        self,
        method: str,
        path: str,
        *,
        json: Any = None,
        headers: dict[str, str] | None = None,
        timeout_s: float | None = None,
        params: dict[str, Any] | None = None,
        content: bytes | None = None,
    ) -> httpx.Response:
        """`method` `path` (after the server's URL) with the query `params` and the body `json`
        (or `content`'s bytes, of the type `headers` give), with the token and a fresh proof
        (whose `htu` has no query): the response, read. A 401 raises (after one renewal on
        `invalid_token`)."""
        url = f"{self.server.url}{path}"
        if content is None and json is not None:
            content = jsonlib.dumps(json, separators=(",", ":")).encode()
        renewed = False
        while True:
            token = self.token()
            send = {
                "Authorization": f"DPoP {token}",
                "DPoP": self._agent.key.proof(method, url, token),
            }
            if json is not None:
                send["Content-Type"] = "application/json"
            send.update(headers or {})
            request = self._client.build_request(
                method, url, content=content, headers=send, params=params
            )
            response = self._send(request, timeout_s)
            if response.status_code != 401:
                return response
            challenge = response.headers.get("www-authenticate", "")
            if "invalid_token" in challenge and not renewed:
                renewed = True
                self._token = None
                continue
            error = rest_error(response)
            raise SalsaError(
                error.code if error.code != "http_error" else "unauthenticated",
                error.message or one_line(challenge),
                status=401,
                data={"www_authenticate": one_line(challenge)},
            )

    def rest(
        self,
        method: str,
        path: str,
        body: Any = None,
        query: dict[str, Any] | None = None,
        headers: dict[str, str] | None = None,
    ) -> httpx.Response:
        """A REST request: the 2xx response, else its error (the envelope, or problem details)
        raised as `SalsaError`. `query`'s values are sent as query parameters, and `headers` (an
        edit's `If-Match`) as headers."""
        params = None
        if query:
            params = {k: str(v).lower() if isinstance(v, bool) else v for k, v in query.items()}
        response = self.request(method, path, json=body, params=params, headers=headers)
        if not 200 <= response.status_code < 300:
            raise rest_error(response)
        return response

    def rest_bytes(self, method: str, path: str, data: bytes, media: str) -> httpx.Response:
        """A REST request whose body is `data`, of the type `media` (a clip to transcribe): the
        2xx response, else its error raised as `SalsaError`, as `rest`."""
        response = self.request(method, path, content=data, headers={"Content-Type": media})
        if not 200 <= response.status_code < 300:
            raise rest_error(response)
        return response

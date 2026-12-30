#!/usr/bin/env python3
"""The iframe example (the embed kit): a server-rendered site that keeps Salsa's code out of its
page. Its pages are HTML made here; a session or a recording is shown in Salsa's iframe page
(`SALSA/embed/frame`), which the site's script (site.js, plain JavaScript of the site's own, with
nothing of Salsa's) drives by postMessage. Its backend is the plain example's (`Host` in
web/examples/plain/serve.py): the same calls to Salsa's API, as the agent file's principal.

    python3 -I web/examples/iframe/serve.py --agent-file FILE [--port 8463] --target NAME \
        [--target NAME ...] [--user demo@iframe.example]

- `GET /` is the page: the targets the principal may use that `--target` allows, each with Open;
  the frame; the principal's recordings of those targets, each with Play; and the agent's form.
  With `?run=ID`, the run's state and its steps so far, with Stop, Confirm and Decline while it
  waits for a decision, a message box while it goes on (the reply to a run that asks), and Wake
  while it sleeps in a wait; site.js follows it from there, and has the frame watch the desktop the run drives (the
  last session its events name, in `data-watch`, and each new one as it comes). Its CSP lets it
  frame Salsa's origin, and connect only to its own.
- `/site.js` and `/site.css`.
- `POST /runs` (a form: task, target, provider) starts a run and answers 303 to `/?run=ID` (or to
  `/?refused=…` with Salsa's code and message); `POST /runs/ID/stop` stops it, `POST
  /runs/ID/decide` (approval, decision: confirm or decline) decides the action it showed, `POST
  /runs/ID/message` (text) says the person's words to it, and `POST /runs/ID/wake` wakes it, each
  303 to `/?run=ID` (with `&refused=…` when Salsa refused the words or the wake).
- The plain example's `POST /tickets` (the frame's tickets, which site.js passes on), `GET
  /api/recordings/ID/records|cast` (a recording's bytes, for the frame's player) and `GET
  /api/runs/ID/events` (site.js's follow of a run) and `/api/runs/ID/confirmations/APPROVAL` (what
  it holds), with its rules: only this page's requests.
- It prints `iframe: http://localhost:PORT/` first.

Standard library, the SDK and the plain example's backend only.
"""

from __future__ import annotations

import argparse
import html
import sys
from http.server import ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, quote, unquote, urlsplit

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

from plain.serve import ID, MAX_BODY, Host, error, handler  # noqa: E402

ENDED = ("done", "failed", "stopped", "budget", "killed")


def esc(value: object) -> str:
    return html.escape(str(value), quote=True)


def policy(salsa: str) -> str:
    """The page's CSP: its own script and styles, Salsa's origin in a frame and nowhere else."""
    return (
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; "
        f"frame-src {salsa}; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"
    )


def message_label(state: str) -> str:
    """The message box's label: a reply while the run asks (site.js keeps it so)."""
    return "Your reply to the agent" if state == "asking" else "Message to the agent"


def watched(events: list[dict]) -> str:
    """The handle of the last desktop session the run's events name, or "": the session its
    `session` event names (`{handle, desktop}`)."""
    for e in reversed(events):
        detail = e.get("detail") or {}
        if e["kind"] == "session" and detail.get("desktop") is True and isinstance(detail.get("handle"), str):
            return detail["handle"]
    return ""


class Site:
    def __init__(self, host: Host) -> None:
        self.host = host
        with host.salsa() as salsa:
            url = urlsplit(salsa.url)
        # Salsa's origin, which the page frames.
        self.salsa = f"{url.scheme}://{url.netloc}"

    def page(self, query: dict[str, str]) -> str:
        """The page, rendered from Salsa's answers."""
        host = self.host
        status, targets = host.targets_list()
        items = targets["items"] if status == 200 else []  # type: ignore[index]
        target_rows = "".join(
            f'<li><span>{esc(t["name"])}</span><span>{esc(t["kind"])}</span>'
            f'<button type="button" data-testid="site-open-{esc(t["name"])}" data-open="{esc(t["name"])}" '
            f'data-kind="{esc(t["kind"])}">Open</button></li>'
            for t in items
        )
        status, recordings = host.recordings()
        recording_rows = "".join(
            f'<li><span>{esc(r["target"])}</span><span>{esc(r["kind"])}</span><span>{esc(r["started_at"])}</span>'
            f'<span>{esc(r["duration_ms"])} ms</span><span>{esc(r["state"])}</span>'
            f'<button type="button" data-testid="site-play-{esc(r["id"])}" data-play="{esc(r["id"])}" '
            f'data-kind="{esc(r["kind"])}">Play</button></li>'
            for r in (recordings["items"] if status == 200 else [])  # type: ignore[index]
        )
        status, providers = host.call(lambda api: api.provider_list())
        provider_options = "".join(
            f'<option value="{esc(p["name"])}">{esc(p["name"])} ({esc(p["model"])})</option>'
            for p in (providers["items"] if status == 200 else [])  # type: ignore[index]
        )
        target_options = "".join(f'<option value="{esc(t["name"])}">{esc(t["name"])} ({esc(t["kind"])})</option>' for t in items)
        run, going = self.run_section(query)
        refused = f'<p class="site-status" data-testid="site-refused">{esc(query["refused"])}</p>' if "refused" in query else ""
        return f"""<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Salsa, framed: the iframe example</title>
    <link rel="stylesheet" href="/site.css">
    <script src="/site.js" defer></script>
  </head>
  <body>
    <header>
      <h1>Salsa, framed: the iframe example</h1>
      <p>This site's pages are made on its server, and carry none of Salsa's code: a session or a
        recording is in Salsa's own page, in the frame, which this page drives by messages.</p>
    </header>
    <main class="site-columns">
      <div>
        <section>
          <h2>Targets</h2>
          <ul class="site-list" data-testid="site-targets">{target_rows}</ul>
        </section>
        <section>
          <h2>Recordings</h2>
          <ul class="site-list" data-testid="site-recordings">{recording_rows}</ul>
        </section>
        <section>
          <h2>Agent</h2>
          <form class="site-form" method="post" action="/runs" data-testid="site-agent-form">
            <label>Target <select name="target" data-testid="site-agent-target">{target_options}</select></label>
            <label>Provider <select name="provider" data-testid="site-agent-provider">{provider_options}</select></label>
            <label>Task <textarea name="task" rows="2" cols="50" data-testid="site-agent-task"></textarea></label>
            <button type="submit" data-testid="site-agent-start" {"disabled" if going else ""}>Start</button>
          </form>
          {refused}
          {run}
        </section>
      </div>
      <section class="site-viewer">
        <p><button type="button" data-testid="site-close" data-close>Close</button>
          <span class="site-status" data-testid="site-frame-status">nothing shown</span></p>
        <iframe data-testid="site-frame" title="Salsa" src="{esc(self.salsa)}/embed/frame"></iframe>
      </section>
    </main>
  </body>
</html>
"""

    def run_section(self, query: dict[str, str]) -> tuple[str, bool]:
        """The run `?run=` names: its state, its steps so far, and what can be done to it; and
        whether it goes on."""
        id = query.get("run", "")
        if not ID.match(id):
            return "", False
        status, answer = self.host.run_events(id, None, wait_ms=0)
        if status != 200:
            e = answer["error"]  # type: ignore[index]
            return f'<p class="site-status" data-testid="site-run-state">refused {esc(e["code"])}: {esc(e["message"])}</p>', False
        run = answer["run"]  # type: ignore[index]
        steps = "".join(f"<li><span>{esc(e['kind'])}</span><span>{esc(e['text'])}</span></li>" for e in answer["events"])  # type: ignore[index]
        # Ended once its end is among its events, as site.js's follow reads it.
        ended = run["state"] in ENDED and any(e["kind"] == "ended" for e in answer["events"])  # type: ignore[index]
        held = run["state"] == "waiting" and run.get("waiting") is not None
        # All that the held action does, which the person reads before Confirm: a run's event may
        # leave out what a file gets, an environment or the rest of a long command (its `cut`).
        whole = self.host.run_confirmation(id, run["waiting"]) if held else (404, None)
        what = whole[1]["text"] if whole[0] == 200 else ""  # type: ignore[index]
        asleep = run["state"] == "sleeping"
        # The desktop the run drives, which the page watches in the frame while the run goes on.
        watch = "" if ended else watched(answer["events"])  # type: ignore[index]
        action = f"/runs/{quote(id)}"
        return (
            f"""<div data-testid="site-run" data-run="{esc(id)}" data-after="{esc(answer["after"])}" data-going="{"false" if ended else "true"}" data-watch="{esc(watch)}">
            <p class="site-status" data-testid="site-run-state">{esc(id)} {esc(run["state"])}</p>
            <p class="site-status" data-testid="site-run-lease" role="status"></p>
            <form method="post" action="{action}/stop"><button type="submit" data-testid="site-run-stop">Stop</button></form>
            <form method="post" action="{action}/decide" data-testid="site-run-held" {"" if held else "hidden"}>
              <pre data-testid="site-run-held-text">{esc(what)}</pre>
              <input type="hidden" name="approval" value="{esc(run["waiting"] if held else "")}" data-testid="site-run-approval">
              <button type="submit" name="decision" value="confirm" data-testid="site-run-confirm" {"" if what else "disabled"}>Confirm</button>
              <button type="submit" name="decision" value="decline" data-testid="site-run-decline">Decline</button>
            </form>
            <form method="post" action="{action}/wake" data-testid="site-run-wake-form" {"" if asleep else "hidden"}>
              <button type="submit" data-testid="site-run-wake">Wake</button>
            </form>
            <form class="site-form" method="post" action="{action}/message" data-testid="site-run-message-form" {"hidden" if ended else ""}>
              <label><span data-testid="site-run-message-label">{esc(message_label(run["state"]))}</span>
                <textarea name="text" rows="2" cols="50" required maxlength="4000" data-testid="site-run-message"></textarea></label>
              <button type="submit" data-testid="site-run-message-send">Send</button>
            </form>
            <p class="site-status" data-testid="site-run-trouble" role="status" hidden></p>
            <ol data-testid="site-run-steps">{steps}</ol>
          </div>""",
            not ended,
        )

    def start(self, form: dict[str, str]) -> str:
        """Starts the form's run; where the browser goes next."""
        status, answer = self.host.run_create({k: form[k] for k in ("task", "target", "provider") if k in form})
        if status != 200:
            e = answer["error"]  # type: ignore[index]
            return "/?refused=" + quote(f"refused {e['code']}: {e['message']}")
        return f"/?run={quote(answer['id'])}"  # type: ignore[index]

    def say(self, id: str, form: dict[str, str]) -> str:
        """Says the form's text to the run; where the browser goes next."""
        return self.after(id, self.host.run_message(id, {"text": form.get("text", "")}))

    def wake(self, id: str) -> str:
        """Wakes the run; where the browser goes next."""
        return self.after(id, self.host.run_wake(id))

    @staticmethod
    def after(id: str, answer: tuple[int, object]) -> str:
        """The run's page, saying what refused the act if Salsa did."""
        status, body = answer
        if status == 200:
            return f"/?run={quote(id)}"
        e = body["error"]  # type: ignore[index]
        return f"/?run={quote(id)}&refused=" + quote(f"refused {e['code']}: {e['message']}")

    def decide(self, id: str, form: dict[str, str]) -> None:
        """Decides the held action that the form showed, whatever the run waits for by now."""
        if ID.match(form.get("approval", "")):
            self.host.run_decide(id, form["approval"], {"decision": form.get("decision")})


def site_handler(site: Site) -> type:
    host = site.host
    base = handler(host)

    class Handler(base):  # type: ignore[valid-type, misc]
        server_version = "iframe"

        def see_other(self, where: str) -> None:
            self.send(303, b"", "text/plain", {"Location": where})

        def do_GET(self) -> None:  # noqa: N802
            url = urlsplit(self.path)
            if url.path == "/":
                query = {k: v[-1] for k, v in parse_qs(url.query).items()}
                page = site.page(query).encode()
                self.send(200, page, "text/html; charset=utf-8", {"Content-Security-Policy": policy(site.salsa)})
            elif url.path in ("/site.js", "/site.css"):
                f = HERE / url.path[1:]
                self.send(200, f.read_bytes(), "text/javascript" if f.suffix == ".js" else "text/css")
            elif url.path.startswith("/api/"):
                super().do_GET()
            else:
                self.json(404, error("not_found", "not found"))

        def do_POST(self) -> None:  # noqa: N802
            parts = urlsplit(self.path).path.split("/")
            if parts[1:] == ["tickets"]:
                super().do_POST()
                return
            if parts[1:2] != ["runs"]:
                self.json(404, error("not_found", "not found"))
                return
            if not self.same_page():
                self.json(403, error("forbidden", "requests come from this page only"))
                return
            length = self.length() or 0
            if length > MAX_BODY:
                self.close_connection = True
                self.json(413, error("too_large", f"the body is over {MAX_BODY // 1024} KiB"))
                return
            form = {k: v[-1] for k, v in parse_qs(self.rfile.read(length).decode("utf-8", "replace")).items()}
            ids = [unquote(p) for p in parts[2:3]]
            if parts[1:] == ["runs"]:
                self.see_other(site.start(form))
            elif len(parts) == 4 and ID.match(ids[0]) and parts[3] == "message":
                self.see_other(site.say(ids[0], form))
            elif len(parts) == 4 and ID.match(ids[0]) and parts[3] == "wake":
                self.see_other(site.wake(ids[0]))
            elif len(parts) == 4 and ID.match(ids[0]) and parts[3] in ("stop", "decide"):
                if parts[3] == "stop":
                    host.run_stop(ids[0])
                else:
                    site.decide(ids[0], form)
                self.see_other(f"/?run={quote(ids[0])}")
            else:
                self.json(404, error("not_found", "not found"))

    return Handler


def main() -> int:
    parser = argparse.ArgumentParser(description="The iframe example's site")
    parser.add_argument("--agent-file", required=True)
    parser.add_argument("--port", type=int, default=8463)
    parser.add_argument("--target", action="append", required=True)
    parser.add_argument("--user", default="demo@iframe.example")
    args = parser.parse_args()
    host = Host(args.agent_file, args.port, args.target, args.user)
    site = Site(host)
    server = ThreadingHTTPServer(("127.0.0.1", args.port), site_handler(site))
    server.daemon_threads = True
    print(f"iframe: {host.origin}/", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
        host.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())

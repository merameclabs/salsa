#!/usr/bin/env bash
# cluster.e2e: the e2e specs of what a person does in the app, on three nodes of one instance on
# Postgres behind a front: global-setup.ts's SALSA_E2E_NODES=3 and SALSA_E2E_STORE=postgres, its
# `--dev` server and its login server each so. A feature that keeps what another node needs in one
# edge's memory passes on one server and fails here, the next day. Each test three times with no
# retries, as the `e2e` check runs it (flaky is failed).
#
# The specs, about one per thing a person does: sign in, a terminal, a desktop, watching and taking
# over, an agent's run, the Inbox, a recording. They are chosen by what they cost (about 15 min of
# main's day with the walk: checks/cluster/gate.sh), not trimmed of tests: a spec that is too slow
# here is swapped for another of the same thing, never shortened.
#
# It runs through tools/e2e-run, as `just e2e` does: a failed try's lines name its directory, the
# host's pauses that overlapped it, and the nodes each front sent connections to while it ran; the
# servers' log has each node's lines as `[nI]`. Its runs are in the line's scratch
# ($GATE_TMP/runs), kept on the disk when it fails.
#
#   SALSA_E2E_NODES=3 SALSA_E2E_STORE=postgres just e2e FILE…    one of them, run by hand
set -euo pipefail
SPECS=(
  # Sign-in. (Not app-sign-out-sessions.spec.ts: it expires a sign-in by writing salsa.db with
  # sqlite3, which a Postgres store hasn't.)
  tests/e2e/app-sign-in.spec.ts
  tests/e2e/app-inbox-login.spec.ts
  # A terminal, its files.
  tests/e2e/terminal.spec.ts
  tests/e2e/app-session.spec.ts
  tests/e2e/app-files.spec.ts
  # A desktop.
  tests/e2e/desktop.spec.ts
  tests/e2e/app-desktop-fit.spec.ts
  # Watching and taking over; Live and its thumbnails.
  tests/e2e/watch.spec.ts
  tests/e2e/app-live.spec.ts
  tests/e2e/app-live-thumbs.spec.ts
  tests/e2e/app-runs-lease.spec.ts
  # An agent's run: started, several at once, waiting for a person.
  tests/e2e/app-runs.spec.ts
  tests/e2e/app-runs-several.spec.ts
  tests/e2e/app-runs-wait.spec.ts
  # The Inbox: held calls and an agent's requests.
  tests/e2e/app-inbox.spec.ts
  tests/e2e/app-inbox-requests.spec.ts
  # A recording.
  tests/e2e/app-recordings.spec.ts
  tests/e2e/app-recording-video.spec.ts
)
root=${REPO_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}
cd "$root"
if [[ ${1:-} == --list ]]; then
  printf '%s\n' "${SPECS[@]}"
  exit 0
fi
for spec in "${SPECS[@]}"; do
  [[ -f web/$spec ]] || {
    echo "cluster.e2e: web/$spec is gone: name the spec that tests the same thing in checks/cluster/e2e.sh" >&2
    exit 1
  }
done
export SALSA_E2E_NODES=3 SALSA_E2E_STORE=postgres
export SALSA_E2E_RUNS=${GATE_TMP:-$root/web/e2e-runs}/runs
exec python3 -I tools/e2e-run/e2e-run "${SPECS[@]}" --repeat-each=3 --retries=0 --forbid-only --workers=3 "$@"

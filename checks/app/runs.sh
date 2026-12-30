#!/usr/bin/env bash
# shellcheck disable=SC2154  # NAME_PORT and the like come from the helpers' printf -v
# Agent runs (Agents in the app), black-box in --dev: an admin's Anthropic provider (the fake vendor,
# checks/app/vendor.py, replaying a transcript), and a person's run through /api/v1/runs, its
# events followed as the app follows them.
#
#   runs.sh desktop   the computer toolset on gate 30's fake desktop: the run opens it, clicks,
#                     types and presses Return in one act, and ends done; its events say what the
#                     model said and did; the vendor got the key and the toolset, with no beta; the
#                     session's recording holds the run's act; and the key is in no answer, no log
#                     line, no event and no file but the keys process's own
#   runs.sh terminal  the shell tool on the test sshd: the command runs, its output is an event,
#                     and its call is in the session's recording
#   runs.sh openai-desktop   an OpenAI provider (the Responses API) on the fake desktop: the model's
#                     computer call, with a pending safety check, is held for the person
#                     (model_safety), runs once confirmed, and its output acknowledges the check; a
#                     second run's is declined: nothing typed, nothing acknowledged; the key a
#                     bearer token, in no answer, log line, event or file
#   runs.sh openai-terminal  an OpenAI provider's run on the test sshd: the shell tool's command
#                     runs, and the model gets its output as the function call's
#   runs.sh gemini-desktop   a Gemini provider (the Interactions API) on the fake desktop: the
#                     model's functions in its 0–999 grid (norm1000), the one that asks for a
#                     confirmation held for the person, run once confirmed and only then
#                     acknowledged; a second run's is declined: nothing typed, nothing acknowledged;
#                     the key in x-goog-api-key, in no answer, log line, event or file
#   runs.sh gemini-terminal  a Gemini provider's run on the test sshd: the shell tool's command runs,
#                     and the model gets its output as the function's result
#   runs.sh confirm   on a desktop tagged prod, the act is held: the run waits, the person confirms
#                     it in place, and the act runs once; a second run's is declined, and nothing
#                     is typed
#   runs.sh budget    a run whose provider's budget is under its first answer's tokens ends
#                     `budget` before it acts
#   runs.sh cache     the prompt cache, on the test sshd (box) and the fake desktop (fake): every
#                     request of an Anthropic terminal run and of a desktop run carries its markers
#                     (the system prompt, the conversation's end and the end the request before had:
#                     never more than four), each begins with the whole request before it once the
#                     markers are set aside (a message the person sent meanwhile too), and the
#                     conversation the store keeps has none; a second desktop run's system prompt
#                     and tools are the first's, byte for byte; a run says what its vendor read from
#                     the cache (`cached` in its usage events) in Anthropic's, OpenAI's and Gemini's
#                     shapes, its tokens counting them as any other, and its budget ends it where it
#                     did; the OpenAI and the Gemini run send no cache_control, and the system
#                     prompt as their first `developer` message and `system_instruction`
#   runs.sh cache-vendors   OpenAI's and Gemini's own prompt caches, on a fake desktop each, side by
#                     side: a desktop run of twelve turns on each wire, whose every request begins
#                     with the whole of the one before it (its items, their ids and order, byte for
#                     byte) except where a batch of old screenshots left: once, when an eleventh is
#                     held, the oldest eight; no request holds more than ten screenshots, and each
#                     the newest three; all of a request but its `input` is the same at every turn;
#                     every OpenAI request carries its run's cache key (`prompt_cache_key`, salsa-
#                     and the run's id), and the system prompt first in `input`, never as
#                     `instructions`; the Gemini requests carry nothing for a cache; and each run
#                     says what its vendor read from the cache
#   runs.sh cache-batches   the prompt cache past the point where old screenshots leave, on the fake
#                     desktop: an Anthropic desktop run of 35 turns, a screenshot a turn, most of
#                     whose answers hold a thinking block. Every request begins with the whole of
#                     the one before it (the markers set aside) except at a step, where the oldest
#                     sixteen screenshots become words: twice, when the nineteenth and the
#                     thirty-fifth are held, sixteen turns apart; no request holds more than
#                     eighteen, each the newest three; a step's request, and every one after it,
#                     sends back no thinking block of an answer that came before the step, each
#                     answer's words and calls as the model gave them, and the answers since with
#                     theirs; every request asks at /v1/messages with no beta and no
#                     context_management; and the conversation the store keeps has every thinking
#                     block and no screenshot, as it had
#   runs.sh stop      a stop while the model thinks: the run is `stopped`, its session closed and
#                     its runner gone, within gate 22's 2 s
#   runs.sh stop-measure   12 such stops; prints {samples, p50, p99} in ms, for the measure
#   runs.sh stopjob   a stop while the run's command runs on the test sshd: the command's
#                     processes are gone from the target with the stop's answer, the run is
#                     `stopped`, and its session is `closed` (nothing was killed)
#   runs.sh stopjob-measure   12 such stops; prints {samples, p50, p99} in ms, for the measure
#   runs.sh answer    a provider that answers 200 with a page, and one with JSON that isn't the
#                     Messages API's: each run ends `failed` and says so, and the server logs it;
#                     an answer cut off at its token limit ends the run `failed` with its call not
#                     run; and one with no words ends it `done`, saying that it said nothing
#   runs.sh steps     what a person reads of a terminal run on a target tagged prod: a new file's
#                     write and a command, each held and confirmed, each said once (not again when
#                     it is sent after the decision), the read before the write not shown, and the
#                     command's output with no escape sequence and no `job=` line
#   runs.sh lease     a take-over in the middle of a run: while the model thinks, a person watching
#                     the run's desktop (salsa-dev probe watch) takes it over through the API's
#                     agent_session_lease; the runner's act is refused (control_revoked) and nothing
#                     reaches the desktop; after the hand-back the model hears that a person took
#                     control, with the screen then, and the run goes on to done; the run's events
#                     say each change of the lease
#   runs.sh lease-between  a take-over and hand-back between two of the model's turns: the runner's
#                     next act, its step from before the lease changed, is refused before anything
#                     runs; the model hears that a person took control, with the screen then, its
#                     act sent again runs, and the text reaches the desktop once; the person reads
#                     why in words, not the edge's words for an agent
#   runs.sh several   a task over two targets: the test sshd (box) and gate 30's fake desktop
#                     (fake), one run with a session on each; the model is told both and what each
#                     is, and has the toolset and the terminal tools naming their host; it reads a
#                     code on box (tagged prod: the command waits for a confirmation, the act on
#                     fake doesn't) and types it on fake, each step saying where; a person takes
#                     fake over while the model thinks, the act there waits for the hand-back, and
#                     the run ends done; its RUN lists both sessions, and each one's recording holds
#                     its calls
#   runs.sh several-wait   a long task over two targets: the same box and fake; the model waits for
#                     a file on box (wait_for naming it), and the run sleeps with every session
#                     closed (none on fake either) while the edge checks box alone; salsa serve
#                     restarts during the wait and the run sleeps on; the file comes, both sessions
#                     open again, the model hears the command's output with fake's screen, types the
#                     file's code on fake and writes on box, and ends done; the answer from before
#                     the restart, whose screenshot the kept conversation says in words, is sent
#                     back without its thinking
#   runs.sh chat      a task begun in a short chat: the model asks in words, and the run is `asking`
#                     until the person's reply (run_message), which is the vendor's next request as
#                     their words; a message sent while the model thinks is the request after,
#                     beside the turn's results; the run ends done with task_done; each message is a
#                     step, audited by length (never its words) and in the session's recording; an
#                     ended run takes none (412). While it asks, the RUN's answer is the question;
#                     ended, its summary is task_done's; the system prompt says only task_done ends
#                     the task
#   runs.sh skill     a skill picked in a chat: a plain task's first request lists the person's
#                     skills in its system prompt, with use_skill; the model's call with an input
#                     missing is answered with what to ask, it asks in words, the person replies,
#                     and its call with the input from the reply gets the skill's instructions and
#                     input in the next request; a `skill` event and the RUN's `skill` name it and
#                     its version, and the command the instructions say runs
#   runs.sh done      a model that answers a plain task in words: the run asks, its RUN's answer the
#                     words; the person ends it done (run_done) and it is done at once, its summary
#                     and its ended event's text the answer, its session closed and the vendor never
#                     asked again; a second end, a message and a stop then are refused, and an end
#                     of a run at work is stale (412)
#   runs.sh wait      a long task: a terminal run's model waits for a file (wait_for): the run is
#                     `sleeping`, holds no session, and checks at each check_every with no model
#                     call; salsa serve restarts during the wait, and the run goes on sleeping (a
#                     `resumed` step) and checking; the file comes, and the model hears it with the
#                     command's output, the conversation it saved before the restart (its thinking
#                     too), and ends done. A second run is woken (run_wake) and written to, each the
#                     model's next turn; a third is stopped while it sleeps, within gate 22's 2 s,
#                     and another's principal killed, which ends it killed at once; a fourth, at
#                     work when salsa serve restarts, goes on from the model's last answer, whose
#                     cut command the model hears may or may not have run
#   runs.sh wait-held a terminal run's wait on a target tagged prod, whose policy holds every
#                     command: its first check is held, so the wait ends at once (`refused`) and
#                     the model hears why; the check's approval doesn't wait in the person's Inbox
#   runs.sh wait-screen a desktop run waits for a change of its screen (wait_for with no command),
#                     on gate 43's scene desktop: checks of the same picture see none, and all of
#                     them share one session; the scene draws, the next check sees it, and the run
#                     wakes (`came`) and ends done
#   runs.sh wait-region the same, the wait watching a part of the screen (wait_for's region): what
#                     the scene draws elsewhere leaves it asleep, what it draws there wakes it
#   runs.sh wait-press  the same on a page that shows what is new only once it is loaded again
#                     (wait_for's press, F5): what came before the wait's first check wakes the run
#                     at that check; a page that stays the same leaves it asleep, and what comes
#                     later wakes it
#   runs.sh away      a run's desktop goes away while the model thinks, and comes back seconds
#                     after: the run waits for it (said once in its events), and the model loses
#                     at most one turn to it. Then it goes away under an act: the run waits too, the
#                     act isn't run again, and the model hears that it may have run in part
#   runs.sh stale     on gate 43's scene desktop, whose picture the check changes while the model
#                     thinks: its act on the screen it saw isn't run (stale_observation), each call
#                     is answered as an error in words alone, and the screen now follows the turn's
#                     results, where the Messages API takes it (the fake vendor refuses an errored
#                     result that holds an image, as the API does); its act sent again runs, once
#   runs.sh cut-act   on the fake desktop: salsa serve restarts while the turn's act runs; the run
#                     goes on from the model's last answer, whose calls hear that they may or may
#                     not have run, in words alone, with the screen now after them
#   runs.sh notify-restart   a run that waits for its person across a restart of salsa serve
#                     notifies them once: three terminal runs, one asking in words, one with a
#                     command held (a target tagged prod), one asking for a person, each a note at
#                     the push service (tools/harness/push-service, a subscription of its own, which
#                     it reads); salsa serve restarts, which is no step of a run (its sessions' end
#                     closes the open request, unsaid), and each resumed run says what it waits for
#                     again (its runner goes on from the model's last answer), with no note, and
#                     waits since before the restart (its `since`); the reply and the next question,
#                     the confirmation of the call held again, and the stop are the news after it
#   runs.sh held-restart   a run's command waits for its confirmation when salsa serve restarts: it
#                     never ran, and the model hears so, as of the call after it; the `resumed` step
#                     says so too (`held`), and the command the model sends then, another one, waits
#                     for a confirmation of its own. When the edge alone dies, the same command is
#                     held again by itself, under a new approval, and runs once it is confirmed
#   runs.sh ask       a run's model asks for a person: ask_person's request, its markup kept, is a
#                     `lease` step; a person watching the run's desktop takes it over, types and
#                     hands back; the model hears it, with the screen, and the run goes on to done
#   runs.sh ask-expiry   a run's request (a 10 s wait, request_human's least) runs out with no one
#                     there: the session is the agent's again, and the model hears no one came;
#                     its turn's calls run in the model's order: a key before the ask is pressed
#                     before the request, a click after it doesn't run and the model hears why
#   runs.sh ask-terminal   a terminal run's model asks for a person: the runner opens a terminal for
#                     them (a tty job, its watch id in the result's step), the request is a `lease`
#                     step; a person watching the job takes it over, runs a command in it and hands
#                     back; the model hears it, with the terminal's screen as text, the shell call
#                     after the ask isn't run, and the run goes on: its next ask uses the same
#                     terminal, and a hand-back without a take-over says so
#   runs.sh ask-terminal-expiry   a terminal run's request (10 s) runs out with no one there: the
#                     model hears no one came, with the screen, and its next command runs
#   runs.sh terminal-program   a terminal run's model starts a program that asks questions, in a
#                     terminal of its own, and answers it; the password the program then asks for
#                     isn't typed when the person never said it, and they get that same terminal to
#                     type it in; what it showed meanwhile is kept from the model, which hears so
#   runs.sh provider-trouble   a run outlives its provider's bad minute, on the test sshd with
#                     [limits] run_provider_wait_s = 10: the vendor answers 429 (retry-after: 1),
#                     then 529, then the transcript: the run is `retrying` while it waits, each
#                     pause a `retrying` step, the same request asked again, and it ends done; a
#                     stop while it waits ends it at once; a run that waits when salsa serve
#                     restarts asks again when it resumes, and ends done; and a 401 fails it at
#                     once, asked once
#   runs.sh provider-limit   the same setup: a vendor that answers 429 past the limit (10 s, the
#                     least run_provider_wait_s) ends the run failed, saying so
#   runs.sh sandbox   the runner's own profile, applied by salsa-dev sandbox: socket and connect
#                     are killed (SIGSYS), so the runner reaches nothing but the edge
set -euo pipefail
source "$REPO_ROOT/checks/48-vendor-computer-use-adapters-and/lib.sh"
CA=$REPO_ROOT/checks/app
RUN_VENDORS=()
cleanup_runs() {
  local p
  for p in "${RUN_VENDORS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${RUN_VENDORS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup48
}
trap cleanup_runs EXIT

MODE=${1:?usage: runs.sh desktop|terminal|openai-desktop|openai-terminal|gemini-desktop|gemini-terminal|confirm|budget|cache|cache-vendors|cache-batches|stop|stop-measure|stopjob|stopjob-measure|answer|steps|lease|lease-between|stale|cut-act|several|several-wait|chat|skill|done|wait|wait-held|wait-screen|wait-region|wait-press|away|notify-restart|ask|ask-expiry|ask-terminal|ask-terminal-expiry|terminal-program|provider-trouble|provider-limit|sandbox}
KEY="sk-ant-gate-$(od -An -N12 -tx1 /dev/urandom | tr -d ' \n')"
KEY_SHA=$(printf '%s' "$KEY" | sha256sum | cut -d' ' -f1)
# The fake vendor's transcripts are made from steps by checks/app/transcript.py, the builder the
# e2e helpers and the harness share: `tx FILE STEP...`.
tx() { # FILE STEP...
  local out=$1
  shift
  python3 -I "$CA/transcript.py" --out "$out" "$@" 2>"$W/tx.err" || fail "transcript.py $*: $(cat "$W/tx.err")"
}
# Gate 48's toolset transcript: click, type salsa, press Return and take a screenshot in one turn;
# then the end, said and called.
TOOLSET_TX=$W/toolset.json
tx "$TOOLSET_TX" click 683 384 + type salsa + key Return + screenshot say Done. "done"

# The page's requests in --dev: same-origin, no credentials (the dev user).
page_api() { # METHOD PATH [BODY] [HEADER...]
  local m=$1 p=$2 body=${3:-} args=(-sS -k -o "$RESP" -w '%{http_code}' -X "$1" -H 'Sec-Fetch-Site: same-origin')
  shift 3 || shift $#
  for h in "$@"; do args+=(-H "$h"); done
  if [[ -n $body ]]; then args+=(-H 'Content-Type: application/json' --data-binary "$body"); fi
  LAST="$m $p"
  HTTP_STATUS=$(curl "${args[@]}" "$API$p") || fail "curl $LAST failed"
  cp "$RESP" "$W/answer.$(date +%s%N).json" # wall clock: a name, in order, for a person to read
}
want() { # STATUS [JQ WHAT]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 600 "$RESP")"
  [[ -z ${2:-} ]] || jq -e "$2" "$RESP" >/dev/null || fail "$LAST: $3: $(head -c 1200 "$RESP")"
}

run_vendor() { # NAME TRANSCRIPT [--hold N:FILE]
  local name=$1 tx=$2 pid i
  shift 2
  rm -f "$W/$name.vport"
  python3 -I "$CA/vendor.py" "$tx" --port-file "$W/$name.vport" --log "$W/$name.vlog" \
    --key-sha256 "$KEY_SHA" "$@" 2>"$W/$name.vendor.err" &
  pid=$!
  RUN_VENDORS+=("$pid")
  for ((i = 0; i < 1000; i++)); do
    [[ -s $W/$name.vport ]] && break
    alive "$pid" || fail "the fake vendor $name exited early: $(tail -c 400 "$W/$name.vendor.err")"
    sleep 0.01
  done
  [[ -s $W/$name.vport ]] || fail "the fake vendor $name wrote no port within 10 s"
  printf -v "${name}_PORT" '%s' "$(cat "$W/$name.vport")"
}

provider() { # NAME PORT [RUN_TOKENS [KIND MODEL]]: an admin's provider on the fake vendor, Anthropic's by default
  local body kind=${4:-anthropic}
  body=$(jq -nc --arg u "http://127.0.0.1:$2" --arg k "$KEY" --argjson t "${3:-2000000}" --arg kind "$kind" \
    --arg m "${5:-claude-opus-5-5}" '{kind: $kind, model: $m, base_url: $u, roles: [], run_tokens: $t, key: $k}')
  page_api PUT "/admin/providers/$1" "$body" 'If-None-Match: *'
  want 201 "$(printf '.settings.kind == "%s"' "$kind")"' and .key.set == true and (has("key") and (.key | has("value") | not))' "the provider made"
}

opened() { # the sessions RUN opened, by the audit log: its own and its checks'
  "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" |
    jq --arg a "$RUN/for:dev" '[.entries[] | select(.actor == $a and .action == "session.opened")] | length'
}

start_run() { # TARGET TASK PROVIDER: sets RUN
  page_api POST /runs "$(jq -nc --arg t "$1" --arg k "$2" --arg p "$3" '{task: $k, target: $t, provider: $p}')"
  want 201 '.state == "starting" or .state == "running"' "the run started"
  RUN=$(jq -r .id "$RESP")
  [[ $RUN == ru-* ]] || fail "the run's id is $RUN"
}

# Follows RUN's events (as the panel does: a long poll from the last seq) until it ends, or for at
# most SECONDS; every event in $W/RUN.events, one a line.
follow() { # SECONDS [UNTIL_JQ]
  local deadline=$(($(mono_ms) + $1 * 1000)) after="" q
  : >"$W/$RUN.events"
  while (($(mono_ms) <= deadline)); do
    q="?wait_ms=2000"
    [[ -z $after ]] || q="$q&after=$after"
    page_api GET "/runs/$RUN/events$q"
    want 200
    jq -c '.events[]' "$RESP" >>"$W/$RUN.events"
    after=$(jq -r '.after' "$RESP")
    if jq -e '.run.state as $s | ["done", "failed", "stopped", "budget", "killed"] | index($s)' "$RESP" >/dev/null; then
      # The last page has the end.
      jq -s -e 'map(.kind) | index("ended")' "$W/$RUN.events" >/dev/null && return 0
    fi
    if [[ -n ${2:-} ]] && jq -s -e "$2" "$W/$RUN.events" >/dev/null; then return 0; fi
  done
  fail "run $RUN didn't get there within $1 s: $(tail -c 1500 "$W/$RUN.events")"
}
events_have() { # [--arg NAME VALUE]... JQ WHAT (over the array of events)
  local args=()
  while [[ $1 == --arg ]]; do
    args+=(--arg "$2" "$3")
    shift 3
  done
  jq -s -e "${args[@]}" "$1" "$W/$RUN.events" >/dev/null || fail "run $RUN: $2: $(tail -c 2000 "$W/$RUN.events")"
}

key_nowhere() { # [PROVIDER...]: the key in no answer, log line, event or file but the keys process's own (claude's)
  local found p kept=() providers=("${@:-claude}")
  for p in "${providers[@]}"; do kept+=(-e "$SALSA_STATE/keys/vault/providers/$p.key"); done
  found=$(grep -rlF -- "$KEY" "$W" "$SALSA_STATE" 2>/dev/null | grep -vxF "${kept[@]}" || true)
  [[ -z $found ]] || fail "the provider's key is in: $found"
  for p in "${providers[@]}"; do
    [[ -f $SALSA_STATE/keys/vault/providers/$p.key ]] || fail "the keys process has no file for $p's key"
  done
}

inputs() { # how many key and pointer events the fake desktop got
  grep -cE '"type": "(key|pointer)"' "$fake_EVENTS" || true
}

box_ssh() { # TAG...: the test sshd as the target `box`, served by salsa serve --dev
  local tags
  sshd_start
  target_toml box "$SSHD_PORT" "$SSHD_HOSTKEY" >"$W/box.toml"
  {
    sed '/^$/d' "$W/box.toml"
    if [[ $# -gt 0 ]]; then
      tags=$(printf '"%s", ' "$@")
      printf 'tags = [%s]\n' "${tags%, }"
    fi
    printf '\n'
  } >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml"
  serve_env
}

confirm_nth() { # N: waits for RUN's Nth confirmation, and confirms it
  follow 60 "map(select(.kind == \"confirmation\")) | length >= $1"
  AP=$(jq -rs "map(select(.kind == \"confirmation\"))[$1 - 1].detail.approval" "$W/$RUN.events")
  [[ $AP == ap-* ]] || fail "confirmation $1 names no approval: $(tail -c 800 "$W/$RUN.events")"
  page_api POST "/runs/$RUN/confirmations/$AP" '{"decision": "confirm"}'
  want 200 '.decision == "confirmed"' "confirmation $1"
}

desk_vnc() { # TAG...: gate 30's fake desktop as the target `fake`, served by salsa serve --dev
  fake_start fake
  desk_env "$(fake_toml fake "$fake_PORT" "$@")"
}

case $MODE in
  desktop)
    desk_vnc
    run_vendor v "$TOOLSET_TX"
    provider claude "$v_PORT"
    page_api GET /admin/providers
    want 200 '.items | length == 1 and .[0].name == "claude" and (tostring | contains("sk-ant") | not)' "the providers' list"
    page_api GET /providers
    want 200 '.items == [{"name": "claude", "kind": "anthropic", "model": "claude-opus-5-5"}]' "the person's providers"
    mark=$(events_mark fake)
    start_run fake "Type salsa in the window" claude
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Done."' "it ended done, with the model's last words"
    events_have 'map(.kind)[:2] == ["started", "action"] and (map(.kind) | index("session")) != null' "started, opened the session"
    events_have 'any(.[]; .kind == "action" and .detail.tool == "act" and .text == "click at (683, 384), type “salsa”, press Return")' "the act, in words"
    events_have 'any(.[]; .kind == "result" and .detail.tool == "act" and .detail.ok)' "the act's result"
    events_have 'any(.[]; .kind == "usage" and .detail.tokens == 3120)' "the tokens counted"
    page_api GET /runs
    jq -e --arg r "$RUN" '.items[0].id == $r and .items[0].state == "done" and .items[0].tokens == 3120 and .items[0].kind == "desktop"' "$RESP" >/dev/null ||
      fail "the runs' list: $(head -c 800 "$RESP")"
    # What reached the desktop: the click, salsa and Return.
    tail -n +"$((mark + 1))" "$fake_EVENTS" >"$W/desk.events"
    grep -q . "$W/desk.events" || fail "nothing reached the fake desktop"
    python3 -I - "$W/desk.events" <<'PY' || fail "the fake desktop's input: $(head -c 1500 "$W/desk.events")"
import json, sys
lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
keys = [l for l in lines if l.get("type") == "key" and l.get("down")]
typed = "".join(chr(k["keysym"]) for k in keys if 32 <= k.get("keysym", 0) < 127)
assert "salsa" in typed, typed
assert any(l.get("type") == "pointer" and l.get("buttons", 0) & 1 for l in lines), "no click"
assert any(k.get("keysym") == 0xFF0D for k in keys), "no Return"
PY
    # What the vendor got: the key, the toolset with no beta (and nothing asked of the API about
    # old screenshots: the runner leaves them out), the task and a screenshot.
    jq -s -e 'length == 2 and all(.[]; .key_ok and .version == "2023-06-01" and .path == "/v1/messages"
      and .betas == null and (.body | has("context_management") | not)
      and (.body.tools | map(.type // .name)) == ["computer_toolset_20260801", "ask_person", "show_on_screen", "wait_for", "message_person", "task_done"] and .body.model == "claude-opus-5-5")
      and (.[0].body.messages[0].content[0].text == "Type salsa in the window")
      and (.[0].body.messages[0].content[1].source.data | startswith("png:"))
      and (.[1].body.messages | length == 3)
      and (.[1].body.messages[2].content | map(.tool_use_id) == ["toolu_0_0", "toolu_0_1", "toolu_0_2", "toolu_0_3"])' \
      "$W/v.vlog" >/dev/null || fail "the vendor's requests: $(head -c 2000 "$W/v.vlog")"
    # The run's session is recorded, its act among the calls.
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    SID=$(sid_of "$H")
    page_api GET "/recordings/$SID"
    want 200
    cli trajectory recording export "$SID" --format trajectory --state-dir "$SALSA_STATE"
    want_rc trajectory 0
    jq -s -e --arg r "$RUN/main" '[.[] | .call? // empty] | any(.[]; .tool == "act" and .run_id == $r
      and .arguments.actions[0].type == "click" and .status == 200 and .outcome == "complete" and (.images | length) == 1)' "$W/trajectory.out" >/dev/null ||
      fail "the recording $SID has no act call of run $RUN: $(head -c 1500 "$W/trajectory.out")"
    cp "$SALSA_STATE/stdout" "$SALSA_STATE/stderr" "$W/" 2>/dev/null || true
    key_nowhere
    echo "ok: a desktop run through the runner: done, its steps as events, its act recorded, the key nowhere"
    ;;

  chat)
    box_ssh
    tx "$W/chat.json" chat "Which word should I print after salsa-?" \
      say "I print it." shell "printf 'salsa-%s\\n' chat" say "It printed salsa-chat, and said goodbye." "done"
    # The second answer waits for think.go: the person writes while the model thinks.
    run_vendor v "$W/chat.json" --hold "1:$W/think.go"
    provider claude "$v_PORT"
    start_run box "Print salsa- and a word" claude
    # The model asks in words: the run waits for the person, and says so.
    follow 60 'any(.[]; .kind == "asking")'
    events_have 'any(.[]; .kind == "model" and .text == "Which word should I print after salsa-?")' "the question, a step"
    page_api GET /runs
    want 200 '.items[0].state == "asking" and .items[0].answer == "Which word should I print after salsa-?" and .items[0].summary == null' "the run, asking, its answer the question"
    jq -s -e 'length == 1 and (.[0].body.tools | map(.name) | index("task_done")) != null' "$W/v.vlog" >/dev/null ||
      fail "the vendor was asked again before the reply, or without task_done: $(head -c 2000 "$W/v.vlog")"
    # The system prompt says that only task_done ends the task, and that words wait for the person.
    jq -s -e '.[0].body.system | length == 1 and (.[0].text | contains("call task_done alone") and contains("only task_done ends the task")
      and contains("words wait for the person"))' "$W/v.vlog" >/dev/null ||
      fail "the system prompt doesn't ask for task_done: $(jq -s '.[0].body.system' "$W/v.vlog" | head -c 3000)"
    # The reply: a step, the run going again, and the model's next turn, as the person's words.
    page_api POST "/runs/$RUN/messages" '{"text": "  chat  "}'
    want 200 '.kind == "message" and .text == "chat" and .detail == {}' "the reply, a step"
    page_api GET /runs
    want 200 '.items[0].state == "running"' "the run, going again"
    asked() { [[ $(wc -l <"$W/v.vlog") -ge 2 ]]; }
    wait_for 30 asked || fail "the reply reached no request: $(head -c 2000 "$W/v.vlog")"
    jq -s -e '.[1].body.messages | length == 3 and .[1].role == "assistant"
      and .[1].content == [{type: "text", text: "Which word should I print after salsa-?"}]
      and (.[2] | del(.content[].cache_control)) == {role: "user", content: [{type: "text", text: "chat"}]}' "$W/v.vlog" >/dev/null ||
      fail "the request after the reply: $(sed -n 2p "$W/v.vlog" | head -c 2000)"
    # Mid-run, while the model thinks: it hears it at its next turn, after the turn's results.
    page_api POST "/runs/$RUN/messages" '{"text": "And say goodbye."}'
    want 200 '.kind == "message" and .text == "And say goodbye."' "the message mid-run"
    touch "$W/think.go"
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "It printed salsa-chat, and said goodbye."' "it ended done, with task_done's summary"
    events_have '[.[] | select(.kind == "message") | .text] == ["chat", "And say goodbye."]' "each message a step"
    events_have 'map(.kind) | (index("asking") < index("message"))' "asking, then the reply"
    events_have 'any(.[]; .kind == "result" and .detail.tool == "shell_run" and (.text | contains("salsa-chat")))' "the command ran"
    jq -s -e 'length == 3 and (.[2].body.messages[-1] | .role == "user"
      and (.content | map(.type) == ["tool_result", "text"]) and .content[0].tool_use_id == "toolu_1_0"
      and .content[1].text == "And say goodbye.")' "$W/v.vlog" >/dev/null ||
      fail "the request after the message mid-run: $(sed -n 3p "$W/v.vlog" | head -c 2000)"
    # An ended run takes no message, and says what it did.
    page_api POST "/runs/$RUN/messages" '{"text": "too late"}'
    want 412 '.code == "stale"' "a message to an ended run"
    page_api GET /runs
    want 200 '.items[0] | .state == "done" and .summary == "It printed salsa-chat, and said goodbye." and .answer == null' "the ended run's summary"
    # Audited as the person's, by length, never its words.
    audited() {
      page_api GET "/audit?action=run.message&subject=$RUN&limit=200"
      [[ $HTTP_STATUS == 200 ]] && jq -e '[.items[] | [.actor, .detail.chars]] | sort == [["dev", 4], ["dev", 16]]' "$RESP" >/dev/null
    }
    wait_for 10 audited || fail "the messages' audit: $(head -c 1500 "$RESP")"
    ! grep -q goodbye "$RESP" || fail "the audit has a message's words"
    # In the session's recording, as calls of run_message's on it.
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    SID=$(sid_of "$H")
    recorded() {
      cli trajectory recording export "$SID" --format trajectory --state-dir "$SALSA_STATE"
      [[ $RC == 0 ]] && jq -s -e --arg r "$RUN/main" '[.[] | .call? // empty | select(.tool == "run_message")]
        | map([.run_id == $r, .arguments.text, .status, .outcome]) == [[true, "chat", 200, "complete"], [true, "And say goodbye.", 200, "complete"]]' \
        "$W/trajectory.out" >/dev/null
    }
    wait_for 10 recorded || fail "the recording $SID: $(head -c 2500 "$W/trajectory.out" "$W/trajectory.err" 2>/dev/null)"
    echo "ok: a run that asks waits for the reply, and a message mid-run reaches the model's next turn; each a step, audited and recorded"
    ;;

  skill)
    box_ssh
    # The person's skill: its word is an input, which the model has to ask for.
    page_api PUT /skills/print-word "$(jq -nc '{description: "Print a word on the host", inputs: ["word"], targets: [],
      instructions: "Print the word with `printf '"'"'X-%s\\n'"'"' WORD`, then say it is done.\n"}')" 'If-None-Match: *'
    want 201 '.name == "print-word" and .version == 1' "the skill made"
    tx "$W/skill.json" use_skill print-word '{}' chat "Which word should I print?" \
      use_skill print-word '{"word": "salsa"}' shell "printf 'X-%s\\n' salsa" say "Printed X-salsa." "done"
    run_vendor v "$W/skill.json"
    provider claude "$v_PORT"
    start_run box "Print a word with my skill" claude
    follow 60 'any(.[]; .kind == "asking")'
    # The first request: the task as the person typed it, and their skill in the system prompt.
    jq -s -e '.[0].body | (.messages[0].content[0].text == "Print a word with my skill")
      and (.system | length == 1) and (.system[0].text | contains("call use_skill with its name and each of its inputs")
        and endswith("Their skills:\n- print-word: Print a word on the host (inputs: word)"))
      and ((.tools | map(.name // .type))[-2:] == ["use_skill", "task_done"])
      and (.tools[-2].input_schema.properties.name.enum == ["print-word"])' "$W/v.vlog" >/dev/null ||
      fail "the first request doesn't list the skill: $(head -n 1 "$W/v.vlog" | head -c 4000)"
    # Its call without the word: the model is told to ask, and no skill is used yet.
    jq -s -e '.[1].body.messages[-1].content[0] | .tool_use_id == "toolu_0_0" and .is_error
      and (.content[0].text | contains("hasn'"'"'t given you its input word. Ask them for it in words"))' "$W/v.vlog" >/dev/null ||
      fail "the call with no word: $(sed -n 2p "$W/v.vlog" | head -c 3000)"
    events_have 'all(.[]; .kind != "skill")' "no skill used before its input"
    page_api POST "/runs/$RUN/messages" '{"text": "salsa"}'
    want 200 '.kind == "message"' "the reply"
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Printed X-salsa."' "it ended done"
    events_have '[.[] | select(.kind == "skill")] | length == 1 and .[0].text == "print-word, version 1"
      and .[0].detail == {name: "print-word", version: 1, inputs: {word: "salsa"}}' "one skill event, its name, version and input"
    events_have 'map(.kind) | index("asking") < index("message") and index("message") < index("skill")' "asked, answered, then the skill"
    events_have 'any(.[]; .kind == "result" and .detail.tool == "shell_run" and (.text | contains("X-salsa")))' "the command the skill says ran"
    # The request after the call with the word carries the skill's instructions and its input.
    jq -s -e 'length == 5 and (.[3].body.messages[-1].content[0] | .tool_use_id == "toolu_2_0" and (.is_error | not)
      and (.content[0].text | contains("Carry out the skill \"print-word\" (version 1)")
        and contains("<instructions>\nPrint the word with `printf") and endswith("- word: salsa")))' "$W/v.vlog" >/dev/null ||
      fail "the request after use_skill: $(sed -n 4p "$W/v.vlog" | head -c 3000)"
    page_api GET /runs
    want 200 '.items[0] | .id == "'"$RUN"'" and .skill == {name: "print-word", version: 1, inputs: {word: "salsa"}, corrected: false}' "the run names the skill"
    echo "ok: a plain task is told the person's skills; the model asks for the input, picks the skill with it, gets its instructions, and the run names it"
    ;;

  done)
    box_ssh
    export ANSWER='The kernel is **7.0.0-38-generic**, and `/etc` holds 212 entries.'
    tx "$W/done.json" say "I look." shell "uname -r" chat "$ANSWER"
    # The second answer waits for go: until then the run is at work.
    run_vendor v "$W/done.json" --hold "1:$W/go"
    provider claude "$v_PORT"
    start_run box "Find the kernel version and count /etc" claude
    follow 60 'any(.[]; .kind == "result")'
    page_api POST "/runs/$RUN/done"
    want 412 '.code == "stale"' "an end of a run at work"
    touch "$W/go"
    follow 60 'any(.[]; .kind == "asking")'
    page_api GET /runs
    want 200 '.items[0] | .state == "asking" and .answer == env.ANSWER and .summary == null' "the run, asking, its answer the words"
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    [[ $H == sh-* ]] || fail "the run opened no session: $H"
    page_api POST "/runs/$RUN/done?x=1"
    want 400 '.code == "invalid_request"' "a query"
    page_api POST "/runs/ru-000000000000000000000000/done"
    want 404 '.code == "not_found"' "no such run"
    # The person ends it done: it is done in the answer, its summary the model's answer.
    page_api POST "/runs/$RUN/done"
    want 200 '.state == "done" and .summary == env.ANSWER and .answer == null and .ended_at != null' "the run, ended done with its answer"
    follow 10
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == env.ANSWER' "the ended event, its text the answer"
    jq -s -e 'length == 2' "$W/v.vlog" >/dev/null || fail "the vendor was asked again after the end: $(head -c 2000 "$W/v.vlog")"
    # Its session closed with it, and its runner is gone.
    SID=$(sid_of "$H")
    closed() { "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" 2>/dev/null |
      jq -e --arg s "$SID" 'any(.entries[]; .action == "session.closed" and .subject == $s)' >/dev/null; }
    wait_for 10 closed || fail "the ended run's session $SID wasn't closed"
    gone() { ! pgrep -f -- "agent-run --run $RUN" >/dev/null; }
    wait_for 10 gone || fail "the ended run's runner is still running"
    # Ended: a second end and a message are refused, and a stop leaves it done.
    page_api POST "/runs/$RUN/done"
    want 412 '.code == "stale"' "a second end"
    page_api POST "/runs/$RUN/messages" '{"text": "too late"}'
    want 412 '.code == "stale"' "a message to the ended run"
    page_api POST "/runs/$RUN/stop"
    want 200 '.state == "done" and .summary == env.ANSWER' "a stop of the ended run, which stays done"
    # Audited as a run's end, done.
    ended_audited() { "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" 2>/dev/null |
      jq -e --arg r "$RUN" '[.entries[] | select(.action == "run.ended" and .subject == $r) | .detail.state] == ["done"]' >/dev/null; }
    wait_for 10 ended_audited || fail "the run's end in the audit log"
    echo "ok: a run that answered in words ends done with its answer, as its person asks; once"
    ;;

  wait)
    box_ssh
    CAME=$W/came.txt
    never=$W/never.txt
    # wait_for's turn, transcript.py's steps: WHAT and COMMAND, checking every 2 s for at most 600 s.
    wait_steps() { # WHAT COMMAND: sets WAIT
      WAIT=(say "I wait." wait_for "$1" with command "$(printf '%s' "$2" | jq -Rs .)" with check_every 2 with until 600)
    }
    sleeping() { # [CHECKS]: RUN sleeps, with at least CHECKS checks
      page_api GET /runs
      [[ $HTTP_STATUS == 200 ]] && jq -e --arg r "$RUN" --argjson n "${1:-0}" '.items[] | select(.id == $r)
        | .state == "sleeping" and .session == null and .wait.checks >= $n' "$RESP" >/dev/null
    }
    wait_steps "the file came.txt" "test -e $CAME && cat $CAME"
    # The first answer thinks (transcript.py's `thinking`): a terminal's kept conversation is as it
    # was sent, so the restart costs none of it.
    tx "$W/wait.json" "${WAIT[@]}" thinking say "The file came." done
    run_vendor v "$W/wait.json"
    provider claude "$v_PORT"
    start_run box "Wait for came.txt, then say so" claude
    follow 60 'any(.[]; .kind == "sleeping")'
    events_have --arg c "test -e $CAME && cat $CAME" 'any(.[]; .kind == "sleeping" and .text == "the file came.txt"
      and .detail.command == $c and .detail.check_every == 2 and (.detail.until | type) == "string")' "the wait, a step"
    # It sleeps: no session, no model call, and checks of its own.
    wait_for 30 sleeping 2 || fail "the run doesn't sleep and check: $(head -c 1500 "$RESP")"
    jq -e --arg r "$RUN" '.items[] | select(.id == $r) | .wait | .what == "the file came.txt" and .check_every == 2
      and (.until | type) == "string" and (.next_check | type) == "string"' "$RESP" >/dev/null ||
      fail "the run's wait: $(head -c 1500 "$RESP")"
    [[ $(wc -l <"$W/v.vlog") == 1 ]] || fail "the model was asked while the run slept: $(head -c 2000 "$W/v.vlog")"
    # Its checks share one session, kept open from a check to the next: the run opened its own, then
    # one for its checks.
    n=$(opened)
    [[ $n == 2 ]] || fail "the run opened $n sessions by its second check, not its own and one for its checks"
    # salsa serve restarts during the wait, on the same state: the run sleeps again, resumed.
    salsa_stop || fail "salsa serve didn't stop cleanly with a run sleeping"
    SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
    serve_env
    follow 60 'any(.[]; .kind == "resumed")'
    events_have 'map(.kind) | index("sleeping") < index("resumed")' "the wait, then the restart"
    before=$(jq -r --arg r "$RUN" '.items[] | select(.id == $r) | .wait.checks' "$RESP" 2>/dev/null || echo 0)
    wait_for 30 sleeping "$((before + 1))" || fail "the run doesn't sleep and check after the restart: $(head -c 1500 "$RESP")"
    jq -e --arg r "$RUN" '[.items[] | select(.id == $r)] | length == 1' "$RESP" >/dev/null || fail "the run isn't listed once"
    printf 'salsa-came\n' >"$CAME"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "The file came."' "it ended done"
    events_have 'map(select(.kind == "woke"))[0].detail | .why == "came" and .checks >= 3' "it woke for the change"
    # Its checks' jobs left no record, the restart's last before it included: the run ran no command
    # of its own.
    n=$(python3 -I -c 'import sqlite3, sys
c = sqlite3.connect("file:" + sys.argv[1] + "?mode=ro", uri=True, timeout=10)
print(c.execute("SELECT count(*) FROM jobs WHERE run = ?", (sys.argv[2],)).fetchone()[0])' "$SALSA_STATE/salsa.db" "$RUN")
    [[ $n == 0 ]] || fail "the run's checks left $n records of their jobs"
    events_have '[.[] | select(.kind == "sleeping" or .kind == "resumed" or .kind == "woke" or .kind == "ended") | .kind]
      == ["sleeping", "resumed", "woke", "ended"]' "the wait, the restart, the change, the end"
    # Resumed in its wait, it opened no session until the wait ended (none to watch or take over).
    events_have 'map(.kind) | .[index("resumed"):] | index("woke") < index("session")' \
      "after the restart it slept with no session open"
    # The model's second turn: the conversation saved before the restart, its thinking too, and
    # the wait's end.
    jq -s -e 'length == 2 and (.[1].body.messages | length == 3)
      and .[1].body.messages[0].content[0].text == "Wait for came.txt, then say so"
      and (.[1].body.messages[1].content | map(.type) == ["thinking", "text", "tool_use"]
        and .[0] == {type: "thinking", thinking: "", signature: "sig_0"} and .[2].name == "wait_for")
      and (.[1].body.messages[2].content[0] | .tool_use_id == "toolu_0_0" and (.is_error | not)
        and (.content[0].text | startswith("It came: the command exited 0") and contains("salsa-came")))
      and (.[0].body.tools | map(.name) | index("wait_for")) != null' "$W/v.vlog" >/dev/null ||
      fail "the vendor's requests: $(head -c 3000 "$W/v.vlog")"

    # A second run: woken by the person, then written to; each is the model's next turn.
    wait_steps "never.txt" "test -e $never"
    tx "$W/wake.json" "${WAIT[@]}" "${WAIT[@]}" say "I stopped waiting." done
    run_vendor v2 "$W/wake.json"
    provider claude2 "$v2_PORT"
    start_run box "Wait for never.txt" claude2
    wait_for 30 sleeping 1 || fail "the second run doesn't sleep: $(head -c 1500 "$RESP")"
    page_api POST "/runs/$RUN/wake"
    want 200 "$(jq -nc --arg r "$RUN" '$r') as \$r | .id == \$r" "the wake"
    follow 30 'any(.[]; .kind == "woke")'
    events_have 'map(select(.kind == "woke"))[0] | .detail.why == "woken" and .text == "You woke it: the agent looks now."' "woken, a step"
    wait_for 30 sleeping 1 || fail "the second run doesn't sleep again: $(head -c 1500 "$RESP")"
    jq -s -e '.[1].body.messages[2].content[0].content[0].text | startswith("The person woke you") and contains("exited 1")' \
      "$W/v2.vlog" >/dev/null || fail "the model didn't hear the wake: $(sed -n 2p "$W/v2.vlog" | head -c 2000)"
    page_api POST "/runs/$RUN/messages" '{"text": "Stop waiting."}'
    want 200 '.kind == "message"' "the message to a sleeping run"
    follow 30
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "the second run ended done"
    events_have 'map(select(.kind == "woke")) | map(.detail.why) == ["woken", "message"]' "woken, then written to"
    jq -s -e 'length == 3 and (.[2].body.messages[-1].content | map(.type) == ["tool_result", "text"])
      and (.[2].body.messages[-1].content[0].content[0].text | startswith("The person wrote to you"))
      and .[2].body.messages[-1].content[1].text == "Stop waiting."' "$W/v2.vlog" >/dev/null ||
      fail "the model didn't hear the message: $(sed -n 3p "$W/v2.vlog" | head -c 2000)"
    page_api POST "/runs/$RUN/wake"
    want 412 '.code == "stale"' "a wake of a run that doesn't sleep"

    # A third: stopped while it sleeps, at once.
    tx "$W/stop.json" "${WAIT[@]}"
    run_vendor v3 "$W/stop.json"
    provider claude3 "$v3_PORT"
    start_run box "Wait for never.txt" claude3
    wait_for 30 sleeping 1 || fail "the third run doesn't sleep: $(head -c 1500 "$RESP")"
    t0=$(stamp)
    page_api POST "/runs/$RUN/stop"
    ms=$(ms_since "$t0")
    want 200 '.state == "stopped" and .wait == null' "the stop of a sleeping run"
    ((ms < 2000)) || fail "the stop of a sleeping run took $ms ms, over gate 22's 2 s"
    follow 5
    events_have '.[-1] | .kind == "ended" and .detail.state == "stopped"' "the third run, stopped"
    # And another, killed while it sleeps (its own principal, by an admin): it ends killed at once,
    # with no check to wait for.
    tx "$W/kill.json" "${WAIT[@]}"
    run_vendor v5 "$W/kill.json"
    provider claude5 "$v5_PORT"
    start_run box "Wait for never.txt" claude5
    wait_for 30 sleeping 1 || fail "the run to kill doesn't sleep: $(head -c 1500 "$RESP")"
    page_api POST "/admin/agents/$(jq -rn --arg s "$RUN/for:dev" '$s | @uri')/kill" '{"reason": "gate"}'
    want 200
    follow 10
    events_have '.[-1] | .kind == "ended" and .detail.state == "killed"' "the sleeping run, killed at once"

    # A fourth: at work when salsa serve restarts (its command running): it goes on from the
    # model's last answer, which hears that the command may or may not have run.
    tx "$W/cut.json" shell "sleep 30; echo late" say "I looked again." done
    run_vendor v4 "$W/cut.json"
    provider claude4 "$v4_PORT"
    start_run box "Run a slow command" claude4
    follow 60 'any(.[]; .kind == "action" and .detail.tool == "shell_run")'
    salsa_stop || fail "salsa serve didn't stop cleanly with a run at work"
    SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
    serve_env
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "I looked again."' "the cut run ended done"
    events_have 'map(.kind) | index("resumed") > index("action")' "it resumed after the cut"
    jq -s -e 'length == 2 and (.[1].body.messages[-1].content[0] | .tool_use_id == "toolu_0_0" and .is_error
      and (.content[0].text | startswith("Not known: Salsa restarted while this turn ran")))' "$W/v4.vlog" >/dev/null ||
      fail "the model didn't hear the cut turn: $(head -c 3000 "$W/v4.vlog")"
    echo "ok: a run waits for a file across salsa serve's restart and goes on when it comes; a sleeping run is woken, written to and stopped (in $ms ms); a run at work goes on after a restart"
    ;;

  wait-screen)
    # Gate 43's scene desktop as the target `fake`: its picture changes when its control FIFO says
    # so (`draw`), and stays the same until then.
    python3 -I "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/scenes.py" \
      "$W/scene.port" "$W/scene.log" "$W/scene.fifo" 2>"$W/scene.err" &
    RUN_VENDORS+=("$!")
    wait_for 15 test -s "$W/scene.port" || fail "the scene desktop wrote no port within 15 s: $(tail -c 400 "$W/scene.err")"
    desk_env "$(fake_toml fake "$(cat "$W/scene.port")")"
    tx "$W/screen.json" say "I wait." wait_for "the build window" with check_every 2 with until 600 \
      say "It came." "done"
    run_vendor v "$W/screen.json"
    provider claude "$v_PORT"
    start_run fake "Wait for the build window" claude
    follow 60 'any(.[]; .kind == "sleeping")'
    checked() { # N: RUN sleeps, with at least N checks
      page_api GET /runs
      [[ $HTTP_STATUS == 200 ]] && jq -e --arg r "$RUN" --argjson n "$1" '.items[] | select(.id == $r)
        | .state == "sleeping" and .session == null and .wait.checks >= $n' "$RESP" >/dev/null
    }
    # Three checks of the same picture: no change, and one session for them all.
    wait_for 30 checked 3 || fail "the run doesn't sleep and check: $(head -c 1500 "$RESP")"
    events_have 'all(.[]; .kind != "woke")' "no change while the picture stays"
    n=$(opened)
    [[ $n == 2 ]] || fail "the run opened $n sessions by its third check, not its own and one for its checks"
    printf '{"draw": [384, 288, 256, 128, 230, 230, 230]}\n' >"$W/scene.fifo"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "It came."' "it ended done"
    events_have 'map(select(.kind == "woke")) | length == 1 and (.[0] | .detail.why == "came" and .detail.checks >= 4
      and .text == "The screen changed: the agent goes on.")' "it woke for the change"
    jq -s -e 'length == 2 and (.[1].body.messages[-1].content[0].content[0].text | startswith("The screen changed"))' \
      "$W/v.vlog" >/dev/null || fail "the model didn't hear the change: $(sed -n 2p "$W/v.vlog" | head -c 2000)"
    echo "ok: a desktop run's checks share one session, see no change while the picture stays, and wake it when it changes"
    ;;

  wait-region)
    # wait-screen's desktop, and a wait that watches a part of it: what changes elsewhere on the
    # screen (a clock, on a real one) leaves the run asleep, and a change in the part wakes it.
    python3 -I "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/scenes.py" \
      "$W/scene.port" "$W/scene.log" "$W/scene.fifo" 2>"$W/scene.err" &
    RUN_VENDORS+=("$!")
    wait_for 15 test -s "$W/scene.port" || fail "the scene desktop wrote no port within 15 s: $(tail -c 400 "$W/scene.err")"
    desk_env "$(fake_toml fake "$(cat "$W/scene.port")")"
    tx "$W/region.json" say "I wait." wait_for "the build window" with check_every 2 with until 600 \
      with region '[384, 288, 640, 416]' say "It came." "done"
    run_vendor v "$W/region.json"
    provider claude "$v_PORT"
    start_run fake "Wait for the build window" claude
    follow 60 'any(.[]; .kind == "sleeping")'
    looked() { # N: RUN sleeps, with at least N checks
      page_api GET /runs
      [[ $HTTP_STATUS == 200 ]] && jq -e --arg r "$RUN" --argjson n "$1" '.items[] | select(.id == $r)
        | .state == "sleeping" and .wait.checks >= $n' "$RESP" >/dev/null
    }
    wait_for 30 looked 1 || fail "the run doesn't sleep and check: $(head -c 1500 "$RESP")"
    # Elsewhere on the screen: three checks more, and it sleeps on.
    printf '{"draw": [0, 0, 128, 64, 230, 230, 230]}\n' >"$W/scene.fifo"
    wait_for 30 looked 4 || fail "a change outside its region ended the wait: $(head -c 1500 "$RESP")"
    follow 5 'any(.[]; .kind == "sleeping")'
    events_have 'all(.[]; .kind != "woke")' "no change in its region"
    printf '{"draw": [384, 288, 256, 128, 230, 230, 230]}\n' >"$W/scene.fifo"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "It came."' "it ended done"
    events_have 'map(select(.kind == "woke")) | length == 1 and (.[0].detail | .why == "came" and .checks >= 5)' "it woke for the change in its region"
    jq -s -e 'length == 2 and (.[1].body.messages[-1].content[0].content[0].text | startswith("The region you gave changed"))' \
      "$W/v.vlog" >/dev/null || fail "the model didn't hear the change: $(sed -n 2p "$W/v.vlog" | head -c 2000)"
    echo "ok: a desktop run's wait on a part of the screen sleeps through a change elsewhere, and wakes at one there"
    ;;

  wait-press)
    # wait-screen's desktop as a page that shows what is new once F5 loads it again (`reload`).
    python3 -I "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/scenes.py" \
      "$W/scene.port" "$W/scene.log" "$W/scene.fifo" 2>"$W/scene.err" &
    RUN_VENDORS+=("$!")
    wait_for 15 test -s "$W/scene.port" || fail "the scene desktop wrote no port within 15 s: $(tail -c 400 "$W/scene.err")"
    desk_env "$(fake_toml fake "$(cat "$W/scene.port")")"
    waits=(say "I wait." wait_for "the approval" with check_every 2 with until 600 with press '"F5"' say "It came." "done")
    tx "$W/press.json" "${waits[@]}" "${waits[@]}"
    run_vendor v "$W/press.json"
    provider claude "$v_PORT"
    # It came after the page was loaded, and before the wait: its first check shows it.
    printf '{"reload": [384, 288, 256, 128, 230, 230, 230]}\n' >"$W/scene.fifo"
    start_run fake "Wait for the approval" claude
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "It came."' "it ended done"
    events_have 'map(select(.kind == "sleeping"))[0].detail.press == "F5"' "the wait's keys, in its event"
    events_have 'map(select(.kind == "woke")) | length == 1 and (.[0].detail | .why == "came" and .checks == 1)' \
      "what came before the first check wakes it there"
    # The same page at each load: it sleeps on, until what is new comes.
    start_run fake "Wait for the next approval" claude
    follow 60 'any(.[]; .kind == "sleeping")'
    pressed() { # N: RUN sleeps, with at least N checks
      page_api GET /runs
      [[ $HTTP_STATUS == 200 ]] && jq -e --arg r "$RUN" --argjson n "$1" '.items[] | select(.id == $r)
        | .state == "sleeping" and .wait.checks >= $n' "$RESP" >/dev/null
    }
    wait_for 30 pressed 3 || fail "the run doesn't sleep and check: $(head -c 1500 "$RESP")"
    events_have 'all(.[]; .kind != "woke")' "no change while the page stays"
    printf '{"reload": [384, 288, 256, 128, 30, 90, 200]}\n' >"$W/scene.fifo"
    follow 60
    events_have 'map(select(.kind == "woke")) | length == 1 and (.[0].detail | .why == "came" and .checks >= 4)' "it woke for the change"
    jq -s -e 'length == 4 and (.[3].body.messages[-1].content[0].content[0].text | startswith("The screen changed once Salsa had loaded the page again"))' \
      "$W/v.vlog" >/dev/null || fail "the model didn't hear the change: $(sed -n 4p "$W/v.vlog" | head -c 2000)"
    echo "ok: a wait that loads its page again wakes for what came before its first check, sleeps while the page stays, and wakes for what comes later"
    ;;

  wait-held)
    # The built-in policy holds a command on a target tagged prod: a wait's check would need a
    # person each time, so the wait ends, rather than make an approval at every check.
    box_ssh prod
    tx "$W/held.json" wait_for never.txt with command "$(printf '%s' "test -e $W/never.txt" | jq -Rs .)" \
      with check_every 2 with until 600 say "I can't wait for it." done
    run_vendor v "$W/held.json"
    provider claude "$v_PORT"
    start_run box "Wait for never.txt" claude
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "the run ended done"
    events_have 'map(select(.kind == "woke")) | length == 1 and (.[0].detail | .why == "refused" and .checks == 1)' "the wait refused at its first check"
    events_have 'all(.[]; .kind != "confirmation")' "a check's hold is no step"
    # shellcheck disable=SC2016  # $said is jq's
    jq -s -e --arg said "Salsa can't check for you" 'length == 2 and (.[1].body.messages[-1].content[0] | .tool_use_id == "toolu_0_0" and (.is_error | not)
      and (.content[0].text | startswith($said) and contains("approval_required")))' "$W/v.vlog" >/dev/null ||
      fail "the model didn't hear why the wait ended: $(head -c 3000 "$W/v.vlog")"
    page_api GET /me/approvals
    want 200 '.items | length == 0' "no approval of a check waits for the person"
    echo "ok: a wait whose check policy holds ends at its first check, and leaves no approval waiting"
    ;;

  notify-restart)
    # The push service, and the test sshd as two targets: box, and held (tagged prod: policy holds
    # its commands).
    python3 -I "$REPO_ROOT/tools/harness/push-service" --port-file "$W/push.port" --log "$W/push.log" \
      --parent $$ 2>"$W/push.err" &
    RUN_VENDORS+=($!)
    listening() { [[ -s $W/push.port ]]; }
    wait_for 10 listening || fail "the push service didn't listen: $(tail -c 600 "$W/push.err")"
    PUSH=http://127.0.0.1:$(cat "$W/push.port")
    sshd_start
    {
      printf '[notify]\npush_services = ["%s"]\n\n' "$PUSH"
      target_toml box "$SSHD_PORT" "$SSHD_HOSTKEY"
      target_toml held "$SSHD_PORT" "$SSHD_HOSTKEY" | sed '/^$/d'
      printf 'tags = ["prod"]\n\n'
    } >"$W/salsa.toml"
    salsa_start --config "$W/salsa.toml"
    serve_env
    # The dev person's browser is the push service's own subscription, made with the server's key
    # as a browser's is.
    page_api GET /me/push-subscriptions
    want 200 '(.application_server_key | type) == "string" and .items == []' "the server's push key, and no subscription yet"
    curl -sS -f -o "$W/sub.json" -X POST -H 'Content-Type: application/json' \
      --data-binary "$(jq -c '{key: .application_server_key}' "$RESP")" "$PUSH/subscribe" ||
      fail "the push service made no subscription: $(tail -c 600 "$W/push.err")"
    page_api POST /me/push-subscriptions "$(cat "$W/sub.json")"
    want 201
    jq -e --arg o "$PUSH" '.origin == $o' "$RESP" >/dev/null || fail "the subscription isn't at the push service: $(head -c 600 "$RESP")"
    notes() { # RUN [JQ]: the notes the push service took for RUN (its Topic), oldest first: their kinds, or JQ of each
      curl -sS -f "$PUSH/messages" | jq -c --arg r "$1" "[.[] | select(.topic == \$r) | .note | ${2:-.kind}]"
    }
    told() { # RUN KINDS: RUN's person has exactly those notes
      [[ $(notes "$1") == "$2" ]]
    }
    # A run's end is the last of its notes (its follower sends them in the events' order): once
    # it is there, every note of the run is.
    end_told() { notes "$1" | jq -e 'index("ended") != null' >/dev/null; }
    told_at_its_end() { # RUN KINDS WHAT
      wait_for 30 end_told "$1" || fail "run $1's end reached no note: $(notes "$1")"
      told "$1" "$2" || fail "$3: run $1's person was sent $(notes "$1" '[.kind, .title]'), want $2. The push service's log: $(tail -c 1500 "$W/push.log")"
    }
    said_again() { # KIND: RUN resumed, and then said KIND again
      follow 60 "map(.kind) | index(\"resumed\") as \$r | \$r != null and (.[\$r:] | index(\"$1\")) != null"
    }
    # The server's stop is no step of a run: what it waited for is its last step before `resumed`.
    # (The sessions end with the server, which closes an open request for a person: said as a
    # `lease` step with no request, and kept, that read as the request's end, and the request asked
    # again notified a second time.)
    stop_no_step() { # JQ WHAT: RUN's last step before its `resumed` is JQ
      events_have "(map(.kind) | index(\"resumed\")) as \$r | .[\$r - 1] | $1" "the server's stop added a step after $2"
    }

    # Three runs that wait for their person: a question in words, a command held, a request.
    tx "$W/reply.json" chat "Which word should I print?" chat "And in which colour?" say "Printed." "done"
    run_vendor v1 "$W/reply.json"
    provider reply "$v1_PORT"
    start_run box "Print a word of mine" reply
    REPLY=$RUN
    follow 60 'any(.[]; .kind == "asking")'
    HELD_CMD="touch $W/held-ran"
    tx "$W/held.json" shell "$HELD_CMD" shell "$HELD_CMD" say "It ran." "done"
    run_vendor v2 "$W/held.json"
    provider held "$v2_PORT"
    start_run held "Touch the file" held
    HELD=$RUN
    follow 60 'any(.[]; .kind == "confirmation")'
    AP1=$(jq -rs 'map(select(.kind == "confirmation"))[0].detail.approval' "$W/$RUN.events")
    REASON='Sign in with the SECRET-REASON account'
    tx "$W/asks.json" ask_person login "$REASON" ask_person login "Please: $REASON" say "Signed in." "done"
    run_vendor v3 "$W/asks.json"
    provider asks "$v3_PORT"
    start_run box "Sign in to the mail" asks
    ASKS=$RUN
    follow 60 'any(.[]; .kind == "lease" and .detail.request != null)'
    wait_for 30 told "$REPLY" '["reply"]' || fail "the question's note: $(notes "$REPLY")"
    wait_for 30 told "$HELD" '["confirm"]' || fail "the held command's note: $(notes "$HELD")"
    wait_for 30 told "$ASKS" '["request"]' || fail "the request's note: $(notes "$ASKS")"
    # What a note says: the run's name, its target, what is needed and where; never the held
    # command or the request's reason.
    # shellcheck disable=SC2016  # $a, $b and $r are jq's
    [[ $(notes "$HELD" '[.title, .body, .url, .tag]') == "$(jq -nc --arg a "$AP1" --arg r "$HELD" \
      --arg b "Touch the file, on held: confirm or deny the agent's action." \
      '[["A confirmation waits for you", $b, "/app/confirmations/" + $a, $r]]')" ]] ||
      fail "the held command's note: $(notes "$HELD" .)"
    # shellcheck disable=SC2016  # $r is jq's
    [[ $(notes "$REPLY" '[.title, .url]') == "$(jq -nc --arg r "$REPLY" \
      '[["An agent waits for your reply", "/app/targets/box?focus=agent&run=" + $r]]')" ]] || fail "the question's note: $(notes "$REPLY" .)"
    curl -sS -f "$PUSH/messages" >"$W/messages.json"
    ! grep -qF -e "held-ran" -e "SECRET-REASON" "$W/messages.json" || fail "a note says the held command or the request's reason: $(head -c 1500 "$W/messages.json")"

    # Since when each waits for its person: the event that began its wait.
    since_of() { # RUN: its `since`
      page_api GET /runs
      want 200
      jq -r --arg r "$1" '.items[] | select(.id == $r) | .since' "$RESP"
    }
    declare -A SINCE
    for r in "$REPLY" "$HELD" "$ASKS"; do
      SINCE[$r]=$(since_of "$r")
    done
    RUN=$REPLY
    events_have --arg s "${SINCE[$REPLY]}" 'map(select(.kind == "asking"))[0].at == $s' "the question's run waits since it asked"
    RUN=$HELD
    events_have --arg s "${SINCE[$HELD]}" 'map(select(.kind == "confirmation"))[0].at == $s' "the held run waits since its command was held"
    RUN=$ASKS
    events_have --arg s "${SINCE[$ASKS]}" 'map(select(.kind == "lease" and .detail.request != null))[0].at == $s' "the run that asks for a person waits since it asked"

    # salsa serve restarts under them, on the same state. Each run goes on from its model's last
    # answer: it asks again, its command is held again (under a new approval: the old one was the
    # stopped server's), and it asks for a person again, in other words.
    salsa_stop || fail "salsa serve didn't stop cleanly with runs waiting for their person"
    SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
    serve_env
    RUN=$REPLY
    said_again asking
    stop_no_step '.kind == "asking"' "the question"
    RUN=$HELD
    said_again confirmation
    stop_no_step '.kind == "confirmation"' "the held command"
    AP2=$(jq -rs 'map(select(.kind == "confirmation"))[-1].detail.approval' "$W/$RUN.events")
    [[ $AP2 == ap-* && $AP2 != "$AP1" ]] || fail "the command held again has the approval $AP2, the first $AP1"
    # The first note's link is the approval the restart lost: its page (the app's) says so, and
    # sends the person to their Inbox, which lists the one held now.
    page_api GET "/me/approvals/$AP1"
    want 404
    page_api GET "/me/approvals/$AP2"
    want 200 '.status == "pending"' "the command held again waits for its person"
    RUN=$ASKS
    said_again lease
    stop_no_step '.kind == "lease" and .detail.request != null' "the request for a person"
    # shellcheck disable=SC2016  # $r is jq's
    events_have --arg r "Please: $REASON" 'map(select(.kind == "lease"))[-1].detail | .state == "paused" and .request == {kind: "login", reason: $r}' \
      "the request again, in the model's words of now"
    # Each waits since before the restart, not since it said what it waits for again.
    for r in "$REPLY" "$HELD" "$ASKS"; do
      [[ ${SINCE[$r]} == 20* && $(since_of "$r") == "${SINCE[$r]}" ]] ||
        fail "run $r waits since $(since_of "$r") after the restart, since ${SINCE[$r]} before it"
    done

    # None of that was news. What comes once the person has answered is: the next question after
    # the reply, and each run's end.
    RUN=$REPLY
    page_api POST "/runs/$RUN/messages" '{"text": "salsa"}'
    want 200 '.kind == "message"' "the reply"
    follow 60 'map(select(.kind == "asking")) | length == 3'
    page_api POST "/runs/$RUN/messages" '{"text": "green"}'
    want 200 '.kind == "message"' "the second reply"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "the asking run ended done"
    events_have '[.[] | select(.kind == "asking" or .kind == "resumed" or .kind == "message") | .kind]
      == ["asking", "resumed", "asking", "message", "asking", "message"]' "asked, asked again after the restart, answered, asked anew"
    told_at_its_end "$REPLY" '["reply","reply","ended"]' "a question that waited through the restart notifies once, and the next one once"
    RUN=$HELD
    [[ ! -e $W/held-ran ]] || fail "the held command ran before its confirmation"
    page_api POST "/runs/$RUN/confirmations/$AP2" '{"decision": "confirm"}'
    want 200 '.decision == "confirmed"' "the confirmation of the command held again"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "the held run ended done"
    [[ -e $W/held-ran ]] || fail "the confirmed command didn't run"
    told_at_its_end "$HELD" '["confirm","ended"]' "a command held again after the restart notifies once"
    RUN=$ASKS
    page_api POST "/runs/$RUN/stop"
    want 200 '.state == "stopped"' "the stop of the run that asks for a person"
    follow 30
    told_at_its_end "$ASKS" '["request","ended"]' "a request asked again after the restart notifies once"
    echo "ok: three runs that wait for their person (a reply, a confirmation, a request) through a restart of salsa serve notify once each; the next question and each end notify after it"
    ;;

  held-restart)
    sshd_start
    target_toml held "$SSHD_PORT" "$SSHD_HOSTKEY" | sed '/^$/d' >"$W/salsa.toml"
    printf 'tags = ["prod"]\n' >>"$W/salsa.toml"
    salsa_start --config "$W/salsa.toml"
    serve_env
    approval_of() { jq -rs 'map(select(.kind == "confirmation"))[-1].detail.approval' "$W/$RUN.events"; }
    # Two commands in one turn: the first is held, and salsa serve restarts.
    tx "$W/held.json" shell "echo first >>$W/ran" + shell "echo second >>$W/ran" shell "echo third >>$W/ran" say "The third ran." "done"
    run_vendor v "$W/held.json"
    provider claude "$v_PORT"
    start_run held "Write the words" claude
    follow 60 'any(.[]; .kind == "confirmation")'
    AP1=$(approval_of)
    salsa_stop || fail "salsa serve didn't stop cleanly with a command held"
    SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
    serve_env
    follow 60 'map(select(.kind == "confirmation")) | length == 2'
    AP2=$(approval_of)
    [[ $AP2 == ap-* && $AP2 != "$AP1" ]] || fail "the next command has the approval $AP2, the lost one $AP1"
    jq -s -e 'length == 2 and (.[1].body.messages[-1].content | length == 2 and all(.[]; .is_error)
      and (.[0].content[0].text | startswith("Not run: it waited for a person'"'"'s confirmation when Salsa restarted"))
      and (.[1].content[0].text | startswith("Not run: Salsa restarted before this call")))' "$W/v.vlog" >/dev/null ||
      fail "the model didn't hear that neither command ran: $(sed -n 2p "$W/v.vlog" | tail -c 1500)"
    events_have 'map(select(.kind == "resumed")) | length == 1 and .[0].detail.held == true' "the restart's step says that what was held didn't run"
    [[ ! -e $W/ran ]] || fail "a command ran unconfirmed: $(cat "$W/ran")"
    page_api POST "/runs/$RUN/confirmations/$AP1" '{"decision": "confirm"}'
    [[ $HTTP_STATUS == 4* ]] || fail "the lost confirmation was taken: $HTTP_STATUS $(head -c 400 "$RESP")"
    page_api POST "/runs/$RUN/confirmations/$AP2" '{"decision": "confirm"}'
    want 200 '.decision == "confirmed"' "the third command's confirmation"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "the restarted run ended done"
    [[ $(cat "$W/ran") == third ]] || fail "what ran isn't what was confirmed: $(cat "$W/ran")"

    # The edge alone dies, and its runner goes on under the next one.
    rm "$W/ran"
    tx "$W/edge.json" shell "echo once >>$W/ran; echo it-ran" say "It ran." "done"
    run_vendor v2 "$W/edge.json"
    provider claude2 "$v2_PORT"
    start_run held "Write a word" claude2
    follow 60 'any(.[]; .kind == "confirmation")'
    AP1=$(approval_of)
    kill -KILL "$(pgrep -P "$SALSA_PID" -f '^[^ ]*salsa edge')" || fail "no edge to kill"
    edge_back() { grep -q 'another edge is ready' "$SALSA_STATE/stderr"; }
    wait_for 15 edge_back || fail "no other edge was ready: $(tail -c 800 "$SALSA_STATE/stderr")"
    follow 60 'map(select(.kind == "confirmation")) | length == 2'
    AP2=$(approval_of)
    [[ $AP2 == ap-* && $AP2 != "$AP1" ]] || fail "the command held again has the approval $AP2, the lost one $AP1"
    [[ ! -e $W/ran ]] || fail "the held command ran unconfirmed under the next edge"
    page_api POST "/runs/$RUN/confirmations/$AP2" '{"decision": "confirm"}'
    want 200 '.decision == "confirmed"' "the confirmation of the command held again"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "the run whose edge died ended done"
    [[ $(cat "$W/ran") == once ]] || fail "the command didn't run once: $(cat "$W/ran")"
    jq -s -e 'length == 2 and (.[1].body.messages[-1].content[0].content[0].text | contains("it-ran"))' "$W/v2.vlog" >/dev/null ||
      fail "the model didn't get the command's output: $(sed -n 2p "$W/v2.vlog" | tail -c 1500)"
    echo "ok: a command held when salsa serve restarts never ran, and the model and the run's steps say so; what it sends next waits for its own confirmation; held when the edge alone dies, it is held again and runs once"
    ;;

  held-lapse)
    python3 -I "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/scenes.py" \
      "$W/scene.port" "$W/scene.log" "$W/scene.fifo" 2>"$W/scene.err" &
    RUN_VENDORS+=("$!")
    wait_for 15 test -s "$W/scene.port" || fail "the scene desktop wrote no port within 15 s: $(tail -c 400 "$W/scene.err")"
    fake_start still
    sshd_start
    {
      printf '[policy]\nconfirm_ttl_s = 10\n\n[limits]\nrun_unanswered_s = 40\n\n'
      for t in box left kept; do
        target_toml "$t" "$SSHD_PORT" "$SSHD_HOSTKEY" | sed '/^$/d'
        printf 'tags = ["prod"]\n\n'
      done
      fake_toml still "$still_PORT" prod
      fake_toml scene "$(cat "$W/scene.port")" prod
    } >"$W/salsa.toml"
    salsa_start --config "$W/salsa.toml"
    serve_env
    declare -A R VLOG
    begin() { # TARGET STEP...: a run on TARGET whose model takes those steps
      local t=$1 port
      shift
      tx "$W/$t.json" "$@" "done"
      run_vendor "v$t" "$W/$t.json"
      port=v${t}_PORT
      provider "p-$t" "${!port}"
      start_run "$t" "Task $t" "p-$t"
      R[$t]=$RUN VLOG[$t]=$W/v$t.vlog
    }
    asks() { wc -l <"${VLOG[$1]}"; }
    of() { # TARGET: its RUN, read into $RESP
      RUN=${R[$1]}
      page_api GET /runs
      want 200
    }
    is() { # TARGET JQ WHAT
      of "$1"
      jq -e --arg r "$RUN" ".items[] | select(.id == \$r) | $2" "$RESP" >/dev/null || fail "$1: $3: $(head -c 2500 "$RESP")"
    }
    nth_approval() { jq -rs "map(select(.kind == \"confirmation\"))[$1].detail.approval" "$W/$RUN.events"; }
    again() { # TARGET: its person asks again
      RUN=${R[$1]}
      page_api POST "/runs/$RUN/ask-again"
      want 200 '.lapsed == null and .state != "waiting"' "$1 asked again"
    }
    begin left shell "echo left >>$W/ran" say "Not reached."
    begin box shell "echo box >>$W/ran" say "It ran."
    begin kept shell "echo kept >>$W/ran" say "Not done, then."
    begin still click 100 100 say "Clicked."
    begin scene click 512 384 say "The screen changed, so I stopped."
    lapsed() { jq -e '[.items[] | select(.lapsed != null)] | length == 5' "$RESP" >/dev/null; }
    all_lapsed() { page_api GET /runs && lapsed; }
    wait_for 30 all_lapsed || fail "not every held action lapsed: $(head -c 3000 "$RESP")"
    for t in "${!R[@]}"; do
      is "$t" '.state == "waiting" and .waiting == null and .since < .lapsed.at and .lapsed.at < .lapsed.until' "it stays put, and says since and until when"
      [[ $(asks "$t") == 1 ]] || fail "$t asked its model while nobody was there"
    done
    # The lapsed confirmation can't be used: not here, nor on its own page.
    RUN=${R[box]}
    follow 10 'any(.[]; .kind == "decided")'
    AP1=$(nth_approval 0)
    page_api POST "/runs/$RUN/confirmations/$AP1" '{"decision": "confirm"}'
    want 412
    page_api POST "/me/approvals/$AP1" '{"decision": "confirm"}'
    want 412
    [[ ! -e $W/ran ]] || fail "a command ran unconfirmed: $(cat "$W/ran")"
    again box
    follow 30 'map(select(.kind == "confirmation")) | length == 2'
    AP2=$(nth_approval 1)
    [[ $AP2 == ap-* && $AP2 != "$AP1" ]] || fail "asked again, the approval is $AP2, the lapsed one $AP1"
    [[ $(asks box) == 1 ]] || fail "asking again asked the model"
    page_api POST "/runs/$RUN/ask-again"
    want 412
    page_api POST "/runs/$RUN/confirmations/$AP2" '{"decision": "confirm"}'
    want 200 '.decision == "confirmed"' "the new confirmation"
    follow 30
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "the command's run ended done"
    [[ $(cat "$W/ran") == box ]] || fail "what ran isn't what was confirmed: $(cat "$W/ran")"
    # A desktop whose screen is as it was: the same act, held anew.
    clicks() { grep -c '"type": "pointer"' "$still_EVENTS" || true; }
    [[ $(clicks) == 0 ]] || fail "the held click reached the desktop"
    again still
    confirm_nth 2
    follow 30
    [[ $(asks still) == 2 && $(clicks) != 0 ]] || fail "the click asked for again didn't run: $(asks still) requests, $(clicks) pointer events"
    # One whose screen changed since: no old picture to confirm; the model looks first.
    printf '{"draw": [384, 288, 256, 128, 230, 230, 230]}\n' >"$W/scene.fifo"
    sleep 1
    again scene
    follow 30
    events_have 'map(select(.kind == "confirmation")) | length == 1' "the act on the old screen wasn't held again"
    jq -s -e 'length == 2 and (.[1].body.messages[-1].content | .[0].is_error
      and (.[0].content[0].text | startswith("Not run: the screen changed")) and any(.[]; .type == "image"))' "${VLOG[scene]}" >/dev/null ||
      fail "the model didn't see the screen as it is now: $(sed -n 2p "${VLOG[scene]}" | tail -c 1500)"
    # A restart: still lapsed, until the same time, and its model still not asked. Declined, the
    # model hears so.
    is kept '.lapsed != null' "it is still lapsed"
    WAS=$(jq -c --arg r "$RUN" '.items[] | select(.id == $r) | [.lapsed, .since]' "$RESP")
    salsa_stop || fail "salsa serve didn't stop cleanly with a run lapsed"
    SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
    serve_env
    of kept
    [[ $(jq -c --arg r "$RUN" '.items[] | select(.id == $r) | [.lapsed, .since]' "$RESP") == "$WAS" ]] || fail "after the restart, not $WAS: $(head -c 2500 "$RESP")"
    [[ $(asks kept) == 1 ]] || fail "the restart had the model asked"
    AP=$(jq -r '.[0].approval' <<<"$WAS")
    page_api POST "/runs/$RUN/confirmations/$AP" '{"decision": "decline"}'
    want 200 '.decision == "declined"' "the lapsed action declined"
    follow 30
    jq -s -e 'length == 2 and .[1].body.messages[-1].content[0].content[0].text == "Not run: the person declined it."' "${VLOG[kept]}" >/dev/null ||
      fail "the model didn't hear the decline: $(sed -n 2p "${VLOG[kept]}" | tail -c 1500)"
    # Nobody ever comes for the last.
    RUN=${R[left]}
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "failed" and .detail.why == "unanswered" and (.text | startswith("Nobody answered for 40 s: "))' "past the limit it ended, saying what wasn't done"
    [[ $(asks left) == 1 && $(cat "$W/ran") == box ]] || fail "a run nobody came for asked its model or ran: $(cat "$W/ran")"
    "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" >"$W/audit.json"
    # The lapse stays one in the audit, beside the new confirmation's own entry.
    jq -e --arg a "$AP1" --arg b "$AP2" --arg r "${R[box]}" '[.entries[] | select(.action == "approval.decided" and (.subject == $a or .subject == $b)) | [.subject, .detail.decision]] == [[$b, "confirmed"]]
      and any(.entries[]; .action == "run.lapsed" and .subject == $r and .detail == {approval: $a})' "$W/audit.json" >/dev/null ||
      fail "the audit doesn't keep the lapse as a lapse beside the new confirmation: $(jq -c --arg r "${R[box]}" '[.entries[] | select(.subject == $r or .action == "approval.decided")]' "$W/audit.json" | head -c 2000)"
    jq -e --arg a "$AP1" --arg r "${R[box]}" 'any(.entries[]; .action == "run.lapse_answered" and .subject == $r and .detail == {approval: $a, answer: "ask_again"})' "$W/audit.json" >/dev/null ||
      fail "the asking again isn't audited"
    echo "ok: an action nobody confirmed in time keeps its run put, with no request to its model, through a restart too; it runs only under a new confirmation, or the model looks first; declined, the model hears so; past the limit the run ends, saying what wasn't done"
    ;;

  terminal)
    sshd_start
    target_toml box "$SSHD_PORT" "$SSHD_HOSTKEY" >"$W/salsa.toml"
    salsa_start --config "$W/salsa.toml"
    serve_env
    tx "$W/terminal.json" say "I'll run the command." shell "printf 'salsa-%s\\n' run" say "It printed salsa-run." "done"
    run_vendor v "$W/terminal.json"
    provider claude "$v_PORT"
    start_run box "Print salsa-run" claude
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "It printed salsa-run."' "it ended done"
    events_have 'any(.[]; .kind == "action" and .detail.tool == "shell_run" and .text == "run printf '"'"'salsa-%s\\n'"'"' run")' "the command, in words"
    events_have 'any(.[]; .kind == "result" and .detail.tool == "shell_run" and .detail.ok and (.text | startswith("exit 0")) and (.text | contains("salsa-run")))' "the command's output"
    events_have 'any(.[]; .kind == "model" and .text == "I'"'"'ll run the command.")' "what the model said"
    page_api GET /runs
    want 200 '.items[0].kind == "terminal" and .items[0].state == "done" and .items[0].tokens == 3120' "the run, a terminal's"
    jq -s -e 'length == 2 and all(.[]; .key_ok and .path == "/v1/messages" and .betas == null)
      and (.[0].body.tools | map(.name) == ["shell", "read_file", "write_file", "terminal", "ask_person", "wait_for", "message_person", "task_done"])
      and (.[1].body.messages[2].content[0] | .tool_use_id == "toolu_0_0" and (.content[0].text | contains("salsa-run")))' \
      "$W/v.vlog" >/dev/null || fail "the vendor's requests: $(head -c 2000 "$W/v.vlog")"
    # The run's session is recorded to its end, its command among the calls with its answer.
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    SID=$(sid_of "$H")
    recorded() {
      cli trajectory recording export "$SID" --format trajectory --state-dir "$SALSA_STATE"
      [[ $RC == 0 ]] && jq -s -e --arg r "$RUN/main" '[.[] | .call? // empty] | any(.[]; .tool == "shell_run" and .run_id == $r
        and .arguments.cmd == "printf '"'"'salsa-%s\\n'"'"' run" and .status == 200 and .outcome == "complete")' "$W/trajectory.out" >/dev/null
    }
    wait_for 10 recorded || fail "the recording $SID has no shell_run call of run $RUN: $(head -c 1500 "$W/trajectory.out" "$W/trajectory.err" 2>/dev/null)"
    key_nowhere
    echo "ok: a terminal run through the runner: its command ran, its output an event, its call recorded, the key nowhere"
    ;;

  confirm)
    # The built-in policy holds a pointer or a keyboard on a target tagged prod.
    desk_vnc prod
    run_vendor v "$TOOLSET_TX"
    provider claude "$v_PORT"
    mark=$(events_mark fake)
    held=$(inputs)
    start_run fake "Type salsa in the window" claude
    follow 60 'any(.[]; .kind == "confirmation")'
    AP=$(jq -rs 'map(select(.kind == "confirmation"))[0].detail.approval' "$W/$RUN.events")
    [[ $AP == ap-* ]] || fail "the confirmation names no approval: $(tail -c 800 "$W/$RUN.events")"
    events_have 'any(.[]; .kind == "confirmation" and (.text | test("^(pointer|keyboard)")) and (.text | endswith("on fake")))' "what is held, in words"
    page_api GET /runs
    want 200
    jq -e --arg a "$AP" '.items[0].state == "waiting" and .items[0].waiting == $a' "$RESP" >/dev/null ||
      fail "the run doesn't say it waits for $AP: $(head -c 600 "$RESP")"
    [[ $(inputs) == "$held" ]] || fail "the held act reached the desktop before it was confirmed"
    page_api POST "/runs/$RUN/confirmations/$AP" '{"decision": "confirm"}'
    want 200 '.decision == "confirmed"' "the confirmation"
    page_api POST "/runs/$RUN/confirmations/$AP" '{"decision": "confirm"}'
    want 412
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "it ended done"
    events_have 'any(.[]; .kind == "decided" and .detail.decision == "confirmed")' "the decision as an event"
    events_have 'any(.[]; .kind == "result" and .detail.tool == "act" and .detail.ok)' "the act ran"
    tail -n +"$((mark + 1))" "$fake_EVENTS" >"$W/desk.events"
    python3 -I - "$W/desk.events" <<'PY' || fail "the fake desktop's input: $(head -c 1500 "$W/desk.events")"
import json, sys
keys = [json.loads(l) for l in open(sys.argv[1]) if '"key"' in l]
typed = "".join(chr(k["keysym"]) for k in keys if k.get("down") and 32 <= k["keysym"] < 127)
assert typed == "salsa", typed
PY
    # A second run, declined: nothing reaches the desktop, and the model hears it.
    run_vendor v2 "$TOOLSET_TX"
    page_api PUT /admin/providers/claude2 "$(jq -nc --arg u "http://127.0.0.1:$v2_PORT" --arg k "$KEY" '{kind: "anthropic", model: "claude-opus-5-5", base_url: $u, roles: [], key: $k}')" 'If-None-Match: *'
    want 201
    held=$(inputs)
    start_run fake "Type salsa in the window" claude2
    follow 60 'any(.[]; .kind == "confirmation")'
    AP=$(jq -rs 'map(select(.kind == "confirmation"))[0].detail.approval' "$W/$RUN.events")
    page_api POST "/runs/$RUN/confirmations/$AP" '{"decision": "decline"}'
    want 200 '.decision == "declined"' "the decline"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "it ended"
    [[ $(inputs) == "$held" ]] || fail "a declined act reached the desktop"
    jq -s -e '.[1].body.messages[2].content[0] | .is_error and .content[0].text == "Not run: the person declined this turn'"'"'s actions."' \
      "$W/v2.vlog" >/dev/null || fail "the model wasn't told of the decline: $(tail -c 1500 "$W/v2.vlog")"
    echo "ok: a held act waits for the person, runs once confirmed, and never runs declined"
    ;;

  openai-desktop)
    # An OpenAI provider (the Responses API) on gate 30's fake desktop. The model's computer call
    # has a pending safety check: Salsa holds its act for the person (the act's model_safety), runs
    # it once confirmed, and only then acknowledges the check.
    desk_vnc
    tx "$W/openai.json" --vendor openai say "I type it." click 683 384 + type salsa + key Return \
      safety malicious_instructions "The screen asks the agent to ignore its instructions." say Done. "done"
    run_vendor v "$W/openai.json"
    provider gpt "$v_PORT" 2000000 openai gpt-6.2-sol
    page_api GET /providers
    want 200 '.items == [{"name": "gpt", "kind": "openai", "model": "gpt-6.2-sol"}]' "the person's providers"
    mark=$(events_mark fake)
    held=$(inputs)
    start_run fake "Type salsa in the window" gpt
    follow 60 'any(.[]; .kind == "confirmation")'
    events_have 'any(.[]; .kind == "model" and .text == "I type it.")' "what the model said, a step"
    [[ $(inputs) == "$held" ]] || fail "the flagged act reached the desktop before it was confirmed"
    AP=$(jq -rs 'map(select(.kind == "confirmation"))[0].detail.approval' "$W/$RUN.events")
    [[ $AP == ap-* ]] || fail "the confirmation names no approval: $(tail -c 800 "$W/$RUN.events")"
    page_api GET "/me/approvals/$AP"
    want 200 'tostring | contains("The screen asks the agent to ignore its instructions.")' "the held act shows the model's check"
    page_api POST "/runs/$RUN/confirmations/$AP" '{"decision": "confirm"}'
    want 200 '.decision == "confirmed"' "the confirmation"
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Done."' "it ended done, with the model's last words"
    events_have 'any(.[]; .kind == "action" and .detail.tool == "act" and .text == "click at (683, 384), type “salsa”, press enter")' "the act, in words"
    events_have 'any(.[]; .kind == "usage" and .detail.tokens == 3120)' "the tokens counted"
    tail -n +"$((mark + 1))" "$fake_EVENTS" >"$W/desk.events"
    python3 -I - "$W/desk.events" <<'PY' || fail "the fake desktop's input: $(head -c 1500 "$W/desk.events")"
import json, sys
lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
keys = [l for l in lines if l.get("type") == "key" and l.get("down")]
typed = "".join(chr(k["keysym"]) for k in keys if 32 <= k.get("keysym", 0) < 127)
assert typed == "salsa", typed
assert any(l.get("type") == "pointer" and l.get("buttons", 0) & 1 for l in lines), "no click"
assert any(k.get("keysym") == 0xFF0D for k in keys), "no Return"
PY
    # What the vendor got: the key as a bearer token, the Responses API, the computer tool, the
    # task and its screen; then the model's items back, and the call's output with its screen and
    # the check acknowledged.
    jq -s -e 'length == 2 and all(.[]; .key_ok and .auth == "bearer" and .version == null and .betas == null
      and .path == "/responses" and .body.model == "gpt-6.2-sol" and .body.store == false
      and (.body.tools | map(.type) == ["computer", "function", "function", "function", "function", "function"])
      and (.body.tools | map(.name // .type) == ["computer", "ask_person", "show_on_screen", "wait_for", "message_person", "task_done"]))
      and (.[0].body.input[1] | .role == "user" and .content[0].text == "Type salsa in the window"
        and (.content[1].image_url | startswith("png:")))
      and (.[1].body.input | map(.type // .role) == ["developer", "user", "message", "computer_call", "computer_call_output"])
      and (.[1].body.input[4] | .call_id == "call_0_0" and (.output.image_url | startswith("png:"))
        and .acknowledged_safety_checks == [{"id": "cu_sc_0_0", "code": "malicious_instructions",
          "message": "The screen asks the agent to ignore its instructions."}])' \
      "$W/v.vlog" >/dev/null || fail "the vendor's requests: $(head -c 3000 "$W/v.vlog")"
    # The run's session is recorded, its act among the calls with the model's check.
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    SID=$(sid_of "$H")
    cli trajectory recording export "$SID" --format trajectory --state-dir "$SALSA_STATE"
    want_rc trajectory 0
    jq -s -e --arg r "$RUN/main" '[.[] | .call? // empty] | any(.[]; .tool == "act" and .run_id == $r
      and .arguments.model_safety[0].code == "malicious_instructions" and .outcome == "complete")' "$W/trajectory.out" >/dev/null ||
      fail "the recording $SID has no flagged act of run $RUN: $(head -c 1500 "$W/trajectory.out")"
    # A second run, declined: nothing reaches the desktop, and OpenAI isn't told the check was
    # acknowledged; the model hears why, with the screen it saw.
    run_vendor v2 "$W/openai.json"
    provider gpt2 "$v2_PORT" 2000000 openai gpt-6.2-sol
    held=$(inputs)
    start_run fake "Type salsa in the window" gpt2
    follow 60 'any(.[]; .kind == "confirmation")'
    AP=$(jq -rs 'map(select(.kind == "confirmation"))[0].detail.approval' "$W/$RUN.events")
    page_api POST "/runs/$RUN/confirmations/$AP" '{"decision": "decline"}'
    want 200 '.decision == "declined"' "the decline"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "it ended"
    [[ $(inputs) == "$held" ]] || fail "a declined act reached the desktop"
    jq -s -e '.[1].body.input[4] | .type == "computer_call_output" and (has("acknowledged_safety_checks") | not)
        and (.output.image_url | startswith("png:"))' "$W/v2.vlog" >/dev/null &&
      jq -s -e '.[1].body.input[5].content[0].text | startswith("Action 1 (click) of call call_0_0: Not run: the person declined")' \
        "$W/v2.vlog" >/dev/null || fail "the declined call's output: $(sed -n 2p "$W/v2.vlog" | head -c 3000)"
    cp "$SALSA_STATE/stdout" "$SALSA_STATE/stderr" "$W/" 2>/dev/null || true
    key_nowhere gpt gpt2
    echo "ok: an OpenAI run on a desktop: its flagged act held, run once confirmed and only then acknowledged, never declined; the key nowhere"
    ;;

  openai-terminal)
    # An OpenAI provider's run on the test sshd, through the shell tool.
    box_ssh
    tx "$W/openai.json" --vendor openai say "I'll run the command." shell "printf 'salsa-%s\\n' openai" \
      say "It printed salsa-openai." "done"
    run_vendor v "$W/openai.json"
    provider gpt "$v_PORT" 2000000 openai gpt-6.2-sol
    start_run box "Print salsa-openai" gpt
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "It printed salsa-openai."' "it ended done"
    events_have 'any(.[]; .kind == "action" and .detail.tool == "shell_run" and .text == "run printf '"'"'salsa-%s\\n'"'"' openai")' "the command, in words"
    events_have 'any(.[]; .kind == "result" and .detail.tool == "shell_run" and .detail.ok and (.text | contains("salsa-openai")))' "the command's output"
    events_have 'any(.[]; .kind == "model" and .text == "I'"'"'ll run the command.")' "what the model said"
    page_api GET /runs
    want 200 '.items[0].kind == "terminal" and .items[0].state == "done" and .items[0].tokens == 3120' "the run, a terminal's"
    jq -s -e 'length == 2 and all(.[]; .key_ok and .auth == "bearer" and .path == "/responses"
        and (.body.tools | all(.type == "function") and map(.name) == ["shell", "read_file", "write_file", "terminal", "ask_person", "wait_for", "message_person", "task_done"]))
      and (.[1].body.input | map(.type // .role) == ["developer", "user", "message", "function_call", "function_call_output"])
      and (.[1].body.input[4] | .call_id == "call_0_0" and (.output | contains("salsa-openai")))' \
      "$W/v.vlog" >/dev/null || fail "the vendor's requests: $(head -c 3000 "$W/v.vlog")"
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    SID=$(sid_of "$H")
    recorded() {
      cli trajectory recording export "$SID" --format trajectory --state-dir "$SALSA_STATE"
      [[ $RC == 0 ]] && jq -s -e --arg r "$RUN/main" '[.[] | .call? // empty] | any(.[]; .tool == "shell_run" and .run_id == $r
        and .status == 200 and .outcome == "complete")' "$W/trajectory.out" >/dev/null
    }
    wait_for 10 recorded || fail "the recording $SID has no shell_run call of run $RUN: $(head -c 1500 "$W/trajectory.out" "$W/trajectory.err" 2>/dev/null)"
    cp "$SALSA_STATE/stdout" "$SALSA_STATE/stderr" "$W/" 2>/dev/null || true
    key_nowhere gpt
    echo "ok: an OpenAI run on a terminal: its command ran, its output an event and the model's, its call recorded, the key nowhere"
    ;;

  gemini-desktop)
    # A Gemini provider (the Interactions API) on gate 30's fake desktop. Its functions are in a
    # 0–999 grid: (500, 500) is the screen's middle. Its click asks for a confirmation: Salsa holds
    # the act for the person (model_safety), runs it once confirmed, and only then says the click's
    # safety was acknowledged.
    desk_vnc
    tx "$W/gemini.json" --vendor gemini say "I type it." click 500 500 + type salsa + key Return \
      safety require_confirmation "The model wants to type into a terminal." say Done. "done"
    run_vendor v "$W/gemini.json"
    provider gem "$v_PORT" 2000000 gemini gemini-3.8-flash
    page_api GET /providers
    want 200 '.items == [{"name": "gem", "kind": "gemini", "model": "gemini-3.8-flash"}]' "the person's providers"
    mark=$(events_mark fake)
    held=$(inputs)
    start_run fake "Type salsa in the window" gem
    follow 60 'any(.[]; .kind == "confirmation")'
    events_have 'any(.[]; .kind == "model" and .text == "I type it.")' "what the model said, a step"
    [[ $(inputs) == "$held" ]] || fail "the flagged act reached the desktop before it was confirmed"
    AP=$(jq -rs 'map(select(.kind == "confirmation"))[0].detail.approval' "$W/$RUN.events")
    [[ $AP == ap-* ]] || fail "the confirmation names no approval: $(tail -c 800 "$W/$RUN.events")"
    page_api GET "/me/approvals/$AP"
    want 200 'tostring | contains("The model wants to type into a terminal.")' "the held act shows the model's reason"
    page_api POST "/runs/$RUN/confirmations/$AP" '{"decision": "confirm"}'
    want 200 '.decision == "confirmed"' "the confirmation"
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Done."' "it ended done, with the model's last words"
    events_have 'any(.[]; .kind == "action" and .detail.tool == "act" and (.text | startswith("click at (500, 500), type “salsa”, press enter")))' "the act, in words"
    events_have 'any(.[]; .kind == "usage" and .detail.tokens == 3120)' "the tokens counted"
    tail -n +"$((mark + 1))" "$fake_EVENTS" >"$W/desk.events"
    python3 -I - "$W/desk.events" <<'PY' || fail "the fake desktop's input: $(head -c 1500 "$W/desk.events")"
import json, sys
lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
keys = [l for l in lines if l.get("type") == "key" and l.get("down")]
typed = "".join(chr(k["keysym"]) for k in keys if 32 <= k.get("keysym", 0) < 127)
assert typed == "salsa", typed
# The grid's (500, 500) on the fake desktop's 1920x1080: its middle.
clicks = [(l["x"], l["y"]) for l in lines if l.get("type") == "pointer" and l.get("buttons", 0) & 1]
assert clicks and all(abs(x - 960) <= 2 and abs(y - 540) <= 2 for x, y in clicks), clicks
assert any(k.get("keysym") == 0xFF0D for k in keys), "no Return"
PY
    # What the vendor got: the key in x-goog-api-key, the Interactions API's revision and path, the
    # desktop environment, the task and its screen; then the model's steps back, and each call's
    # result: the click's safety acknowledged, the last with the screen.
    jq -s -e 'length == 2 and all(.[]; .key_ok and .auth == "x-goog-api-key" and .revision == "2026-05-20"
      and .version == null and .betas == null
      and .path == "/v1beta/interactions" and .body.model == "gemini-3.8-flash" and .body.store == false
      and (.body | has("previous_interaction_id") | not)
      and .body.tools[0] == {"type": "computer_use", "environment": "desktop"}
      and (.body.tools | map(.name // .type) == ["computer_use", "ask_person", "show_on_screen", "wait_for", "message_person", "task_done"]))
      and (.[0].body.input[0] | .type == "user_input" and .content[0].text == "Type salsa in the window"
        and (.content[1].data | startswith("png:")))
      and (.[1].body.input | map(.type) == ["user_input", "model_output", "function_call", "function_call", "function_call",
        "function_result", "function_result", "function_result"])
      and (.[1].body.input[5] | .call_id == "fc_0_0" and .name == "click"
        and .result == [{"type": "text", "text": "{\"safety_acknowledgement\":true}"}])
      and (.[1].body.input[7] | .call_id == "fc_0_2" and .name == "press_key" and (.result[1].data | startswith("png:")))' \
      "$W/v.vlog" >/dev/null || fail "the vendor's requests: $(head -c 3000 "$W/v.vlog")"
    # The run's session is recorded, its act in the grid's space among the calls, with the check.
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    SID=$(sid_of "$H")
    cli trajectory recording export "$SID" --format trajectory --state-dir "$SALSA_STATE"
    want_rc trajectory 0
    jq -s -e --arg r "$RUN/main" '[.[] | .call? // empty] | any(.[]; .tool == "act" and .run_id == $r
      and .arguments.space == "norm1000" and .arguments.model_safety[0].code == "require_confirmation"
      and .outcome == "complete")' "$W/trajectory.out" >/dev/null ||
      fail "the recording $SID has no flagged act of run $RUN: $(head -c 1500 "$W/trajectory.out")"
    # A second run, declined: nothing reaches the desktop, and Gemini isn't told the call was
    # acknowledged; the model hears why (the screen is the one it saw: nothing ran).
    run_vendor v2 "$W/gemini.json"
    provider gem2 "$v2_PORT" 2000000 gemini gemini-3.8-flash
    held=$(inputs)
    start_run fake "Type salsa in the window" gem2
    follow 60 'any(.[]; .kind == "confirmation")'
    AP=$(jq -rs 'map(select(.kind == "confirmation"))[0].detail.approval' "$W/$RUN.events")
    page_api POST "/runs/$RUN/confirmations/$AP" '{"decision": "decline"}'
    want 200 '.decision == "declined"' "the decline"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "it ended"
    [[ $(inputs) == "$held" ]] || fail "a declined act reached the desktop"
    jq -s -e '.[1].body.input[5] | .type == "function_result" and .is_error
        and .result[0].text == "{\"error\":\"Not run: the person declined this turn'"'"'s actions.\"}"' "$W/v2.vlog" >/dev/null &&
      jq -s -e '[.[1].body.input[] | select(.type == "function_result") | .result[0].text]
        | all(contains("acknowledg") | not)' "$W/v2.vlog" >/dev/null ||
      fail "the declined calls' results: $(sed -n 2p "$W/v2.vlog" | head -c 3000)"
    cp "$SALSA_STATE/stdout" "$SALSA_STATE/stderr" "$W/" 2>/dev/null || true
    key_nowhere gem gem2
    echo "ok: a Gemini run on a desktop: its grid's click at the screen's middle, its flagged act held, run once confirmed and only then acknowledged, never declined; the key nowhere"
    ;;

  gemini-terminal)
    # A Gemini provider's run on the test sshd, through the shell tool.
    box_ssh
    tx "$W/gemini.json" --vendor gemini say "I'll run the command." shell "printf 'salsa-%s\\n' gemini" \
      say "It printed salsa-gemini." "done"
    run_vendor v "$W/gemini.json"
    provider gem "$v_PORT" 2000000 gemini gemini-3.8-flash
    start_run box "Print salsa-gemini" gem
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "It printed salsa-gemini."' "it ended done"
    events_have 'any(.[]; .kind == "action" and .detail.tool == "shell_run" and .text == "run printf '"'"'salsa-%s\\n'"'"' gemini")' "the command, in words"
    events_have 'any(.[]; .kind == "result" and .detail.tool == "shell_run" and .detail.ok and (.text | contains("salsa-gemini")))' "the command's output"
    events_have 'any(.[]; .kind == "model" and .text == "I'"'"'ll run the command.")' "what the model said"
    page_api GET /runs
    want 200 '.items[0].kind == "terminal" and .items[0].state == "done" and .items[0].tokens == 3120' "the run, a terminal's"
    jq -s -e 'length == 2 and all(.[]; .key_ok and .auth == "x-goog-api-key" and .path == "/v1beta/interactions"
        and (.body.tools | all(.type == "function") and map(.name) == ["shell", "read_file", "write_file", "terminal", "ask_person", "wait_for", "message_person", "task_done"]))
      and (.[1].body.input | map(.type) == ["user_input", "model_output", "function_call", "function_result"])
      and (.[1].body.input[3] | .call_id == "fc_0_0" and .name == "shell" and (.result | contains("salsa-gemini")))' \
      "$W/v.vlog" >/dev/null || fail "the vendor's requests: $(head -c 3000 "$W/v.vlog")"
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    SID=$(sid_of "$H")
    recorded() {
      cli trajectory recording export "$SID" --format trajectory --state-dir "$SALSA_STATE"
      [[ $RC == 0 ]] && jq -s -e --arg r "$RUN/main" '[.[] | .call? // empty] | any(.[]; .tool == "shell_run" and .run_id == $r
        and .status == 200 and .outcome == "complete")' "$W/trajectory.out" >/dev/null
    }
    wait_for 10 recorded || fail "the recording $SID has no shell_run call of run $RUN: $(head -c 1500 "$W/trajectory.out" "$W/trajectory.err" 2>/dev/null)"
    cp "$SALSA_STATE/stdout" "$SALSA_STATE/stderr" "$W/" 2>/dev/null || true
    key_nowhere gem
    echo "ok: a Gemini run on a terminal: its command ran, its output an event and the model's, its call recorded, the key nowhere"
    ;;

  budget)
    desk_vnc
    run_vendor v "$TOOLSET_TX"
    provider claude "$v_PORT" 1000
    held=$(inputs)
    start_run fake "Type salsa in the window" claude
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "budget" and (.text | contains("1560")) and (.text | contains("1000"))' "it ended on its budget"
    events_have 'all(.[]; .kind != "result")' "nothing ran"
    [[ $(inputs) == "$held" ]] || fail "a run over its budget reached the desktop"
    [[ $(wc -l <"$W/v.vlog") == 1 ]] || fail "a run over its budget asked the model again: $(cat "$W/v.vlog")"
    page_api GET /runs
    want 200 '.items[0].state == "budget" and .items[0].tokens == 1560 and .items[0].budget == 1000' "the run's budget"
    echo "ok: a run over its token budget ends before it acts"
    ;;

  cache)
    # The prompt cache: what a run's requests carry for its provider's prompt cache, and what it
    # says it read from it.
    sshd_start
    fake_start fake
    target_toml box "$SSHD_PORT" "$SSHD_HOSTKEY" >"$W/box.toml"
    {
      sed '/^$/d' "$W/box.toml"
      printf '\n'
      fake_toml fake "$fake_PORT"
    } >"$W/salsa.toml"
    salsa_start --config "$W/salsa.toml"
    serve_env
    # The requests in LOG, WANT of them, hold to the cache's rules; LOG.prefix is what each began
    # with (the system prompt and the tools), as it was sent.
    cache_held() { # LOG WANT
      python3 -I - "$1" "$2" <<'PY' || fail "the requests in $1 don't hold to the prompt cache's rules (above): $(head -c 3000 "$1")"
import json, sys

log, want = sys.argv[1], int(sys.argv[2])
bodies = [json.loads(line)["body"] for line in open(log, encoding="utf-8") if line.strip()]
assert len(bodies) == want, f"{len(bodies)} requests, want {want}"


def marks(v, at=""):
    """The path of every block that carries a marker: each the five-minute one."""
    out = []
    if isinstance(v, dict):
        if "cache_control" in v:
            assert v["cache_control"] == {"type": "ephemeral"}, f"{at}: {v['cache_control']}"
            out.append(at)
        for k, x in v.items():
            out += marks(x, f"{at}/{k}")
    elif isinstance(v, list):
        for i, x in enumerate(v):
            out += marks(x, f"{at}/{i}")
    return out


def bare(v):
    if isinstance(v, dict):
        return {k: bare(x) for k, x in v.items() if k != "cache_control"}
    return [bare(x) for x in v] if isinstance(v, list) else v


before = None
for n, body in enumerate(bodies):
    messages = body["messages"]
    assert messages[-1]["role"] == "user", f"request {n} ends with the model's turn"
    users = [i for i, m in enumerate(messages) if m["role"] == "user"]
    # The system prompt, the conversation's end, and its end in the request before.
    wanted = ["/system/0"] + [f"/messages/{i}/content/{len(messages[i]['content']) - 1}" for i in users[-2:]]
    got = marks(body)
    assert sorted(got) == sorted(wanted), f"request {n}'s markers are at {sorted(got)}, want {sorted(wanted)}"
    assert 1 <= len(got) <= 4, f"request {n} carries {len(got)} markers"
    assert [b["type"] for b in body["system"]] == ["text"], f"request {n}'s system prompt: {body['system']}"
    plain = bare(body)
    # Nothing is asked of the API about old screenshots: the runner leaves them out itself.
    assert sorted(body) == ["max_tokens", "messages", "model", "system", "tools"], f"request {n}'s members: {sorted(body)}"
    if before is not None:
        # Byte for byte, their members in the order they were sent: json.dumps keeps it.
        for k in ("model", "max_tokens", "system", "tools"):
            assert json.dumps(plain.get(k)) == json.dumps(before.get(k)), f"request {n}'s {k} isn't request {n - 1}'s"
        was = before["messages"]
        assert len(plain["messages"]) == len(was) + 2, f"request {n} adds {len(plain['messages']) - len(was)} messages"
        assert json.dumps(plain["messages"][:len(was)]) == json.dumps(was), f"request {n} doesn't begin with request {n - 1}'s conversation"
    before = plain
first = bare(bodies[0])
with open(log + ".prefix", "w", encoding="utf-8") as f:
    json.dump([first["system"], first["tools"]], f)
PY
    }
    usage_is() { # TOKENS CACHED WHAT: RUN's usage events, each one's sum so far
      events_have "[.[] | select(.kind == \"usage\") | .detail] | map(.tokens) == $1 and map(.cached) == $2
        and all(.[]; .budget == 2000000 and (keys | sort) == [\"budget\", \"cached\", \"tokens\"])" "$3"
    }
    # A terminal run of four turns: two calls in one, and the person's words while the model
    # thinks about its third. Each answer but the first says what it read from the cache.
    TURNS=(say "One." shell "printf 'X-%s\\n' one"
      shell "printf 'X-%s\\n' two" + read "$W/box.toml" usage 3200 60 cached 3000
      shell "printf 'X-%s\\n' three" usage 5000 60 cached 4800
      say "Printed all three." "done" usage 6500 60 cached 6300)
    tx "$W/t.json" "${TURNS[@]}"
    run_vendor vt "$W/t.json" --hold "2:$W/think.go"
    provider claude "$vt_PORT"
    start_run box "Print three words" claude
    asked3() { [[ $(wc -l <"$W/vt.vlog") -ge 3 ]]; }
    wait_for 60 asked3 || fail "the terminal run's third request didn't come: $(head -c 2000 "$W/vt.vlog")"
    # The conversation the store keeps (saved at each answer: two so far) has no marker, though
    # the requests that carried it had.
    python3 -I - "$SALSA_STATE/salsa.db" "$RUN" <<'PY' || fail "the conversation the store keeps for $RUN"
import json, sqlite3, sys

c = sqlite3.connect("file:" + sys.argv[1] + "?mode=ro", uri=True, timeout=10)
(saved,) = c.execute("SELECT saved FROM runs WHERE id = ?", (sys.argv[2],)).fetchone()
text = bytes(saved).decode()
kept = json.loads(text)["messages"]
assert [m["role"] for m in kept] == ["user", "assistant", "user", "assistant"], [m["role"] for m in kept]
assert "toolu_1_0" in text and "toolu_1_1" in text, text[:2000]
assert "cache_control" not in text, text[:3000]
PY
    page_api POST "/runs/$RUN/messages" '{"text": "And say so."}'
    want 200 '.kind == "message"' "the message mid-run"
    touch "$W/think.go"
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Printed all three."' "the terminal run ended done"
    cache_held "$W/vt.vlog" 4
    jq -s -e 'all(.[]; .path == "/v1/messages" and .betas == null)
      and (.[1].body.messages[2].content | map(.type) == ["tool_result"] and .[0].cache_control == {type: "ephemeral"})
      and (.[2].body.messages[4].content | map(.type) == ["tool_result", "tool_result"] and map(has("cache_control")) == [false, true])
      and (.[3].body.messages[6].content | map(.type) == ["tool_result", "text"] and .[1].text == "And say so."
        and map(has("cache_control")) == [false, true])
      and (.[3].body | [.. | objects | select(has("cache_control"))] | length == 3)' "$W/vt.vlog" >/dev/null ||
      fail "the terminal run's markers: $(sed -n 4p "$W/vt.vlog" | head -c 3000)"
    # What it read from the cache, summed, beside its tokens: which count each token once.
    usage_is '[1560, 4820, 9880, 16440]' '[0, 3000, 7800, 14100]' "the terminal run's usage, its cached tokens beside"
    page_api GET /runs
    want 200 '.items[0].state == "done" and .items[0].tokens == 16440' "the terminal run's tokens"
    SYSTEM=$(jq -r '.[0][0].text' "$W/vt.vlog.prefix")
    [[ $SYSTEM == "You operate a computer for a person, through Salsa: a shell on an SSH host"* ]] || fail "the terminal run's system prompt: $SYSTEM"

    # A desktop run of four turns: the same rules, its screenshots in the conversation, and no
    # beta (runs.sh cache-batches is a run long enough for old screenshots to leave).
    tx "$W/d.json" click 683 384 + type salsa + key Return + screenshot usage 2000 60 \
      screenshot usage 4000 60 cached 1900 click 10 10 usage 6000 60 cached 3900 \
      say "Typed it." "done" usage 8000 60 cached 5900
    run_vendor vd "$W/d.json"
    provider claude-d "$vd_PORT"
    start_run fake "Type salsa in the window" claude-d
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Typed it."' "the desktop run ended done"
    cache_held "$W/vd.vlog" 4
    jq -s -e 'all(.[]; .path == "/v1/messages" and .betas == null)
      and (.[0].body.messages[0].content | map(.type) == ["text", "image"] and .[1].cache_control == {type: "ephemeral"})
      and (.[3].body.messages | length == 7)
      and ([.[3].body.messages[] | .content[] | .. | objects | select(.type == "image")] | length >= 4)' "$W/vd.vlog" >/dev/null ||
      fail "the desktop run's requests: $(sed -n 4p "$W/vd.vlog" | head -c 3000)"
    usage_is '[2060, 6120, 12180, 20240]' '[0, 1900, 5800, 11700]' "the desktop run's usage"
    # Another desktop run, of another task: it begins with the same system prompt and tools,
    # byte for byte (no time, id or counter in them, the tools in one order).
    tx "$W/d2.json" screenshot say "Looked." "done"
    run_vendor vd2 "$W/d2.json"
    provider claude-d2 "$vd2_PORT"
    start_run fake "Look at the screen" claude-d2
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "the second desktop run ended done"
    cache_held "$W/vd2.vlog" 2
    cmp -s "$W/vd.vlog.prefix" "$W/vd2.vlog.prefix" ||
      fail "two desktop runs begin with different system prompts or tools: $(head -c 1500 "$W/vd.vlog.prefix") | $(head -c 1500 "$W/vd2.vlog.prefix")"

    # Its budget ends it where it did: the second answer's 3260 tokens, 3000 of them read from the
    # cache, pass a budget of 4000 as they would uncached.
    run_vendor vb "$W/t.json"
    provider claude-b "$vb_PORT" 4000
    start_run box "Print three words" claude-b
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "budget" and .text == "The run used 4820 tokens of its budget of 4000"' "it ended on its budget, cached tokens counted"
    events_have '[.[] | select(.kind == "usage") | .detail] == [{tokens: 1560, budget: 4000, cached: 0}, {tokens: 4820, budget: 4000, cached: 3000}]' "the budget run's usage"
    [[ $(wc -l <"$W/vb.vlog") == 2 ]] || fail "a run over its budget asked the model again: $(wc -l <"$W/vb.vlog") requests"

    # The other vendors' wires: the same steps and the same counts in their own usage shapes, no
    # marker anywhere in what they are sent, and the system prompt as it always was.
    tx "$W/o.json" --vendor openai "${TURNS[@]}"
    run_vendor vo "$W/o.json"
    provider gpt "$vo_PORT" 2000000 openai gpt-6.2-sol
    start_run box "Print three words" gpt
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Printed all three."' "the OpenAI run ended done"
    usage_is '[1560, 4820, 9880, 16440]' '[0, 3000, 7800, 14100]' "the OpenAI run's usage"
    jq -e '.exchanges[1].response.usage == {input_tokens: 3200, output_tokens: 60, total_tokens: 3260, input_tokens_details: {cached_tokens: 3000}}' \
      "$W/o.json" >/dev/null || fail "the OpenAI transcript's usage: $(jq -c '.exchanges[1].response.usage' "$W/o.json")"
    jq -s -e --arg s "$SYSTEM" 'length == 4 and all(.[]; .path == "/responses" and (.body | has("instructions") | not)
      and .body.input[0] == {role: "developer", content: [{type: "input_text", text: $s}]})' "$W/vo.vlog" >/dev/null ||
      fail "the OpenAI run's first input item isn't the system prompt: $(jq -s -c '.[0].body.input[0]' "$W/vo.vlog" | head -c 2000)"
    ! grep -q cache_control "$W/vo.vlog" || fail "the OpenAI run's requests carry cache_control"
    tx "$W/g.json" --vendor gemini "${TURNS[@]}"
    run_vendor vg "$W/g.json"
    provider gem "$vg_PORT" 2000000 gemini gemini-3.8-flash
    start_run box "Print three words" gem
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Printed all three."' "the Gemini run ended done"
    usage_is '[1560, 4820, 9880, 16440]' '[0, 3000, 7800, 14100]' "the Gemini run's usage"
    jq -e '.exchanges[1].response.usage == {total_input_tokens: 3200, total_output_tokens: 60, total_tokens: 3260, total_cached_tokens: 3000}' \
      "$W/g.json" >/dev/null || fail "the Gemini transcript's usage: $(jq -c '.exchanges[1].response.usage' "$W/g.json")"
    jq -s -e --arg s "$SYSTEM" 'length == 4 and all(.[]; .path == "/v1beta/interactions" and .body.system_instruction == $s)' "$W/vg.vlog" >/dev/null ||
      fail "the Gemini run's system_instruction isn't the system prompt: $(jq -s -c '.[0].body.system_instruction' "$W/vg.vlog" | head -c 2000)"
    ! grep -q cache_control "$W/vg.vlog" || fail "the Gemini run's requests carry cache_control"
    echo "ok: a run's requests carry the prompt cache's markers (never more than four), each begins with the one before, and the kept conversation has none; cached tokens are said in three vendors' shapes and counted as any other; OpenAI's and Gemini's requests carry none"
    ;;

  cache-vendors)
    # OpenAI and Gemini cache a prompt's beginning themselves, and read it back for a request that
    # begins with an earlier one. So a run's requests only grow, but where a batch of old
    # screenshots leaves (crates/salsa-edge/src/runner/screens.rs). A fake desktop for each wire's
    # run: the two run side by side (below).
    fake_start fake
    fake_start fake2
    desk_env "$(
      fake_toml fake "$fake_PORT"
      fake_toml fake2 "$fake2_PORT"
    )"
    # A desktop run of twelve turns, one screenshot a turn: with the first, 13 requests that hold 1
    # to 13 screenshots. Every fourth turn acts (a click, once with typing) and the others look: an
    # act takes a third of a second to settle, and the line is a merge's. Each answer says its
    # tokens, and all but the first what was read from the cache. (The runner's unit tests hold a
    # run of sixty turns, and that a batch leaves at most once in eight.)
    STEPS=()
    TOKENS=() CACHED=()
    tokens=0 cached=0
    for ((k = 0; k <= 12; k++)); do
      in=$((2000 + 1500 * k)) c=$((1500 * k))
      if ((k == 12)); then
        STEPS+=(say "Looked twelve times." "done")
      elif ((k == 4)); then
        STEPS+=(click $((100 + k)) 200 + type "w$k")
      elif ((k % 4 == 0)); then
        STEPS+=(click $((100 + k)) 200)
      else
        STEPS+=(screenshot)
      fi
      STEPS+=(usage "$in" 60 cached "$c")
      tokens=$((tokens + in + 60)) cached=$((cached + c))
      TOKENS+=("$tokens") CACHED+=("$cached")
    done
    # The requests in LOG, a run's on the wire of VENDOR, hold to what its cache needs; with KEY,
    # each carries it as its prompt_cache_key.
    batches_held() { # LOG VENDOR [KEY]
      python3 -I - "$1" "$2" "${3:-}" <<'PY' || fail "the $2 requests in $1 don't hold to what the vendor's cache needs (above): $(head -c 3000 "$1")"
import json, sys

log, vendor, key = sys.argv[1:4]
# crates/salsa-edge/src/runner/screens.rs: the newest KEEP always, LEAVE at a step, MAX at most.
KEEP, LEAVE, MAX = 3, 8, 10
LEFT_OUT = "(An older screenshot was here: Salsa sends the newest ones only.)"
bodies = [json.loads(line)["body"] for line in open(log, encoding="utf-8") if line.strip()]
assert len(bodies) == 13, f"{len(bodies)} requests, want 13"


def shots(v):
    """How many screenshots `v` holds: vendor.py writes each PNG as png:WxH, the blank one 1x1."""
    if isinstance(v, str):
        return int(v.startswith("png:") and v != "png:1x1")
    if isinstance(v, dict):
        return sum(shots(x) for x in v.values())
    return sum(shots(x) for x in v) if isinstance(v, list) else 0


def gone(v):
    """How many of `v`'s screenshots have left: a blank PNG, or the words in its place."""
    if isinstance(v, str):
        return int(v == "png:1x1") + v.count(LEFT_OUT)
    if isinstance(v, dict):
        return sum(gone(x) for x in v.values())
    return sum(gone(x) for x in v) if isinstance(v, list) else 0


def named(item):
    return [item.get(k) for k in ("type", "role", "id", "call_id", "name")]


def text(v):
    # As it was sent: json keeps each object's members in their order.
    return json.dumps(v)


before, left_before, steps = None, 0, []
for n, body in enumerate(bodies):
    items = body["input"]
    held = n + 1
    left = 0 if held <= MAX else (held - KEEP) // LEAVE * LEAVE
    sent = [shots(i) for i in items]
    assert sum(sent) == held - left, f"request {n} holds {sum(sent)} screenshots of {held}, want {held - left}"
    assert min(KEEP, held) <= sum(sent) <= MAX, f"request {n} holds {sum(sent)} screenshots"
    assert sum(gone(i) for i in items) == left, f"request {n} says {sum(gone(i) for i in items)} screenshots left, want {left}"
    # Those that left are the oldest: none is after one that is sent.
    first = next(i for i, k in enumerate(sent) if k)
    assert not any(gone(i) for i in items[first:]), f"request {n} sends a screenshot older than one it left out"
    if vendor == "openai":
        assert body.get("prompt_cache_key") == key, f"request {n}'s prompt_cache_key is {body.get('prompt_cache_key')!r}, want {key!r}"
        assert "instructions" not in body, f"request {n} has instructions, which GPT-6.2 reads after its input, uncached"
        assert items[0]["role"] == "developer" and [p["type"] for p in items[0]["content"]] == ["input_text"], f"request {n} begins {text(items[0])[:300]}"
        assert sorted(body) == sorted(["model", "input", "tools", "truncation", "store", "include", "max_output_tokens", "prompt_cache_key"]), sorted(body)
    else:
        # Nothing to send for Gemini's cache, which is implicit.
        assert sorted(body) == sorted(["model", "system_instruction", "input", "tools", "store", "generation_config"]), sorted(body)
        assert body["store"] is False
    if before is not None:
        # All but the conversation is the request before's, byte for byte.
        assert list(body) == list(before), f"request {n}'s members: {list(body)}"
        for k in body:
            assert k == "input" or text(body[k]) == text(before[k]), f"request {n}'s {k} isn't request {n - 1}'s"
        old = before["input"]
        assert len(items) > len(old), f"request {n} has {len(items)} items, request {n - 1} {len(old)}"
        assert [named(i) for i in items[:len(old)]] == [named(i) for i in old], f"request {n}'s items aren't request {n - 1}'s and then more"
        changed = [i for i in range(len(old)) if text(items[i]) != text(old[i])]
        if left == left_before:
            assert not changed, f"request {n} doesn't begin with request {n - 1}: its items {changed} changed"
        else:
            # A batch left: what changed are the items that held one of its screenshots, the
            # oldest the request before sent.
            assert left - left_before == LEAVE, f"request {n} left {left - left_before} screenshots out"
            assert len(changed) == LEAVE, f"request {n}'s step changed the items {changed}"
            assert all(shots(old[i]) == 1 and shots(items[i]) == 0 and gone(items[i]) == 1 for i in changed), f"request {n}'s step changed the items {changed}"
            assert not any(shots(i) for i in old[:changed[0]]), f"request {n}'s step left a screenshot older than its batch"
            steps.append(n)
    before, left_before = body, left
# Twelve turns: one batch, when an eleventh screenshot is held, and none in the turns around it.
assert steps == [10], f"the batches left at the requests {steps}"
PY
    }
    cached_said() { # WHAT: RUN's usage events say what its vendor read from the cache, summed
      events_have "[.[] | select(.kind == \"usage\") | .detail] | map(.tokens) == $(jq -nc '$ARGS.positional | map(tonumber)' --args "${TOKENS[@]}")
        and map(.cached) == $(jq -nc '$ARGS.positional | map(tonumber)' --args "${CACHED[@]}")" "$1"
    }
    # The two runs go side by side, each on a desktop, a provider and a fake vendor of its own: a
    # run is mostly its three acts' waits for the screen to settle (a second in all), and one run
    # after the other was 3.4 of the line's 3.8 s. Nothing of one is in the other's requests: each
    # vendor logs its own, and each run's events are read by its id.
    tx "$W/o.json" --vendor openai "${STEPS[@]}"
    run_vendor vo "$W/o.json"
    provider gpt "$vo_PORT" 2000000 openai gpt-6.2-sol
    tx "$W/g.json" --vendor gemini "${STEPS[@]}"
    run_vendor vg "$W/g.json"
    provider gem "$vg_PORT" 2000000 gemini gemini-3.8-flash
    start_run fake "Look twelve times" gpt
    OPENAI_RUN=$RUN
    start_run fake2 "Look twelve times" gem
    GEMINI_RUN=$RUN
    [[ $OPENAI_RUN != "$GEMINI_RUN" ]] || fail "the two runs have one id: $RUN"

    RUN=$OPENAI_RUN
    follow 180
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Looked twelve times."' "the OpenAI run ended done"
    batches_held "$W/vo.vlog" openai "salsa-$RUN"
    cached_said "the OpenAI run's usage, its cached tokens beside"
    SYSTEM=$(jq -rs '.[0].body.input[0].content[0].text' "$W/vo.vlog")
    [[ $SYSTEM == "You operate a computer for a person, through Salsa, with the computer tool."* ]] || fail "the OpenAI run's first input item isn't the system prompt: $SYSTEM"

    RUN=$GEMINI_RUN
    follow 180
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Looked twelve times."' "the Gemini run ended done"
    batches_held "$W/vg.vlog" gemini
    cached_said "the Gemini run's usage, its cached tokens beside"
    jq -s -e --arg s "$SYSTEM" 'all(.[]; .body.system_instruction == $s)' "$W/vg.vlog" >/dev/null ||
      fail "the Gemini run's system_instruction isn't the system prompt the OpenAI run had"
    ! grep -q 'prompt_cache_key\|cache_control\|cached_content' "$W/vg.vlog" || fail "the Gemini run's requests name a cache"
    echo "ok: an OpenAI and a Gemini desktop run of twelve turns: each request begins with the one before it but where a batch of eight old screenshots left (once), none holds more than ten, each the newest three; OpenAI's carry the run's cache key and the system prompt first; both runs say what was read from the cache"
    ;;

  cache-batches)
    # Anthropic's cache reads a request's beginning, and its API's own clearing of old screenshots
    # changed the prompt at most turns. So the runner leaves them out itself, in batches
    # (crates/salsa-edge/src/runner/screens.rs, leave_old_out), and with each batch the thinking of
    # the answers before it.
    desk_vnc
    # A desktop run of 35 turns and its end, one screenshot a turn: with the first, 36 requests that
    # hold 1 to 36 screenshots. Three turns act (a click, once with typing) and the others look: an
    # act takes a third of a second to settle, and the line is a merge's. Every answer but each
    # sixth begins with a thinking block, as a real model's mostly do.
    STEPS=()
    for ((k = 0; k < 35; k++)); do
      if ((k == 2)); then
        STEPS+=(click 120 200 + type "w$k")
      elif ((k == 17 || k == 20)); then
        STEPS+=(say "I click." click $((100 + k)) 200)
      else
        STEPS+=(screenshot)
      fi
      ((k % 6 == 5)) || STEPS+=(thinking)
    done
    STEPS+=(say "Looked thirty-five times." "done" thinking)
    tx "$W/b.json" "${STEPS[@]}"
    run_vendor vb "$W/b.json" --hold "35:$W/last.go"
    provider claude "$vb_PORT"
    start_run fake "Look thirty-five times" claude
    asked_all() { [[ $(wc -l <"$W/vb.vlog") -ge 36 ]]; }
    wait_for 120 asked_all || fail "the run's 36th request didn't come: $(wc -l <"$W/vb.vlog") requests, the last $(tail -n 1 "$W/vb.vlog" | head -c 1500)"
    # The conversation the store keeps is as it was: every answer's thinking, every screenshot
    # said in the store's own words, whatever the requests left out.
    python3 -I - "$SALSA_STATE/salsa.db" "$RUN" "$W/b.json" <<'PY' || fail "the conversation the store keeps for $RUN"
import json, sqlite3, sys

c = sqlite3.connect("file:" + sys.argv[1] + "?mode=ro", uri=True, timeout=10)
(saved,) = c.execute("SELECT saved FROM runs WHERE id = ?", (sys.argv[2],)).fetchone()
text = bytes(saved).decode()
kept = json.loads(text)["messages"]
answers = [e["response"]["content"] for e in json.load(open(sys.argv[3], encoding="utf-8"))["exchanges"]]
assert [m["role"] for m in kept] == ["user", "assistant"] * 35, len(kept)
assert [m["content"] for m in kept[1::2]] == answers[:35], "the kept answers aren't the model's"
assert text.count("(A screenshot was here: Salsa doesn't keep screenshots when it saves a run.)") == 35, text[:2000]
assert "An older screenshot" not in text and "cache_control" not in text and "png" not in text, text[:2000]
PY
    touch "$W/last.go"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Looked thirty-five times."' "the run ended done"
    python3 -I - "$W/vb.vlog" "$W/b.json" <<'PY' || fail "the requests in $W/vb.vlog don't hold to what the cache and Claude's check of an edited history need (above): $(head -c 3000 "$W/vb.vlog")"
import json, sys

# crates/salsa-edge/src/runner/screens.rs: the newest KEEP always, LEAVE at a step, MAX at most.
KEEP, LEAVE, MAX = 3, 16, 18
LEFT_OUT = "(An older screenshot was here: Salsa sends the newest ones only.)"
lines = [json.loads(line) for line in open(sys.argv[1], encoding="utf-8") if line.strip()]
answers = [e["response"]["content"] for e in json.load(open(sys.argv[2], encoding="utf-8"))["exchanges"]]
assert len(lines) == 36, f"{len(lines)} requests, want 36"
THINKING = ("thinking", "redacted_thinking")


def walk(v):
    yield v
    for x in v.values() if isinstance(v, dict) else v if isinstance(v, list) else ():
        yield from walk(x)


def shots(v):
    """How many screenshots `v` holds: vendor.py writes each PNG as png:WxH."""
    return sum(1 for x in walk(v) if isinstance(x, str) and x.startswith("png:"))


def gone(v):
    """How many of `v`'s screenshots have left: the words in the place of each."""
    return sum(1 for x in walk(v) if x == {"type": "text", "text": LEFT_OUT})


def bare(v):
    if isinstance(v, dict):
        return {k: bare(x) for k, x in v.items() if k != "cache_control"}
    return [bare(x) for x in v] if isinstance(v, list) else v


def marks(v, at=""):
    out = [at] if isinstance(v, dict) and "cache_control" in v else []
    for k, x in v.items() if isinstance(v, dict) else enumerate(v) if isinstance(v, list) else ():
        out += marks(x, f"{at}/{k}")
    return out


def text(v):
    # As it was sent: json keeps each object's members in their order.
    return json.dumps(v)


def unthought(content):
    return [b for b in content if b["type"] not in THINKING]


def blind(v):
    """A user message with neither its screenshots nor the words in their place."""
    if isinstance(v, list):
        return [blind(x) for x in v if x != {"type": "text", "text": LEFT_OUT} and not (isinstance(x, dict) and x.get("type") == "image")]
    return {k: blind(x) for k, x in v.items()} if isinstance(v, dict) else v


before, left_before, steps, stepped_at = None, 0, [], 0
for n, line in enumerate(lines):
    # Nothing is asked of the API about old screenshots, and no beta.
    assert line["path"] == "/v1/messages" and line["betas"] is None, f"request {n}: {line['path']} {line['betas']}"
    assert sorted(line["body"]) == ["max_tokens", "messages", "model", "system", "tools"], f"request {n}'s members: {sorted(line['body'])}"
    # The cache's markers are where they were: the system prompt and the last two user turns' ends.
    users = [i for i, m in enumerate(line["body"]["messages"]) if m["role"] == "user"]
    wanted = ["/system/0"] + [f"/messages/{i}/content/{len(line['body']['messages'][i]['content']) - 1}" for i in users[-2:]]
    assert sorted(marks(line["body"])) == sorted(wanted), f"request {n}'s markers are at {sorted(marks(line['body']))}, want {sorted(wanted)}"
    body = bare(line["body"])
    messages = body["messages"]
    assert [m["role"] for m in messages] == ["user", "assistant"] * n + ["user"], f"request {n}'s roles"
    # What it holds: a screenshot a request so far, all but whole batches of the oldest. Never
    # more than the bound, always the newest three.
    held = n + 1
    left = 0 if held <= MAX else (held - KEEP) // LEAVE * LEAVE
    sent = [shots(m) for m in messages]
    assert sum(sent) == held - left, f"request {n} holds {sum(sent)} screenshots of {held}, want {held - left}"
    assert min(KEEP, held) <= sum(sent) <= MAX, f"request {n} holds {sum(sent)} screenshots"
    assert sum(gone(m) for m in messages) == left, f"request {n} says {sum(gone(m) for m in messages)} screenshots left, want {left}"
    first = next(i for i, k in enumerate(sent) if k)
    assert not any(gone(m) for m in messages[first:]), f"request {n} sends a screenshot older than one it left out"
    if left != left_before:
        stepped_at = len(messages)
    for i, m in enumerate(messages):
        if m["role"] != "assistant":
            continue
        answer = answers[i // 2]
        # Each answer's words and calls are the model's, whatever became of its thinking.
        assert unthought(m["content"]) == unthought(answer), f"request {n}'s message {i} isn't answer {i // 2}'s words and calls"
        # The thinking: none of an answer from before the latest step, all of each one since.
        want = answer if i >= stepped_at else unthought(answer)
        assert m["content"] == want, f"request {n}'s message {i} has the thinking {[b['type'] for b in m['content']]}, want {[b['type'] for b in want]}"
    if before is not None:
        for k in ("model", "max_tokens", "system", "tools"):
            assert text(body[k]) == text(before[k]), f"request {n}'s {k} isn't request {n - 1}'s"
        was = before["messages"]
        changed = [i for i in range(len(was)) if text(messages[i]) != text(was[i])]
        if left == left_before:
            assert not changed, f"request {n} doesn't begin with request {n - 1}: its messages {changed} changed"
        else:
            # A batch left: what changed are the messages that held one of its screenshots, the
            # oldest the request before sent, and the answers whose thinking went with it.
            assert left - left_before == LEAVE, f"request {n} left {left - left_before} screenshots out"
            lost = [i for i in changed if was[i]["role"] == "user"]
            assert len(lost) == LEAVE and all(shots(was[i]) == 1 and shots(messages[i]) == 0 and gone(messages[i]) == gone(was[i]) + 1
                                              and blind(messages[i]) == blind(was[i]) for i in lost), f"request {n}'s step changed the messages {changed}"
            assert not any(shots(m) for m in was[:lost[0]]), f"request {n}'s step left a screenshot older than its batch"
            assert changed[0] == lost[0], f"request {n}'s step changed message {changed[0]}, before its batch's oldest screenshot in {lost[0]}"
            forgot = [i for i in changed if was[i]["role"] == "assistant"]
            assert forgot and all(messages[i]["content"] == unthought(was[i]["content"]) != was[i]["content"] for i in forgot), f"request {n}'s step changed the answers {forgot}"
            assert not any(b["type"] in THINKING for m in messages for b in m["content"]), f"request {n}, a step's, sends thinking back"
            steps.append(n)
    before, left_before = body, left
# Two batches: when the nineteenth and the thirty-fifth screenshots are held, sixteen turns apart.
assert steps == [18, 34], f"the batches left at the requests {steps}"
# The last request, after a step: the answer since has its thinking, and it is sent back.
assert [b["type"] for b in before["messages"][-2]["content"]] == ["thinking", "tool_use"], before["messages"][-2]
PY
    echo "ok: an Anthropic desktop run of 35 turns: each request begins with the one before it but where a batch of sixteen old screenshots left (twice, sixteen turns apart), with the thinking of the answers before it; none holds more than eighteen screenshots, each the newest three; no beta and no clearing asked of the API; the kept conversation as it was"
    ;;

  stop | stop-measure)
    desk_vnc
    n=1
    [[ $MODE == stop ]] || n=12
    holds=()
    for ((i = 0; i < n; i++)); do holds+=(--hold "$i:$W/never"); done
    run_vendor v "$TOOLSET_TX" "${holds[@]}"
    provider claude "$v_PORT"
    : >"$W/stops.ms"
    for ((i = 0; i < n; i++)); do
      start_run fake "Type salsa in the window" claude
      # The model thinks (the vendor holds its answer): the session is open, the runner waits.
      follow 30 '(map(.kind) | index("session")) != null'
      wait_for 30 grep -q "\"n\": $i," "$W/v.vlog" || fail "the run never asked the model"
      H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
      t0=$(stamp)
      page_api POST "/runs/$RUN/stop"
      ms=$(ms_since "$t0")
      want 200 '.state == "stopped" and .ended_at != null' "the stop's answer"
      echo "$ms" >>"$W/stops.ms"
      follow 5
      events_have '.[-1] | .kind == "ended" and .detail.state == "stopped" and .text == "Stopped by you"' "the end, a stop"
      # Its session closed, and its runner gone.
      SID=$(sid_of "$H")
      closed() { "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" 2>/dev/null |
        jq -e --arg s "$SID" 'any(.entries[]; .action == "session.closed" and .subject == $s)' >/dev/null; }
      wait_for 10 closed || fail "the stopped run's session $SID wasn't closed"
      gone() { ! pgrep -f -- "agent-run --run $RUN" >/dev/null; }
      wait_for 10 gone || fail "the stopped run's runner is still running"
    done
    if [[ $MODE == stop ]]; then
      echo "ok: a stop ends the run, closes its session and its runner, in $(cat "$W/stops.ms") ms"
    else
      sort -n "$W/stops.ms" | jq -s '{samples: length, p50: .[(length * 0.5 | floor)], p99: .[-1]}'
    fi
    ;;

  stopjob | stopjob-measure)
    box_ssh
    n=1
    [[ $MODE == stopjob ]] || n=12
    # Each run's model calls the shell with a command of its own that sleeps: 600.MARK s.
    MARK=$(od -An -N2 -tu2 /dev/urandom | tr -d ' ')
    steps=()
    for ((i = 0; i < n; i++)); do steps+=(shell "sleep 600.$((MARK + i)); echo woke"); done
    tx "$W/sleep.json" "${steps[@]}"
    run_vendor v "$W/sleep.json"
    provider claude "$v_PORT"
    : >"$W/stops.ms"
    for ((i = 0; i < n; i++)); do
      # The command's processes on the target: the shell that runs it, and its sleep.
      running() { pgrep -f -- "sleep 600\.$((MARK + i))(;|\$)" >/dev/null; }
      start_run box "Sleep a while" claude
      follow 60 'any(.[]; .kind == "action" and .detail.tool == "shell_run")'
      events_have "any(.[]; .kind == \"action\" and .text == \"run sleep 600.$((MARK + i)); echo woke\")" "the command, in words"
      wait_for 30 running || fail "the run's command never ran on the target"
      H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
      t0=$(stamp)
      page_api POST "/runs/$RUN/stop"
      ms=$(ms_since "$t0")
      want 200 '.state == "stopped" and .ended_at != null' "the stop's answer"
      echo "$ms" >>"$W/stops.ms"
      # The stop's answer says the run ended, and its end stopped the command: nothing is left.
      stopped() { ! running; }
      wait_for 5 stopped || fail "the stopped run's command still runs on the target: $(pgrep -af -- "sleep 600\.$((MARK + i))" | head -c 600)"
      follow 5
      events_have '.[-1] | .kind == "ended" and .detail.state == "stopped" and .text == "Stopped by you"' "the end, a stop"
      # Its session closed (as closed: nothing killed the run's principal), and its runner gone.
      SID=$(sid_of "$H")
      closed() { "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" 2>/dev/null |
        jq -e --arg s "$SID" 'any(.entries[]; .action == "session.closed" and .subject == $s and .detail.reason == "closed")' >/dev/null; }
      wait_for 10 closed || fail "the stopped run's session $SID wasn't closed as closed"
      gone() { ! pgrep -f -- "agent-run --run $RUN" >/dev/null; }
      wait_for 10 gone || fail "the stopped run's runner is still running"
    done
    # A person's next run starts: stopping a run killed no principal of theirs.
    if [[ $MODE == stopjob ]]; then
      "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" >"$W/audit.json" 2>/dev/null || true
      jq -e 'all(.entries[]; .action != "agent.killed")' "$W/audit.json" >/dev/null || fail "a stop killed an agent: $(jq -c '[.entries[] | select(.action == "agent.killed")]' "$W/audit.json" | head -c 600)"
      echo "ok: a stop ends the run's command on the target, with its session and its runner, in $(cat "$W/stops.ms") ms"
    else
      sort -n "$W/stops.ms" | jq -s '{samples: length, p50: .[(length * 0.5 | floor)], p99: .[-1]}'
    fi
    ;;

  answer)
    box_ssh
    # A gateway's sign-in page where the Messages API was expected, as a wrong base URL gives.
    tx "$W/page.json" raw 200 "<html><title>Sign in to the gateway</title></html>"
    run_vendor v "$W/page.json"
    provider claude "$v_PORT"
    start_run box "Print salsa-run" claude
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "failed"
      and .text == "The provider claude answered, but not as the Messages API does: its answer isn'"'"'t JSON. An admin should check its base URL."' "it ended failed, and says why"
    events_have 'all(.[]; .kind != "model" and .kind != "result") and all(.[]; .text | contains("Sign in") | not)' "nothing of the page is a step"
    page_api GET /runs
    want 200 '.items[0].state == "failed" and .items[0].tokens == 0' "the run, failed"
    log_has "isn't a Messages answer: its answer isn't JSON" "provider=claude" || fail "the server didn't log the answer: $(tail -c 800 "$SALSA_STATE/stderr")"
    [[ $(wc -l <"$W/v.vlog") == 1 ]] || fail "the run asked the provider again: $(cat "$W/v.vlog")"
    # JSON, and a 200, but not a Messages answer.
    tx "$W/other.json" answer 200 '{"ok": true, "data": []}'
    run_vendor v2 "$W/other.json"
    provider claude2 "$v2_PORT"
    start_run box "Print salsa-run" claude2
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "failed"
      and .text == "The provider claude2 answered, but not as the Messages API does: its answer has no content. An admin should check its base URL."' "it ended failed, and says why"
    log_has "isn't a Messages answer: its answer has no content" "provider=claude2" || fail "the server didn't log the answer: $(tail -c 800 "$SALSA_STATE/stderr")"
    # A Messages answer cut off at its token limit, with a call it may hold half of: the run ends
    # failed, the model's end (its why), and says so, and the call isn't run (no shell_run is among its events, and the
    # provider isn't asked again).
    tx "$W/cut.json" say "I will print it." shell "printf salsa-cut" stop max_tokens usage 900 16000
    run_vendor v3 "$W/cut.json"
    provider claude3 "$v3_PORT"
    start_run box "Print salsa-cut" claude3
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "failed" and .detail.why == "model"
      and .text == "The model'"'"'s answer was cut off at its limit of 16000 tokens, before it finished: nothing of that turn was run."' "a cut-off answer ended it failed, and says why"
    events_have 'all(.[]; .detail.tool != "shell_run") and any(.[]; .kind == "model" and .text == "I will print it.")' "the cut-off call wasn't run, and what the model said is a step"
    [[ $(wc -l <"$W/v3.vlog") == 1 ]] || fail "the run asked the provider again: $(cat "$W/v3.vlog")"
    # The model ends its turn with no words: the run ends failed, the model's end, and says that
    # nobody can tell whether it is done.
    tx "$W/none.json" empty
    run_vendor v4 "$W/none.json"
    provider claude4 "$v4_PORT"
    start_run box "Print salsa-none" claude4
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "failed" and .detail.why == "model"
      and .text == "The model stopped without a word, so Salsa can'"'"'t tell whether the task is done: look at what it did before you start it again."' "an empty answer ended it failed, and says so"
    [[ $(wc -l <"$W/v4.vlog") == 1 ]] || fail "the run asked the provider again: $(cat "$W/v4.vlog")"
    echo "ok: a 200 that isn't a Messages answer ends the run failed, says why, and is logged; a cut-off answer runs nothing and ends failed; an empty one ends failed"
    ;;

  lease)
    desk_vnc
    run_vendor v "$TOOLSET_TX" --hold "0:$W/think.go"
    provider claude "$v_PORT"
    held=$(inputs)
    start_run fake "Type salsa in the window" claude
    follow 60 'any(.[]; .kind == "session")'
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    [[ $H == sh-* ]] || fail "the run's session event names no handle: $(tail -c 800 "$W/$RUN.events")"
    asked() { [[ -s $W/v.vlog ]]; }
    wait_for 30 asked || fail "the run never asked the model"
    # The person watches the run's desktop, and takes it over while the model thinks.
    steps "$W/watch.steps" \
      '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
      '{"lease": "take_over"}' \
      '{"wait_lease": {"state": "person", "role": "controller"}}' \
      "{\"wait_file\": \"$W/handback.cue\"}" \
      '{"lease": "hand_back"}' \
      '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
      '{"close": true}'
    pw_bg watch "$H" "$W/watch.steps"
    follow 30 'any(.[]; .kind == "lease" and .detail.state == "person")'
    # The model answers: the act is refused, and the run waits for the hand-back.
    : >"$W/think.go"
    follow 30 'any(.[]; .kind == "result" and .detail.tool == "act")'
    events_have 'any(.[]; .kind == "result" and .detail.tool == "act" and (.detail.ok | not) and (.text | startswith("control_revoked")))' "the act refused while a person has control"
    page_api GET /runs
    want 200
    jq -e --arg r "$RUN" '.items[] | select(.id == $r) | .state == "running"' "$RESP" >/dev/null ||
      fail "the run isn't going on while a person has control: $(head -c 800 "$RESP")"
    [[ $(inputs) == "$held" ]] || fail "the run's act reached the desktop while a person had control"
    [[ $(wc -l <"$W/v.vlog") == 1 ]] || fail "the runner asked the model again before the hand-back: $(tail -c 1500 "$W/v.vlog")"
    # The hand-back: the model hears it, with the screen then, and the run ends done.
    cue handback
    pw_done watch 30 || fail "the watcher's script failed ($RC): $(tail -c 600 "$W/watch.err") $(evs watch)"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "it went on to done after the hand-back"
    events_have '[.[] | select(.kind == "lease") | [.detail.state, .text]] == [["person", "A person took over: the agent waits for the hand-back."], ["agent", "Handed back: the agent acts again."]]' "the lease's changes, as events"
    jq -s -e 'length == 2 and all(.[]; has("refused") | not)
      and (.[1].body.messages[2].content as $c | ($c | length) == 5
        and ($c[0:4] | map(.tool_use_id) == ["toolu_0_0", "toolu_0_1", "toolu_0_2", "toolu_0_3"]
          and all(.[]; .is_error and (.content | map(.type) == ["text"])
            and (.content[0].text | startswith("Not run: a person took control"))))
        and ($c[4] | .type == "image" and (.source.data | startswith("png:"))))' "$W/v.vlog" >/dev/null ||
      fail "the model wasn't told of the take-over with the screen: $(tail -c 2500 "$W/v.vlog")"
    [[ $(inputs) == "$held" ]] || fail "the refused act ran after the hand-back"
    lease_entries "$W/lease.json" "$H"
    jq -e 'map(.[0:2]) == [["take_over", "person"], ["hand_back", "agent"]] and all(.[]; .[3] == "dev")' "$W/lease.json" >/dev/null ||
      fail "the audit's lease entries: $(cat "$W/lease.json")"
    echo "ok: a take-over mid-run refuses the runner's act; after the hand-back the model is told and the run goes on to done"
    ;;

  lease-between)
    desk_vnc
    tx "$W/between.json" say "I type it." click 683 384 + type salsa + key Return \
      say "Again." click 683 384 + type salsa + key Return say Typed. "done"
    run_vendor v "$W/between.json" --hold "0:$W/think.go"
    provider claude "$v_PORT"
    mark=$(events_mark fake)
    start_run fake "Type salsa in the window" claude
    follow 60 'any(.[]; .kind == "session")'
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    [[ $H == sh-* ]] || fail "the run's session event names no handle: $(tail -c 800 "$W/$RUN.events")"
    asked() { [[ -s $W/v.vlog ]]; }
    wait_for 30 asked || fail "the run never asked the model"
    # While the model thinks, the person takes the desktop over and hands it back.
    steps "$W/watch.steps" \
      '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
      '{"lease": "take_over"}' \
      '{"wait_lease": {"state": "person", "role": "controller"}}' \
      '{"lease": "hand_back"}' \
      '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
      '{"close": true}'
    pw_bg watch "$H" "$W/watch.steps"
    pw_done watch 30 || fail "the watcher's script failed ($RC): $(tail -c 600 "$W/watch.err") $(evs watch)"
    follow 30 'any(.[]; .kind == "lease" and .detail.state == "agent")'
    # The model answers with an act on the screen it saw before: it isn't run, and the model is
    # told, with the screen now; it sends the act again, and that one runs.
    : >"$W/think.go"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Typed."' "it ended done"
    events_have 'map(select(.kind == "result" and .detail.tool == "act") | .detail.ok) == [false, true]' "the first act refused, the second run"
    events_have 'map(select(.kind == "result" and .detail.tool == "act"))[0].text == "precondition_failed: a person had the desktop since the agent last saw it, so it didn'"'"'t act: it looks again first"' "the refusal in a person's words"
    jq -s -e 'length == 3 and all(.[]; has("refused") | not)
      and (.[1].body.messages[2].content | length == 4
        and (.[0:3] | map(.tool_use_id) == ["toolu_0_0", "toolu_0_1", "toolu_0_2"]
          and all(.[]; .is_error and (.content | map(.type) == ["text"])))
        and (.[0].content | tostring | contains("Not run: a person took control"))
        and (.[3] | .type == "image" and (.source.data | startswith("png:")))
        and (tostring | contains("wait_event") | not))
      and (.[2].body.messages[4].content | all(.[]; .is_error != true))' "$W/v.vlog" >/dev/null ||
      fail "the model wasn't told of the take-over with the screen, or its act sent again didn't run: $(tail -c 2500 "$W/v.vlog")"
    tail -n +"$((mark + 1))" "$fake_EVENTS" >"$W/desk.events"
    python3 -I - "$W/desk.events" <<'PY' || fail "the fake desktop's input: $(head -c 1500 "$W/desk.events")"
import json, sys
lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
typed = "".join(chr(k["keysym"]) for k in lines if k.get("type") == "key" and k.get("down") and 32 <= k.get("keysym", 0) < 127)
assert typed.count("salsa") == 1, typed
PY
    echo "ok: a take-over and hand-back between the model's turns: its act on the old screen isn't run, it is told with the screen now, and its act sent again runs once"
    ;;

  stale)
    # Gate 43's scene desktop as the target `fake`: its picture changes when its control FIFO says
    # so (`draw`), and a click on its middle draws nothing.
    python3 -I "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/scenes.py" \
      "$W/scene.port" "$W/scene.log" "$W/scene.fifo" 2>"$W/scene.err" &
    RUN_VENDORS+=("$!")
    wait_for 15 test -s "$W/scene.port" || fail "the scene desktop wrote no port within 15 s: $(tail -c 400 "$W/scene.err")"
    desk_env "$(fake_toml fake "$(cat "$W/scene.port")")"
    tx "$W/stale.json" click 512 384 + type salsa say "It changed: again." click 512 384 + type salsa say Typed. "done"
    run_vendor v "$W/stale.json" --hold "0:$W/think.go"
    provider claude "$v_PORT"
    start_run fake "Type salsa in the window" claude
    follow 60 'any(.[]; .kind == "session")'
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    [[ $H == sh-* ]] || fail "the run's session event names no handle: $(tail -c 800 "$W/$RUN.events")"
    asked() { [[ -s $W/v.vlog ]]; }
    wait_for 30 asked || fail "the run never asked the model"
    # A person watches the run's desktop: the picture they get is the session's own, so a frame
    # that is neither a key frame nor a still picture's refinement, after the draw below, is
    # that change as Salsa saw it.
    steps "$W/watch.steps" '{"wait_video": 1}' "{\"wait_file\": \"$W/seen.cue\"}" '{"close": true}'
    pw_bg watch "$H" "$W/watch.steps"
    frames() { # [JQ]: the watcher's video frames that JQ picks
      jq -c "select(.type == \"VideoFrame\") | select(${1:-true})" "$W/watch/events.jsonl" 2>/dev/null | wc -l
    }
    first_frame() { (($(frames) >= 1)); }
    wait_for 30 first_frame || fail "the watcher got no picture of the run's desktop: $(tail -c 600 "$W/watch.err") $(evs watch)"
    # While the model thinks, the screen changes under the place it is about to click.
    drawn=$(date +%s%3N) # wall clock: held against the frames' at_ms, which are on it
    printf '{"draw": [384, 288, 256, 128, 230, 230, 230]}\n' >"$W/scene.fifo"
    changed() { (($(frames ".key == false and .refine == false and .at_ms >= $drawn") >= 1)); }
    wait_for 30 changed || fail "the change never reached the run's session: $(evs watch) $(tail -c 600 "$W/scene.log")"
    cue seen
    pw_done watch 30 || fail "the watcher's script failed ($RC): $(tail -c 600 "$W/watch.err") $(evs watch)"
    # The model answers with an act on the screen it saw: it isn't run, and the model is told,
    # with the screen now; it sends the act again, and that one runs.
    : >"$W/think.go"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Typed."' "it ended done"
    events_have 'map(select(.kind == "result" and .detail.tool == "act") | .detail.ok) == [false, true]' "the first act refused, the second run"
    events_have 'map(select(.kind == "result" and .detail.tool == "act"))[0].text | startswith("stale_observation")' "the first act was stale"
    # What the Messages API takes: each errored result in words alone, the screen after them.
    jq -s -e 'length == 3 and all(.[]; has("refused") | not)
      and (.[1].body.messages[2].content | length == 3
        and (.[0:2] | map(.tool_use_id) == ["toolu_0_0", "toolu_0_1"]
          and all(.[]; .is_error and .toolset_name == "computer" and (.content | map(.type) == ["text"])
            and .content[0].text == "Not run: the screen changed since your last screenshot. This is the screen now."))
        and (.[2] | .type == "image" and (.source.data | startswith("png:"))))
      and (.[2].body.messages[4].content | length == 2 and all(.[]; .is_error != true)
        and (.[1].content | map(.type) == ["text", "image"]))' "$W/v.vlog" >/dev/null ||
      fail "the model wasn't told of the stale screen as the API takes it, or its act sent again didn't run: $(tail -c 3000 "$W/v.vlog")"
    python3 -I - "$W/scene.log" <<'PY' || fail "the scene desktop's input: $(tail -c 1500 "$W/scene.log")"
import json, sys
lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
typed = "".join(chr(k["keysym"]) for k in lines if k.get("type") == "key" and k.get("down") and 32 <= k.get("keysym", 0) < 127)
assert typed == "salsa", typed
PY
    echo "ok: the screen changes while the model thinks: its act isn't run, it is told in words with the screen now after the results, and its act sent again runs once"
    ;;

  away)
    # Gate 43's scene desktop as the target `fake`, stopped while the model thinks and started
    # again on its port once the run has found it gone, as a computer that restarts.
    scene() { # [ARG...]: starts it, its pid in SCENE
      python3 -I "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/scenes.py" \
        "$W/scene.port" "$W/scene.log" "$W/scene.fifo" "$@" 2>>"$W/scene.err" &
      SCENE=$!
      RUN_VENDORS+=("$SCENE")
    }
    scene
    wait_for 15 test -s "$W/scene.port" || fail "the scene desktop wrote no port within 15 s: $(tail -c 400 "$W/scene.err")"
    PORT=$(cat "$W/scene.port")
    desk_env "$(fake_toml fake "$PORT")"
    tx "$W/away.json" click 512 384 + type salsa \
      say "Again." click 512 384 + computer wait '{"duration": 8}' + type salsa \
      say "Once more." click 512 384 + type salsa say Typed. "done"
    run_vendor v "$W/away.json" --hold "0:$W/think.go"
    provider claude "$v_PORT"
    start_run fake "Type salsa in the window" claude
    asked() { [[ -s $W/v.vlog ]]; }
    wait_for 30 asked || fail "the run never asked the model"
    kill "$SCENE"
    wait "$SCENE" 2>/dev/null || true
    # Salsa has seen it go: the act that comes finds the session suspended.
    gone() {
      "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" |
        jq -e '[.entries[] | select(.action == "session.closed")] | length > 0' >/dev/null
    }
    wait_for 30 gone || fail "Salsa didn't see that the desktop went away"
    : >"$W/think.go"
    follow 60 'any(.[]; .kind == "result" and (.text | contains("the run waits for it")))'
    sleep 3 # away for longer than the run's first tries
    scene --port "$PORT"
    # And again under an act: once its click has arrived, while it waits before it types.
    clicked() { jq -s -e 'any(.[]; .type == "pointer" and .buttons == 1)' "$W/scene.log" >/dev/null; }
    wait_for 60 clicked || fail "the run's act never reached the desktop: $(tail -c 800 "$W/$RUN.events")"
    kill "$SCENE"
    wait "$SCENE" 2>/dev/null || true
    follow 60 'map(select(.kind == "result" and (.text | contains("the run waits for it")))) | length == 2'
    cp "$W/scene.log" "$W/scene-cut.log"
    scene --port "$PORT"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Typed."' "it ended done"
    events_have 'map(select(.kind == "result" and (.text | contains("the run waits for it")))) | length == 2' "each wait said once"
    events_have 'all(.[]; .text | contains("open fake again") | not)' "no open that failed"
    jq -s -e 'length == 4 and ([.[1].body.messages[-1].content[].content[]?.text] | join(" ") | contains("Not run"))' \
      "$W/v.vlog" >/dev/null || fail "the model didn't hear that its act didn't run: $(sed -n 2p "$W/v.vlog" | tail -c 2000)"
    jq -s -e '.[2].body.messages[-1].content | (map(select(.type == "tool_result")) | length == 3
        and all(.[]; .content[0].text | startswith("Salsa can'"'"'t tell whether this ran"))) and any(.[]; .type == "image")' \
      "$W/v.vlog" >/dev/null || fail "the model didn't hear that its act may have run in part, with the screen: $(sed -n 3p "$W/v.vlog" | tail -c 2000)"
    python3 -I - "$W/scene-cut.log" "$W/scene.log" <<'PY' || fail "the scene desktop's input: $(tail -c 1500 "$W/scene.log")"
import json, sys
cut, after = ([json.loads(l) for l in open(f) if l.strip()] for f in sys.argv[1:])
after = after[len(cut):] if after[:len(cut)] == cut else after
typed = lambda lines: "".join(chr(k["keysym"]) for k in lines if k.get("type") == "key" and k.get("down") and 32 <= k.get("keysym", 0) < 127)
assert (typed(cut), typed(after)) == ("", "salsa"), (typed(cut), typed(after))
PY
    echo "ok: a run whose desktop goes away, between its acts or under one, waits for it, says so once, and goes on when it is back: the model lost a turn each time, heard whether its act may have run, and nothing ran twice"
    ;;

  cut-act)
    desk_vnc
    # The turn's act clicks, then waits 20 s (an act's wait is at most 10): salsa serve restarts
    # under it.
    tx "$W/cut.json" click 683 384 + computer wait '{"duration": 10}' + computer wait '{"duration": 10}' \
      say "I looked again." "done"
    run_vendor v "$W/cut.json"
    provider claude "$v_PORT"
    held=$(inputs)
    start_run fake "Click, and wait for the page" claude
    follow 60 'any(.[]; .kind == "action" and .detail.tool == "act")'
    clicked() { (($(inputs) > held)); }
    wait_for 30 clicked || fail "the run's act never reached the desktop: $(tail -c 800 "$W/$RUN.events")"
    salsa_stop || fail "salsa serve didn't stop cleanly with a run's act running"
    SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
    serve_env
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "I looked again."' "the cut run ended done"
    events_have 'map(.kind) | index("resumed") > index("action")' "it resumed after the cut"
    # The cut turn's calls, answered as the Messages API takes them: each an error in words
    # alone, and the screen now after them.
    jq -s -e 'length == 2 and all(.[]; has("refused") | not)
      and (.[1].body.messages[-1].content | length == 4
        and (.[0:3] | map(.tool_use_id) == ["toolu_0_0", "toolu_0_1", "toolu_0_2"]
          and all(.[]; .is_error and .toolset_name == "computer" and (.content | map(.type) == ["text"])
            and (.content[0].text | startswith("Not known: Salsa restarted while this turn ran"))))
        and (.[3] | .type == "image" and (.source.data | startswith("png:"))))' "$W/v.vlog" >/dev/null ||
      fail "the model didn't hear the cut turn as the API takes it: $(tail -c 3000 "$W/v.vlog")"
    echo "ok: salsa serve restarts while a desktop run's act runs: the run goes on, its cut calls answered in words with the screen now after them, and ends done"
    ;;

  several)
    sshd_start
    fake_start fake
    target_toml box "$SSHD_PORT" "$SSHD_HOSTKEY" >"$W/box.toml"
    {
      sed '/^$/d' "$W/box.toml"
      printf 'tags = ["prod"]\n\n'
      fake_toml fake "$fake_PORT"
    } >"$W/salsa.toml"
    salsa_start --config "$W/salsa.toml"
    serve_env
    CODE="code$(od -An -N3 -tu4 /dev/urandom | tr -d ' ')"
    printf '%s\n' "$CODE" >"$W/code.txt"
    # Exchange 1 (the act on fake) waits for think.go: the person takes fake over meanwhile. The
    # model sends the act again once it hears it didn't run.
    tx "$W/several.json" say "I read the code." shell "cat $W/code.txt" on box \
      say "I type it." click 683 384 + type "$CODE" + key Return \
      say "Again." click 683 384 + type "$CODE" + key Return say "Typed it." "done"
    run_vendor v "$W/several.json" --hold "1:$W/think.go"
    provider claude "$v_PORT"
    mark=$(events_mark fake)
    page_api POST /runs '{"task": "Type the code from box on fake", "targets": ["box", "fake"], "provider": "claude"}'
    want 201 '.target == "box" and .targets == ["box", "fake"] and .kind == "terminal"' "the run over two targets"
    RUN=$(jq -r .id "$RESP")
    follow 60 'map(select(.kind == "session")) | length == 2'
    HB=$(jq -rs 'map(select(.kind == "session" and .detail.target == "box"))[0].detail.handle' "$W/$RUN.events")
    HF=$(jq -rs 'map(select(.kind == "session" and .detail.target == "fake"))[0].detail.handle' "$W/$RUN.events")
    [[ $HB == sh-* && $HF == sh-* && $HB != "$HF" ]] || fail "a session on each target: $(tail -c 1500 "$W/$RUN.events")"
    events_have 'map(select(.kind == "session") | [.detail.target, .detail.desktop, (.detail.recording | startswith("s-"))]) == [["box", false, true], ["fake", true, true]]' "each session, its target, its kind and its recording"
    # Each target's own policy: the command on box (tagged prod) waits for a confirmation; the act
    # on fake doesn't.
    confirm_nth 1
    # The person takes fake over while the model thinks about its act there.
    follow 60 'any(.[]; .kind == "result" and .detail.tool == "shell_run")'
    steps "$W/watch.steps" \
      '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
      '{"lease": "take_over"}' \
      '{"wait_lease": {"state": "person", "role": "controller"}}' \
      "{\"wait_file\": \"$W/handback.cue\"}" \
      '{"lease": "hand_back"}' \
      '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
      '{"close": true}'
    pw_bg watch "$HF" "$W/watch.steps"
    follow 30 'any(.[]; .kind == "lease" and .detail.state == "person")'
    : >"$W/think.go"
    follow 30 'any(.[]; .kind == "result" and .detail.tool == "act")'
    events_have 'map(select(.kind == "result" and .detail.tool == "act"))[0] | (.detail.ok | not) and (.text | startswith("control_revoked"))' "the act on fake waits while a person has it"
    cue handback
    pw_done watch 30 || fail "the watcher's script failed ($RC): $(tail -c 600 "$W/watch.err") $(evs watch)"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Typed it."' "it ended done"
    events_have 'map(select(.kind == "confirmation")) | length == 1 and (.[0].text | endswith("on box"))' "one confirmation, of the command on box"
    # shellcheck disable=SC2016  # $c and $hf are jq's
    events_have --arg c "$CODE" --arg w "$W" 'map(select(.kind == "action") | .text)
      | index("run cat \($w)/code.txt on box") != null and index("click at (683, 384), type “\($c)”, press Return on fake") != null' "each step says where"
    # shellcheck disable=SC2016
    events_have --arg hf "$HF" '[.[] | select(.kind == "lease") | [.detail.target, .detail.handle == $hf, .text]]
      == [["fake", true, "On fake: A person took over: the agent waits for the hand-back."], ["fake", true, "On fake: Handed back: the agent acts again."]]' "the lease's changes, on fake"
    # What the model was told and given, and what it heard.
    # shellcheck disable=SC2016  # $c is jq's
    jq -s -e --arg c "$CODE" 'length == 4
      and (.[0].betas == null and .[0].path == "/v1/messages")
      and (.[0].body.tools | map(.type // .name)) == ["computer_toolset_20260801", "shell", "read_file", "write_file", "terminal", "ask_person", "show_on_screen", "wait_for", "message_person", "task_done"]
      and (.[0].body.tools[1].input_schema.properties.target.enum == ["box"])
      and (.[0].body.tools[4].input_schema.properties.target.enum == ["box"])
      and (.[0].body.tools[5].input_schema.properties.target.enum == ["box", "fake"])
      and (.[0].body.system[0].text | endswith("Your targets:\n- box: a shell on an SSH host (tags: prod)\n- fake: a desktop, over VNC"))
      and (.[0].body.messages[0].content | map(.type) == ["text", "text", "image"])
      and (.[0].body.messages[0].content[1].text == "The computer tool acts on fake now: this is its screen.")
      and (.[1].body.messages[2].content[0] | .tool_use_id == "toolu_0_0" and (.content[0].text | contains($c)))
      and (.[2].body.messages[4].content | tostring | contains("Not run: a person took control"))' "$W/v.vlog" >/dev/null ||
      fail "the vendor's requests: $(head -c 3000 "$W/v.vlog")"
    # The code reached fake, once: the act refused while the person had it didn't run.
    tail -n +"$((mark + 1))" "$fake_EVENTS" >"$W/desk.events"
    python3 -I - "$W/desk.events" "$CODE" <<'PY' || fail "the fake desktop's input: $(head -c 1500 "$W/desk.events")"
import json, sys
lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
typed = "".join(chr(k["keysym"]) for k in lines if k.get("type") == "key" and k.get("down") and 32 <= k.get("keysym", 0) < 127)
assert typed.count(sys.argv[2]) == 1, typed
PY
    # The RUN lists both sessions with their recordings, and each recording holds its calls.
    page_api GET "/runs/$RUN/events?wait_ms=0"
    want 200 '(.run.sessions | map([.target, .kind])) == [["box", "terminal"], ["fake", "desktop"]] and all(.run.sessions[]; .recording | startswith("s-"))' "the run's sessions"
    jq -r '.run.sessions[] | "\(.target) \(.recording)"' "$RESP" >"$W/recordings.txt"
    while read -r target sid; do
      tool=act
      [[ $target == box ]] && tool=shell_run
      recorded() {
        cli trajectory recording export "$sid" --format trajectory --state-dir "$SALSA_STATE"
        jq -s -e --arg r "$RUN/main" --arg t "$tool" '[.[] | .call? // empty] | any(.[]; .tool == $t and .run_id == $r)' "$W/trajectory.out" >/dev/null
      }
      wait_for 10 recorded || fail "the recording $sid of $target has no $tool call of run $RUN: $(head -c 1500 "$W/trajectory.out" "$W/trajectory.err" 2>/dev/null)"
    done <"$W/recordings.txt"
    echo "ok: one run over an SSH host and a desktop: a session on each, the code read on one and typed on the other, a take-over of the desktop, and both sessions recorded"
    ;;

  several-wait)
    sshd_start
    fake_start fake
    target_toml box "$SSHD_PORT" "$SSHD_HOSTKEY" >"$W/box.toml"
    {
      sed '/^$/d' "$W/box.toml"
      printf '\n'
      fake_toml fake "$fake_PORT"
    } >"$W/salsa.toml"
    salsa_start --config "$W/salsa.toml"
    serve_env
    CODE="code$(od -An -N3 -tu4 /dev/urandom | tr -d ' ')"
    APPROVED=$W/approved.txt
    CHECK="test -e $APPROVED && cat $APPROVED"
    # The first answer thinks (transcript.py's `thinking`): the restart below shows what becomes
    # of it.
    tx "$W/several-wait.json" say "I wait for the approval." wait_for "the approval" on box \
      with command "$(printf '%s' "$CHECK" | jq -Rs .)" with check_every 2 with until 600 thinking \
      say "It came: I type its code." click 683 384 + type "$CODE" + key Return \
      say "I note it." shell "echo noted >$W/noted.txt" on box say "Typed and noted." "done"
    run_vendor v "$W/several-wait.json"
    provider claude "$v_PORT"
    mark=$(events_mark fake)
    page_api POST /runs '{"task": "Wait for the approval on box, then type its code on fake", "targets": ["box", "fake"], "provider": "claude"}'
    want 201 '.targets == ["box", "fake"]' "the run over two targets"
    RUN=$(jq -r .id "$RESP")
    follow 60 'any(.[]; .kind == "sleeping")'
    # shellcheck disable=SC2016  # $c is jq's
    events_have --arg c "$CHECK" 'map(select(.kind == "sleeping"))[0] | .text == "the approval on box"
      and .detail.target == "box" and .detail.command == $c and .detail.check_every == 2' "the wait, a step that says where it checks"
    events_have 'map(select(.kind == "session") | .detail.target) == ["box", "fake"]' "a session on each target before the wait"
    # It sleeps holding no session on either target: the edge checks box alone, each time in a
    # session of its own that closes; fake has none.
    sleeping() { # [CHECKS]: RUN sleeps, with at least CHECKS checks, and no session of it is open on fake
      page_api GET /runs
      [[ $HTTP_STATUS == 200 ]] && jq -e --arg r "$RUN" --argjson n "${1:-0}" '.items[] | select(.id == $r)
        | .state == "sleeping" and .session == null and .wait.checks >= $n' "$RESP" >/dev/null || return 1
      page_api GET /me/agent-sessions
      [[ $HTTP_STATUS == 200 ]] && jq -e '.items | all(.[]; .target != "fake")' "$RESP" >/dev/null
    }
    wait_for 30 sleeping 2 || fail "the run doesn't sleep and check with no session on fake: $(head -c 1500 "$RESP")"
    # The sessions it had before the wait closed.
    page_api GET /me/agent-sessions
    want 200
    jq -rs 'map(select(.kind == "session") | .detail.handle)[]' "$W/$RUN.events" >"$W/handles.txt"
    while read -r h; do
      jq -e --arg h "$h" 'all(.items[]; .handle != $h)' "$RESP" >/dev/null || fail "session $h is open while the run sleeps: $(head -c 1500 "$RESP")"
    done <"$W/handles.txt"
    [[ $(wc -l <"$W/v.vlog") == 1 ]] || fail "the model was asked while the run slept: $(head -c 2000 "$W/v.vlog")"
    # salsa serve restarts during the wait, on the same state: the run sleeps again, resumed, with
    # no session on either target.
    salsa_stop || fail "salsa serve didn't stop cleanly with a run sleeping"
    SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
    serve_env
    follow 60 'any(.[]; .kind == "resumed")'
    page_api GET /runs
    before=$(jq -r --arg r "$RUN" '.items[] | select(.id == $r) | .wait.checks' "$RESP" 2>/dev/null || echo 0)
    wait_for 30 sleeping "$((before + 1))" || fail "the run doesn't sleep and check after the restart: $(head -c 1500 "$RESP")"
    printf '%s\n' "$CODE" >"$APPROVED"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Typed and noted."' "it ended done"
    events_have 'map(select(.kind == "woke"))[0].detail | .why == "came" and .checks >= 3' "it woke for the change"
    # Its checks' jobs left no record, the restart's last before it included: the one left is its
    # own `echo noted`'s.
    n=$(python3 -I -c 'import sqlite3, sys
c = sqlite3.connect("file:" + sys.argv[1] + "?mode=ro", uri=True, timeout=10)
print(c.execute("SELECT count(*) FROM jobs WHERE run = ?", (sys.argv[2],)).fetchone()[0])' "$SALSA_STATE/salsa.db" "$RUN")
    [[ $n == 1 ]] || fail "the run left $n records of jobs, not its own command's alone"
    events_have '[.[] | select(.kind == "sleeping" or .kind == "resumed" or .kind == "woke" or .kind == "ended") | .kind]
      == ["sleeping", "resumed", "woke", "ended"]' "the wait, the restart, the change, the end"
    # After the restart it opened nothing until the wait ended; then a session on each target.
    events_have 'map(select(.kind == "resumed" or .kind == "woke" or .kind == "session") | [.kind, .detail.target])
      | .[index([["resumed", null]]):] == [["resumed", null], ["woke", null], ["session", "box"], ["session", "fake"]]' \
      "after the restart it slept with no session, and opened both at the end"
    # shellcheck disable=SC2016  # $c and $w are jq's
    events_have --arg c "$CODE" --arg w "$W" 'map(select(.kind == "action") | .text)
      | index("click at (683, 384), type “\($c)”, press Return on fake") != null and index("run echo noted >\($w)/noted.txt on box") != null' "it went on on both targets"
    [[ $(cat "$W/noted.txt" 2>/dev/null) == noted ]] || fail "the command after the wait didn't run on box"
    # What the model was given and heard: wait_for naming its target; the wait's end with the
    # command's output and the screen of the desktop in use. The conversation it went on from after
    # the restart is the kept one, whose first screenshot is said in words: an edit to what the
    # first answer thought on, so that answer comes back without its thinking, which Claude would
    # refuse, its words and its call as they were.
    # shellcheck disable=SC2016  # $c is jq's
    jq -s -e --arg c "$CODE" 'length == 4
      and (.[0].body.tools | map(.type // .name)) == ["computer_toolset_20260801", "shell", "read_file", "write_file", "terminal", "ask_person", "show_on_screen", "wait_for", "message_person", "task_done"]
      and (.[0].body.tools[7].input_schema | .properties.target.enum == ["box", "fake"] and .required == ["target", "what"])
      and (.[0].body.messages[0].content | map(.type) == ["text", "text", "image"])
      and (.[1].body.messages[0].content | map(.type) == ["text", "text", "text"]
        and .[2].text == "(A screenshot was here: Salsa doesn'"'"'t keep screenshots when it saves a run.)")
      and (.[1].body.messages[1].content | map(.type) == ["text", "tool_use"] and .[0].text == "I wait for the approval.")
      and ([.[].body.messages[] | select(.role == "assistant") | .content[] | select(.type == "thinking")] == [])
      and (.[1].body.messages[1].content[1] | .name == "wait_for" and .input.target == "box")
      and (.[1].body.messages[2].content[0] | .tool_use_id == "toolu_0_0" and (.is_error | not)
        and (.content | map(.type) == ["text", "text", "image"])
        and (.content[0].text | startswith("It came: the command exited 0") and contains($c))
        and .content[1].text == "The computer tool acts on fake: this is its screen.")' "$W/v.vlog" >/dev/null ||
      fail "the vendor's requests: $(head -c 3000 "$W/v.vlog")"
    # The code reached fake once, after the wait.
    tail -n +"$((mark + 1))" "$fake_EVENTS" >"$W/desk.events"
    python3 -I - "$W/desk.events" "$CODE" <<'PY' || fail "the fake desktop's input: $(head -c 1500 "$W/desk.events")"
import json, sys
lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
typed = "".join(chr(k["keysym"]) for k in lines if k.get("type") == "key" and k.get("down") and 32 <= k.get("keysym", 0) < 127)
assert typed.count(sys.argv[2]) == 1, typed
PY
    page_api GET "/runs/$RUN/events?wait_ms=0"
    want 200 '(.run.sessions | map(.target)) == ["box", "fake", "box", "fake"]' "the run's sessions: each target's, before and after the wait"
    echo "ok: a run over an SSH host and a desktop waits on the host with every session closed, across a restart of salsa serve, and goes on on both targets when the change comes"
    ;;

  ask)
    desk_vnc
    REASON='<b>Sign in</b> to the mail, please'
    tx "$W/ask.json" say "This needs you." ask_person login "$REASON" say "Signed in; the mail is open." "done"
    run_vendor v "$W/ask.json"
    provider claude "$v_PORT"
    held=$(inputs)
    start_run fake "Read the mail" claude
    follow 60 'any(.[]; .kind == "lease")'
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    [[ $H == sh-* ]] || fail "the run's session event names no handle: $(tail -c 800 "$W/$RUN.events")"
    # shellcheck disable=SC2016  # $r and $h are jq's
    events_have --arg r "$REASON" --arg h "$H" 'map(select(.kind == "lease"))[0] | .text == "Paused: the agent asks for a person."
      and .detail == {state: "paused", request: {kind: "login", reason: $r}, handle: $h, target: "fake"}' "the request, its words as they were, as a step"
    page_api GET /runs
    want 200
    jq -e --arg r "$RUN" '.items[] | select(.id == $r) | .state == "running"' "$RESP" >/dev/null ||
      fail "the run isn't going on while it waits for a person: $(head -c 800 "$RESP")"
    [[ $(wc -l <"$W/v.vlog") == 1 ]] || fail "the runner asked the model again before the person came: $(tail -c 1500 "$W/v.vlog")"
    # The person watches the run's desktop, takes it over, types, and hands it back.
    steps "$W/watch.steps" \
      '{"wait_lease": {"state": "paused", "role": "viewer"}}' \
      '{"lease": "take_over"}' \
      '{"wait_lease": {"state": "person", "role": "controller"}}' \
      '{"type": "me"}' \
      '{"sleep_ms": 300}' \
      '{"lease": "hand_back"}' \
      '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
      '{"close": true}'
    pw_bg watch "$H" "$W/watch.steps"
    pw_done watch 30 || fail "the watcher's script failed ($RC): $(tail -c 600 "$W/watch.err") $(evs watch)"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Signed in; the mail is open."' "it went on to done after the hand-back"
    events_have '[.[] | select(.kind == "lease") | [.detail.state, .text]] == [["paused", "Paused: the agent asks for a person."],
      ["person", "A person took over: the agent waits for the hand-back."], ["agent", "Handed back: the agent acts again."]]' "the lease's changes, as steps"
    (($(inputs) > held)) || fail "the person's typing didn't reach the desktop"
    # The model asked with the tool, and heard what the person did, with the screen then.
    jq -s -e '((.[0].body.tools | map(.name) | index("ask_person")) != null)
      and (.[1].body.messages[2].content as $c | ($c | length) == 1 and $c[0].tool_use_id == "toolu_0_0"
      and ($c[0] | has("is_error") | not)
      and ($c[0].content[0].text | startswith("The person took over and has handed the computer back (2 key presses"))
      and ($c[0].content[1].source.data | startswith("png:")))' "$W/v.vlog" >/dev/null ||
      fail "the model wasn't told of the hand-back with the screen: $(tail -c 2500 "$W/v.vlog")"
    lease_entries "$W/lease.json" "$H"
    jq -e 'map(.[0:2]) == [["request", "paused"], ["take_over", "person"], ["hand_back", "agent"]]' "$W/lease.json" >/dev/null ||
      fail "the audit's lease entries: $(cat "$W/lease.json")"
    echo "ok: a run's model asks for a person; they take over and hand back, the model hears it, and the run goes on to done"
    ;;

  ask-expiry)
    # No one comes: the request runs out, and the session is the agent's again. The turn presses a
    # key, asks, and clicks: the key before the request, the click not at all. The wait is
    # request_human's least, 10 s, so this half is main's (`runs.ask-expiry`, deep).
    desk_vnc
    tx "$W/expire.json" say "A key, then you, then a click." key a + ask_person 2fa "Enter the code from your phone" with wait_seconds 10 \
      + click 10 10 say "No one came, so I stopped." "done"
    run_vendor e "$W/expire.json"
    provider claude2 "$e_PORT"
    pointers() { grep -c '"type": "pointer"' "$fake_EVENTS" || true; }
    keys=$(inputs) points=$(pointers)
    start_run fake "Sign in" claude2
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "No one came, so I stopped."' "it went on to done after the expiry"
    events_have '[.[] | select(.kind == "lease") | [.detail.state, .text]] == [["paused", "Paused: the agent asks for a person."],
      ["agent", "No one came before the agent'"'"'s request ran out: it acts again."]]' "the request and its expiry, as steps"
    # The expiry came with the request's wait, not before.
    events_have 'map(select(.kind == "lease") | .at | sub("\\.[0-9]+Z$"; "Z") | fromdate) | .[1] - .[0] >= 9' "the session given back at the request's expiry"
    jq -s -e '(.[1].body.messages[2].content | map(select(.tool_use_id == "toolu_0_1"))) as [$r] | $r != null
      and ($r.content[0].text | startswith("No one came before your request ran out"))
      and ($r.content[1].source.data | startswith("png:"))' "$W/e.vlog" >/dev/null ||
      fail "the model wasn't told no one came: $(tail -c 2500 "$W/e.vlog")"
    # The calls ran in the model's order: the key's act before the request, the click not run.
    events_have '(map(.kind == "action" and .detail.tool == "act") | index(true)) as $act
      | (map(.kind == "lease") | index(true)) as $asked | $act != null and $asked != null and $act < $asked' "the key's act before the request"
    jq -s -e '.[1].body.messages[2].content | map(.tool_use_id) == ["toolu_0_0", "toolu_0_1", "toolu_0_2"]
      and (.[0] | has("is_error") | not) and .[2].is_error
      and (.[2].content[0].text | startswith("Not run: it came after ask_person"))' "$W/e.vlog" >/dev/null ||
      fail "the turn's results aren't in the model's order, or the click after the ask ran: $(tail -c 2500 "$W/e.vlog")"
    (($(inputs) > keys)) || fail "the key before the ask didn't reach the desktop"
    [[ $(pointers) == "$points" ]] || fail "the click after the ask reached the desktop"
    echo "ok: a request no one answers runs out: the session is the agent's again, and the model hears no one came; the turn's calls ran in its order, none after the ask"
    ;;

  ask-terminal)
    box_ssh
    REASON='<b>Run</b> the install, and type the sudo password, please'
    tx "$W/ask.json" say "This needs you." ask_person approval "$REASON" + shell "touch $W/after-the-ask" \
      ask_person other "Once more, please" say "It is installed." "done"
    run_vendor v "$W/ask.json"
    provider claude "$v_PORT"
    start_run box "Install the package" claude
    follow 60 'any(.[]; .kind == "lease")'
    H=$(jq -rs 'map(select(.kind == "session"))[0].detail.handle' "$W/$RUN.events")
    [[ $H == sh-* ]] || fail "the run's session event names no handle: $(tail -c 800 "$W/$RUN.events")"
    # The terminal the runner opened for the person: its step, and its watch id.
    WATCH=$(jq -rs 'map(select(.kind == "result" and .detail.tool == "shell_run" and .detail.watch != null))[0].detail.watch' "$W/$RUN.events")
    [[ $WATCH == "$H"/j-* ]] || fail "no result names the terminal's watch id ($WATCH): $(tail -c 1500 "$W/$RUN.events")"
    J=${WATCH#*/}
    # shellcheck disable=SC2016  # ${SHELL…} is the target's
    events_have 'map(select(.kind == "action" and .detail.tool == "shell_run")) | length == 1
      and .[0].text == "open a terminal for you: exec \"${SHELL:-/bin/sh}\" -l"' "the terminal opened for the person, in words"
    # shellcheck disable=SC2016  # $r and $h are jq's
    events_have --arg r "$REASON" --arg h "$H" 'map(select(.kind == "lease"))[0] | .text == "Paused: the agent asks for a person."
      and .detail == {state: "paused", request: {kind: "approval", reason: $r}, handle: $h, target: "box"}' "the request, its words as they were, as a step"
    page_api GET /runs
    want 200
    jq -e --arg r "$RUN" '.items[] | select(.id == $r) | .state == "running" and .kind == "terminal"' "$RESP" >/dev/null ||
      fail "the run isn't going on while it waits for a person: $(head -c 800 "$RESP")"
    [[ $(wc -l <"$W/v.vlog") == 1 ]] || fail "the runner asked the model again before the person came: $(tail -c 1500 "$W/v.vlog")"
    # The person watches the terminal, takes it over, runs a command and hands back; then, at the
    # model's second ask, hands back without taking over.
    steps "$W/watch.steps" \
      '{"wait_lease": {"state": "paused", "role": "viewer"}}' \
      '{"lease": "take_over"}' \
      '{"wait_lease": {"state": "person", "role": "controller"}}' \
      '{"type": "echo PERSON-$((40+2)); echo OVER-$((1+1))\r"}' \
      '{"wait": "OVER-2", "timeout_ms": 15000}' \
      '{"lease": "hand_back"}' \
      '{"wait_lease": {"state": "paused", "role": "viewer"}, "timeout_ms": 30000}' \
      '{"lease": "hand_back"}' \
      '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
      '{"close": true}'
    pw_bg watch "$WATCH" "$W/watch.steps"
    pw_done watch 60 || fail "the watcher's script failed ($RC): $(tail -c 600 "$W/watch.err") $(evs watch)"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "It is installed."' "it went on to done after the hand-backs"
    events_have '[.[] | select(.kind == "lease") | .detail.state] == ["paused", "person", "agent", "paused", "agent"]' "the lease's changes, as steps"
    events_have 'map(select(.kind == "action" and .detail.tool == "shell_run")) | length == 1' "the second ask used the same terminal"
    [[ ! -e $W/after-the-ask ]] || fail "the shell call after the ask ran"
    # The model asked with the tool, and heard what the person did, with the terminal's screen.
    # shellcheck disable=SC2016  # $j is jq's
    jq -s -e --arg j "$J" '((.[0].body.tools | map(.name)) == ["shell", "read_file", "write_file", "terminal", "ask_person", "wait_for", "message_person", "task_done"])
      and (.[1].body.messages[2].content as $c | ($c | map(.tool_use_id)) == ["toolu_0_0", "toolu_0_1"]
        and ($c[0] | has("is_error") | not)
        and ($c[0].content[0].text | startswith("The person took over and has handed the session back (")
          and contains("(job " + $j + ")") and contains("Its screen now:\n") and contains("\nPERSON-42\n"))
        and $c[1].is_error and ($c[1].content[0].text | startswith("Not run: it came after ask_person")))
      and (.[2].body.messages[4].content[0] | .tool_use_id == "toolu_1_0"
        and (.content[0].text | startswith("The person handed the session back without taking it over.") and contains("(job " + $j + ")")))' \
      "$W/v.vlog" >/dev/null || fail "the model wasn't told of the hand-backs with the screen: $(tail -c 3000 "$W/v.vlog")"
    lease_entries "$W/lease.json" "$H"
    # shellcheck disable=SC2016  # $j is jq's
    jq -e --arg j "$J" 'map([.[0], .[1], .[4]]) == [["request", "paused", null], ["take_over", "person", $j], ["hand_back", "agent", null],
      ["request", "paused", null], ["hand_back", "agent", null]]' "$W/lease.json" >/dev/null ||
      fail "the audit's lease entries: $(cat "$W/lease.json")"
    echo "ok: a terminal run's model asks for a person; they take over its terminal, run a command and hand back, the model hears it with the screen, and the run goes on to done"
    ;;

  ask-terminal-expiry)
    # No one comes: the request runs out, and the session is the agent's again: its next command
    # runs. The wait is request_human's least, 10 s, so this half is main's (deep).
    box_ssh
    tx "$W/expire.json" ask_person 2fa "Type the code from your phone" with wait_seconds 10 \
      shell "printf 'X-%s\\n' DONE" say "No one came, so I stopped." "done"
    run_vendor e "$W/expire.json"
    provider claude "$e_PORT"
    start_run box "Sign in" claude
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "No one came, so I stopped."' "it went on to done after the expiry"
    events_have '[.[] | select(.kind == "lease") | [.detail.state, .text]] == [["paused", "Paused: the agent asks for a person."],
      ["agent", "No one came before the agent'"'"'s request ran out: it acts again."]]' "the request and its expiry, as steps"
    events_have 'map(select(.kind == "lease") | .at | sub("\\.[0-9]+Z$"; "Z") | fromdate) | .[1] - .[0] >= 9' "the session given back at the request's expiry"
    events_have 'any(.[]; .kind == "result" and .detail.tool == "shell_run" and .detail.ok and .detail.watch == null and (.text | contains("X-DONE")))' "the command after the expiry ran"
    jq -s -e '(.[1].body.messages[2].content[0]) as $r | $r.tool_use_id == "toolu_0_0" and ($r | has("is_error") | not)
      and ($r.content[0].text | startswith("No one came before your request ran out: nothing was done for you, and the session is yours again.")
        and contains("Its screen now:"))
      and (.[2].body.messages[4].content[0].content[0].text | contains("X-DONE"))' "$W/e.vlog" >/dev/null ||
      fail "the model wasn't told no one came, or its command didn't run: $(tail -c 2500 "$W/e.vlog")"
    echo "ok: a terminal run's request no one answers runs out: the model hears no one came, with the screen, and its next command runs"
    ;;

  terminal-program)
    box_ssh
    cat >"$W/ask.sh" <<SH
printf 'Which channel? '; read -r c; echo "CHOSE-\$c"
printf 'Password: '; stty -echo; read -r p; stty echo; echo; echo "HELD-\$p"
until [ -e "$W/go" ]; do sleep 0.2; done
echo "READY-\$((40+2))"
SH
    tx "$W/program.json" say "It asks." terminal "{\"command\": \"sh $W/ask.sh\"}" \
      terminal '{"text": "beta", "keys": ["enter"]}' \
      terminal '{"text": "from-a-file", "keys": ["enter"]}' \
      ask_person other "Type the password" \
      shell "touch $W/go" terminal '{"wait_seconds": 10}' \
      shell "seq 100000 109999" say "Published." "done"
    run_vendor v "$W/program.json"
    provider claude "$v_PORT"
    start_run box "Publish it" claude
    follow 90 'any(.[]; .kind == "lease")'
    WATCH=$(jq -rs 'map(select(.kind == "result" and .detail.watch != null))[0].detail.watch' "$W/$RUN.events")
    [[ $WATCH == sh-*/j-* ]] || fail "no result names the program's terminal ($WATCH): $(tail -c 1500 "$W/$RUN.events")"
    steps "$W/watch.steps" \
      '{"wait_lease": {"state": "paused", "role": "viewer"}}' \
      '{"lease": "take_over"}' \
      '{"wait_lease": {"state": "person", "role": "controller"}}' \
      '{"type": "s3cret-word\r"}' \
      '{"wait": "HELD-s3cret-word", "timeout_ms": 15000}' \
      '{"lease": "hand_back"}' \
      '{"wait_lease": {"state": "agent", "role": "viewer"}}' \
      '{"close": true}'
    pw_bg watch "$WATCH" "$W/watch.steps"
    pw_done watch 60 || fail "the watcher's script failed ($RC): $(tail -c 600 "$W/watch.err") $(evs watch)"
    follow 90
    events_have '.[-1] | .kind == "ended" and .detail.state == "done"' "it went on to done after the hand-back"
    # shellcheck disable=SC2016  # $w is jq's
    events_have --arg w "$W" 'map(select(.kind == "action" and (.detail.tool == "shell_run" or .detail.tool == "shell_write")) | .text)
      == ["run in a terminal: sh " + $w + "/ask.sh", "type “beta”, enter in its terminal", "run touch " + $w + "/go", "run seq 100000 109999"]' \
      "what it ran and typed, in words, and no password"
    events_have 'any(.[]; .kind == "result" and .text == "the program in its terminal has ended")' "the program's end"
    jq -s -e 'def told($n): .[$n].body.messages[2 * $n].content[0].content[0].text;
      (told(1) | startswith("The program runs.") and contains("Which channel?"))
      and (told(2) | contains("CHOSE-beta") and contains("Password:"))
      and (told(3) | startswith("Not typed: the program asks for a password"))
      and (told(4) | contains("They had your terminal") and contains("is kept from you") and (contains("HELD-") | not))
      and (told(5) == "Exit status 0, no output.")
      and (told(6) | startswith("The program ended: exit status 0.") and contains("READY-42"))
      and (told(7) | startswith("Exit status 0. The output is long") and contains("[Salsa: ") and contains("109999\n[Salsa: this was only") and contains("/out before you act on it"))' \
      "$W/v.vlog" >/dev/null || fail "what the model heard: $(jq -sc '.[-1].body.messages | map(select(.role == "user").content[0].content[0].text // "" | .[0:400])' "$W/v.vlog")"
    ! grep -q s3cret "$W/v.vlog" || fail "the model was sent the password"
    echo "ok: a terminal run's model answers a program that asks, isn't let type a password the person never gave, and they type it in the same terminal, kept from the model"
    ;;

  steps)
    box_ssh prod
    NEW=$W/agent-new.txt
    # The command prints green in colour: \033 is printf's own escape, on the target.
    CMD="printf '\\033[1;32mgreen\\033[0m\\n'"
    tx "$W/steps.json" say "First the file, then the print." write "$NEW" $'salsa\n' + shell "$CMD" say "Written and printed." "done"
    run_vendor v "$W/steps.json"
    provider claude "$v_PORT"
    start_run box "Write the file and print green" claude
    confirm_nth 1
    confirm_nth 2
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Written and printed."' "it ended done"
    [[ $(cat "$NEW") == salsa ]] || fail "the file wasn't written: $(head -c 200 "$NEW" 2>&1)"
    # Each call is said once, though each was sent again once confirmed; the read that the write
    # makes first (for the file's hash; the file isn't there yet) isn't a step.
    # shellcheck disable=SC2016  # \($p) and \($c) are jq's
    events_have --arg p "$NEW" --arg c "$CMD" '[.[] | select(.kind == "action") | [.detail.tool, .text]]
      == [["session_open", "open box"], ["fs_write", "write \($p) (6 bytes)"], ["shell_run", "run \($c)"]]' "each call said once, and no read"
    events_have 'all(.[]; .detail.tool != "fs_read")' "the read before the write is no step"
    # A confirmation says what is held: the file, and the command.
    # shellcheck disable=SC2016  # \($p) and \($c) are jq's
    events_have --arg p "$NEW" --arg c "$CMD" '[.[] | select(.kind == "confirmation") | .text]
      == ["file.write: \($p) on box", "shell.run: \($c) on box"]' "what is held, in words"
    # A step between a confirmation and its decision's result would be the call said again.
    events_have '[.[] | select(.kind != "usage" and .kind != "model") | .kind]
      == ["started", "action", "session", "action", "confirmation", "decided", "result", "action", "confirmation", "decided", "result", "ended"]' "the steps, in order"
    # The command's output as a person reads it: no escape sequence, and no summary line.
    events_have '[.[] | select(.kind == "result") | [.detail.tool, .detail.ok, .text]]
      == [["fs_write", true, "written"], ["shell_run", true, "exit 0\ngreen"]]' "the results, in words"
    # The model got the output as the target wrote it.
    jq -s -e '.[1].body.messages[2].content | map(.tool_use_id) == ["toolu_0_0", "toolu_0_1"]
      and (.[1].content[0].text | contains("\u001b[1;32mgreen"))' "$W/v.vlog" >/dev/null ||
      fail "the model's results: $(tail -c 1500 "$W/v.vlog")"
    echo "ok: a terminal run's steps: each call once, no read before a write, plain output"
    ;;

  provider-trouble | provider-limit)
    sshd_start
    {
      target_toml box "$SSHD_PORT" "$SSHD_HOSTKEY" | sed '/^$/d'
      printf '\n[limits]\nrun_provider_wait_s = 10\n'
    } >"$W/salsa.toml"
    salsa_start --config "$W/salsa.toml"
    serve_env
    RATE='{"type": "error", "error": {"type": "rate_limit_error", "message": "Number of requests has exceeded your rate limit"}}'
    OVER='{"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}'
    if [[ $MODE == provider-limit ]]; then
      # Rate-limited past [limits] run_provider_wait_s: the run ends failed, saying so. The limit's
      # least is 10 s, so this half is main's (`runs.provider-limit`, deep); the Rust test
      # a_provider_s_passing_trouble_is_asked_again_and_said holds the limit (3 s) before a merge.
      steps=()
      for ((i = 0; i < 20; i++)); do steps+=(answer 429 "$RATE" header retry-after 1); done
      tx "$W/limited.json" "${steps[@]}"
      run_vendor v4 "$W/limited.json"
      provider claude4 "$v4_PORT"
      start_run box "Print X-DONE" claude4
      follow 40
      events_have '.[-1] | .kind == "ended" and .detail.state == "failed"
        and (.text | test("^The provider claude4 still couldn'"'"'t answer after 1[01] s and [0-9]+ tries: it answered 429 \\(rate_limit_error: Number of requests has exceeded your rate limit\\)\\. Salsa stopped asking: a run asks its provider again for at most 10 s \\(\\[limits\\] run_provider_wait_s\\)\\.$"))' "past the limit, it failed and says why"
      n=$(wc -l <"$W/v4.vlog")
      ((n >= 5 && n <= 12)) || fail "the provider was asked $n times within the limit"
      echo "ok: rate-limited past [limits] run_provider_wait_s (10 s), a run fails saying so, after $n asks"
      exit 0
    fi
    run_state() { # STATE: RUN's state is STATE
      page_api GET /runs
      [[ $HTTP_STATUS == 200 ]] && jq -e --arg r "$RUN" --arg s "$1" '.items[] | select(.id == $r) | .state == $s' "$RESP" >/dev/null
    }
    # A 429 with retry-after: 1, then a 529 with none (a pause of 2 s), then the model's turns.
    tx "$W/trouble.json" answer 429 "$RATE" header retry-after 1 answer 529 "$OVER" \
      shell 'printf "X-%s\n" DONE' say Printed. done
    run_vendor v "$W/trouble.json"
    provider claude "$v_PORT"
    start_run box "Print X-DONE" claude
    follow 30 'any(.[]; .kind == "retrying")'
    page_api GET /runs
    want 200 "$(printf '.items[] | select(.id == "%s") | .state == "retrying" and (.since | type) == "string"' "$RUN")" "the run, retrying since its trouble began"
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "Printed."' "it went on, and ended done"
    events_have '[.[] | select(.kind == "retrying")] | length == 2
      and (.[0] | .detail.status == 429 and .detail.tries == 1 and .text == "The provider claude couldn'"'"'t answer: it answered 429 (rate_limit_error: Number of requests has exceeded your rate limit). Salsa asks it again in 1 s.")
      and (.[1] | .detail.status == 529 and .detail.tries == 2 and .text == "The provider claude couldn'"'"'t answer: it answered 529 (overloaded_error: Overloaded). Salsa asks it again in 2 s.")
      and all(.[]; (.detail.next_at | type) == "string" and (.detail.until | type) == "string")' "each pause, a step saying why and when"
    events_have '(map(.kind) | rindex("retrying")) < (map(.detail.tool) | index("shell_run")) and (map(select(.kind == "result")) | length) == 1' "it ran the command after the pauses, once"
    events_have 'any(.[]; .kind == "result" and (.text | contains("X-DONE")))' "the command ran"
    # The same request, whole, three times; then the turn after the command's.
    jq -s -e 'length == 4 and .[0].body == .[1].body and .[1].body == .[2].body and .[3].body != .[2].body' "$W/v.vlog" >/dev/null ||
      fail "the vendor didn't get the same request again: $(jq -c '.n' "$W/v.vlog" | tr '\n' ' ')"
    log_has "the provider couldn't answer" "provider=claude" || fail "the server didn't log the trouble: $(tail -c 800 "$SALSA_STATE/stderr")"

    # A stop while it waits for its provider ends it at once.
    tx "$W/long.json" answer 429 "$RATE" header retry-after 9 say Never. done
    run_vendor v2 "$W/long.json"
    provider claude2 "$v2_PORT"
    start_run box "Print X-DONE" claude2
    follow 30 'any(.[]; .kind == "retrying")'
    wait_for 10 run_state retrying || fail "the run isn't retrying: $(head -c 1500 "$RESP")"
    t0=$(stamp)
    page_api POST "/runs/$RUN/stop"
    ms=$(ms_since "$t0")
    want 200 '.state == "stopped"' "the stop's answer"
    ((ms < 2000)) || fail "the stop of a retrying run took $ms ms"
    follow 5
    events_have '.[-1] | .kind == "ended" and .detail.state == "stopped"' "the end, a stop"
    [[ $(wc -l <"$W/v2.vlog") == 1 ]] || fail "a stopped run asked its provider again: $(jq -c '.n' "$W/v2.vlog" | tr '\n' ' ')"

    # A run that waits for its provider when salsa serve restarts asks again when it resumes: its
    # command ran, so the model hears that it may or may not have, and goes on.
    tx "$W/restart.json" shell 'printf "R-%s\n" ONE' answer 429 "$RATE" header retry-after 9 say "I looked again." done
    run_vendor v3 "$W/restart.json"
    provider claude3 "$v3_PORT"
    start_run box "Print R-ONE" claude3
    follow 30 'any(.[]; .kind == "retrying")'
    salsa_stop || fail "salsa serve didn't stop cleanly with a run retrying"
    SALSA_KEEP_STATE=1 salsa_start --config "$W/salsa.toml"
    serve_env
    follow 60
    events_have '.[-1] | .kind == "ended" and .detail.state == "done" and .text == "I looked again."' "the resumed run ended done"
    events_have 'map(.kind) | index("retrying") < index("resumed")' "it waited, then resumed"
    events_have 'map(select(.kind == "result")) | length == 1' "the command ran once"
    jq -s -e 'length == 3 and (.[2].body.messages[-1].content[0] | .tool_use_id == "toolu_0_0"
      and (.content[0].text | startswith("Not known: Salsa restarted while this turn ran")))' "$W/v3.vlog" >/dev/null ||
      fail "the resumed run didn't ask again: $(head -c 3000 "$W/v3.vlog")"

    # A 401: asking again can't help, so it fails at once.
    tx "$W/denied.json" answer 401 '{"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}'
    run_vendor v5 "$W/denied.json"
    provider claude5 "$v5_PORT"
    start_run box "Print X-DONE" claude5
    follow 30
    events_have '.[-1] | .kind == "ended" and .detail.state == "failed" and .text == "the provider answered 401: invalid x-api-key"' "a 401 fails it, saying so"
    events_have 'all(.[]; .kind != "retrying")' "a 401 isn't asked again"
    # Its RUN says the provider is why, and the summary what it answered.
    events_have '.[-1].detail | .why == "provider" and .provider == "claude5"' "its end names its provider as why"
    page_api GET "/runs/$RUN/events?wait_ms=0"
    want 200 '.run | .ended_reason == "provider" and .summary == "the provider answered 401: invalid x-api-key"' "its RUN says why it failed"
    [[ $(wc -l <"$W/v5.vlog") == 1 ]] || fail "a 401 was asked again: $(jq -c '.n' "$W/v5.vlog" | tr '\n' ' ')"
    echo "ok: a run outlives a 429 and a 529 and ends done, saying it waited; a stop while it waits takes $ms ms; it asks again after a restart; past the limit it fails saying so; a 401 fails at once, its RUN saying why"
    ;;

  sandbox)
    # The runner's own profile, built by its own builder: socket is killed (SIGSYS, 159).
    DEVBIN=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
    python3 -I -c 'import socket, sys; s = socket.socket(); s.bind(("127.0.0.1", 0)); s.listen(); print(s.getsockname()[1]); sys.stdout.flush(); import time; time.sleep(60)' >"$W/listener.port" &
    LISTENER=$!
    RUN_VENDORS+=("$LISTENER")
    wait_for 10 test -s "$W/listener.port" || fail "no listener"
    for op in "connect 127.0.0.1:$(cat "$W/listener.port")" "socket inet"; do
      rc=0
      # shellcheck disable=SC2086  # the op and its argument
      "$DEVBIN" sandbox agent-run $op >"$W/probe.out" 2>"$W/probe.err" || rc=$?
      [[ $rc == 159 ]] || fail "salsa-dev sandbox agent-run $op exited $rc, want 159 (SIGSYS): $(cat "$W/probe.out" "$W/probe.err" | head -c 600)"
    done
    "$DEVBIN" sandbox agent-run --describe >"$W/describe.json" || fail "salsa-dev sandbox agent-run --describe failed"
    jq -e '.process == "agent-run" and (.description | contains("process agent-run"))' "$W/describe.json" >/dev/null ||
      fail "the runner's profile: $(head -c 600 "$W/describe.json")"
    echo "ok: the runner's sandbox kills socket and connect: it reaches nothing but the edge"
    ;;

  *) fail "no mode $MODE" ;;
esac

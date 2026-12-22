#!/usr/bin/env bash
# Gate 12: attachments, black-box with `salsa-dev ticket connect` in --dev.
# - On an open ticket's connection: an Open of another target, or a Join, is ticket_mismatch,
#   and the ticket's Open then opens; a second Open while the session is open is session_limit;
#   after Close, ticket_used.
# - A refused Open (dev-ssh-badpin's host key) uses up its connection: the next Open is
#   ticket_used.
# - A join ticket joins its own session only, as a viewer.
# - A resume ticket from another key gets unknown_viewer. From the slot's key it resumes, as
#   controller, after a ticket_mismatch for another viewer id.
set -euo pipefail
source "$REPO_ROOT/checks/12-tickets-and-pop/lib.sh"
trap login_cleanup EXIT

results() { # NAME RESULTS_JSON [MORE JQ]
  jqf "$1" ".welcome == true and ([.attach[].result] == $2)${3:+ and $3}"
}

dev_mode

# An open ticket's connection makes one attachment: its own.
ticket_for o1 "$K1" --target dev-ssh
connect order "$K1" --attach open:hello --attach join:s-000000000000000000000000 --attach open:dev-ssh \
  --attach open:dev-ssh --attach close --attach open:dev-ssh
results order '["ticket_mismatch", "ticket_mismatch", "opened", "session_limit", "closed", "ticket_used"]'

# A refused Open uses up its connection.
ticket_for o2 "$K1" --target dev-ssh-badpin
connect badpin "$K1" --attach open:dev-ssh-badpin --attach open:dev-ssh-badpin
results badpin '["host_key_mismatch", "ticket_used"]'

# Two sessions opened with K1. Their connections leave, and their slots linger for a resume.
ticket_for s1 "$K1" --target dev-ssh
connect open1 "$K1" --attach open:dev-ssh
results open1 '["opened"]' '.attach[0].role == "controller"'
S1=$(jq -r '.attach[0].session_id' "$W/open1.json")
V1=$(jq -r '.attach[0].viewer_id' "$W/open1.json")
ticket_for s2 "$K1" --target dev-ssh
connect open2 "$K1" --attach open:dev-ssh
results open2 '["opened"]'
S2=$(jq -r '.attach[0].session_id' "$W/open2.json")
[[ $S1 != "$S2" ]] || fail "the two sessions have one id, $S1"

# A join ticket for S1 joins S1 only, as a viewer.
ticket_for j1 "$K2" --join "$S1"
connect join "$K2" --attach "join:$S2" --attach "join:$S1"
results join '["ticket_mismatch", "joined"]' ".attach[1].session_id == \"$S1\" and .attach[1].role == \"viewer\""

# A resume of S1's controller slot needs the key that made it.
ticket_for r3 "$K3" --resume "$S1" --viewer "$V1"
connect resume-other-key "$K3" --attach "resume:$S1:$V1"
results resume-other-key '["unknown_viewer"]'
ticket_for r1 "$K1" --resume "$S1" --viewer "$V1"
connect resume "$K1" --attach "resume:$S1:v-00000000000000000000000000000000" --attach "resume:$S1:$V1" \
  --attach close
results resume '["ticket_mismatch", "resumed", "closed"]' '.attach[1].role == "controller"'
echo "ok: one attachment per ticket; joins and resumes bound to their session, slot and key"

#!/usr/bin/env bash
# Gives an agent a task with curl alone, follows it, answers it, and prints its result.
#
#   SALSA_AGENT_FILE=portal.json bash task.sh desk-1 'Which version of Firefox is installed here?'
#
# `salsa headers` signs each request as the agent file's principal; curl and jq do the rest.
set -euo pipefail
SALSA=$(jq -r .url "$SALSA_AGENT_FILE")
# A certificate of the server's own, if the agent file names one, as a path beside the file.
ca=$(jq -r '.ca_file // empty' "$SALSA_AGENT_FILE")
[[ -z $ca || $ca == /* ]] || ca=$(dirname "$SALSA_AGENT_FILE")/$ca

call() { # METHOD PATH [JSON]: one request of the API; its answer, or its error and a failure: 2 if none came
  local answer
  if answer=$(salsa headers "$1" "$SALSA/api/v1$2" |
    curl -s --fail-with-body ${ca:+--cacert "$ca"} -X "$1" -H @- ${3:+--json "$3"} "$SALSA/api/v1$2"); then
    printf '%s\n' "$answer"
  else
    jq -r '"\(.code): \(.detail)"' <<<"${answer:-$NO_ANSWER}" >&2
    [[ -n $answer ]] && return 1 || return 2
  fi
}
NO_ANSWER="{\"code\": \"unreachable\", \"detail\": \"$SALSA doesn't answer\"}"

# With a key of its own, the start sent again after an answer that never came is the same run.
task=$(jq -n --arg target "$1" --arg task "$2" --arg start_key "task-$(date +%s)-$RANDOM$RANDOM" '{$target, $task, $start_key}')
run=$(call POST /runs "$task") || {
  (($? == 2)) || exit 1
  sleep 2
  run=$(call POST /runs "$task")
}
run=/runs/$(jq -r .id <<<"$run")
after=
while true; do
  # The answer comes as soon as something is new, or after 20 s with nothing.
  news=$(call GET "$run/events?${after:+after=$after&}wait_ms=20000")
  jq -r '.events[] | "  \(.kind): \(.text)"' <<<"$news"
  after=$(jq .after <<<"$news")
  case $(jq -r .run.state <<<"$news") in
    asking)
      jq -r '.run.answer' <<<"$news"
      read -rp '> ' reply
      call POST "$run/messages" "$(jq -n --arg text "$reply" '{$text}')" >/dev/null
      ;;
    waiting)
      read -rp 'Let it? [y/N] ' reply
      [[ $reply == y ]] && decision=confirm || decision=decline
      call POST "$run/confirmations/$(jq -r .run.waiting <<<"$news")" "{\"decision\": \"$decision\"}" >/dev/null
      ;;
    done | failed | stopped | budget | killed)
      # Its last event is `ended`, whose text is the result, or why there is none.
      jq -r '.events[-1].text' <<<"$news"
      jq -r '.run.sessions[] | "recording: \(.recording)"' <<<"$news" >&2
      break
      ;;
  esac
done

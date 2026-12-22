# shellcheck shell=bash
# Helpers for the gate files (checks/*/gate.sh). A gate.sh runs with:
#   GATE_ID (01 for checks/01-ssh-terminal, docs for checks/docs) · GATE_DIR (its directory)
#   GATE_RESULTS · GATE_LOGDIR · GATE_TMP · GATE_RUN_DIR
#   GATE_MODE (only | list) · GATE_STAGE (any | checks | measures) · REPO_ROOT
#   GATE_NAMES (the only check and measure lines to run, space-separated)
#
# `just gate` runs one line at a time (tools/checks/gate-line.sh sets GATE_NAMES to it, and
# GATE_STAGE to `any`). With GATE_MODE=list, a gate.sh runs nothing and prints
# `KIND<TAB>NAME<TAB>TIMEOUT<TAB>USES` for each check, measure and budget line:
# tools/checks/discover.py lists the checks that way. With GATE_LIST=argv as well, each of those
# lines has a fifth column, the command as bash was given it (quoted, on one line), and each metric
# is listed too (`metric<TAB>MEASURE<TAB>0<TAB><TAB>its arguments`): how discover.py tells the line a
# change adds or edits from the one that was there (its "first run").
#
# A gate.sh is a list of the lines below. Each records one result, and a failure never stops
# the rest of the gate.
#
#   check   NAME [--timeout SECONDS] -- CMD [ARG...]     passes when CMD exits 0
#   measure NAME [--timeout SECONDS] -- CMD [ARG...]     CMD prints one JSON object on stdout
#   budget  NAME [--timeout SECONDS] -- CMD [ARG...]     a measure of what doesn't vary from run
#                                                        to run (a bundle's size)
#   metric  MEASURE NAME JQ_PATH OP LIMIT [UNIT [NOTE]]  a number from a measure's JSON;
#                                                        OP is le, lt, ge or gt
#   built                                                gate 00's: the later gates may start
#
# CMD runs from the repo root with stdin closed and must be an executable, so wrap pipelines
# and shell syntax in `bash -c '…'`. The default timeout is 900 s. CMD output goes to
# $GATE_LOGDIR/<id>.<name>.log (a measure's stdout goes to <id>.<name>.json).
#
# The stages `checks` and `measures` split a gate into the lines before its first measure and the
# rest. `just gate` doesn't use them (GATE_STAGE=any): it runs measures one at a time, in a run of
# every check.
#
# A budget is a measure in everything but when it runs. It times nothing and reads only what the
# build left, so it needs no quiet machine: it runs before a merge, as a check does
# (discover.py), and the change that breaks a size limit is the one that is told.

if [[ -z ${GATE_ID:-} || -z ${GATE_RESULTS:-} ]]; then
  echo "a gate.sh is run by just gate (tools/checks/gate-line.sh)" >&2
  exit 2
fi
cd "$REPO_ROOT" || exit 2
_gate_measured=0

# _gate_skip: true when this line belongs to the other stage, or the gate is only being listed.
_gate_skip() {
  [[ ${GATE_MODE:-} == list ]] && return 0
  [[ ${GATE_STAGE:-} == any ]] && return 1
  if ((_gate_measured)); then [[ $GATE_STAGE == checks ]]; else [[ $GATE_STAGE == measures ]]; fi
}

# _gate_unwanted NAME: true when GATE_NAMES names other lines than this one. A metric
# goes with its measure.
_gate_unwanted() { [[ -n ${GATE_NAMES:-} && " $GATE_NAMES " != *" $1 "* ]]; }

# A line's seconds are the machine's (/proc/uptime: gate 00's mono_ms says why), not the wall
# clock's, which is stepped forward over a pause of the VM.
_gate_now() {
  local up
  read -r up _ </proc/uptime
  echo "$up"
}
_gate_since() { awk -v a="$1" -v b="$(_gate_now)" 'BEGIN { printf "%.1f", b - a }'; }

# _gate_record KIND NAME STATUS DURATION LOG VALUE OP LIMIT UNIT MESSAGE NOTE
_gate_record() {
  jq -cn --arg gate "$GATE_ID" --arg kind "$1" --arg name "$2" --arg status "$3" \
    --arg duration "$4" --arg log "$5" --arg value "$6" --arg op "$7" --arg limit "$8" \
    --arg unit "$9" --arg message "${10}" --arg note "${11}" '
    def num: if . == "" then null else (try tonumber catch .) end;
    {phase: $gate, kind: $kind, name: $name, status: $status, duration_s: ($duration | num),
     log: $log, value: ($value | num), op: $op, threshold: ($limit | num), unit: $unit,
     message: $message, note: $note}' >>"$GATE_RESULTS"
}

_gate_print() { # STATUS TEXT
  local mark
  case $1 in pass) mark="✓" ;; fail) mark="✗" ;; *) mark="·" ;; esac
  printf '  %s %s\n' "$mark" "$2"
}

_gate_misuse() { # NAME PROBLEM
  _gate_record check "$1" fail "" "" "" "" "" "" "gate.sh error: $2" ""
  _gate_print fail "$1: gate.sh error: $2"
}

# _gate_run KIND NAME [--timeout S] -- CMD...   (shared by check and measure)
_gate_run() {
  local kind=$1 name=$2 timeout=900
  shift 2
  while [[ $# -gt 0 && $1 != -- ]]; do
    case $1 in
      --timeout) timeout=$2; shift 2 ;;
      *) _gate_misuse "$name" "unknown option $1"; return 0 ;;
    esac
  done
  if [[ ${1:-} != -- || $# -lt 2 ]]; then
    _gate_misuse "$name" "usage: $kind NAME [--timeout SECONDS] -- CMD [ARG...]"
    return 0
  fi
  shift
  local log="$GATE_LOGDIR/$GATE_ID.$name.log" out t0 rc status=pass msg="" dur
  if [[ $kind == measure ]]; then out="$GATE_LOGDIR/$GATE_ID.$name.json"; else out=$log; fi
  t0=$(_gate_now)
  if [[ $kind == measure ]]; then
    timeout --kill-after=10 "$timeout" "$@" >"$out" 2>"$log" </dev/null
  else
    timeout --kill-after=10 "$timeout" "$@" >"$log" 2>&1 </dev/null
  fi
  rc=$?
  if ((rc == 124 || rc == 137)); then
    status=fail msg="timed out after ${timeout} s"
  elif ((rc != 0)); then
    status=fail msg="exit $rc"
  elif [[ $kind == measure ]] && ! jq -e 'type == "object"' "$out" >/dev/null 2>&1; then
    status=fail msg="stdout is not a single JSON object"
  fi
  dur=$(_gate_since "$t0")
  _gate_record "$kind" "$name" "$status" "$dur" "$log" "" "" "" "" "$msg" ""
  _gate_print "$status" "$name (${dur} s)${msg:+: $msg}"
  return 0
}

# _gate_list KIND NAME [--timeout S] -- CMD…: the line, for GATE_MODE=list. USES names what of a
# check run's setup the line reads, comma-separated, and discover.py gives it the step that makes it:
# - `tests-list` for a line that runs require-rust-tests.sh: the list of the Rust tests (`00.tests.list`);
# - `web-unit` for one that runs require-web-tests.sh, or a gate's web-unit-required.sh, which runs
#   it: the JUnit report of the web unit tests (`00.web.unit.junit`).
_gate_list() {
  [[ ${GATE_MODE:-} == list ]] || return 1
  local timeout=900 uses=() arg
  [[ ${3:-} == --timeout ]] && timeout=$4
  for arg in "$@"; do
    case $arg in
      */require-rust-tests.sh) uses+=(tests-list) ;;
      */require-web-tests.sh | */web-unit-required.sh) uses+=(web-unit) ;;
    esac
  done
  printf '%s\t%s\t%s\t%s' "$1" "$2" "$timeout" "$(IFS=,; echo "${uses[*]}")"
  if [[ ${GATE_LIST:-} == argv ]]; then # what follows `--`: the timeout isn't the command
    shift 2
    while (($#)) && [[ $1 != -- ]]; do shift; done
    (($#)) && shift
    printf '\t%s' "${*@Q}"
  fi
  printf '\n'
}

# _gate_list_metric MEASURE NAME JQ_PATH OP LIMIT…: a metric, for GATE_MODE=list with GATE_LIST=argv.
_gate_list_metric() {
  [[ ${GATE_MODE:-} == list && ${GATE_LIST:-} == argv ]] || return 1
  local measure=${1:-}
  (($#)) && shift
  printf 'metric\t%s\t0\t\t%s\n' "$measure" "${*@Q}"
}

check() { _gate_list check "$@" || _gate_skip || _gate_unwanted "$1" || _gate_run check "$@"; }
measure() {
  _gate_measured=1
  _gate_list measure "$@" || _gate_skip || _gate_unwanted "$1" || _gate_run measure "$@"
}
budget() { _gate_list budget "$@" || _gate_skip || _gate_unwanted "$1" || _gate_run measure "$@"; }
built() { _gate_skip || touch "$GATE_RUN_DIR/built"; }

metric() {
  _gate_list_metric "$@" && return 0
  _gate_skip || _gate_unwanted "$1" && return 0
  if [[ $# -lt 5 ]]; then
    _gate_misuse "${2:-metric}" "usage: metric MEASURE NAME JQ_PATH OP LIMIT [UNIT [NOTE]]"
    return 0
  fi
  local m=$1 name=$2 path=$3 op=$4 limit=$5 unit=${6:-} note=${7:-}
  local file="$GATE_LOGDIR/$GATE_ID.$m.json" value="" status=fail msg=""
  case $op in le | lt | ge | gt) ;; *) _gate_misuse "$name" "OP must be le, lt, ge or gt"; return 0 ;; esac
  if [[ ! -s $file ]]; then
    msg="measure '$m' produced no output"
  else
    value=$(jq -r "$path" "$file" 2>/dev/null)
    if [[ ! $value =~ ^-?[0-9]+(\.[0-9]+)?([eE][-+]?[0-9]+)?$ ]]; then
      msg="no number at $path (got '${value:-nothing}')"
      value=""
    elif awk -v v="$value" -v l="$limit" -v op="$op" 'BEGIN {
      exit !((op == "le" && v <= l) || (op == "lt" && v < l) || (op == "ge" && v >= l) || (op == "gt" && v > l)) }'; then
      status=pass
    else
      msg="$value${unit:+ $unit} is not $op $limit"
    fi
  fi
  _gate_record perf "$name" "$status" "" "$file" "$value" "$op" "$limit" "$unit" "$msg" "$note"
  _gate_print "$status" "$name = ${value:-?}${unit:+ $unit} ($op $limit)${msg:+: $msg}"
  return 0
}

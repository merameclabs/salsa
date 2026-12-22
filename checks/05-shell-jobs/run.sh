#!/usr/bin/env bash
# Gate 05: jobs that run to completion, through `salsa exec`. Exit statuses, output, --json, the
# spool, workdir, env and the prefix, SALSA_JOB, login and shell, closed stdin, the job's own
# session with default signals, and quoting.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env

# The remote exit status; stdout and stderr together, in order, on stdout; nothing on stderr.
cli a exec dev-ssh -- 'echo out; echo err >&2; exit 3'
want_rc a 3
[[ $(cat "$W/a.out") == $'out\nerr' ]] || fail "stdout was: $(cat "$W/a.out")"
[[ ! -s $W/a.err ]] || fail "salsa wrote to stderr: $(cat "$W/a.err")"
cli b exec dev-ssh -- no-such-command-salsa-gate
want_rc b 127

# --json: exactly the job result and its ref. (screen is null outside a screen view.)
cli c exec --json dev-ssh -- 'printf abc'
want_rc c 0
jq -e '(keys == ["exit_code", "head", "job", "next_offset", "offset", "omitted", "ref", "screen", "status", "tail", "timed_out", "withheld"])
  and (.job | test("^j-[0-9a-f]{24}$")) and .ref == ("dev-ssh:" + .job) and .status == "exited"
  and .exit_code == 0 and .timed_out == false and .offset == 0 and .next_offset == 3
  and .head == "abc" and .tail == "" and .omitted == null and .screen == null and .withheld == []' "$W/c.out" >/dev/null ||
  fail "the --json result is $(cat "$W/c.out")"

# The spool on the target: out, then exit with the status and a newline, in a 0700 directory.
J=$(jq -r .job "$W/c.out")
[[ $(stat -c %a "$SPOOL/$J") == 700 ]] || fail "$SPOOL/$J has mode $(stat -c %a "$SPOOL/$J")"
[[ $(cat "$SPOOL/$J/out") == abc ]] || fail "the spool's out is $(cat "$SPOOL/$J/out")"
[[ $(
  cat "$SPOOL/$J/exit"
  echo .
) == $'0\n.' ]] || fail "the spool's exit is $(od -c "$SPOOL/$J/exit")"
cli d exec --json dev-ssh -- 'exit 9'
[[ $(cat "$SPOOL/$(jq -r .job "$W/d.out")/exit") == 9 ]] || fail "exit 9 wasn't recorded"

# workdir: the home by default, absolute, relative to the home, and one that doesn't exist.
[[ $("$SALSA_BIN" exec dev-ssh -- pwd) == "$TARGET_HOME" ]] || fail "the default workdir isn't the home"
[[ $("$SALSA_BIN" exec --workdir /tmp dev-ssh -- pwd) == /tmp ]] || fail "--workdir /tmp"
mkdir -p "$TARGET_HOME/sub dir"
[[ $("$SALSA_BIN" exec --workdir 'sub dir' dev-ssh -- pwd) == "$TARGET_HOME/sub dir" ]] ||
  fail "a relative workdir isn't relative to the home"
cli e exec --workdir /nonexistent-salsa-gate dev-ssh -- 'echo ran'
[[ $RC != 0 ]] && grep -q nonexistent-salsa-gate "$W/e.out" && ! grep -q ran "$W/e.out" ||
  fail "a missing workdir: exit $RC, output $(cat "$W/e.out")"

# env, the non-interactive prefix (which env overrides), and SALSA_JOB (which it doesn't).
[[ $("$SALSA_BIN" exec --env FOO=bar --env 'BAZ=a b=c' dev-ssh -- 'echo "$FOO|$BAZ"') == 'bar|a b=c' ]] ||
  fail "env values didn't arrive"
got=$("$SALSA_BIN" exec dev-ssh -- \
  'echo "$TERM $NO_COLOR $PAGER $GIT_PAGER $MANPAGER $SYSTEMD_PAGER $GIT_TERMINAL_PROMPT $DEBIAN_FRONTEND"')
[[ $got == 'dumb 1 cat cat cat cat 0 noninteractive' ]] || fail "the prefix is: $got"
[[ $("$SALSA_BIN" exec --env PAGER=less dev-ssh -- 'echo $PAGER') == less ]] || fail "env doesn't override the prefix"
cli f exec --json --env SALSA_JOB=x dev-ssh -- 'printf %s "$SALSA_JOB"'
[[ $(jq -r .head "$W/f.out") == "$(jq -r .job "$W/f.out")" ]] || fail "SALSA_JOB isn't the job id: $(cat "$W/f.out")"

# login and shell: the argv the wrapper runs, and the profile a login shell reads.
argv='tr "\0" "\n" </proc/$$/cmdline | head -n 3; true'
[[ $("$SALSA_BIN" exec dev-ssh -- "$argv" | head -n 3) == $'/bin/sh\n-l\n-c' ]] || fail "the default isn't /bin/sh -l -c"
[[ $("$SALSA_BIN" exec --no-login dev-ssh -- "$argv" | head -n 2) == $'/bin/sh\n-c' ]] || fail "--no-login isn't /bin/sh -c"
bash=$(command -v bash)
[[ $("$SALSA_BIN" exec --shell "$bash" dev-ssh -- "$argv" | head -n 3) == "$bash"$'\n-l\n-c' ]] ||
  fail "--shell $bash isn't used"
printf 'export SALSA_GATE_LOGIN=yes\n' >"$TARGET_HOME/.profile"
[[ $("$SALSA_BIN" exec dev-ssh -- 'echo ${SALSA_GATE_LOGIN:-no}') == yes ]] || fail "a login shell didn't read ~/.profile"
[[ $("$SALSA_BIN" exec --no-login dev-ssh -- 'echo ${SALSA_GATE_LOGIN:-no}') == no ]] || fail "--no-login read ~/.profile"
rm "$TARGET_HOME/.profile"

# stdin is /dev/null: cat ends at once.
cli g exec --yield-ms 5000 dev-ssh -- 'cat; echo "cat ended $?"; readlink /proc/$$/fd/0'
want_rc g 0
[[ $(cat "$W/g.out") == $'cat ended 0\n/dev/null' ]] || fail "stdin isn't /dev/null: $(cat "$W/g.out")"

# The job leads its own session and process group, and starts with INT and QUIT not ignored.
cli h exec --json --yield-ms 0 dev-ssh -- 'sleep 3101'
want_rc h 75
J=$(jq -r .job "$W/h.out")
jq -e '.status == "running" and .exit_code == null' "$W/h.out" >/dev/null || fail "a sleeping job is $(cat "$W/h.out")"
wait_for 5 job_leader "$J" >/dev/null || fail "no process of job $J leads its own session"
L=$(job_leader "$J")
[[ $(stat_field "$L" 3) == "$L" ]] || fail "the job's session leader doesn't lead its process group"
seen=0
for p in $(job_procs "$J"); do
  [[ $(cat "/proc/$p/comm" 2>/dev/null) == sleep ]] || continue
  seen=1
  [[ $(stat_field "$p" 3) == "$L" ]] || fail "the job's sleep isn't in the job's process group"
  ign=$(awk '/^SigIgn:/ { print $2 }' "/proc/$p/status")
  (((16#$ign & 6) == 0)) || fail "the job runs with SIGINT or SIGQUIT ignored (SigIgn $ign)"
done
((seen)) || fail "found no sleep process for job $J"
"$SALSA_BIN" job --signal KILL --yield-ms 3000 "dev-ssh:$J" >/dev/null 2>&1 || true

# Quoting: the command's words, a multi-line command, and values full of shell syntax.
[[ $("$SALSA_BIN" exec dev-ssh -- echo one two) == 'one two' ]] || fail "COMMAND words aren't joined with spaces"
[[ $("$SALSA_BIN" exec dev-ssh -- $'echo one\necho two') == $'one\ntwo' ]] || fail "a multi-line command"
weird=$'it\'s "$HOME" `id` $(id) \\ \t; | & * ~\nnaïve €'
[[ $("$SALSA_BIN" exec --env "W=$weird" dev-ssh -- 'printf %s "$W"') == "$weird" ]] ||
  fail "an env value didn't arrive byte for byte"
[[ $("$SALSA_BIN" exec dev-ssh -- "printf %s 'a\"b\$c\`d'") == 'a"b$c`d' ]] || fail "the command's quoting changed"
mkdir -p "$TARGET_HOME/it's \$dir"
[[ $("$SALSA_BIN" exec --workdir "it's \$dir" dev-ssh -- pwd) == "$TARGET_HOME/it's \$dir" ]] ||
  fail "a workdir with a quote and a dollar"

# A bad request is the CLI's own failure.
cli i exec --env '1BAD=x' dev-ssh -- true
want_rc i 125
grep -q '^salsa: invalid_request: ' "$W/i.err" || fail "a bad env name printed $(cat "$W/i.err")"
echo ok

## Remote machines: use `salsa`

Run every command and touch every file on remote targets with the `salsa` CLI, never with `ssh`
or `scp`. Targets have names, and paths on them are absolute.

### Commands

`salsa exec TARGET -- CMD` runs CMD on TARGET (under `/bin/sh -l -c`) and prints its output.
Quote CMD as one argument when it has pipes or `$`: `salsa exec web1 -- 'ls /var/log | wc -l'`.
The exit status is the command's own, except:
- **75**: still running: run the `salsa job TARGET:JOB --offset N` line stderr prints to wait
  more and read the new output.
- **124**: `--timeout-ms` stopped it.
- **125**: salsa's own error (`salsa: CODE: MESSAGE`), or the job was lost.

`--yield-ms N` waits up to N ms (default 10000) before 75; `--timeout-ms N` stops it after N
ms. Stop a job with `salsa job TARGET:JOB --signal INT`. Long output is cut to its head
and tail; a line in it says how to read the rest.

### Programs that need a terminal

`salsa exec --tty TARGET -- CMD` runs CMD on a terminal and prints its screen. Type with
`salsa job TARGET:JOB --screen --chars TEXT` (Enter is `\r`, Ctrl-C is `\x03`; in bash, `$'…'`),
and look again with `salsa job TARGET:JOB --screen`.

### Files

- `salsa fs read TARGET:/path` prints the file's bytes on stdout and, on stderr,
  `salsa: TARGET:/path: SIZE bytes, sha256 SHA`. Keep SHA: writes need it.
- `salsa fs edit --if-match SHA --old 'OLD' --new 'NEW' TARGET:/path` replaces OLD with NEW.
  OLD must match the file's bytes exactly (whitespace, quotes and line endings included) and
  occur exactly once: add surrounding lines until it is unique, or pass `--replace-all`. stderr prints the new sha256.
- `salsa fs write --if-match SHA TARGET:/path < file` replaces the file with stdin;
  `--if-match absent` creates a new one (failing if the path exists). Its directory must exist.
- On `precondition_failed` (the file changed since you read it, or OLD didn't match once), read
  the file again and redo the change.
- `$(…)` drops trailing newlines: pass multi-line text with `$'line 1\nline 2\n'`, or write a
  local file and use `salsa fs write`.
- Edit config files with `salsa fs edit`, not `sed -i`: it never overwrites another's change.

### Root

- `salsa exec --sudo TARGET -- CMD` runs CMD as root through the target's sudo. Where sudo
  needs a password, add `--sudo-secret-ref NAME`, the secret's name you were given: Salsa
  answers sudo's prompt itself.
- Output then starts with `[salsa sudo …]`: expected.
- Never put a password in a command, an `--env` or a file, and never ask the user for one.
  Without a secret ref, sudo says `sudo: a password is required`: ask for a secret ref, or for
  a NOPASSWD rule.
- Secrets in output show as `*`s.
- `salsa fs` works as the target's account, not root: for root-owned files use
  `salsa exec --sudo`.

### Refusals

- `salsa: policy_denied: …` (exit 125): Salsa's policy refused the action, or it needs a
  person's confirmation, which `salsa exec` can't ask for. Don't retry or work around it: tell
  the user what you tried and the message.
- `salsa: agent_killed: …` (exit 125) means a person stopped you: stop, and tell the user.
- `salsa: rate_limited: …` (exit 125): wait the seconds it says, then go on.

## Desktops (MCP)

`session_open` on a vnc or rdp target returns the screen. `act` in its coordinates returns the
new screen once it settles (`settled=false`: it timed out). `observe` with `if_changed_since`
(the last `frame`) skips an unchanged screen; a `region` zooms, in pixels `act` doesn't take.
Pass `step` or `call_id`. `stale_observation`: the screen under your act changed since you
looked (if confirmed, since held); nothing ran: look, then act (it asks again). Your
model's safety checks go in `model_safety`: the user confirms; `acknowledged` returns them.
`stopped` says why it ended early, on a new page say: look, send the rest. `invalid_request`
and `out_of_bounds` ran nothing. If a person takes over or pauses, calls fail with
`control_revoked` or `paused`; `wait_event` (the handle alone) returns `lease_returned` and a
new step.

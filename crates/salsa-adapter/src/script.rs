//! The target side of shell jobs: the POSIX `sh` scripts an agent session sends to `/bin/sh -s`.
//!
//! The command string of every exec request is exactly `/bin/sh -s`; the script goes on the
//! channel's stdin, and user content (`cmd`, `env`, `workdir`, `shell`, `chars`) enters it only as
//! single-quoted strings ([`sh_quote`]), or as a `printf` format for `chars`. Job ids are checked
//! with [`salsa_ipc::valid_job_id`] before they reach a script.
//!
//! **The spool** is `$HOME/.salsa/jobs/<job>/` (mode 0700, parents created 0700):
//! - `out`: stdout and stderr, together, in order (appended);
//! - `exit`: the shell's `$?` and a newline, written last, by a rename;
//! - `run`: the wrapper; `wrapper`, `pid` (the job's process group) and `holder` (the stdin FIFO's
//!   holder): pids; `started` and `ended`: `date +%s`; `timedout`: the timeout fired; `in`: the
//!   stdin FIFO;
//! - for a tty job: `tty`, `<cols> <rows>` and a newline, which marks it as
//!   one (rewritten by [`resize`]); `inner`, the script that runs on the terminal; and `pts`, the
//!   terminal's device. `in` always exists, and `out` holds exactly what the terminal's output
//!   side carried;
//! - for a sudo job: `sudo`, empty, which marks it as one. With a secret,
//!   `in` exists, for the secret only.
//!
//! **Control lines** go to the script's stderr, each `salsa:<word> …`; output bytes go to its
//! stdout. A status report is
//! `salsa:<word> <size> <stdin 0|1> <timed out 0|1> <tty COLSxROWS|-> <status> [<exit>]`
//! ([`parse_report`]).
//!
//! **The launcher** ([`launch`]) creates the spool, writes the wrapper, starts the cleanup in the
//! background, streams `out` with `tail -f` in the background, and runs the wrapper under
//! `setsid` in the *foreground* (F1: an async list would start the job with SIGINT and SIGQUIT
//! ignored). When the wrapper ends it stops `tail` and reports the final size (F2: `tail` can stop
//! short, so the adapter reads the rest by offset).
//!
//! **The wrapper** ([`wrapper`]) runs in its own session, detached from the channel. It starts the
//! stdin holder and the timeout watchdog, changes directory, exports the environment, and runs
//! the command through `setsid` in the foreground, so the command's pid is its process group and
//! its session. It records `exit` when the command ends; a stopped command is still running.
//!
//! **A sudo job's wrapper** runs `SUDO -n -- /bin/sh -c SCRIPT salsa-sudo …`, or with a secret
//! `SUDO -S -p PROMPT -- …` with stdin from `in`, in the place of the shell ([`SudoLine`]). sudo
//! resets the environment, so SCRIPT (as root) closes stdin and exports the prefix, `env` and
//! `SALSA_JOB` again, from separate quoted words, then execs the shell. [`answer`] writes the
//! secret into `in` and closes it.
//!
//! **A tty job's wrapper** runs util-linux `script` instead, from the spool
//! directory, with the stdin FIFO as its input. `script` creates the terminal and runs its `-c`
//! string with the account's `$SHELL`, so that string is only `exec /bin/sh ./inner`, which
//! every shell parses the same way. `inner` records its pid (the terminal's session leader and
//! foreground process group), sets the size, changes directory, exports the environment and
//! becomes the command.

use std::fmt::Write as _;

use salsa_ipc::{JobSignal, JobStatus, RunJob, TtySize, valid_env_name, valid_job_id};

/// The spool, relative to `$HOME`.
pub const SPOOL: &str = ".salsa/jobs";

/// The tools the scripts use. A missing one fails the job's start, naming it.
pub const TOOLS: [&str; 13] = [
    "setsid", "tail", "mkfifo", "kill", "cat", "head", "wc", "date", "sleep", "mkdir", "mv", "rm",
    "grep",
];

/// The tools tty jobs need as well (util-linux `script`, with `-q`, `-e`, `-f` and `-c`).
pub const TTY_TOOLS: [&str; 2] = ["script", "stty"];

/// The variables a tty job starts with, before `env` and `SALSA_JOB`: it is interactive on purpose.
pub const TTY_PREFIX: [(&str, &str); 1] = [("TERM", "xterm-256color")];

/// The variables every other job starts with, before `env` (which overrides them) and
/// `SALSA_JOB`.
pub const PREFIX: [(&str, &str); 8] = [
    ("TERM", "dumb"),
    ("NO_COLOR", "1"),
    ("PAGER", "cat"),
    ("GIT_PAGER", "cat"),
    ("MANPAGER", "cat"),
    ("SYSTEMD_PAGER", "cat"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("DEBIAN_FRONTEND", "noninteractive"),
];

/// How long a write to a job's stdin may wait for the job to read it.
pub const WRITE_TIMEOUT_S: u32 = 30;

/// How a sudo job's wrapper calls sudo: the target's `sudo_path`, and the prompt (with a secret
/// ref) or none (`sudo -n`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SudoLine {
    pub path: String,
    pub prompt: Option<String>,
}

impl SudoLine {
    /// The prompt for `nonce`: `[salsa sudo NONCE]` and a newline.
    pub fn prompt(nonce: &str) -> String {
        format!("[salsa sudo {nonce}]\n")
    }
}

/// What runs after sudo, as root: stdin from /dev/null, then each `NAME=VALUE` word up to `--`
/// exported, then the command.
pub const AFTER_SUDO: &str =
    r#"exec </dev/null; while [ "$1" != -- ]; do export "$1"; shift; done; shift; exec "$@""#;

/// Quotes `s` as one POSIX shell word: `'…'`, with each `'` written as `'\''`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The `printf` format that writes exactly `text`: `%` and `\` escaped, and ASCII control
/// characters (NUL included) as octal escapes. Single-quote it.
pub fn printf_format(text: &str) -> String {
    let mut f = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        match c {
            '%' => f.push_str("%%"),
            '\\' => f.push_str("\\\\"),
            '\0'..='\x1f' | '\x7f' => {
                let _ = write!(f, "\\{:03o}", c as u32);
            }
            _ => f.push(c),
        }
    }
    f
}

/// `alive DIR ID`: whether the job's wrapper still runs, and is the job's (its pid wasn't reused).
const ALIVE: &str = r#"alive() {
  p=$(cat "$1/wrapper" 2>/dev/null) && kill -0 "$p" 2>/dev/null || return 1
  [ -r "/proc/$p/cmdline" ] || return 0
  grep -qF "$2" "/proc/$p/cmdline" 2>/dev/null
}
"#;

/// `group_ok PID`: whether a `pid` read from the spool is a decimal integer above 1 with no leading
/// zero, so a tampered spool never aims `kill -- -PID` at a group below 2.
const GROUP_OK: &str = r#"group_ok() {
  case $1 in ''|0*|*[!0-9]*) return 1 ;; esac
  [ ${#1} -le 9 ] && [ "$1" -gt 1 ]
}
"#;

/// Shell functions and variables every script starts with: `J`, `D` (the spool directory),
/// `alive DIR ID` (the job's wrapper still runs) and `report WORD` (a status report).
fn prelude(job: &str) -> String {
    debug_assert!(valid_job_id(job));
    format!(
        r#"J={job}
D="$HOME/{SPOOL}/$J"
{ALIVE}report() {{
  if [ -e "$D/exit" ]; then s="exited $(cat "$D/exit")"
  elif alive "$D" "$J"; then s=running
  elif [ -e "$D/exit" ]; then s="exited $(cat "$D/exit")"
  else s=lost
  fi
  n=$(wc -c <"$D/out")
  i=0; [ -p "$D/in" ] && i=1
  t=0; [ -e "$D/timedout" ] && t=1
  y=-; [ -e "$D/tty" ] && {{ read -r c r <"$D/tty"; y="${{c}}x${{r}}"; }}
  echo "salsa:$1 $((n)) $i $t $y $s" >&2
}}
"#
    )
}

/// Starts job `job` and streams its output from offset 0 until it ends. A sudo job (`sudo`) runs
/// through the target's sudo.
pub fn launch(job: &str, run: &RunJob, ttl_s: u64, sudo: Option<&SudoLine>) -> String {
    let mut s = prelude(job);
    let mut tools = TOOLS.to_vec();
    if run.tty.is_some() {
        tools.extend(TTY_TOOLS);
    }
    let tools = tools.join(" ");
    let _ = write!(
        s,
        r#"for t in {tools}; do
  command -v "$t" >/dev/null 2>&1 || {{ echo "salsa:error the target has no $t, which salsa jobs need" >&2; exit 0; }}
done
if [ ! -d "$HOME" ] || [ ! -w "$HOME" ]; then echo "salsa:error \$HOME ($HOME) isn't a writable directory" >&2; exit 0; fi
{sudo_check}for d in "$HOME/.salsa" "$HOME/{SPOOL}"; do
  [ -d "$d" ] || mkdir -m 700 "$d" 2>/dev/null || [ -d "$d" ] || {{ echo "salsa:error can't create $d" >&2; exit 0; }}
done
mkdir -m 700 "$D" && cd "$D" || {{ echo "salsa:error can't create $D" >&2; exit 0; }}
date +%s >started
: >out
printf '%s\n' {wrapper} >run
"#,
        wrapper = sh_quote(&wrapper(job, run, sudo)),
        sudo_check = match sudo {
            Some(line) => format!(
                "[ -f {p} ] && [ -x {p} ] || {{ echo \"salsa:error the target's sudo_path, $(printf '%s' {p}), isn't an executable file\" >&2; exit 0; }}\n",
                p = sh_quote(&line.path)
            ),
            None => String::new(),
        },
    );
    if sudo.is_some() {
        s.push_str(": >sudo\n");
    }
    if let Some(size) = run.tty {
        let _ = write!(
            s,
            "printf '%s\\n' {inner} >inner\nprintf '%s %s\\n' {cols} {rows} >tty\n",
            inner = sh_quote(&inner(job, run, size)),
            cols = size.cols,
            rows = size.rows,
        );
    }
    if fifo(run, sudo) {
        s.push_str("mkfifo in || { echo \"salsa:error can't create the stdin FIFO $D/in\" >&2; exit 0; }\n");
    }
    let _ = write!(
        s,
        r#"(
{cleanup}) </dev/null >/dev/null 2>&1 &
tail -c +1 -f out 2>/dev/null &
T=$!
echo salsa:started >&2
setsid /bin/sh "$D/run" </dev/null >>out 2>&1
kill "$T" 2>/dev/null
wait "$T" 2>/dev/null
report end
"#,
        cleanup = cleanup_body(ttl_s),
    );
    s
}

/// The wrapper: the file `run` in the spool, run as `setsid /bin/sh …/run`.
fn wrapper(job: &str, run: &RunJob, sudo: Option<&SudoLine>) -> String {
    let mut s = format!(
        r#"J={job}
D="$HOME/{SPOOL}/$J"
echo $$ >"$D/wrapper"
finish() {{
"#
    );
    let fifo = fifo(run, sudo);
    if fifo {
        s.push_str("  kill \"$H\" 2>/dev/null\n");
    }
    if run.timeout_ms.is_some() {
        s.push_str("  kill \"$W\" 2>/dev/null\n");
    }
    s.push_str(
        r#"  date +%s >"$D/ended"
  echo "$1" >"$D/exit.tmp" && mv -f "$D/exit.tmp" "$D/exit"
  exit 0
}
"#,
    );
    if fifo {
        s.push_str(
            "sleep 2147483647 <>\"$D/in\" >/dev/null 2>&1 &\nH=$!\necho \"$H\" >\"$D/holder\"\n",
        );
    }
    if let Some(ms) = run.timeout_ms {
        let secs = ms.div_ceil(1000).max(1);
        let _ = write!(
            s,
            r#"{GROUP_OK}(
  n={secs}
  while [ "$n" -gt 0 ]; do sleep 1; [ -e "$D/exit" ] && exit 0; n=$((n - 1)); done
  p=$(cat "$D/pid" 2>/dev/null) && group_ok "$p" || exit 0
  [ -e "$D/exit" ] && exit 0
  : >"$D/timedout"
  kill -s TERM -- "-$p" 2>/dev/null
  sleep 1; [ -e "$D/exit" ] && exit 0
  sleep 1; [ -e "$D/exit" ] && exit 0
  kill -s KILL -- "-$p" 2>/dev/null
) </dev/null >/dev/null 2>&1 &
W=$!
"#
        );
    }
    if run.tty.is_some() {
        // `script`'s own complaints stay out of `out`, which holds only the terminal's output.
        s.push_str(
            r#"cd "$D" || finish $?
{ script -qefc 'exec /bin/sh ./inner' /dev/null <"$D/in" 2>/dev/null; } 2>/dev/null
finish $?
"#,
        );
        return s;
    }
    // A sudo job's shell runs through sudo, which keeps the working directory; the environment
    // is exported again after it, by `AFTER_SUDO`.
    let (via, stdin) = match sudo {
        Some(line) => {
            enter_dir(&mut s, run, "finish $?");
            let mut words = String::new();
            for (name, value) in PREFIX.iter().copied().chain(env_exports(run)) {
                let _ = write!(words, " {}", sh_quote(&format!("{name}={value}")));
            }
            let (sudo_args, stdin) = match &line.prompt {
                Some(prompt) => (format!("-S -p {} --", sh_quote(prompt)), "\"$D/in\""),
                None => ("-n --".to_owned(), "/dev/null"),
            };
            let via = format!(
                "{sudo} {sudo_args} /bin/sh -c {after} salsa-sudo{words} \"SALSA_JOB=$J\" -- ",
                sudo = sh_quote(&line.path),
                after = sh_quote(AFTER_SUDO),
            );
            (via, stdin)
        }
        None => {
            enter(&mut s, &PREFIX, run, "finish $?");
            let stdin = if run.stdin { "\"$D/in\"" } else { "/dev/null" };
            (String::new(), stdin)
        }
    };
    // The intermediate sh records its pid (the job's process group), then becomes the shell.
    // The command's stderr is `out`; the wrapper's own is /dev/null meanwhile, so its report
    // of a command a signal ended ("Terminated …") stays out of the output. The command takes `out`
    // as its stderr itself: dash makes a command's redirections its own until the command ends,
    // so with a `2>&1` here its report went to `out`.
    let _ = write!(
        s,
        r#"{{ setsid /bin/sh -c 'exec 2>&1; echo $$ >"$1/pid"; shift; exec "$@"' salsa-job "$D" {via}{shell} -c {cmd} <{stdin}; }} 2>/dev/null
finish $?
"#,
        shell = shell(run),
        cmd = sh_quote(&run.cmd),
    );
    s
}

/// Whether the job has a stdin FIFO: a tty job always does, and a sudo job with a
/// secret does, for the secret.
fn fifo(run: &RunJob, sudo: Option<&SudoLine>) -> bool {
    run.stdin || run.tty.is_some() || sudo.is_some_and(|l| l.prompt.is_some())
}

/// Changes to `$HOME`, then to `workdir`, running `fail` if either fails.
fn enter_dir(s: &mut String, run: &RunJob, fail: &str) {
    let _ = writeln!(s, "cd \"$HOME\" || {fail}");
    if let Some(dir) = run.workdir.as_deref().filter(|d| !d.is_empty()) {
        let _ = writeln!(s, "cd -- {} || {fail}", sh_quote(dir));
    }
}

/// `env`: the variables a job exports after its prefix and before `SALSA_JOB`. The edge checked
/// the names; they are checked again, since they become shell syntax.
fn env_exports(run: &RunJob) -> impl Iterator<Item = (&str, &str)> {
    run.env
        .iter()
        .filter(|(name, _)| valid_env_name(name))
        .map(|(n, v)| (n.as_str(), v.as_str()))
}

/// Changes to `$HOME`, then to `workdir`, running `fail` if either fails; then exports `prefix`,
/// `env` and `SALSA_JOB` (`$J`).
fn enter(s: &mut String, prefix: &[(&str, &str)], run: &RunJob, fail: &str) {
    enter_dir(s, run, fail);
    s.push_str("export");
    for (name, value) in prefix {
        let _ = write!(s, " {name}={value}");
    }
    s.push('\n');
    for (name, value) in env_exports(run) {
        let _ = writeln!(s, "export {name}={}", sh_quote(value));
    }
    s.push_str("export SALSA_JOB=\"$J\"\n");
}

/// The job's shell, quoted, with ` -l` for a login shell.
fn shell(run: &RunJob) -> String {
    let shell = sh_quote(run.shell.as_deref().unwrap_or("/bin/sh"));
    if run.login { shell + " -l" } else { shell }
}

/// A tty job's `inner`: run on the terminal as `/bin/sh ./inner` from the spool directory, as
/// the terminal's session leader. It records its pid and its terminal's device, sets the size,
/// and becomes the command.
fn inner(job: &str, run: &RunJob, size: TtySize) -> String {
    let mut s = format!(
        r#"J={job}
echo $$ >pid
t=$(tty 2>/dev/null) && printf '%s\n' "$t" >pts
stty rows {rows} cols {cols} 2>/dev/null
"#,
        rows = size.rows,
        cols = size.cols,
    );
    enter(&mut s, &TTY_PREFIX, run, "exit $?");
    let _ = writeln!(
        s,
        "exec {shell} -c {cmd}",
        shell = shell(run),
        cmd = sh_quote(&run.cmd),
    );
    s
}

/// Streams an existing job's output from `offset` until it ends: a job this adapter didn't start,
/// or no longer streams. It notices the end within 1 s.
pub fn attach(job: &str, offset: u64) -> String {
    let mut s = prelude(job);
    let _ = write!(
        s,
        r#"cd "$D" 2>/dev/null || {{ echo salsa:notfound >&2; exit 0; }}
tail -c +{from} -f out 2>/dev/null &
T=$!
echo salsa:started >&2
while [ ! -e exit ] && alive "$D" "$J"; do sleep 0.2 2>/dev/null || sleep 1; done
kill "$T" 2>/dev/null
wait "$T" 2>/dev/null
report end
"#,
        from = offset.saturating_add(1),
    );
    s
}

/// A watch session's command: one line of POSIX `sh`, as `/bin/sh -c '…'`,
/// in which the job id, checked, is the only variable content. In the job's spool (or it exits 1
/// with a message, as when its `tty` file is missing), it puts its terminal in raw mode without
/// echo, copies what the terminal reads into `in` (opened read-write, so the open never blocks;
/// the copy's stdin given explicitly, as an asynchronous command's would be `/dev/null`), and
/// writes `out` from its first byte, following it until the session ends.
pub fn watch(job: &str) -> String {
    assert!(valid_job_id(job), "a watch's job id is checked first");
    format!(
        r#"/bin/sh -c 'cd "$HOME/{SPOOL}/{job}" 2>/dev/null && [ -f tty ] || {{ echo "salsa: tty job {job} is gone" >&2; exit 1; }}; stty raw -echo; exec 3<&0; cat <&3 1<>in & exec tail -c +1 -f out'"#
    )
}

/// Resizes a running tty job's terminal to `size`: `stty -F` on its device
/// (`pts`, or the session leader's stdin for a job started before it was recorded), so the kernel
/// sends the job SIGWINCH, then its `tty` file, by a rename. A device that isn't a `/dev/pts/N`
/// is the leader's stdin instead, so a spool written by hand aims it at no other terminal. It
/// answers `salsa:notfound` or `salsa:notty`, or reports the job's status (`salsa:status …`),
/// whose size is the new one once the terminal took it.
pub fn resize(job: &str, size: TtySize) -> String {
    let mut s = prelude(job);
    let _ = write!(
        s,
        r#"{GROUP_OK}[ -d "$D" ] || {{ echo salsa:notfound >&2; exit 0; }}
[ -e "$D/tty" ] || {{ echo salsa:notty >&2; exit 0; }}
if [ ! -e "$D/exit" ] && alive "$D" "$J"; then
  p=$(cat "$D/pts" 2>/dev/null)
  case $p in /dev/pts/[0-9]*) ;; *) l=$(cat "$D/pid" 2>/dev/null) && group_ok "$l" && p=/proc/$l/fd/0 || p= ;; esac
  [ -n "$p" ] && stty -F "$p" rows {rows} cols {cols} 2>/dev/null \
    && printf '%s %s\n' {cols} {rows} >"$D/tty.new" && mv -f "$D/tty.new" "$D/tty"
fi
report status
"#,
        rows = size.rows,
        cols = size.cols,
    );
    s
}

/// What a `shell_write` does on the target before it waits.
#[derive(Debug, Clone, Copy, Default)]
pub struct Actions<'a> {
    /// The window's offset, checked against the output's size before anything happens.
    pub offset: u64,
    pub chars: &'a str,
    pub eof: bool,
    pub signal: Option<JobSignal>,
    /// A screen view: refused (`salsa:notty`) for a job without a tty, before anything happens.
    pub screen: bool,
}

/// Checks the offset, writes `chars`, closes stdin if `eof`, sends `signal` to the process group
/// while the job runs, then reports the job's status (`salsa:status …`). It answers
/// `salsa:notfound`, `salsa:oob`, `salsa:notty` (a screen view of a job without a tty),
/// `salsa:noeof` (`eof` to a tty job), `salsa:nostdin` or `salsa:ended` instead when those apply,
/// and then does nothing.
pub fn write(job: &str, a: &Actions<'_>) -> String {
    let mut s = prelude(job);
    let _ = write!(
        s,
        r#"[ -d "$D" ] || {{ echo salsa:notfound >&2; exit 0; }}
n=$(wc -c <"$D/out")
[ {offset} -le $((n)) ] || {{ echo "salsa:oob $((n))" >&2; exit 0; }}
"#,
        offset = a.offset,
    );
    if a.screen {
        s.push_str("[ -e \"$D/tty\" ] || { echo salsa:notty >&2; exit 0; }\n");
    }
    if a.eof {
        // F7: a terminal never passes end-of-file on from `script`'s input.
        s.push_str("[ -e \"$D/tty\" ] && { echo salsa:noeof >&2; exit 0; }\n");
    }
    if !a.chars.is_empty() || a.eof {
        s.push_str(
            r#"[ -e "$D/sudo" ] && { echo salsa:sudo >&2; exit 0; }
[ -p "$D/in" ] || { echo salsa:nostdin >&2; exit 0; }
if [ -e "$D/exit" ] || ! alive "$D" "$J"; then echo salsa:ended >&2; exit 0; fi
"#,
        );
    }
    if !a.chars.is_empty() {
        // Opened read-write, a FIFO never blocks the open; the write waits while the pipe is
        // full, for at most WRITE_TIMEOUT_S.
        let _ = write!(
            s,
            r#"printf {format} 1<>"$D/in" &
w=$!
(
  i=0
  while kill -0 "$w" 2>/dev/null; do
    [ "$i" -ge {WRITE_TIMEOUT_S} ] && {{ kill "$w"; exit 0; }}
    sleep 1; i=$((i + 1))
  done
) </dev/null >/dev/null 2>&1 &
wait "$w" || {{ echo "salsa:error the job didn't read its stdin within {WRITE_TIMEOUT_S} s" >&2; exit 0; }}
"#,
            format = sh_quote(&printf_format(a.chars)),
        );
    }
    if a.eof {
        s.push_str("h=$(cat \"$D/holder\" 2>/dev/null) && kill \"$h\" 2>/dev/null\n");
    }
    if let Some(signal) = a.signal {
        let _ = write!(
            s,
            r#"{GROUP_OK}if [ ! -e "$D/exit" ] && alive "$D" "$J"; then
  p=$(cat "$D/pid" 2>/dev/null) && group_ok "$p" && kill -s {sig} -- "-$p" 2>/dev/null
fi
"#,
            sig = signal.as_str(),
        );
    }
    s.push_str("report status\n");
    s
}

/// Answers a sudo job's prompt: writes `secret` and a newline into the
/// job's FIFO with the shell's `printf` builtin, so the secret is in no process's arguments or
/// environment and in no file, then kills the FIFO's holder, which closes it. Prints nothing. The
/// script is zeroized when dropped.
pub fn answer(job: &str, secret: &str) -> zeroize::Zeroizing<String> {
    debug_assert!(valid_job_id(job));
    // Room for the whole script up front, so that no reallocation leaves a copy behind.
    let mut s = zeroize::Zeroizing::new(String::with_capacity(256 + 4 * secret.len()));
    let _ = write!(
        s,
        "D=\"$HOME/{SPOOL}/{job}\"\n[ -p \"$D/in\" ] || exit 0\nprintf '%s\\n' '"
    );
    // sh_quote, in place.
    for c in secret.chars() {
        match c {
            '\'' => s.push_str(r"'\''"),
            c => s.push(c),
        }
    }
    s.push_str(
        "' 1<>\"$D/in\" 2>/dev/null\nh=$(cat \"$D/holder\" 2>/dev/null) && kill \"$h\" 2>/dev/null\nexit 0\n",
    );
    s
}

/// Writes the output bytes of each range `[from, to)` on stdout, in order. The ranges must lie
/// within the output.
pub fn read(job: &str, ranges: &[(u64, u64)]) -> String {
    let mut s = prelude(job);
    s.push_str("cd \"$D\" 2>/dev/null || { echo salsa:notfound >&2; exit 0; }\n");
    for &(from, to) in ranges {
        let _ = writeln!(s, "tail -c +{} out | head -c {}", from + 1, to - from);
    }
    s
}

/// How long the kill script waits for a running job's `pid`, launched a moment ago.
pub const KILL_START_WAIT_MS: u32 = 500;

/// Stops the jobs `jobs`, each id checked with [`valid_job_id`] (others are
/// left out). A job is running when its spool has no `exit` and its wrapper is alive, as
/// [`write`]'s signal decides it; one with no `pid` yet is waited for, at most
/// [`KILL_START_WAIT_MS`] in all. Its `pid` must be a decimal integer above 1, with no leading
/// zero, or the job is skipped, so a tampered spool never aims the kill at a group below 2. Every
/// running job's process group gets TERM (`salsa:stopped JOB`); any that still has a process
/// `grace_ms` later gets KILL (`salsa:forced JOB`). It ends with `salsa:killed`.
///
/// It naps 50 ms at a time with `sleep 0.05`, or whole seconds on a `sleep` without fractions.
pub fn kill(jobs: &[String], grace_ms: u32) -> String {
    let ids: Vec<&str> = jobs
        .iter()
        .map(String::as_str)
        .filter(|j| valid_job_id(j))
        .collect();
    format!(
        r#"{ALIVE}{GROUP_OK}w=0
nap() {{
  if [ -z "$whole" ] && sleep 0.05 2>/dev/null; then w=$((w + 50)); else whole=1; sleep 1; w=$((w + 1000)); fi
}}
G=
for J in {ids}; do
  D="$HOME/{SPOOL}/$J"
  [ -d "$D" ] || continue
  g=
  while :; do
    [ -e "$D/exit" ] && break
    if [ -e "$D/wrapper" ]; then
      alive "$D" "$J" || break
      g=$(cat "$D/pid" 2>/dev/null)
      [ -n "$g" ] && break
    fi
    [ "$w" -ge {wait} ] && break
    nap
  done
  group_ok "$g" || continue
  [ -e "$D/exit" ] && continue
  alive "$D" "$J" || continue
  kill -s TERM -- "-$g" 2>/dev/null || continue
  echo "salsa:stopped $J" >&2
  G="$G $J:$g"
done
w=0
while [ -n "$G" ] && [ "$w" -lt {grace} ]; do
  left=
  for x in $G; do kill -s 0 -- "-${{x#*:}}" 2>/dev/null && {{ left=1; break; }}; done
  [ -n "$left" ] || break
  nap
done
for x in $G; do
  if kill -s 0 -- "-${{x#*:}}" 2>/dev/null; then
    kill -s KILL -- "-${{x#*:}}" 2>/dev/null
    echo "salsa:forced ${{x%%:*}}" >&2
  fi
done
echo salsa:killed >&2
"#,
        ids = ids.join(" "),
        wait = KILL_START_WAIT_MS,
        grace = grace_ms,
    )
}

/// Removes the spool directories of jobs whose `exit` is older than `ttl_s` seconds, and of lost
/// jobs (no `exit`, no wrapper) that started more than `ttl_s` ago. A standalone script, for
/// tests; [`launch`] runs the same in the background.
///
/// Every job's start looks at every job the target keeps, a day's by default, so what it does for
/// one that stays is the shell's own (`read`, `[`) and starts no process: with a `cat` for each,
/// a few thousand kept jobs made each command take seconds of the target's CPU, and commands
/// that came faster than that piled up. For the same reason it looks once a minute at most (or
/// once a `ttl_s`, when that is shorter), whatever the commands' pace: `cleaned` in the spool says
/// when it last began. Two may still overlap (commands started in the same second, or a look
/// longer than a minute), which harms nothing: each only removes old jobs.
pub fn cleanup(ttl_s: u64) -> String {
    let mut s = prelude("j-000000000000000000000000");
    s.push_str(&cleanup_body(ttl_s));
    s
}

fn cleanup_body(ttl_s: u64) -> String {
    let id_glob = format!("j-{}", "[0-9a-f]".repeat(24));
    format!(
        r#"now=$(date +%s)
c=; read -r c 2>/dev/null <"$HOME/{SPOOL}/cleaned"
case $c in ''|*[!0-9]*) c=0 ;; esac
[ "$c" -gt "$now" ] || [ $((now - c)) -ge {every} ] || exit 0
echo "$now" >"$HOME/{SPOOL}/cleaned"
for d in "$HOME/{SPOOL}"/j-*; do
  [ -d "$d" ] || continue
  id=${{d##*/}}
  case $id in {id_glob}) ;; *) continue ;; esac
  if [ -e "$d/exit" ]; then
    e=; read -r e 2>/dev/null <"$d/ended"
    case $e in ''|*[!0-9]*) continue ;; esac
    [ $((now - e)) -gt {ttl_s} ] || continue
  else
    b=; read -r b 2>/dev/null <"$d/started"
    case $b in ''|*[!0-9]*) continue ;; esac
    [ $((now - b)) -gt {ttl_s} ] || continue
    alive "$d" "$id" && continue
    [ -e "$d/exit" ] && continue
  fi
  rm -rf "$d"
done
"#,
        every = ttl_s.min(60),
    )
}

/// A status report: `salsa:<word> <size> <stdin> <timed out> <status> [<exit>]`, after the word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    /// The size of `out`.
    pub size: u64,
    /// The job has a stdin FIFO.
    pub stdin: bool,
    pub timed_out: bool,
    /// A tty job's size (its `tty` file).
    pub tty: Option<TtySize>,
    pub status: JobStatus,
    pub exit_code: Option<i32>,
}

/// Parses `COLSxROWS`, or `-` for no tty.
fn parse_tty(field: &str) -> Option<Option<TtySize>> {
    if field == "-" {
        return Some(None);
    }
    let (cols, rows) = field.split_once('x')?;
    Some(Some(TtySize {
        cols: cols.parse().ok()?,
        rows: rows.parse().ok()?,
    }))
}

/// Parses the fields of a report line after `salsa:<word> `.
pub fn parse_report(fields: &str) -> Option<Report> {
    let mut f = fields.split_ascii_whitespace();
    let size = f.next()?.parse().ok()?;
    let stdin = f.next()? == "1";
    let timed_out = f.next()? == "1";
    let tty = parse_tty(f.next()?)?;
    let (status, exit_code) = match f.next()? {
        "running" => (JobStatus::Running, None),
        "lost" => (JobStatus::Lost, None),
        "exited" => (JobStatus::Exited, Some(f.next()?.parse().ok()?)),
        _ => return None,
    };
    Some(Report {
        size,
        stdin,
        timed_out: timed_out && status == JobStatus::Exited,
        tty,
        status,
        exit_code,
    })
}

/// A control line from a script's stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// The job (or the attached stream) has started.
    Started,
    /// The stream ended with this report.
    End(Report),
    /// The status after a `shell_write`'s actions.
    Status(Report),
    NotFound,
    /// The offset is past the output's end, which is this size.
    OutOfBounds(u64),
    NoStdin,
    /// A screen view of a job without a tty.
    NoTty,
    /// `eof` to a tty job.
    NoEof,
    /// `chars` or `eof` to a sudo job.
    Sudo,
    Ended,
    /// The kill script sent TERM to this job's process group.
    Stopped(String),
    /// The kill script sent KILL to this job's process group too.
    Forced(String),
    /// The kill script is done.
    Killed,
    /// A failure, with its message.
    Error(String),
    /// Anything else on stderr: a tool's complaint, kept for error messages.
    Other(String),
}

impl Control {
    pub fn parse(line: &str) -> Self {
        let Some(rest) = line.strip_prefix("salsa:") else {
            return Self::Other(line.to_owned());
        };
        let (word, fields) = rest.split_once(' ').unwrap_or((rest, ""));
        let report = |wrap: fn(Report) -> Self| {
            parse_report(fields).map_or_else(|| Self::Other(line.to_owned()), wrap)
        };
        match word {
            "started" => Self::Started,
            "end" => report(Self::End),
            "status" => report(Self::Status),
            "notfound" => Self::NotFound,
            "oob" => fields
                .trim()
                .parse()
                .map_or_else(|_| Self::Other(line.to_owned()), Self::OutOfBounds),
            "nostdin" => Self::NoStdin,
            "notty" => Self::NoTty,
            "noeof" => Self::NoEof,
            "sudo" => Self::Sudo,
            "ended" => Self::Ended,
            "stopped" if valid_job_id(fields) => Self::Stopped(fields.to_owned()),
            "forced" if valid_job_id(fields) => Self::Forced(fields.to_owned()),
            "killed" => Self::Killed,
            "error" => Self::Error(fields.to_owned()),
            _ => Self::Other(line.to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
        assert_eq!(sh_quote(""), "''");
        assert_eq!(printf_format("a%b\\c'\n\0€"), "a%%b\\\\c'\\012\\000€");
    }

    /// A target's status script reports the output's size, and a stream attaches from it: the
    /// largest it can report is a place to read from all the same (nothing is there).
    #[test]
    fn attach_reads_from_any_offset() {
        let id = salsa_ipc::new_job_id();
        assert!(attach(&id, 0).contains("tail -c +1 -f out"));
        assert!(attach(&id, u64::MAX).contains("tail -c +18446744073709551615 -f out"));
    }

    #[test]
    fn control_lines() {
        assert_eq!(Control::parse("salsa:started"), Control::Started);
        assert_eq!(
            Control::parse("salsa:end 12 0 1 - exited 143"),
            Control::End(Report {
                size: 12,
                stdin: false,
                timed_out: true,
                tty: None,
                status: JobStatus::Exited,
                exit_code: Some(143),
            })
        );
        assert_eq!(
            Control::parse("salsa:status 0 1 1 80x24 running"),
            Control::Status(Report {
                size: 0,
                stdin: true,
                timed_out: false,
                tty: Some(TtySize { cols: 80, rows: 24 }),
                status: JobStatus::Running,
                exit_code: None,
            })
        );
        assert_eq!(Control::parse("salsa:oob 9"), Control::OutOfBounds(9));
        assert_eq!(Control::parse("salsa:notty"), Control::NoTty);
        assert_eq!(Control::parse("salsa:noeof"), Control::NoEof);
        assert_eq!(
            Control::parse("salsa:status 0 1 0 80 running"),
            Control::Other("salsa:status 0 1 0 80 running".into())
        );
        assert_eq!(
            Control::parse("salsa:error no tail"),
            Control::Error("no tail".into())
        );
        assert_eq!(
            Control::parse("salsa:end x"),
            Control::Other("salsa:end x".into())
        );
        assert_eq!(
            Control::parse("mkdir: no"),
            Control::Other("mkdir: no".into())
        );
    }
}

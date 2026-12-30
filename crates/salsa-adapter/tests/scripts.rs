//! The job scripts (`salsa_adapter::script`), run under a local `/bin/sh -s` with `HOME` set to a
//! temporary directory, as an SSH target runs them. `scripts_run_under_dash` runs them all again
//! under dash, Debian's and Ubuntu's `/bin/sh`.

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use salsa_adapter::script::{self, Control};
use salsa_ipc::{JobSignal, JobStatus, JobView, RunJob, TtySize};

thread_local! {
    /// The shell `spawn` runs scripts under, and a job's wrapper with them: `/bin/sh`, or dash in
    /// `scripts_run_under_dash`.
    static SH: RefCell<PathBuf> = RefCell::new(PathBuf::from("/bin/sh"));
}

/// Starts `script` under `SH -s` in a clean environment, with SIGINT and SIGQUIT at their
/// defaults (as sshd starts a session), and closes its stdin after the script.
fn spawn(home: &Path, script: &str) -> Child {
    spawn_with(home, script, &std::env::var("PATH").unwrap())
}

/// [`spawn`], with `path` as the script's `PATH`.
fn spawn_with(home: &Path, script: &str, path: &str) -> Child {
    let sh = SH.with_borrow(Clone::clone);
    let wrapper = r#"/bin/sh "$D/run""#;
    let script = script.replace(wrapper, &wrapper.replace("/bin/sh", &sh.to_string_lossy()));
    let mut child = Command::new("env")
        .args(["-i", "--default-signal=INT,QUIT"])
        .arg(format!("HOME={}", home.display()))
        .arg(format!("PATH={path}"))
        .arg(sh)
        .arg("-s")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(script.as_bytes()).unwrap();
    drop(stdin);
    child
}

/// Runs `script` to the end: its stdout, and its stderr's lines parsed as control lines.
fn run(home: &Path, script: &str) -> (Vec<u8>, Vec<Control>) {
    let out = spawn(home, script).wait_with_output().unwrap();
    let controls = String::from_utf8_lossy(&out.stderr)
        .lines()
        .map(Control::parse)
        .collect();
    (out.stdout, controls)
}

fn job(cmd: &str) -> RunJob {
    RunJob {
        cmd: cmd.into(),
        workdir: None,
        env: Vec::new(),
        login: false,
        shell: None,
        stdin: false,
        yield_ms: 0,
        timeout_ms: None,
        max_output_tokens: 5000,
        tty: None,
        view: JobView::Stream,
        sudo: None,
    }
}

const ID: &str = "j-0123456789abcdef01234567";

fn spool(home: &Path, id: &str) -> PathBuf {
    home.join(script::SPOOL).join(id)
}

fn end_report(controls: &[Control]) -> script::Report {
    controls
        .iter()
        .find_map(|c| match c {
            Control::End(r) => Some(*r),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no end report in {controls:?}"))
}

#[test]
fn job_script_round_trips_arguments() {
    let home = tempfile::tempdir().unwrap();
    let weird = "it's \"$HOME\" `id` $(id) \\ \\n \t; | & * ~ ' ''\nnaïve € 日本\r!";
    // The shell: /bin/sh, through a symlink whose path is full of shell syntax.
    let odd_dir = home
        .path()
        .join(format!("shell {}", weird.replace('/', "_")));
    std::fs::create_dir(&odd_dir).unwrap();
    let shell = odd_dir.join("sh $x");
    std::os::unix::fs::symlink("/bin/sh", &shell).unwrap();
    // The workdir: relative to the home, with the same characters.
    let workdir = format!("work {}", weird.replace('/', "_"));
    std::fs::create_dir(home.path().join(&workdir)).unwrap();
    // The command records its own argv, its environment's values and its directory. The comment
    // carries the same characters.
    let cmd = format!(
        "cat /proc/$$/cmdline >\"$HOME/argv\"\nprintf %s \"$W1\" >\"$HOME/w1\"\n\
         printf %s \"$W2\" >\"$HOME/w2\"\npwd >\"$HOME/pwd\"\n# {}\nexit 4",
        weird.replace('\n', " ")
    );
    let mut run_job = job(&cmd);
    run_job.env = vec![("W1".into(), weird.into()), ("W2".into(), String::new())];
    run_job.workdir = Some(workdir.clone());
    run_job.shell = Some(shell.to_str().unwrap().into());
    let (out, controls) = run(home.path(), &script::launch(ID, &run_job, 86_400, None));
    assert_eq!(out, b"", "the job wrote nothing to its output");
    assert!(controls.contains(&Control::Started), "{controls:?}");
    let end = end_report(&controls);
    assert_eq!((end.status, end.exit_code), (JobStatus::Exited, Some(4)));

    let argv = std::fs::read(home.path().join("argv")).unwrap();
    let mut want = Vec::new();
    for arg in [shell.as_os_str().as_bytes(), b"-c", cmd.as_bytes()] {
        want.extend_from_slice(arg);
        want.push(0);
    }
    assert_eq!(
        String::from_utf8_lossy(&argv),
        String::from_utf8_lossy(&want),
        "the shell and the command"
    );
    let read = |name: &str| std::fs::read_to_string(home.path().join(name)).unwrap();
    assert_eq!(read("w1"), weird);
    assert_eq!(read("w2"), "");
    assert_eq!(
        read("pwd"),
        format!("{}/{workdir}\n", home.path().display()),
        "the workdir"
    );
    let dir = spool(home.path(), ID);
    assert_eq!(std::fs::read_to_string(dir.join("exit")).unwrap(), "4\n");

    // A login shell gets -l; a workdir that doesn't exist fails the job, with the shell's message.
    let id2 = "j-0123456789abcdef01234568";
    let mut run_job = job("echo ran");
    run_job.login = true;
    run_job.workdir = Some("/nonexistent-'$dir".into());
    let (_, controls) = run(home.path(), &script::launch(id2, &run_job, 86_400, None));
    let end = end_report(&controls);
    assert_eq!(end.status, JobStatus::Exited);
    assert_ne!(end.exit_code, Some(0));
    let out = std::fs::read_to_string(spool(home.path(), id2).join("out")).unwrap();
    assert!(
        out.contains("/nonexistent-'$dir") && !out.lines().any(|l| l == "ran"),
        "{out}"
    );
}

#[test]
fn tty_script_round_trips_arguments() {
    let home = tempfile::tempdir().unwrap();
    let weird = "it's \"$HOME\" `id` $(id) \\ \\n \t; | & * ~ ' ''\nnaïve € 日本\r!";
    let odd_dir = home
        .path()
        .join(format!("shell {}", weird.replace('/', "_")));
    std::fs::create_dir(&odd_dir).unwrap();
    let shell = odd_dir.join("sh $x");
    std::os::unix::fs::symlink("/bin/sh", &shell).unwrap();
    let workdir = format!("work {}", weird.replace('/', "_"));
    std::fs::create_dir(home.path().join(&workdir)).unwrap();
    // The command records its argv, its environment's values, its directory, the terminal's
    // size and type, and that it is on a terminal. The comment carries the same characters.
    let cmd = format!(
        "cat /proc/$$/cmdline >\"$HOME/argv\"\nprintf %s \"$W1\" >\"$HOME/w1\"\n\
         printf %s \"$W2\" >\"$HOME/w2\"\npwd >\"$HOME/pwd\"\nstty size >\"$HOME/size\"\n\
         printf '%s|%s|%s' \"$TERM\" \"${{NO_COLOR-unset}}\" \"$SALSA_JOB\" >\"$HOME/env\"\n\
         [ -t 0 ] && [ -t 1 ] && tty >\"$HOME/tty\"\n# {}\nexit 4",
        weird.replace('\n', " ")
    );
    let mut run_job = job(&cmd);
    run_job.env = vec![("W1".into(), weird.into()), ("W2".into(), String::new())];
    run_job.workdir = Some(workdir.clone());
    run_job.shell = Some(shell.to_str().unwrap().into());
    run_job.tty = Some(TtySize {
        cols: 123,
        rows: 45,
    });
    let (out, controls) = run(home.path(), &script::launch(ID, &run_job, 86_400, None));
    assert!(controls.contains(&Control::Started), "{controls:?}");
    let end = end_report(&controls);
    assert_eq!((end.status, end.exit_code), (JobStatus::Exited, Some(4)));
    assert_eq!(end.tty, run_job.tty);
    assert!(end.stdin, "a tty job always has its input FIFO");

    let argv = std::fs::read(home.path().join("argv")).unwrap();
    let mut want = Vec::new();
    for arg in [shell.as_os_str().as_bytes(), b"-c", cmd.as_bytes()] {
        want.extend_from_slice(arg);
        want.push(0);
    }
    assert_eq!(
        String::from_utf8_lossy(&argv),
        String::from_utf8_lossy(&want),
        "the shell and the command"
    );
    let read = |name: &str| std::fs::read_to_string(home.path().join(name)).unwrap();
    assert_eq!(read("w1"), weird);
    assert_eq!(read("w2"), "");
    assert_eq!(
        read("pwd"),
        format!("{}/{workdir}\n", home.path().display()),
        "the workdir"
    );
    assert_eq!(read("size"), "45 123\n");
    assert_eq!(read("env"), format!("xterm-256color|unset|{ID}"));
    assert!(read("tty").starts_with("/dev/pts/"), "{}", read("tty"));
    let dir = spool(home.path(), ID);
    assert_eq!(std::fs::read_to_string(dir.join("exit")).unwrap(), "4\n");
    assert_eq!(
        std::fs::read_to_string(dir.join("tty")).unwrap(),
        "123 45\n"
    );
    assert!(dir.join("in").exists());
    // The output is only what the terminal carried: the command wrote nothing to it.
    assert_eq!(out, b"");
    assert_eq!(std::fs::read(dir.join("out")).unwrap(), b"");

    // Output passes through the terminal (\n becomes \r\n); eof is refused, before anything
    // happens, and a screen view of a job without a tty is refused.
    let id2 = "j-0123456789abcdef01234568";
    let mut run_job = job("echo one; echo two");
    run_job.tty = Some(TtySize { cols: 80, rows: 24 });
    let (_, controls) = run(home.path(), &script::launch(id2, &run_job, 86_400, None));
    assert_eq!(end_report(&controls).exit_code, Some(0));
    assert_eq!(
        std::fs::read(spool(home.path(), id2).join("out")).unwrap(),
        b"one\r\ntwo\r\n"
    );
    let eof = script::Actions {
        eof: true,
        ..Default::default()
    };
    assert_eq!(
        run(home.path(), &script::write(id2, &eof)).1,
        [Control::NoEof]
    );
    let id3 = "j-0123456789abcdef01234569";
    run(
        home.path(),
        &script::launch(id3, &job("true"), 86_400, None),
    );
    let screen = script::Actions {
        screen: true,
        ..Default::default()
    };
    assert_eq!(
        run(home.path(), &script::write(id3, &screen)).1,
        [Control::NoTty]
    );
}

/// A watched tty job's resize (watching in depth): the resize script sets the job's terminal to
/// the new size, which the job hears as SIGWINCH and `stty size` reads, and its `tty` file, which
/// the status report carries. A `pts` that names no `/dev/pts/N` falls back to the session
/// leader's stdin; an ended job and a job without a terminal change nothing.
#[test]
fn tty_resize_script_resizes_the_job_s_terminal() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let mut run_job = job(
        "trap 'stty size >\"$HOME/winch.new\"; mv \"$HOME/winch.new\" \"$HOME/winch\"' WINCH; \
             echo ready >\"$HOME/ready\"; while :; do sleep 0.05; done",
    );
    run_job.tty = Some(TtySize { cols: 80, rows: 24 });
    let mut launcher = spawn(h, &script::launch(ID, &run_job, 86_400, None));
    wait_for_file(&h.join("ready"));
    let dir = spool(h, ID);
    assert!(
        std::fs::read_to_string(dir.join("pts"))
            .unwrap()
            .starts_with("/dev/pts/"),
        "the job's terminal is recorded"
    );
    let status = |controls: &[Control]| {
        controls
            .iter()
            .find_map(|c| match c {
                Control::Status(r) => Some(*r),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no status in {controls:?}"))
    };
    let size = |cols, rows| TtySize { cols, rows };

    let (_, controls) = run(h, &script::resize(ID, size(132, 43)));
    let r = status(&controls);
    assert_eq!((r.status, r.tty), (JobStatus::Running, Some(size(132, 43))));
    assert_eq!(wait_for_file(&h.join("winch")), "43 132\n");
    assert_eq!(
        std::fs::read_to_string(dir.join("tty")).unwrap(),
        "132 43\n"
    );

    // A `pts` written by hand aims at no other terminal: the leader's stdin is resized instead.
    std::fs::write(
        dir.join("pts"),
        format!("{}\n", h.join("elsewhere").display()),
    )
    .unwrap();
    std::fs::remove_file(h.join("winch")).unwrap();
    let (_, controls) = run(h, &script::resize(ID, size(100, 30)));
    assert_eq!(status(&controls).tty, Some(size(100, 30)));
    assert_eq!(wait_for_file(&h.join("winch")), "30 100\n");
    assert!(!h.join("elsewhere").exists());

    // Ended: the size stays as it was.
    let pid: i32 = std::fs::read_to_string(dir.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    Command::new("kill")
        .args(["-TERM", "--", &format!("-{pid}")])
        .status()
        .unwrap();
    launcher.wait().unwrap();
    let (_, controls) = run(h, &script::resize(ID, size(90, 20)));
    let r = status(&controls);
    assert_eq!((r.status, r.tty), (JobStatus::Exited, Some(size(100, 30))));

    // No terminal, or no such job.
    let id2 = "j-0123456789abcdef01234568";
    run(h, &script::launch(id2, &job("true"), 86_400, None));
    assert_eq!(
        run(h, &script::resize(id2, size(90, 20))).1,
        [Control::NoTty]
    );
    let id3 = "j-0123456789abcdef01234569";
    assert_eq!(
        run(h, &script::resize(id3, size(90, 20))).1,
        [Control::NotFound]
    );
}

/// A job's timeout: the watchdog in its wrapper sends its process group TERM, and the job ends
/// timed out. A watchdog that never fires lets the job run its 8 s. Its output is what the command
/// wrote, on stdout and stderr: not the wrapper's word that a signal ended it.
#[test]
fn job_script_times_out() {
    let home = tempfile::tempdir().unwrap();
    let mut slow = job("echo a; echo b >&2; exec sleep 8");
    slow.timeout_ms = Some(1000);
    let t0 = Instant::now();
    let (_, controls) = run(home.path(), &script::launch(ID, &slow, 86_400, None));
    let r = end_report(&controls);
    assert_eq!(
        (r.status, r.exit_code, r.timed_out),
        (JobStatus::Exited, Some(143), true)
    );
    assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    let out = std::fs::read_to_string(spool(home.path(), ID).join("out")).unwrap();
    assert_eq!(out, "a\nb\n");
}

/// The processes whose process group is `pgid`.
fn group(pgid: i32) -> Vec<i32> {
    let mut pids = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        if stat_field(pid, 3) == Some(pgid) {
            pids.push(pid);
        }
    }
    pids
}

/// Field `n` of `/proc/PID/stat` after the command name: 2 ppid, 3 pgrp, 4 session.
fn stat_field(pid: i32, n: usize) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 2..];
    rest.split(' ').nth(n - 1)?.parse().ok()
}

fn sig_ignored(pid: i32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status.lines().find(|l| l.starts_with("SigIgn:")).unwrap();
    u64::from_str_radix(line.split_whitespace().nth(1).unwrap(), 16).unwrap()
}

fn wait_for_file(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && text.ends_with('\n')
        {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn job_script_starts_with_default_signals() {
    let home = tempfile::tempdir().unwrap();
    let mut child = spawn(
        home.path(),
        &script::launch(ID, &job("sleep 3601; echo after"), 86_400, None),
    );
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    assert_eq!(line, "salsa:started\n");

    let dir = spool(home.path(), ID);
    let pid: i32 = wait_for_file(&dir.join("pid")).trim().parse().unwrap();
    // The job leads its own session and process group, apart from the launcher's.
    assert_eq!(stat_field(pid, 3), Some(pid), "its process group");
    assert_eq!(stat_field(pid, 4), Some(pid), "its session");
    assert_ne!(stat_field(child.id() as i32, 4), Some(pid));
    // Its sleep starts with SIGINT (2) and SIGQUIT (3) not ignored, and so does its shell's
    // SIGINT. (bash ignores SIGQUIT in itself, by design, but never in its children.)
    let deadline = Instant::now() + Duration::from_secs(10);
    let sleep = loop {
        let sleep = group(pid).into_iter().find(|p| {
            std::fs::read_to_string(format!("/proc/{p}/comm")).is_ok_and(|c| c == "sleep\n")
        });
        if let Some(sleep) = sleep {
            break sleep;
        }
        assert!(Instant::now() < deadline, "the job's sleep never started");
        std::thread::sleep(Duration::from_millis(10));
    };
    let ignored = sig_ignored(sleep);
    assert_eq!(
        ignored & 0b110,
        0,
        "sleep ignores SIGINT or SIGQUIT ({ignored:x})"
    );
    let ignored = sig_ignored(pid);
    assert_eq!(
        ignored & 0b10,
        0,
        "the job's shell ignores SIGINT ({ignored:x})"
    );

    // INT to the group ends the job with 130, and the launcher reports it.
    nix::sys::signal::killpg(
        nix::unistd::Pid::from_raw(pid),
        nix::sys::signal::Signal::SIGINT,
    )
    .unwrap();
    let mut rest = String::new();
    stderr.read_to_string(&mut rest).unwrap();
    assert!(child.wait().unwrap().success());
    let end = end_report(&rest.lines().map(Control::parse).collect::<Vec<_>>());
    assert_eq!((end.status, end.exit_code), (JobStatus::Exited, Some(130)));
    assert_eq!(std::fs::read_to_string(dir.join("exit")).unwrap(), "130\n");
    assert!(
        !std::fs::read_to_string(dir.join("out"))
            .unwrap()
            .contains("after")
    );
    assert!(group(pid).is_empty(), "the job's processes are gone");
}

/// The cleanup every job's start runs looks at each finished job the target keeps, which may be
/// thousands: it does so without starting a process for each. Here the only programs are `date`
/// and `rm`, which it runs once, and once for a job it removes.
#[test]
fn job_spool_cleanup_starts_no_process_for_a_kept_job() {
    let home = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let ran = bin.path().join("ran");
    for tool in ["date", "rm"] {
        let real = salsa_devkit::testenv::which(tool).unwrap();
        let file = bin.path().join(tool);
        let text = format!(
            "#!/bin/sh\necho {tool} >>'{}'\nexec '{}' \"$@\"\n",
            ran.display(),
            real.display()
        );
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let make = |n: u32, name: &str, at: u64| {
        let dir = spool(home.path(), &format!("j-{n:024x}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), format!("{at}\n")).unwrap();
        dir
    };
    for n in 0..200 {
        let dir = make(n, "ended", now);
        std::fs::write(dir.join("exit"), "0\n").unwrap();
    }
    let old = make(1000, "ended", now - 100);
    std::fs::write(old.join("exit"), "0\n").unwrap();
    // Lost or running, started within the TTL: kept, whichever it is.
    let new = make(1001, "started", now);

    let path = bin.path().to_str().unwrap();
    let out = spawn_with(home.path(), &script::cleanup(10), path)
        .wait_with_output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), "date\nrm\n");
    assert!(!old.exists() && new.exists());
    let kept = std::fs::read_dir(old.parent().unwrap()).unwrap().count();
    // The 201 kept, and `cleaned`.
    assert_eq!(kept, 202);

    // Again within the TTL (a minute, for a longer one): it looks at no job.
    let late = make(1002, "ended", now - 100);
    std::fs::write(late.join("exit"), "0\n").unwrap();
    let again = || {
        let out = spawn_with(home.path(), &script::cleanup(10), path)
            .wait_with_output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    };
    let cleaned = old.with_file_name("cleaned");
    again();
    assert!(late.exists());
    // After it, and when the clock was set back since: it does.
    for at in [now - 10, now + 1000] {
        std::fs::create_dir_all(&late).unwrap();
        std::fs::write(late.join("ended"), format!("{}\n", now - 100)).unwrap();
        std::fs::write(late.join("exit"), "0\n").unwrap();
        std::fs::write(&cleaned, format!("{at}\n")).unwrap();
        again();
        assert!(!late.exists(), "last cleaned at {at}, now {now}");
    }
}

#[test]
fn job_spool_cleanup_rules() {
    let home = tempfile::tempdir().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let ttl = 10;
    let id = |n: u32| format!("j-{n:024x}");
    // A process whose command line holds a job's id stands in for that job's wrapper.
    let wrapper_of = |job: &str| {
        Command::new("sleep")
            // coreutils may be one binary that runs the program its argv[0] names.
            .arg0(format!("/{job}/sleep"))
            .arg("60")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let mut dead = Command::new("true").spawn().unwrap();
    let dead_pid = dead.id();
    dead.wait().unwrap();
    let mut live = Vec::new();

    let make = |job: &str, files: &[(&str, String)]| {
        let dir = spool(home.path(), job);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("out"), "x").unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        dir
    };
    let old = (now - 100).to_string();
    let recent = (now - 2).to_string();
    // Finished past the TTL: removed. Finished within it: kept.
    let finished_old = make(&id(1), &[("exit", "0\n".into()), ("ended", old.clone())]);
    let finished_new = make(&id(2), &[("exit", "0\n".into()), ("ended", recent.clone())]);
    // Lost (no exit, its wrapper gone) and started past the TTL: removed.
    let lost_old = make(
        &id(3),
        &[("started", old.clone()), ("wrapper", dead_pid.to_string())],
    );
    // Running (its wrapper alive) and started long ago: kept.
    let w = wrapper_of(&id(4));
    let running_old = make(
        &id(4),
        &[("started", old.clone()), ("wrapper", w.id().to_string())],
    );
    live.push(w);
    // Lost, but started within the TTL: kept.
    let lost_new = make(
        &id(5),
        &[
            ("started", recent.clone()),
            ("wrapper", dead_pid.to_string()),
        ],
    );
    // Its wrapper's pid now belongs to a process of another job: lost, so removed.
    let w = wrapper_of(&id(99));
    let reused = make(
        &id(6),
        &[("started", old.clone()), ("wrapper", w.id().to_string())],
    );
    live.push(w);
    // Not a job's directory, and a finished job without its end time: both kept.
    let stranger = make(
        "j-not-a-job",
        &[("exit", "0\n".into()), ("ended", old.clone())],
    );
    let no_end = make(&id(7), &[("exit", "0\n".into())]);

    let (_, controls) = run(home.path(), &script::cleanup(ttl));
    assert!(
        controls.iter().all(|c| !matches!(c, Control::Other(_))),
        "{controls:?}"
    );
    for (dir, kept) in [
        (&finished_old, false),
        (&finished_new, true),
        (&lost_old, false),
        (&running_old, true),
        (&lost_new, true),
        (&reused, false),
        (&stranger, true),
        (&no_end, true),
    ] {
        assert_eq!(dir.exists(), kept, "{}", dir.display());
    }
    for mut w in live {
        let _ = w.kill();
        let _ = w.wait();
    }
}

#[test]
fn write_and_read_scripts() {
    let home = tempfile::tempdir().unwrap();
    // A job that reads its stdin: writes arrive in order, and EOF ends it.
    let mut run_job = job("cat; echo done");
    run_job.stdin = true;
    let mut child = spawn(home.path(), &script::launch(ID, &run_job, 86_400, None));
    let dir = spool(home.path(), ID);
    wait_for_file(&dir.join("pid"));
    let status = |controls: &[Control]| {
        controls
            .iter()
            .find_map(|c| match c {
                Control::Status(r) => Some(*r),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no status in {controls:?}"))
    };
    let write = |a: script::Actions<'_>| run(home.path(), &script::write(ID, &a)).1;
    let r = status(&write(script::Actions {
        chars: "x'y\\%s\u{0}z\n",
        ..Default::default()
    }));
    assert_eq!((r.status, r.stdin), (JobStatus::Running, true));
    let r = status(&write(script::Actions {
        chars: "more\n",
        eof: true,
        ..Default::default()
    }));
    assert!(r.stdin);
    assert!(child.wait().unwrap().success());
    assert_eq!(
        std::fs::read(dir.join("out")).unwrap(),
        b"x'y\\%s\0z\nmore\ndone\n"
    );
    // Writes to an ended job, offsets past the end, and unknown jobs are refused.
    assert_eq!(
        write(script::Actions {
            chars: "late",
            ..Default::default()
        }),
        [Control::Ended]
    );
    assert_eq!(
        write(script::Actions {
            offset: 99,
            ..Default::default()
        }),
        [Control::OutOfBounds(19)]
    );
    let r = status(&write(script::Actions::default()));
    assert_eq!(
        (r.status, r.exit_code, r.size),
        (JobStatus::Exited, Some(0), 19)
    );
    let other = "j-0123456789abcdef0123456f";
    assert_eq!(
        run(
            home.path(),
            &script::write(other, &script::Actions::default())
        )
        .1,
        [Control::NotFound]
    );
    // Reads by offset.
    let (bytes, _) = run(home.path(), &script::read(ID, &[(0, 3), (14, 19)]));
    assert_eq!(bytes, b"x'ydone\n");
}

/// A stand-in for sudo: records its arguments (each followed by a NUL) in `$HOME/sudo-argv`; with
/// `-S -p PROMPT` it prints PROMPT on stderr and records the line it reads in `$HOME/sudo-read`;
/// then it resets the environment, as sudo does, and execs the command.
const STAND_IN: &str = r#"#!/bin/sh
printf '%s\0' "$@" >"$HOME/sudo-argv"
if [ "$1" = -S ]; then
  printf '%s' "$3" >&2
  IFS= read -r got || exit 1
  printf '%s' "$got" >"$HOME/sudo-read"
  shift 4
else
  shift 2
fi
exec env -i PATH="$PATH" HOME="$HOME" "$@"
"#;

fn nul_split(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|&b| b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect()
}

#[test]
fn sudo_script_builds_the_command_line() {
    let home = tempfile::tempdir().unwrap();
    let sudo = home.path().join("stand-in sudo");
    std::fs::write(&sudo, STAND_IN).unwrap();
    std::fs::set_permissions(&sudo, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = sudo.to_str().unwrap().to_owned();
    let weird = "it's \"q\" $HOME `id` \\ back\nslash naïve € 日本";
    // The command records its environment, its stdin and its directory.
    let cmd = "env -0 >\"$HOME/cmd-env\"; readlink /proc/$$/fd/0 >\"$HOME/cmd-stdin\"; \
               cat >/dev/null; pwd -P >\"$HOME/cmd-pwd\"; exit 5";
    std::fs::create_dir(home.path().join("work")).unwrap();
    let mut run_job = job(cmd);
    run_job.env = vec![("W1".into(), weird.into()), ("W2".into(), String::new())];
    run_job.workdir = Some("work".into());
    let read = |name: &str| std::fs::read(home.path().join(name)).unwrap();

    // With a secret: -S -p PROMPT, stdin from the FIFO, answered by the answer script.
    let nonce = "0123456789abcdef0123456789abcdef";
    let prompt = script::SudoLine::prompt(nonce);
    assert_eq!(prompt, format!("[salsa sudo {nonce}]\n"));
    let line = script::SudoLine {
        path: path.clone(),
        prompt: Some(prompt.clone()),
    };
    let child = spawn(
        home.path(),
        &script::launch(ID, &run_job, 86_400, Some(&line)),
    );
    let dir = spool(home.path(), ID);
    let started = Instant::now();
    while !std::fs::read(dir.join("out")).is_ok_and(|o| o.ends_with(prompt.as_bytes())) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no prompt in out"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(dir.join("sudo").is_file(), "the spool marks a sudo job");
    // chars and eof are refused for a sudo job.
    for actions in [
        script::Actions {
            chars: "x",
            ..Default::default()
        },
        script::Actions {
            eof: true,
            ..Default::default()
        },
    ] {
        let (_, controls) = run(home.path(), &script::write(ID, &actions));
        assert_eq!(controls, [Control::Sudo]);
    }
    let secret = "s3cr'et \"$x\" `y` \\n €";
    let answer = script::answer(ID, secret);
    // The secret appears only as the quoted argument of printf '%s\n'.
    let quoted = format!("printf '%s\\n' {} 1<>", script::sh_quote(secret));
    assert_eq!(answer.matches(&quoted).count(), 1, "{}", answer.as_str());
    assert!(!answer.replace(&quoted, "").contains("s3cr"));
    let (out, controls) = run(home.path(), &answer);
    assert!(out.is_empty() && controls.is_empty(), "{controls:?}");
    let out = child.wait_with_output().unwrap();
    let controls: Vec<Control> = String::from_utf8_lossy(&out.stderr)
        .lines()
        .map(Control::parse)
        .collect();
    let end = end_report(&controls);
    assert_eq!((end.status, end.exit_code), (JobStatus::Exited, Some(5)));
    assert_eq!(read("sudo-read"), secret.as_bytes(), "sudo read the secret");
    let argv = nul_split(&read("sudo-argv"));
    assert_eq!(argv[..5], ["-S", "-p", prompt.as_str(), "--", "/bin/sh"]);
    assert_eq!(argv[5..8], ["-c", script::AFTER_SUDO, "salsa-sudo"]);
    assert_eq!(
        argv[argv.len() - 4..],
        ["--", "/bin/sh", "-c", cmd],
        "then the shell and the command"
    );
    assert!(
        !argv.iter().any(|a| a.contains("s3cr")),
        "no secret in sudo's arguments"
    );
    // After env -i: the prefix, env and SALSA_JOB, byte for byte; stdin /dev/null; the workdir.
    let env = nul_split(&read("cmd-env"));
    for (name, value) in
        script::PREFIX
            .iter()
            .copied()
            .chain([("W1", weird), ("W2", ""), ("SALSA_JOB", ID)])
    {
        let want = format!("{name}={value}");
        assert!(env.contains(&want), "{want:?} not in {env:?}");
    }
    // HOME and PATH are the test's own, and a random temporary directory in them can hold any
    // letters (a check run's TMPDIR once ended `x7s3crk9`): what is left of each
    // variable without them holds nothing of the secret.
    let (home_s, path_s) = (
        home.path().to_str().unwrap(),
        std::env::var("PATH").unwrap(),
    );
    assert!(
        !env.iter()
            .any(|v| v.replace(home_s, "").replace(&path_s, "").contains("s3cr")),
        "the secret in the job's environment: {env:?}"
    );
    assert_eq!(read("cmd-stdin"), b"/dev/null\n");
    assert_eq!(
        String::from_utf8(read("cmd-pwd")).unwrap(),
        format!(
            "{}/work\n",
            std::fs::canonicalize(home.path()).unwrap().display()
        )
    );
    assert_eq!(
        std::fs::read(dir.join("out")).unwrap(),
        prompt.as_bytes(),
        "the prompt, then nothing"
    );

    // Without a secret: -n, no FIFO, stdin /dev/null all the way.
    let id2 = "j-0123456789abcdef01234568";
    std::fs::remove_file(home.path().join("cmd-env")).unwrap();
    let line = script::SudoLine {
        path: path.clone(),
        prompt: None,
    };
    let (_, controls) = run(
        home.path(),
        &script::launch(id2, &run_job, 86_400, Some(&line)),
    );
    let end = end_report(&controls);
    assert_eq!((end.status, end.exit_code), (JobStatus::Exited, Some(5)));
    let argv = nul_split(&read("sudo-argv"));
    assert_eq!(argv[..4], ["-n", "--", "/bin/sh", "-c"]);
    assert!(!spool(home.path(), id2).join("in").exists(), "no FIFO");
    assert!(spool(home.path(), id2).join("sudo").is_file());
    let env = nul_split(&read("cmd-env"));
    assert!(env.contains(&format!("W1={weird}")) && env.contains(&format!("SALSA_JOB={id2}")));
    assert_eq!(read("cmd-stdin"), b"/dev/null\n");
    // The answer script does nothing for a job without a FIFO.
    let (out, controls) = run(home.path(), &script::answer(id2, secret));
    assert!(out.is_empty() && controls.is_empty());

    // A sudo_path that isn't an executable file fails the start, naming it.
    let id3 = "j-0123456789abcdef01234569";
    let line = script::SudoLine {
        path: "/nonexistent/it's sudo".into(),
        prompt: None,
    };
    let (_, controls) = run(
        home.path(),
        &script::launch(id3, &run_job, 86_400, Some(&line)),
    );
    assert!(
        controls
            .iter()
            .any(|c| matches!(c, Control::Error(m) if m.contains("/nonexistent/it's sudo"))),
        "{controls:?}"
    );
}

/// Whether `pid` runs: it exists and isn't a zombie.
fn live(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.get(s.rfind(')')? + 2..)?.chars().next())
        .is_some_and(|state| state != 'Z')
}

/// Whether process group `pgid` has a live process.
fn group_live(pgid: i32) -> bool {
    group(pgid).into_iter().any(live)
}

/// A stand-in wrapper whose command line names `id`, as `alive` checks it. Its own process group,
/// for `end_wrapper`: the shell forks the sleep, which would outlive it by an hour.
fn fake_wrapper(home: &Path, id: &str) -> Child {
    let dir = spool(home, id);
    std::fs::create_dir_all(&dir).unwrap();
    let child = Command::new("/bin/sh")
        .args(["-c", "sleep 3609; :", id])
        .process_group(0)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::fs::write(dir.join("wrapper"), format!("{}\n", child.id())).unwrap();
    child
}

/// Kills a [`fake_wrapper`]'s group, its sleep with it, and reaps the shell.
fn end_wrapper(mut w: Child) {
    let _ = nix::sys::signal::killpg(
        nix::unistd::Pid::from_raw(w.id() as i32),
        nix::sys::signal::Signal::SIGKILL,
    );
    let _ = w.wait();
}

#[test]
fn kill_script_stops_process_groups() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let plain = "j-00000000000000000000000a";
    let stubborn = "j-00000000000000000000000b";
    let tty = "j-00000000000000000000000c";
    let ended = "j-00000000000000000000000d";
    let late = "j-00000000000000000000000e";
    let missing = "j-00000000000000000000000f";
    let tampered = [
        ("j-000000000000000000000010", "1"),
        ("j-000000000000000000000011", "0"),
        ("j-000000000000000000000012", "-5"),
        ("j-000000000000000000000013", "x"),
        ("j-000000000000000000000014", "01"),
    ];

    // Jobs launched for real: one plain, one that ignores TERM, a tty one; and one that ended.
    let mut tty_job = job("sleep 3603");
    tty_job.tty = Some(TtySize { cols: 80, rows: 24 });
    let mut launchers = Vec::new();
    for (id, run_job) in [
        (plain, job("sleep 3601")),
        (stubborn, job("trap '' TERM; sleep 3602")),
        (tty, tty_job),
    ] {
        launchers.push(spawn(h, &script::launch(id, &run_job, 86_400, None)));
    }
    run(h, &script::launch(ended, &job("true"), 86_400, None));
    assert!(spool(h, ended).join("exit").exists());
    let pid_of = |id: &str| -> i32 {
        wait_for_file(&spool(h, id).join("pid"))
            .trim()
            .parse()
            .unwrap()
    };
    let groups: Vec<i32> = [plain, stubborn, tty].map(pid_of).to_vec();
    // The stubborn job's sleep runs, so it is the TERM it ignores.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !group(groups[1])
        .into_iter()
        .any(|p| std::fs::read_to_string(format!("/proc/{p}/comm")).is_ok_and(|c| c == "sleep\n"))
    {
        assert!(
            Instant::now() < deadline,
            "the stubborn job's sleep never started"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // Tampered spools: a live wrapper, and a pid that isn't a decimal integer above 1.
    let mut wrappers = Vec::new();
    for (id, pid) in tampered {
        wrappers.push(fake_wrapper(h, id));
        std::fs::write(spool(h, id).join("pid"), format!("{pid}\n")).unwrap();
    }
    // A job launched a moment ago: its pid appears 200 ms after the kill starts.
    wrappers.push(fake_wrapper(h, late));
    let late_dir = spool(h, late);
    // This thread reaps it at once, as a job's wrapper does.
    let (late_tx, late_rx) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        let mut child = Command::new("sleep")
            .arg("3604")
            .process_group(0)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::fs::write(late_dir.join("pid"), format!("{}\n", child.id())).unwrap();
        late_tx.send(child.id() as i32).unwrap();
        child.wait().unwrap()
    });

    let mut ids: Vec<String> = [plain, stubborn, tty, ended, missing]
        .into_iter()
        .chain(tampered.map(|(id, _)| id))
        .chain([late])
        .map(str::to_owned)
        .collect();
    // An id that isn't a job's never reaches the script.
    ids.push("j-x; touch \"$HOME/bad\"".into());
    let script = script::kill(&ids, 1000);
    assert!(!script.contains("bad"), "an invalid id reached the script");
    let t0 = Instant::now();
    let (_, controls) = run(h, &script);
    let took = t0.elapsed();
    let late_group = late_rx.recv().unwrap();

    let ids_of = |f: fn(&Control) -> Option<&str>| {
        let mut ids: Vec<&str> = controls.iter().filter_map(f).collect();
        ids.sort_unstable();
        ids
    };
    let stopped = ids_of(|c| match c {
        Control::Stopped(j) => Some(j),
        _ => None,
    });
    let forced = ids_of(|c| match c {
        Control::Forced(j) => Some(j),
        _ => None,
    });
    assert_eq!(stopped, [plain, stubborn, tty, late], "{controls:?}");
    assert_eq!(forced, [stubborn], "{controls:?}");
    assert_eq!(controls.last(), Some(&Control::Killed));
    // TERM, then KILL after the grace to the group that ignored it.
    assert!(
        took >= Duration::from_millis(1000) && took < Duration::from_secs(5),
        "the kill took {took:?}"
    );
    for g in groups.iter().copied().chain([late_group]) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while group_live(g) {
            assert!(
                Instant::now() < deadline,
                "group {g} still has a live process"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(!writer.join().unwrap().success());
    // The launchers report how their jobs ended: TERM, KILL, and the tty job's TERM.
    for (mut launcher, want) in launchers.into_iter().zip([143, 137]) {
        let out = launcher.wait().unwrap();
        assert!(out.success());
        let mut err = String::new();
        launcher
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .unwrap();
        let end = end_report(&err.lines().map(Control::parse).collect::<Vec<_>>());
        assert_eq!((end.status, end.exit_code), (JobStatus::Exited, Some(want)));
    }
    // shell_write's signal skips the tampered spools too.
    for (id, _) in tampered {
        std::fs::write(spool(h, id).join("out"), "").unwrap();
        let term = script::Actions {
            signal: Some(JobSignal::Term),
            ..Default::default()
        };
        run(h, &script::write(id, &term));
    }
    // Nothing signalled the tampered spools' wrappers, nor anything else of this user's.
    for w in wrappers {
        assert!(live(w.id() as i32), "a wrapper was signalled");
        end_wrapper(w);
    }
    assert!(!h.join("bad").exists());

    // No jobs: the script only reports that it is done.
    let (_, controls) = run(h, &script::kill(&[], 1000));
    assert_eq!(controls, [Control::Killed]);
}

/// Every test above again, with the scripts under dash: a target's `/bin/sh` is often dash, which
/// lacks bash's extensions (`kill -0 -- -PGID` is `Illegal number` there). The dev shell has dash.
#[test]
fn scripts_run_under_dash() {
    let dash = salsa_devkit::testenv::which("dash")
        .expect("dash isn't on PATH: run the tests in the dev shell (nix develop)");
    SH.set(dash);
    job_script_round_trips_arguments();
    tty_script_round_trips_arguments();
    tty_resize_script_resizes_the_job_s_terminal();
    job_script_starts_with_default_signals();
    job_script_times_out();
    job_spool_cleanup_rules();
    job_spool_cleanup_starts_no_process_for_a_kept_job();
    write_and_read_scripts();
    sudo_script_builds_the_command_line();
    kill_script_stops_process_groups();
}

//! The clean start: a job is in the store before its wrapper starts, the
//! sessions an unclean shutdown left open are closed, and the spool's leftover
//! temporary files are removed.

use salsa_ipc::{JobRequest, JobResult, JobStatus, JobView, RunJob};

use crate::agent::Cmd;
use crate::api::{ApiError, Code};

fn run_job(cmd: &str) -> RunJob {
    RunJob {
        cmd: cmd.into(),
        workdir: None,
        env: Vec::new(),
        login: false,
        shell: None,
        stdin: false,
        yield_ms: 0,
        timeout_ms: None,
        max_output_tokens: 100,
        tty: None,
        view: JobView::Stream,
        sudo: None,
    }
}

fn exited(job: String) -> JobResult {
    JobResult {
        job,
        status: JobStatus::Exited,
        exit_code: Some(0),
        timed_out: false,
        offset: 0,
        next_offset: 0,
        head: String::new(),
        tail: String::new(),
        omitted: None,
        screen: None,
        withheld: Vec::new(),
    }
}

/// The store holds the job's row, with its owner, target and run, when the adapter is asked to
/// start it, and the adapter starts it under that id; a job the adapter refuses leaves no row.
#[tokio::test]
async fn a_job_is_recorded_before_its_wrapper_starts() {
    let dir = tempfile::tempdir().unwrap();
    let state = crate::desktop_mcp_tests::dev_state(dir.path()).await;
    let (agent, mut adapter) = state.agents.insert_test_agent_with(
        "dev",
        "run-1",
        "dev-ssh",
        crate::random_id::<12>("sh-"),
        None,
        None,
    );
    let row = |job: String| {
        let state = state.clone();
        async move { state.db.run(move |s| s.job_owner(&job)).await.unwrap() }
    };

    // Started: the row is there when the request reaches the adapter.
    let place = state.limits.run(&state.agents, "dev").unwrap();
    let (s, a) = (state.clone(), agent.clone());
    let started =
        tokio::spawn(
            async move { crate::api::start_job(&s, &a, run_job("true"), None, place).await },
        );
    let Some(Cmd::Job {
        request: JobRequest::Run { job, run },
        reply,
        ..
    }) = adapter.recv().await
    else {
        panic!("the adapter got no run");
    };
    assert_eq!(run.cmd, "true");
    assert!(salsa_ipc::valid_job_id(&job), "{job}");
    let owner = row(job.clone())
        .await
        .expect("the job's row before its wrapper starts");
    assert_eq!(
        (
            owner.owner.as_str(),
            owner.target.as_str(),
            owner.run.as_str()
        ),
        ("dev", "dev-ssh", "run-1")
    );
    reply.send(Ok(exited(job.clone()))).unwrap();
    let result = started.await.unwrap().unwrap();
    assert_eq!(result.job, job);
    assert!(row(job).await.is_some(), "a started job keeps its row");

    // Refused: the row goes with the adapter's answer.
    let place = state.limits.run(&state.agents, "dev").unwrap();
    let (s, a) = (state.clone(), agent.clone());
    let refused =
        tokio::spawn(
            async move { crate::api::start_job(&s, &a, run_job("false"), None, place).await },
        );
    let Some(Cmd::Job {
        request: JobRequest::Run { job, .. },
        reply,
        ..
    }) = adapter.recv().await
    else {
        panic!("the adapter got no run");
    };
    assert!(row(job.clone()).await.is_some());
    reply
        .send(Err(ApiError::new(
            Code::TargetUnavailable,
            "the target is gone",
        )))
        .unwrap();
    assert!(refused.await.unwrap().is_err());
    assert!(row(job).await.is_none(), "a refused job left its row");
}

/// Sessions opened and not closed, as a SIGKILL leaves them, get one `session.closed` each with
/// `unclean_shutdown`, their owner as actor and their kind, in the order they opened, before the
/// edge serves; a session that closed gets none, and a second start adds none.
#[tokio::test]
async fn sessions_an_unclean_shutdown_left_open_are_closed_at_start() {
    use salsa_control::audit::Event;
    let dir = tempfile::tempdir().unwrap();
    let opened = |kind: &'static str, handle: Option<&str>| Event::SessionOpened {
        kind,
        target: "dev-ssh".into(),
        ssh_user: "dev".into(),
        handle: handle.map(str::to_owned),
        user: None,
    };
    {
        let mut store = salsa_control::Store::open(&dir.path().join("state")).unwrap();
        let at = salsa_control::store::now() - 60;
        let mut append = |actor: &str, subject: &str, event: Event| {
            store.audit_append(actor, subject, &event, at).unwrap();
        };
        append("u-a", "s-term", opened("terminal", None));
        append("u-b", "s-done", opened("terminal", None));
        append("dev", "s-agent", opened("agent", Some("sh-1")));
        append(
            "u-b",
            "s-done",
            Event::SessionClosed {
                kind: "terminal",
                reason: "exited".into(),
            },
        );
        append("u-c", "s-desk", opened("desktop", None));
    }
    let closes = |entries: &[salsa_control::audit::Entry]| -> Vec<(String, String, String)> {
        entries
            .iter()
            .filter(|e| e.action == "session.closed" && e.detail["reason"] == "unclean_shutdown")
            .map(|e| {
                (
                    e.subject.clone(),
                    e.actor.clone(),
                    e.detail["kind"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let entries = |state: &crate::AppState| {
        let state = state.clone();
        async move { state.db.run(|s| s.audit_entries(0)).await.unwrap() }
    };

    let state = crate::desktop_mcp_tests::dev_state(dir.path()).await;
    let after = entries(&state).await;
    let s = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
    assert_eq!(
        closes(&after),
        [
            s("s-term", "u-a", "terminal"),
            s("s-agent", "dev", "agent"),
            s("s-desk", "u-c", "desktop")
        ]
    );
    // Each session.opened has exactly one session.closed.
    for subject in ["s-term", "s-done", "s-agent", "s-desk"] {
        let count = |action: &str| {
            after
                .iter()
                .filter(|e| e.subject == subject && e.action == action)
                .count()
        };
        assert_eq!(
            (count("session.opened"), count("session.closed")),
            (1, 1),
            "{subject}"
        );
    }
    assert!(
        state
            .db
            .run(|s| s.open_sessions())
            .await
            .unwrap()
            .is_empty()
    );
    let verified = state.db.run(|s| s.audit_verify()).await.unwrap();
    assert!(verified.is_ok(), "{verified:?}");
    drop(state);

    // A second start closes nothing twice.
    let state = crate::desktop_mcp_tests::dev_state(dir.path()).await;
    assert_eq!(entries(&state).await.len(), after.len());
}

/// The edge's start removes the spool's `.ID.rec.tmp` files, headers never renamed into place,
/// and nothing else: recordings, other dot files and directories stay.
#[tokio::test]
async fn the_spool_drops_leftover_temporary_files_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    let spool = crate::recording::prepare_spool(&state_dir).unwrap();
    let file = |name: &str| {
        std::fs::write(spool.join(name), b"x").unwrap();
    };
    file(".r-0123456789abcdef01234567.rec.tmp");
    file(".r-89abcdef0123456789abcdef.rec.tmp");
    file("r-0123456789abcdef01234567.rec");
    file(".other");
    file("note.rec.tmp");
    std::fs::create_dir(spool.join(".dir.rec.tmp")).unwrap();
    let state = crate::desktop_mcp_tests::dev_state(dir.path()).await;
    let mut left: Vec<String> = std::fs::read_dir(&spool)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            ".dir.rec.tmp",
            ".other",
            "note.rec.tmp",
            "r-0123456789abcdef01234567.rec"
        ]
    );
    drop(state);
    // Nothing left to remove.
    assert_eq!(crate::recording::sweep_spool(&spool).unwrap(), 0);
}

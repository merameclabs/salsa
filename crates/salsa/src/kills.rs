//! `salsa agent`: an admin kills and lifts any agent through the kill log
//! in `salsa.db`, and lists the kills in force. A running `salsa serve` reads the log every
//! 100 ms and enforces each row; `kill` and `lift` wait for that, up to `--wait-ms`.
//!
//! Refusals are `salsa agent: MESSAGE` lines with exit 1, as the other admin CLIs'.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use salsa_control::kills::{self, Killed, Lifted, Outcome};
use salsa_control::store::{self, Store};
use serde_json::{Value, json};

use crate::admin::{StateArgs, cli_actor, finish, table};

/// How often `kill` and `lift` read their row while they wait.
const WAIT_POLL: Duration = Duration::from_millis(50);

#[derive(clap::Args, Debug)]
pub struct AgentArgs {
    #[command(subcommand)]
    command: AgentCommand,
}

#[derive(clap::Subcommand, Debug)]
enum AgentCommand {
    /// Kill an agent: its sessions close, its jobs on targets are stopped (TERM, then KILL, by
    /// process group), and its calls are refused with agent_killed until the kill is lifted.
    ///
    /// ID is dev, sp-…, mc-…/for:u-…, ct-…/for:u-…, or a run's ru-…/for:u-… (ru-…/for:sp-… for an
    /// embedder's run: that run alone).
    Kill {
        /// The agent's id: dev, a service principal's sp-…, or an app's, a token's or a run's
        /// (mc-…/for:u-…, ct-…/for:u-…, ru-…/for:u-…).
        id: String,
        /// Why, for the audit and the agent's refusals: at most 200 characters.
        #[arg(long, value_name = "TEXT", default_value = "")]
        reason: String,
        /// How long to wait for a running salsa serve to enforce it, in milliseconds.
        #[arg(long, value_name = "N", default_value_t = 5000,
              value_parser = clap::value_parser!(u64).range(0..=60_000))]
        wait_ms: u64,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Lift an agent's kill: its calls are served again. Nothing it had restarts.
    Lift {
        /// The killed agent's id, as salsa agent killed lists it.
        id: String,
        /// How long to wait for a running salsa serve to apply it, in milliseconds.
        #[arg(long, value_name = "N", default_value_t = 5000,
              value_parser = clap::value_parser!(u64).range(0..=60_000))]
        wait_ms: u64,
        #[command(flatten)]
        state: StateArgs,
    },
    /// List the kills in force, oldest first.
    Killed {
        /// Print JSON: {"killed":[{"agent","kill","at","by","reason","done_at","sessions","jobs",
        /// "unreached"}]}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
}

/// `salsa agent`.
pub fn agent(args: AgentArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("agent", run(args, default))
}

/// `N session(s) closed, M job(s) stopped`, as the page says it, with `; couldn't reach T1, T2`.
fn outcome_line(o: &Outcome) -> String {
    let plural = |n: u64, one: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {one}s")
        }
    };
    let mut line = format!(
        "{} closed, {} stopped",
        plural(o.sessions, "session"),
        plural(o.jobs, "job")
    );
    if !o.unreached.is_empty() {
        line.push_str(&format!("; couldn't reach {}", o.unreached.join(", ")));
    }
    line
}

/// Reads row `seq` every [`WAIT_POLL`] until it has a `done_at`, for up to `wait_ms`.
fn wait_done(store: &Store, seq: i64, wait_ms: u64) -> Result<Option<kills::KillRow>> {
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    loop {
        let row = store
            .kill_row(seq)?
            .ok_or_else(|| anyhow!("the kill log lost row {seq}"))?;
        if row.done_at.is_some() {
            return Ok(Some(row));
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        std::thread::sleep(WAIT_POLL.min(deadline - now));
    }
}

fn run(args: AgentArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    match args.command {
        AgentCommand::Kill {
            id,
            reason,
            wait_ms,
            state,
        } => {
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            store.check_agent(&id)?.map_err(|e| anyhow!(e))?;
            kills::check_reason(&reason).map_err(|e| anyhow!(e))?;
            let row = match store.kill(&id, &cli_actor(), &reason, store::now())? {
                Killed::Already(row) => {
                    return Ok(format!(
                        "{id} was already killed at {} by {}\n",
                        store::rfc3339(row.at),
                        row.by
                    ));
                }
                Killed::New(row) => row,
            };
            Ok(match wait_done(&store, row.seq, wait_ms)? {
                Some(done) => format!(
                    "killed {id}: {}\n",
                    outcome_line(&done.outcome.unwrap_or_default())
                ),
                None => format!("killed {id}; salsa serve will enforce it when it runs\n"),
            })
        }
        AgentCommand::Lift { id, wait_ms, state } => {
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            // A kill in force is liftable even when its agent is gone (a token revoked since).
            if kills::agent_form(&id).is_none() {
                return Err(anyhow!(kills::not_an_agent(&id)));
            }
            match store.lift(&id, &cli_actor(), None, store::now())? {
                Lifted::NotKilled => {
                    store.check_agent(&id)?.map_err(|e| anyhow!(e))?;
                    Err(anyhow!("{id} isn't killed"))
                }
                Lifted::NotTheirs(_) => unreachable!("the CLI lifts any kill"),
                Lifted::Lifted { lift, .. } => {
                    wait_done(&store, lift.seq, wait_ms)?;
                    Ok(format!("lifted {id}\n"))
                }
            }
        }
        AgentCommand::Killed { json, state } => {
            let store = crate::opened::to_read(&state.resolve(default)?)?;
            let rows = store.kills_in_force()?;
            if json {
                let killed: Vec<_> = rows
                    .iter()
                    .map(|r| {
                        let mut kill =
                            serde_json::Map::from_iter([("agent".into(), json!(r.principal))]);
                        if let Value::Object(fields) = r.to_json() {
                            kill.extend(fields);
                        }
                        Value::Object(kill)
                    })
                    .collect();
                return Ok(format!("{}\n", json!({ "killed": killed })));
            }
            let dash = |n: Option<u64>| n.map_or("-".to_owned(), |n| n.to_string());
            let lines: Vec<[String; 6]> = rows
                .iter()
                .map(|r| {
                    [
                        r.principal.clone(),
                        store::rfc3339(r.at),
                        r.by.clone(),
                        dash(r.outcome.as_ref().map(|o| o.sessions)),
                        dash(r.outcome.as_ref().map(|o| o.jobs)),
                        if r.reason.is_empty() {
                            "-".to_owned()
                        } else {
                            r.reason.clone()
                        },
                    ]
                })
                .collect();
            Ok(table(
                ["AGENT", "KILLED_AT", "BY", "SESSIONS", "JOBS", "REASON"],
                &lines,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_lines() {
        let o = |sessions, jobs, unreached: &[&str]| Outcome {
            sessions,
            jobs,
            unreached: unreached.iter().map(|s| (*s).to_owned()).collect(),
        };
        assert_eq!(
            outcome_line(&o(1, 1, &[])),
            "1 session closed, 1 job stopped"
        );
        assert_eq!(
            outcome_line(&o(0, 2, &["a-ssh", "b-ssh"])),
            "0 sessions closed, 2 jobs stopped; couldn't reach a-ssh, b-ssh"
        );
    }
}

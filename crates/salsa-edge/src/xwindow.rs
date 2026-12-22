//! The title of the window an act is in on a desktop's X server:
//! what a desktop act's decision knows as `context.window`. Which window, and how
//! its title is read, is `salsa_xwindow`'s; this is which X server, and how it is reached.
//!
//! - **Which X server:** the one `[x_displays]` names for the target (`config.rs`). `":N"`: a
//!   desktop served from this machine, whose display's socket is `/tmp/.X11-unix/XN`, read here
//!   with no authorization (an X server that wants a cookie refuses, and the title is `""`).
//!   `"SSH_TARGET:N"`: display `:N` of the machine the
//!   SSH target reaches, read there over an agent session ([`crate::xwindow_over`]).
//!   `"SSH_TARGET:windows"`: the Windows desktop of
//!   the SSH target's account, read over the same kind of session from the window reader the
//!   admin installed in that account's session. Any other desktop's title is `""`: neither RFB
//!   nor RDP carries it.
//! - **Bounded:** a read gives up after [`salsa_xwindow::DEADLINE`]. Every failure is `""`,
//!   logged at debug.
//! - **The title** is cut at [`salsa_xwindow::MAX_TITLE`] characters, its control characters
//!   made spaces.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::time::Instant;

use crate::config::Display;

/// A display's socket: `:N`'s is `/tmp/.X11-unix/XN`.
pub(crate) fn socket_path(display: u32) -> PathBuf {
    PathBuf::from(format!("/tmp/.X11-unix/X{display}"))
}

/// The title of the window an act of the desktop session `agent` is in, when `[x_displays]`
/// names its target's display; else `""`. `at` is where the act starts with the pointer, in
/// screen pixels (`Plan::start`): the window there; else the window with the focus.
pub(crate) async fn of_agent(
    state: &crate::AppState,
    agent: &Arc<crate::agent::Agent>,
    at: Option<(u16, u16)>,
) -> String {
    let Some(xd) = state.config.targets.x_displays.get(&agent.target) else {
        return String::new();
    };
    let read = match (&xd.over, xd.display) {
        (None, Display::X(number)) => local(number, at).await,
        (Some(over), display) => {
            state
                .agents
                .readers()
                .title(&state.agents, agent, over, display, at)
                .await
        }
        // `[x_displays]` names a Windows desktop only over an SSH target.
        (None, Display::Windows) => Err("a Windows desktop on Salsa's own machine".to_owned()),
    };
    match read {
        Ok(title) => salsa_xwindow::clean(&title),
        Err(e) => {
            tracing::debug!(
                target = %agent.target,
                x_display = ?xd.display,
                over = xd.over.as_deref().unwrap_or(""),
                error = %e,
                "reading the window's title failed"
            );
            String::new()
        }
    }
}

/// The title of the window at `at` on display `:number` of this machine, or of the window with
/// the focus when `at` is `None`.
pub(crate) async fn local(number: u32, at: Option<(u16, u16)>) -> Result<String, String> {
    let deadline = Instant::now() + salsa_xwindow::DEADLINE;
    let path = socket_path(number);
    let stream = tokio::time::timeout_at(deadline, tokio::net::UnixStream::connect(&path))
        .await
        .map_err(|_| format!("{}: no connection by the deadline", path.display()))?
        .map_err(|e| format!("{}: {e}", path.display()))?;
    salsa_xwindow::title(stream, None, at, deadline).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_display_with_no_socket_is_an_error_at_once() {
        // No X server listens on a display this high.
        let started = std::time::Instant::now();
        assert!(local(65_000, None).await.is_err());
        assert!(local(65_000, Some((1, 1))).await.is_err());
        assert!(started.elapsed() < salsa_xwindow::DEADLINE);
    }
}

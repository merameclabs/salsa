//! Per-host wait caps (`design/agent-surface.md` §5): waits are clamped per
//! host from `clientInfo.name` in `_meta`. `clientInfo` is self-reported, so a cap is a courtesy
//! to the host, never a security decision.
//!
//! - **Built in:** [`BUILT_IN_CAPS`]. `mcp` is the Python `mcp` package's `DEFAULT_CLIENT_INFO`
//!   name, which openai-agents 0.20.0's `MCPServerStdio` sends with a 5 s read timeout: it waits
//!   at most 4 s, so that a wait returns before the SDK gives up on it. Another Python client that
//!   keeps the default name gets shorter waits and continues with `wait_event`.
//! - **Configured:** an `[[mcp.client]]` row (in both modes) with the same name replaces a
//!   built-in cap, tighter or looser, within 1000–25000 ms.
//! - **The bound:** every cap is at most [`MAX_WAIT`], 25 s.

use std::time::Duration;

use super::tools::MAX_WAIT;
use crate::config::McpClient;

/// The built-in caps, by `clientInfo.name`, in milliseconds.
pub(crate) const BUILT_IN_CAPS: [(&str, u64); 1] = [("mcp", 4_000)];

/// The wait cap of a client: its `[[mcp.client]]` row's, else its built-in row's, else
/// [`MAX_WAIT`]. Never above [`MAX_WAIT`].
pub(crate) fn wait_cap(config: &[McpClient], client_name: Option<&str>) -> Duration {
    let Some(name) = client_name else {
        return MAX_WAIT;
    };
    let ms = config
        .iter()
        .find(|c| c.name == name)
        .map(|c| c.max_wait_ms)
        .or_else(|| {
            BUILT_IN_CAPS
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, ms)| *ms)
        });
    ms.map_or(MAX_WAIT, |ms| MAX_WAIT.min(Duration::from_millis(ms)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, max_wait_ms: u64) -> McpClient {
        McpClient {
            name: name.into(),
            max_wait_ms,
        }
    }

    #[test]
    fn the_python_sdks_default_name_waits_at_most_4_seconds() {
        assert_eq!(wait_cap(&[], Some("mcp")), Duration::from_millis(4_000));
        // Exact names only: other clients, and none, get the absolute cap.
        for other in [
            "MCP",
            "mcp ",
            "openai-mcp",
            "claude-code",
            "Visual Studio Code",
            "",
        ] {
            assert_eq!(wait_cap(&[], Some(other)), MAX_WAIT, "{other:?}");
        }
        assert_eq!(wait_cap(&[], None), MAX_WAIT);
        // Another client's row leaves the built-in cap alone.
        assert_eq!(
            wait_cap(&[row("s8-ts-sdk", 3_000)], Some("mcp")),
            Duration::from_millis(4_000)
        );
        // No built-in cap exceeds the absolute one.
        for (name, ms) in BUILT_IN_CAPS {
            assert!(Duration::from_millis(ms) <= MAX_WAIT, "{name}");
        }
    }

    #[test]
    fn an_mcp_client_row_overrides_a_built_in_cap() {
        // Looser and tighter: the row wins either way.
        assert_eq!(
            wait_cap(&[row("mcp", 20_000)], Some("mcp")),
            Duration::from_millis(20_000)
        );
        assert_eq!(
            wait_cap(&[row("mcp", 1_000)], Some("mcp")),
            Duration::from_millis(1_000)
        );
        // A row for a name with no built-in cap, and one above the absolute cap, which config
        // refuses but the bound still holds for.
        assert_eq!(
            wait_cap(&[row("s8-ts-sdk", 3_000)], Some("s8-ts-sdk")),
            Duration::from_millis(3_000)
        );
        assert_eq!(wait_cap(&[row("big", 90_000)], Some("big")), MAX_WAIT);
    }
}

//! Where a new desktop opens (`docs/design/reliability-and-scale.md`, "Several
//! nodes", point 5): on the node its connection reached when that node has room in its frame
//! budget, else on another node up with room, as each node's row says ([`crate::cluster::beat`]
//! writes it as it changes), reached through the relay. The person or agent sees only a session
//! that opened. With no room on any node up, the open is this node's, and refused `at_capacity`
//! (an agent's `rate_limited`): every node is full. A node that is gone is given nothing.
//!
//! The rows are a hint; each node's ledger is the truth. So the open is carried to the nodes with
//! room in turn ([`ranked`]: those seen within [`FRESH`] first, then the most room), each asked to
//! hold a place for it as the carried request arrives ([`PLACE_HEADER`], [`hold`]), before it is
//! authenticated or a ticket spent there. A node that has no place left answers [`NO_ROOM_HEADER`],
//! and one the link can't reach is passed over: the next is tried. So two opens at the same moment,
//! which both read the same row, both open while any node has room, and a node gone silent but not
//! yet gone costs a link's timeout, not the open. The place held is the open's
//! ([`admit`]): nothing between the hold and the open can take it.
//!
//! - **A person's desktop**: the SWP connection whose ticket opens it is carried to that node
//!   ([`crate::relay::swp_node`], [`crate::relay::open_ws_placed`]); its launch offers no
//!   WebTransport then ([`crate::tickets::route`]).
//! - **An agent's**: its `session_open` (MCP or REST) is carried there
//!   ([`crate::relay::open_elsewhere`], [`crate::relay::carry_placed`]).
//! - **An agent run's**: a run on a desktop target is started on that node, which drives it and
//!   holds its desktop ([`crate::relay::carry_api`]); the place held goes to the run's first
//!   desktop.
//!
//! Only a desktop is placed: a terminal takes no place in the frame budget.

use std::cmp::Reverse;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderName, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use salsa_control::nodes::Node;

use crate::AppState;
use crate::budget::{AtCapacity, Ledger, Place};
use crate::config::TargetKind;

/// A carried open's header: the node that placed it asks this one to hold a
/// desktop's place for it as it arrives ([`hold`]). Only a relayed request's is read; a client's
/// own is dropped by the relay ([`crate::relay`]).
pub(crate) const PLACE_HEADER: HeaderName = HeaderName::from_static("salsa-place");

/// The answer's header of a node that had no place to hold ([`hold`]): the placing node tries the
/// next.
pub(crate) const NO_ROOM_HEADER: HeaderName = HeaderName::from_static("salsa-no-room");

/// A node whose row was written this recently is tried before one that wasn't: three beats.
pub(crate) const FRESH: Duration = Duration::from_secs(3 * salsa_control::nodes::BEAT.as_secs());

/// How long a place held for a carried open waits for it ([`hold`]): an open that came over the
/// relay takes it at once, a run's first desktop soon after its start.
const HOLD_FOR: Duration = Duration::from_secs(30);

/// A desktop's place held for an open carried here ([`hold`]), until the open takes it
/// ([`admit`]), the request or connection that holds it ends, or [`HOLD_FOR`] has passed.
#[derive(Clone)]
pub(crate) struct Held(Arc<Mutex<Option<Place>>>);

impl Held {
    fn new(place: Place) -> Self {
        let held = Self(Arc::new(Mutex::new(Some(place))));
        let weak = Arc::downgrade(&held.0);
        tokio::spawn(async move {
            tokio::time::sleep(HOLD_FOR).await;
            if let Some(held) = weak.upgrade() {
                drop(Self(held).take());
            }
        });
        held
    }

    fn take(&self) -> Option<Place> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

tokio::task_local! {
    /// The place held for what the task serves: a carried open, the connection it carried, or a
    /// run started by one.
    static HELD: Option<Held>;
}

/// `f`, with `held` as the place its desktop open takes ([`admit`]). The future itself, wrapped
/// once: an open's future is large, and a debug build's stack holds a copy of it for each async
/// layer it passes through.
pub(crate) fn with_held<F: std::future::Future>(
    held: Option<Held>,
    f: F,
) -> tokio::task::futures::TaskLocalFuture<Option<Held>, F> {
    HELD.scope(held, f)
}

/// The place held for what the task serves, if any: for an open or a run started by a carried
/// open, which takes it to a task of its own.
pub(crate) fn held_now() -> Option<Held> {
    HELD.try_with(Clone::clone).ok().flatten()
}

/// A place for a desktop session about to spawn: the one held for the open this task serves, when
/// a node placed it here; else the ledger's ([`Ledger::admit`]).
pub(crate) fn admit(budget: &Arc<Ledger>, principal: &str) -> Result<Place, AtCapacity> {
    if let Some(place) = HELD
        .try_with(|held| held.as_ref().and_then(Held::take))
        .ok()
        .flatten()
    {
        tracing::info!(
            principal,
            "a desktop placed here takes the place held for it"
        );
        return Ok(place);
    }
    budget.admit(principal)
}

/// The edge's layer for a carried open: a relayed request with
/// [`PLACE_HEADER`] holds a desktop's place before any route sees it, for the open it carries,
/// which takes it ([`admit`]); with none left it is answered 503 with [`NO_ROOM_HEADER`], before
/// its credentials are checked or its ticket spent, and the placing node tries the next.
pub(crate) async fn hold(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    if !(crate::relay::relayed(headers) && headers.contains_key(PLACE_HEADER)) {
        return next.run(request).await;
    }
    // A drained node holds no place; the placing node tries the next.
    let admitted = if state.trust.draining() {
        Err("this node is drained: it takes no new session".to_owned())
    } else {
        state
            .budget
            .admit("an open another node placed here")
            .map_err(|refused| refused.message())
    };
    match admitted {
        Ok(place) => {
            let held = Held::new(place);
            request.extensions_mut().insert(held.clone());
            HELD.scope(Some(held), next.run(request)).await
        }
        Err(reason) => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(NO_ROOM_HEADER, "1")],
            axum::Json(serde_json::json!({"error": "at_capacity", "reason": reason})),
        )
            .into_response(),
    }
}

/// Whether `answer` is a node's that had no place to hold for a carried open ([`hold`]).
pub(crate) fn no_room(answer: &axum::http::HeaderMap) -> bool {
    answer.contains_key(NO_ROOM_HEADER)
}

/// Whether this node has room for one more desktop: none while it is drained.
pub(crate) fn room_here(state: &AppState) -> bool {
    state.budget.room().0 > 0 && !state.trust.draining()
}

/// Where a new session on `target` opens when it isn't this node:
/// a desktop this node has no room for, on the nodes with room, in turn
/// ([`desktop_nodes`]); anything else (a terminal, or a desktop no node has room for) that reaches
/// a drained node, on the node serving that was seen last. None: it is this node's, as when no
/// node serves at all (the last one was drained with `--last`).
pub(crate) async fn carry_open(state: &AppState, target: &str) -> Option<crate::relay::Carry> {
    let nodes = desktop_nodes(state, target).await;
    if !nodes.is_empty() {
        return Some(crate::relay::Carry::Place(nodes));
    }
    if !state.trust.draining() {
        return None;
    }
    let node = serving_node(state).await?;
    tracing::info!(%node, target, "this node is drained: a new session opens on another");
    Some(crate::relay::Carry::To(node))
}

/// Whether the store has no node but this one: nothing an SWP connection's `Hello` names is
/// then another node's, and none is carried. A store that can't be read says nothing: false.
pub(crate) async fn alone(state: &AppState) -> bool {
    let me = state.identity.name.clone();
    state
        .db
        .run(move |s| Ok(s.nodes()?.iter().all(|n| n.name == me)))
        .await
        .unwrap_or(false)
}

/// The node other than this one that serves and was seen last, if any.
pub(crate) async fn serving_node(state: &AppState) -> Option<String> {
    let me = state.identity.name.clone();
    let nodes = state
        .db
        .run(|s| s.nodes())
        .await
        .inspect_err(|e| tracing::warn!("reading the nodes that serve: {e:#}"))
        .ok()?;
    serving(&nodes, &me).first().map(|n| n.name.clone())
}

/// The nodes other than `me` that serve, of `nodes`: up and not drained, the one seen last first.
pub(crate) fn serving<'a>(nodes: &'a [Node], me: &str) -> Vec<&'a Node> {
    let mut serving: Vec<&Node> = nodes
        .iter()
        .filter(|n| n.serving() && n.name != me)
        .collect();
    serving.sort_by_key(|n| (n.seen_ago_ms, n.name.clone()));
    serving
}

/// The nodes other than `me` a desktop may be placed on, of `nodes`, in the order they are tried:
/// up, with a desktop left; those seen within [`FRESH`] first (one gone silent is tried last),
/// then the most desktops left, then the most encode units, then by name.
pub(crate) fn ranked<'a>(nodes: &'a [Node], me: &str) -> Vec<&'a Node> {
    let mut with_room: Vec<&Node> = nodes
        .iter()
        .filter(|n| n.serving() && n.name != me && n.desktops > 0)
        .collect();
    let fresh = |n: &Node| n.seen_ago_ms <= FRESH.as_millis() as i64;
    with_room.sort_by_key(|n| {
        (
            Reverse(fresh(n)),
            Reverse(n.desktops),
            Reverse(n.encode_units),
            n.name.clone(),
        )
    });
    with_room
}

/// The nodes a new desktop session on `target` is carried to, in turn, when it isn't this one's
/// ([`ranked`]): none when this node has room, `target` is no desktop (or none the store has), or
/// no other node up has room (then the open is this node's, and refused: every node is full).
pub(crate) async fn desktop_nodes(state: &AppState, target: &str) -> Vec<String> {
    if room_here(state) {
        return Vec::new();
    }
    let (name, me) = (target.to_owned(), state.identity.name.clone());
    let found = state
        .db
        .run(move |s| {
            let desktop = s
                .target(&name)?
                .is_some_and(|t| matches!(t.kind, TargetKind::Vnc | TargetKind::Rdp));
            if !desktop {
                return Ok(Vec::new());
            }
            let nodes = s.nodes()?;
            Ok(ranked(&nodes, &me)
                .into_iter()
                .map(|n| n.name.clone())
                .collect())
        })
        .await;
    match found {
        Ok(nodes) => {
            if !nodes.is_empty() {
                tracing::info!(
                    ?nodes,
                    target,
                    "this node is full: a desktop placed on the nodes with room, in turn"
                );
            }
            nodes
        }
        Err(e) => {
            tracing::warn!("reading where a desktop has room: {e:#}");
            Vec::new()
        }
    }
}

/// A refusal's words for a desktop this node has no room for: on a node of several (another is up,
/// as the store `db` says now), every node up is full.
pub(crate) async fn at_capacity(db: &crate::db::Db, refused: &AtCapacity) -> String {
    if db.run(|s| s.others_up()).await.unwrap_or(false) {
        refused.message_on_every_node()
    } else {
        refused.message()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, desktops: u32, encode_units: u32, gone: bool) -> Node {
        Node {
            name: name.into(),
            address: format!("{name}:8443"),
            version: "0".into(),
            schema_version: 0,
            started_at_ms: 0,
            seen_at_ms: 0,
            seen_ago_ms: 0,
            gone,
            stopped: gone,
            clock_offset_ms: 0,
            sessions: 0,
            desktops,
            encode_units,
            key: None,
            runs: 0,
            links: 0,
            drain: None,
        }
    }

    /// A full node's desktop goes to the nodes up with room, in turn: those
    /// seen lately first, then the most desktops left, then the most encode units, then by name;
    /// never to itself, a gone node, or one with none left.
    #[test]
    fn a_desktop_goes_to_the_nodes_up_with_room_the_most_first() {
        let order = |nodes: &[Node]| -> Vec<String> {
            ranked(nodes, "n1").iter().map(|n| n.name.clone()).collect()
        };
        assert!(order(&[]).is_empty());
        assert!(
            order(&[node("n1", 5, 40, false)]).is_empty(),
            "never itself"
        );
        let nodes = [
            node("n1", 0, 0, false),
            node("n2", 1, 40, false),
            node("n3", 2, 10, false),
            node("n4", 9, 99, true),
            node("n5", 0, 99, false),
        ];
        assert_eq!(
            order(&nodes),
            ["n3", "n2"],
            "most desktops, not gone, not full"
        );
        let nodes = [node("n2", 2, 10, false), node("n3", 2, 30, false)];
        assert_eq!(order(&nodes), ["n3", "n2"], "then most units");
        let nodes = [node("n3", 2, 30, false), node("n2", 2, 30, false)];
        assert_eq!(order(&nodes), ["n2", "n3"], "then by name");
        let nodes = [node("n2", 0, 30, false), node("n3", 4, 30, true)];
        assert!(order(&nodes).is_empty(), "every node up is full");
        // A node silent for longer than three beats (stopped, or its machine paused) but not yet
        // gone is tried after every node seen lately, whatever its room.
        let mut silent = node("n3", 9, 99, false);
        silent.seen_ago_ms = FRESH.as_millis() as i64 + 1;
        let mut late = node("n4", 1, 1, false);
        late.seen_ago_ms = FRESH.as_millis() as i64;
        assert_eq!(
            order(&[silent, node("n2", 1, 10, false), late]),
            ["n2", "n4", "n3"]
        );
    }

    /// A drained node takes no new desktop, and isn't where an open that reaches a
    /// drained node goes: the nodes serving are, the one seen last first; never itself or a gone one.
    #[test]
    fn a_drained_node_is_passed_over() {
        let drained = |mut n: Node| {
            n.drain = Some(salsa_control::nodes::Drain {
                since_ms: 0,
                by: "frank".into(),
                carried: None,
            });
            n
        };
        let names =
            |nodes: Vec<&Node>| -> Vec<String> { nodes.iter().map(|n| n.name.clone()).collect() };
        let mut late = node("n4", 1, 1, false);
        late.seen_ago_ms = 900;
        let nodes = [
            node("n1", 5, 40, false),
            drained(node("n2", 9, 99, false)),
            node("n3", 2, 10, false),
            late,
            node("n5", 9, 99, true),
        ];
        assert_eq!(names(ranked(&nodes, "n1")), ["n3", "n4"]);
        assert_eq!(names(serving(&nodes, "n2")), ["n1", "n3", "n4"]);
        assert_eq!(names(serving(&nodes, "n1")), ["n3", "n4"]);
        assert!(serving(&[drained(node("n2", 9, 99, false))], "n1").is_empty());
    }

    /// A place held for an open carried here is the one its open takes, though
    /// the ledger has none left; outside it, or once taken, the ledger's rule holds.
    #[tokio::test]
    async fn an_open_takes_the_place_held_for_it() {
        let budget = Ledger::new(crate::config::Budget {
            desktops: 1,
            encode_units: 9,
            lean_launch: true,
        });
        let held = Held::new(budget.admit("u").unwrap());
        assert!(admit(&budget, "u").is_err(), "the place is held");
        let place = with_held(Some(held.clone()), async {
            let place = admit(&budget, "u").expect("the place held");
            assert!(admit(&budget, "u").is_err(), "taken once");
            place
        })
        .await;
        assert_eq!(budget.room().0, 0);
        drop(place);
        assert_eq!(budget.room().0, 1);
        // Held and never taken: freed when the last of what holds it goes.
        let held = Held::new(budget.admit("u").unwrap());
        assert_eq!(budget.room().0, 0);
        drop(held);
        assert_eq!(budget.room().0, 1);
    }
}

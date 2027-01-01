//! An agent's desktop: `observe` and `act`, for MCP and REST alike.
//!
//! - **The session's state** ([`Desk`]): its image profile (fixed at open), the screen's size as
//!   the newest observation found it, and the pointer's position. Every observation sets the
//!   screen; every act's pointer action sets the pointer.
//! - **Coordinates** are mapped by `salsa_ipc::frame`'s integer formulas ([`fit`], [`to_screen`],
//!   [`to_image`]), which `salsa frame` uses too. `act`'s `image` space is always the session's
//!   whole-screen image: a region's image is never a coordinate frame.
//! - **Checking** ([`compile`]): the request's shape when it is parsed ([`observe_request`],
//!   [`act_request`]); then, once the session is found, each action's meaning, the bounds in its
//!   space, the key names, the text and the total wait. An act that fails any check runs nothing.
//!   What passes becomes a [`Plan`]: the inputs in screen pixels, the waits, its policy class and
//!   its summary.
//! - **Running** ([`Desk::act_with`]): one act at a time per session, in arrival order, whatever
//!   its lane, in a task of its own. What the act holds (keys from `key_down`, buttons from `down`)
//!   is released in reverse order at its end, and when it ends early: its client went (the call
//!   was dropped), a kill, a close or shutdown. Nothing is held between acts.
//! - **The screen it returns** waits for the screen to settle first
//!   ([`crate::settle`]); `observe` settles when asked, and the open always.
//! - **Staleness**: an MCP act is checked, at its turn and before any input,
//!   against its lane's [`Base`]: the screen's size every time, and when the lane is armed, the
//!   tiles under its targets after a drain. A stale act sends nothing.
//! - **Images** are never in a log line or a `Debug` output.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use salsa_ipc::frame::{
    Image, Ink, MAX_BLANKS, MAX_OBSERVE_BYTES, Observation, ObserveRequest, Omitted, Typing, fit,
    to_image, to_screen,
};
use salsa_ipc::layout;
use salsa_ipc::picture::Rect;
use salsa_ipc::{PointerInput, ToAdapter, WheelStep};
use salsa_proto::cursor::{Act, ActKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::api::{self, ApiError, Code};
use crate::hub::Hub;
use crate::settle::{
    AFTER_INPUT, ActiveRegion, Event, Screen, Settled, Terms, TileSet, Until, Watcher,
};

/// The image profile when `session_open` gives none.
pub(crate) const DEFAULT_PROFILE: (u16, u16) = (1366, 768);
/// A profile's sides.
pub(crate) const PROFILE_SIDES: std::ops::RangeInclusive<u64> = 200..=2000;
/// How long an open waits for the desktop's first picture after `Opened`.
pub(crate) const FIRST_PICTURE: Duration = Duration::from_secs(10);
/// The open's settle: quiet for this long…
pub(crate) const OPEN_QUIET: Duration = Duration::from_millis(300);
/// …or this long on a Windows server: after its logon notification, a first logon shows
/// still screens for over a second ("Personalized Settings", then black) before the desktop.
pub(crate) const OPEN_QUIET_WINDOWS: Duration = Duration::from_millis(2000);
/// …taking the screen anyway at most this long after the first picture.
pub(crate) const OPEN_SETTLE: Duration = Duration::from_secs(10);
/// How long an observation waits for `salsa frame`.
pub(crate) const OBSERVE_WAIT: Duration = Duration::from_secs(5);
/// The least `max_bytes`.
pub(crate) const MIN_BYTES: u64 = 16_384;
/// The most coordinates any space takes: 0–8191 (the shape).
const MAX_COORD: u64 = 8191;
/// Follow along: while a watcher has it on, a pointer action that presses
/// or scrolls has its target shown this long before its input goes.
pub(crate) const FOLLOW_PACE: Duration = Duration::from_millis(600);

// ---------------------------------------------------------------------------------------------
// The request's shape

/// The coordinate space of a request's points and regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Space {
    #[default]
    Image,
    Screen,
    Norm1000,
}

/// A region, in its space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Region {
    pub(crate) x: u64,
    pub(crate) y: u64,
    pub(crate) width: u64,
    pub(crate) height: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ObserveBody {
    region: Option<Region>,
    space: Option<Space>,
    if_changed_since: Option<u64>,
    max_bytes: Option<u64>,
    draw_cursor: Option<bool>,
    settle: Option<SettleBody>,
}

/// `settle`, as a body gives it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettleBody {
    until: Option<Until>,
    min_ms: Option<u64>,
    quiet_ms: Option<u64>,
    timeout_ms: Option<u64>,
    ignore: Option<Vec<Region>>,
}

/// `settle`'s arguments, with the defaults applied; `until` stays unset, since its default is the
/// tool's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettleArgs {
    pub(crate) until: Option<Until>,
    pub(crate) min_ms: u64,
    pub(crate) quiet_ms: u64,
    pub(crate) timeout_ms: u64,
    /// In the call's space.
    pub(crate) ignore: Vec<Region>,
}

impl Default for SettleArgs {
    fn default() -> Self {
        Self {
            until: None,
            min_ms: 0,
            quiet_ms: 300,
            timeout_ms: 2000,
            ignore: Vec::new(),
        }
    }
}

impl SettleArgs {
    /// Its shape: the bounds of each member, and `min_ms` within `timeout_ms`.
    fn checked(b: SettleBody) -> Result<Self, ApiError> {
        let d = Self::default();
        let min_ms = api::range("settle.min_ms", b.min_ms, 0, 10_000, d.min_ms)?;
        let quiet_ms = api::range("settle.quiet_ms", b.quiet_ms, 50, 5000, d.quiet_ms)?;
        let timeout_ms = api::range("settle.timeout_ms", b.timeout_ms, 100, 25_000, d.timeout_ms)?;
        let ignore = b.ignore.unwrap_or_default();
        within("settle.ignore's length", ignore.len() as u64, 0..=16)?;
        for (i, r) in ignore.iter().enumerate() {
            region_shape(&format!("settle.ignore[{i}]"), r)?;
        }
        if min_ms > timeout_ms {
            return Err(ApiError::invalid("settle.min_ms is over settle.timeout_ms"));
        }
        Ok(Self {
            until: b.until,
            min_ms,
            quiet_ms,
            timeout_ms,
            ignore,
        })
    }

    /// Its terms, `until` defaulting to `until`, and the timeout clamped to `cap`.
    pub(crate) fn terms(&self, until: Until, cap: Duration) -> Terms {
        Terms {
            until: self.until.unwrap_or(until),
            min: Duration::from_millis(self.min_ms),
            quiet: Duration::from_millis(self.quiet_ms),
            timeout: Duration::from_millis(self.timeout_ms).min(cap),
        }
    }
}

/// `settle.ignore` on the screen: each rectangle within the call's space (`out_of_bounds`
/// otherwise), as `observe`'s `region`.
fn ignore_to_screen(
    ignore: &[Region],
    space: Space,
    image: (u32, u32),
    screen: (u16, u16),
) -> Result<Vec<Rect>, ApiError> {
    ignore
        .iter()
        .enumerate()
        .map(|(i, r)| {
            region_to_screen(*r, space, image, screen)
                .map_err(|e| ApiError::new(e.code, format!("settle.ignore[{i}]: {}", e.message)))
        })
        .collect()
}

/// `observe`'s arguments, with the defaults applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObserveArgs {
    pub(crate) region: Option<Region>,
    pub(crate) space: Space,
    pub(crate) if_changed_since: Option<u64>,
    pub(crate) max_bytes: u32,
    pub(crate) draw_cursor: bool,
    /// Settles first when given (`until` `quiet` by default).
    pub(crate) settle: Option<SettleArgs>,
}

impl Default for ObserveArgs {
    /// The whole screen, as the open and an act's `screenshot` take it.
    fn default() -> Self {
        Self {
            region: None,
            space: Space::Image,
            if_changed_since: None,
            max_bytes: MAX_OBSERVE_BYTES,
            draw_cursor: false,
            settle: None,
        }
    }
}

/// The largest integer JSON carries exactly: `if_changed_since`'s bound.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, ApiError> {
    api::parse(body, true)
}

pub(crate) fn within<T: PartialOrd + std::fmt::Display + Copy>(
    name: &str,
    value: T,
    range: std::ops::RangeInclusive<T>,
) -> Result<T, ApiError> {
    api::range(name, Some(value), *range.start(), *range.end(), value)
}

/// An act on Windows whose triple click is for replacing text ([`over`]), refused before any of it
/// goes. Windows' own fields (a Save As dialog's name, for one) select nothing on a third click, and
/// nothing tells which field is under the pointer: a real model that was told so saved
/// `budgetBudget-final.xlsx` all the same.
const JOINS_TEXT: &str = "a triple click selects nothing in many Windows fields, so this would \
     join the text that is there: after a click, press ctrl+a to select a whole field, or Home and \
     then shift+End to select a line. Nothing of this act was done";

/// Whether an action writes over what is selected.
fn over(a: &Action) -> bool {
    match a.kind {
        ActionType::Type => true,
        ActionType::Key => a
            .keys
            .as_deref()
            .and_then(named_key)
            .is_some_and(|k| matches!(k, 0xff08 | 0xffff)),
        _ => false,
    }
}

/// Between the clicks of a double or triple click. Chromium takes two presses of the same
/// millisecond for one event told twice, and counts no second click: without a pause, 9 triple
/// clicks of 13 selected less than the line (2 of 13 with 20 ms, since the target may read its
/// input in bursts), and what was typed next joined the old text.
const CLICK_GAP_MS: u64 = 50;

/// A string's length as JSON Schema counts it: in code points.
pub(crate) fn chars_within(
    name: &str,
    value: &str,
    range: std::ops::RangeInclusive<usize>,
) -> Result<(), ApiError> {
    let n = value.chars().count();
    if range.contains(&n) {
        Ok(())
    } else {
        Err(ApiError::invalid(format!(
            "{name} has {n} characters; it must have {} to {}",
            range.start(),
            range.end()
        )))
    }
}

fn region_shape(name: &str, r: &Region) -> Result<(), ApiError> {
    within(&format!("{name}.x"), r.x, 0..=MAX_COORD)?;
    within(&format!("{name}.y"), r.y, 0..=MAX_COORD)?;
    within(&format!("{name}.width"), r.width, 1..=MAX_COORD + 1)?;
    within(&format!("{name}.height"), r.height, 1..=MAX_COORD + 1)?;
    Ok(())
}

/// `observe`'s body (REST's, and MCP's arguments but its own): its shape, with the defaults.
pub(crate) fn observe_request(body: &[u8]) -> Result<ObserveArgs, ApiError> {
    let b: ObserveBody = parse(body)?;
    if let Some(r) = &b.region {
        region_shape("region", r)?;
    }
    if let Some(f) = b.if_changed_since {
        within("if_changed_since", f, 0..=MAX_SAFE_INTEGER)?;
    }
    let max_bytes = within(
        "max_bytes",
        b.max_bytes.unwrap_or(u64::from(MAX_OBSERVE_BYTES)),
        MIN_BYTES..=u64::from(MAX_OBSERVE_BYTES),
    )?;
    Ok(ObserveArgs {
        region: b.region,
        space: b.space.unwrap_or_default(),
        if_changed_since: b.if_changed_since,
        max_bytes: max_bytes as u32,
        draw_cursor: b.draw_cursor.unwrap_or(false),
        settle: b.settle.map(SettleArgs::checked).transpose()?,
    })
}

/// An action's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActionType {
    Move,
    Click,
    Down,
    Up,
    Drag,
    Scroll,
    Key,
    KeyDown,
    KeyUp,
    Type,
    /// A vault secret typed into a field: the act's only action.
    TypeSecret,
    Wait,
}

impl ActionType {
    fn name(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Click => "click",
            Self::Down => "down",
            Self::Up => "up",
            Self::Drag => "drag",
            Self::Scroll => "scroll",
            Self::Key => "key",
            Self::KeyDown => "key_down",
            Self::KeyUp => "key_up",
            Self::Type => "type",
            Self::TypeSecret => "type_secret",
            Self::Wait => "wait",
        }
    }

    /// The fields it takes, besides `type`.
    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Move => &["x", "y"],
            Self::Click => &["x", "y", "button", "count"],
            Self::Down | Self::Up => &["x", "y", "button"],
            Self::Drag => &["path", "button", "dwell_ms"],
            Self::Scroll => &["x", "y", "dx", "dy"],
            Self::Key => &["keys"],
            Self::KeyDown | Self::KeyUp => &["key"],
            Self::Type => &["text"],
            Self::TypeSecret => &["ref", "region"],
            Self::Wait => &["ms"],
        }
    }
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Button {
    #[default]
    Left,
    Middle,
    Right,
}

impl Button {
    /// `PointerInput.buttons`' bit.
    fn bit(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Middle => 2,
            Self::Right => 4,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }
}

/// A point of a drag's path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Point {
    pub(crate) x: u64,
    pub(crate) y: u64,
}

/// One action, as its object gives it: every field its type might take.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Action {
    #[serde(rename = "type")]
    kind: ActionType,
    x: Option<u64>,
    y: Option<u64>,
    button: Option<Button>,
    count: Option<u64>,
    path: Option<Vec<Point>>,
    dwell_ms: Option<u64>,
    dx: Option<i64>,
    dy: Option<i64>,
    keys: Option<String>,
    key: Option<String>,
    text: Option<String>,
    ms: Option<u64>,
    /// `type_secret`'s vault secret, by name.
    #[serde(rename = "ref")]
    secret: Option<String>,
    /// `type_secret`'s field, in the act's space.
    region: Option<Region>,
}

impl Action {
    /// The names of the fields it has, besides `type`.
    fn present(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        let mut has = |name, present: bool| {
            if present {
                out.push(name);
            }
        };
        has("x", self.x.is_some());
        has("y", self.y.is_some());
        has("button", self.button.is_some());
        has("count", self.count.is_some());
        has("path", self.path.is_some());
        has("dwell_ms", self.dwell_ms.is_some());
        has("dx", self.dx.is_some());
        has("dy", self.dy.is_some());
        has("keys", self.keys.is_some());
        has("key", self.key.is_some());
        has("text", self.text.is_some());
        has("ms", self.ms.is_some());
        has("ref", self.secret.is_some());
        has("region", self.region.is_some());
        out
    }

    /// The ranges and lengths the schema gives each field.
    fn shape(&self, at: usize) -> Result<(), ApiError> {
        let name = |f: &str| format!("actions[{at}].{f}");
        for (f, v) in [("x", self.x), ("y", self.y)] {
            if let Some(v) = v {
                within(&name(f), v, 0..=MAX_COORD)?;
            }
        }
        if let Some(c) = self.count {
            within(&name("count"), c, 1..=3)?;
        }
        if let Some(path) = &self.path {
            let n = path.len() as u64;
            within(&format!("{}'s length", name("path")), n, 2..=64)?;
            for (i, p) in path.iter().enumerate() {
                within(&format!("{}[{i}].x", name("path")), p.x, 0..=MAX_COORD)?;
                within(&format!("{}[{i}].y", name("path")), p.y, 0..=MAX_COORD)?;
            }
        }
        if let Some(d) = self.dwell_ms {
            within(&name("dwell_ms"), d, 0..=1000)?;
        }
        for (f, v) in [("dx", self.dx), ("dy", self.dy)] {
            if let Some(v) = v {
                within(&name(f), v, -20..=20)?;
            }
        }
        if let Some(k) = &self.keys {
            chars_within(&name("keys"), k, 1..=64)?;
        }
        if let Some(k) = &self.key {
            chars_within(&name("key"), k, 1..=16)?;
        }
        if let Some(t) = &self.text {
            chars_within(&name("text"), t, 1..=4096)?;
        }
        if let Some(ms) = self.ms {
            within(&name("ms"), ms, 0..=10_000)?;
        }
        if let Some(secret) = &self.secret
            && !salsa_ipc::control::valid_secret_name(secret)
        {
            return Err(ApiError::invalid(format!(
                "{} must match ^[a-z0-9][a-z0-9._-]{{0,62}}$",
                name("ref")
            )));
        }
        if let Some(r) = &self.region {
            region_shape(&name("region"), r)?;
        }
        Ok(())
    }

    /// Whether it types a vault secret.
    pub(crate) fn types_secret(&self) -> bool {
        self.kind == ActionType::TypeSecret
    }
}

/// What an act returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Return {
    #[default]
    Screenshot,
    Crop,
    None,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActBody {
    actions: Vec<Action>,
    space: Option<Space>,
    #[serde(rename = "return")]
    ret: Option<Return>,
    justification: Option<String>,
    settle: Option<SettleBody>,
    model_safety: Option<Vec<SafetyCheck>>,
}

/// One of a model's safety checks, as the agent gave it: untrusted text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SafetyCheck {
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) code: Option<String>,
    pub(crate) message: String,
}

impl SafetyCheck {
    /// As an act's result's `acknowledged` gives it: every member, `code` null when it had none
    /// (a result's fields are always present).
    pub(crate) fn acknowledged(&self) -> Value {
        json!({"id": self.id, "code": self.code, "message": self.message})
    }
}

/// The most safety checks an act carries.
pub(crate) const MAX_SAFETY_CHECKS: u64 = 8;

/// `act`'s arguments, with the defaults applied: only their shape is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActArgs {
    pub(crate) actions: Vec<Action>,
    pub(crate) space: Space,
    pub(crate) ret: Return,
    pub(crate) justification: Option<String>,
    /// The act's settle: the defaults when not given.
    pub(crate) settle: SettleArgs,
    /// A model's safety checks: they hold the act for confirmation.
    pub(crate) model_safety: Option<Vec<SafetyCheck>>,
}

/// `act`'s body (REST's, and MCP's arguments but its own): its shape, with the defaults.
pub(crate) fn act_request(body: &[u8]) -> Result<ActArgs, ApiError> {
    let mut b: ActBody = parse(body)?;
    within("actions' length", b.actions.len() as u64, 1..=32)?;
    for (i, a) in b.actions.iter().enumerate() {
        a.shape(i)?;
    }
    // A key action's `key` alone is its `keys`, as models write it: the same act from here on.
    for a in &mut b.actions {
        if a.kind == ActionType::Key && a.keys.is_none() {
            a.keys = a.key.take();
        }
    }
    if let Some(j) = &b.justification {
        chars_within("justification", j, 0..=1000)?;
    }
    if let Some(checks) = &b.model_safety {
        within(
            "model_safety's length",
            checks.len() as u64,
            1..=MAX_SAFETY_CHECKS,
        )?;
        for (i, c) in checks.iter().enumerate() {
            let name = |f: &str| format!("model_safety[{i}].{f}");
            chars_within(&name("id"), &c.id, 1..=128)?;
            if let Some(code) = &c.code {
                chars_within(&name("code"), code, 1..=64)?;
            }
            chars_within(&name("message"), &c.message, 1..=1000)?;
        }
    }
    Ok(ActArgs {
        actions: b.actions,
        space: b.space.unwrap_or_default(),
        ret: b.ret.unwrap_or_default(),
        justification: b.justification,
        settle: b
            .settle
            .map(SettleArgs::checked)
            .transpose()?
            .unwrap_or_default(),
        model_safety: b.model_safety,
    })
}

/// `session_open`'s `image`: the profile, each side 200 to 2,000.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImageBody {
    width: u64,
    height: u64,
}

impl ImageBody {
    /// The profile, once its sides are in range.
    pub(crate) fn profile(self) -> Result<(u16, u16), ApiError> {
        let w = within("image.width", self.width, PROFILE_SIDES)?;
        let h = within("image.height", self.height, PROFILE_SIDES)?;
        Ok((w as u16, h as u16))
    }
}

// ---------------------------------------------------------------------------------------------
// Keys and text

/// The keysyms of the longer key names, matched without regard to case.
fn named_key(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    Some(match lower.as_str() {
        "ctrl" | "control" => 0xffe3,
        "shift" => 0xffe1,
        "alt" => 0xffe9,
        "super" | "win" | "meta" | "cmd" => 0xffeb,
        "return" | "enter" => 0xff0d,
        "tab" => 0xff09,
        "escape" | "esc" => 0xff1b,
        "backspace" => 0xff08,
        "space" => 0x20,
        "delete" | "del" => 0xffff,
        "insert" => 0xff63,
        "home" => 0xff50,
        "end" => 0xff57,
        "pageup" | "page_up" | "prior" => 0xff55,
        "pagedown" | "page_down" | "next" => 0xff56,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "menu" => 0xff67,
        "print" => 0xff61,
        "pause" => 0xff13,
        "capslock" | "caps_lock" => 0xffe5,
        "numlock" | "num_lock" => 0xff7f,
        "scrolllock" | "scroll_lock" => 0xff14,
        "plus" => 0x2b,
        _ => {
            let digits = lower.strip_prefix('f')?;
            // Digits only: `parse` would take "f+1" as F1.
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let n = digits.parse::<u32>().ok()?;
            if !(1..=12).contains(&n) || lower.len() > 3 || lower.starts_with("f0") {
                return None;
            }
            0xffbe + n - 1
        }
    })
}

/// A key name's keysym: one character is that character's, else a name of the table.
pub(crate) fn key_name(name: &str) -> Result<u32, ApiError> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Ok(layout::keysym(c));
    }
    named_key(name).ok_or_else(|| ApiError::invalid(format!("unknown key name {name}")))
}

/// A chord's keysyms: 1 to 8 names joined by `+`.
pub(crate) fn chord(keys: &str) -> Result<Vec<u32>, ApiError> {
    let names: Vec<&str> = keys.split('+').collect();
    if names.len() > 8 {
        return Err(ApiError::invalid(format!(
            "keys {keys:?} names {} keys; a chord has 1 to 8",
            names.len()
        )));
    }
    names.into_iter().map(key_name).collect()
}

/// A key's name as a person reads it: one character in upper case, a name
/// of the table as its keysym is commonly named.
fn key_label(name: &str) -> String {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return c.to_uppercase().collect();
    }
    let label = match named_key(name) {
        Some(0xffe3) => "Ctrl",
        Some(0xffe1) => "Shift",
        Some(0xffe9) => "Alt",
        Some(0xffeb) => "Super",
        Some(0xff0d) => "Enter",
        Some(0xff09) => "Tab",
        Some(0xff1b) => "Esc",
        Some(0xff08) => "Backspace",
        Some(0x20) => "Space",
        Some(0xffff) => "Delete",
        Some(0xff63) => "Insert",
        Some(0xff50) => "Home",
        Some(0xff57) => "End",
        Some(0xff55) => "PageUp",
        Some(0xff56) => "PageDown",
        Some(0xff51) => "Left",
        Some(0xff52) => "Up",
        Some(0xff53) => "Right",
        Some(0xff54) => "Down",
        Some(0xff67) => "Menu",
        Some(0xff61) => "PrintScreen",
        Some(0xff13) => "Pause",
        Some(0xffe5) => "CapsLock",
        Some(0xff7f) => "NumLock",
        Some(0xff14) => "ScrollLock",
        Some(0x2b) => "+",
        Some(f @ 0xffbe..=0xffc9) => return format!("F{}", f - 0xffbe + 1),
        _ => name,
    };
    label.to_owned()
}

/// A chord's label (`Ctrl+S`): its keys' labels joined by `+`, at most `Act.keys`' length.
pub(crate) fn chord_label(keys: &str) -> String {
    let label: Vec<String> = keys.split('+').map(key_label).collect();
    label
        .join("+")
        .chars()
        .take(salsa_proto::cursor::MAX_ACT_KEYS)
        .collect()
}

/// Return and Tab.
const RETURN: u32 = 0xff0d;
const TAB: u32 = 0xff09;
/// Shift_L, which the edge holds around a shifted character on RDP.
const SHIFT_L: u32 = 0xffe1;

/// After a key that moves the focus ([`moves_focus`]), an act's next action waits until the
/// screen shows the key's effect (Ctrl+L: the address bar's text selected; Tab: the next field's
/// ring) and then holds still ([`KEY_SEEN_QUIET`]), at most this long. Chromium takes Ctrl+L's
/// address bar a moment after the chord, and keys sent before then go to the page. A fixed pause
/// doesn't do: over xdotool a fresh Chromium's first Ctrl+L needed 50 to 100 ms, but over x11vnc,
/// which reads input between its screen scans, the address's first characters still went to the
/// page 200 ms after the chord. A change on the screen comes only after the key arrived.
pub(crate) const KEY_SEEN_MS: u64 = 1000;

/// After a click, an act's next key waits the same way, for this long at most: the click gives the
/// focus, and a program takes it a moment later. A key sent at once is lost or goes to the wrong
/// place: in a Windows Save As dialog whose list of suggestions was open, 16 of 40 names typed
/// straight after the click on the field were wrong (`Mnutes 2026-12-28.txt`), and none of 25
/// typed 300 ms after it.
pub(crate) const CLICK_SEEN_MS: u64 = 300;

/// How long the screen holds still after a key's change before the act's next action goes
/// ([`KEY_SEEN_MS`] bounds the whole wait). The first change after the key isn't always its
/// effect: Chromium draws for about 750 ms on its own after a download starts (its icon flies
/// from the page to the toolbar, 50 to 60 px a frame, into tiles that weren't changing before),
/// and an act's Ctrl+L just after it ended its wait on such a frame, 30 ms after the chord, before
/// the address bar had the focus: the address lost its first character.
/// A Ctrl+L pressed while the download bubble has the focus shows in two steps too, the page's
/// focus ring and then the address bar, 15 to 60 ms apart.
pub(crate) const KEY_SEEN_QUIET: Duration = Duration::from_millis(100);

/// Whether a `key` action's keysyms may move the focus: a key that types no text (Return, Tab,
/// Escape, F5: the keysyms 0xfe00 to 0xffff) or a chord with a modifier, less the keys that only
/// edit where the focus is ([`edits`]). Those go where the keys before them went, so the next
/// action needs no wait: its effect shows where the screen just changed (the text typed before
/// it), which the wait leaves out as it does a caret's blink, and every such key would wait its
/// whole [`KEY_SEEN_MS`].
pub(crate) fn moves_focus(syms: &[u32]) -> bool {
    syms.iter()
        .any(|&k| modifier(k) || (0xfe00..=0xffff).contains(&k))
        && !edits(syms)
}

/// Whether a chord only edits where the focus is: a key of text, BackSpace, Delete, an arrow,
/// Home, End, Page Up or Down or Insert, with Shift or none; or with Control (and Shift or none),
/// one of those that isn't text, or A, C, V, X, Y or Z (select all, copy, paste, cut, redo, undo).
/// Any other chord with Control, and any with Alt or Super, may move the focus: Ctrl+L to the
/// address bar, Ctrl+W to the next tab, Ctrl+E (a browser's search) as well as a shell's
/// end-of-line.
fn edits(syms: &[u32]) -> bool {
    const SHIFT: [u32; 2] = [0xffe1, 0xffe2];
    const CONTROL: [u32; 2] = [0xffe3, 0xffe4];
    let editing =
        |k: u32| matches!(k, 0xff08 | 0xffff | 0xff50..=0xff57 | 0xff63 | 0xff95..=0xff9f);
    let text = |k: u32| !(0xfe00..=0xffff).contains(&k);
    let control = syms.iter().any(|k| CONTROL.contains(k));
    let mut keys = syms.iter().filter(|&&k| !modifier(k)).peekable();
    keys.peek().is_some()
        && syms
            .iter()
            .all(|&k| !modifier(k) || SHIFT.contains(&k) || CONTROL.contains(&k))
        && keys.all(|&k| {
            editing(k)
                || if control {
                    matches!(k | 0x20, 0x61 | 0x63 | 0x76 | 0x78 | 0x79 | 0x7a)
                } else {
                    text(k)
                }
        })
}

/// The keysym a VNC server is sent for `sym`'s key while Shift is held: a letter's capital. A
/// server types the character it is sent, whatever is held (RFC 6143, 7.5.4): for a small `s`
/// x11vnc lifts Shift, so Ctrl+Shift+S, "Save As", came to the program as Ctrl+S and saved over
/// the original. Digits and signs stay as they are: which character Shift makes of them is the
/// host's layout's to say, which nobody here knows. An RDP host is sent the key, which is the
/// same for both.
fn under_shift(sym: u32) -> u32 {
    let mut upper = layout::character(sym)
        .into_iter()
        .flat_map(char::to_uppercase);
    match (upper.next(), upper.next()) {
        (Some(upper), None) => layout::keysym(upper),
        _ => sym,
    }
}

/// Whether a keysym is a modifier: Shift, Control, Alt or Super, either side, or Meta.
fn modifier(keysym: u32) -> bool {
    (0xffe1..=0xffee).contains(&keysym) && !matches!(keysym, 0xffe5 | 0xffe6)
}

/// A text's characters as keysyms: Return for `\n`, `\r\n` and a lone `\r`, Tab for `\t`; any
/// other C0 control or DEL is refused.
pub(crate) fn text_keysyms(text: &str) -> Result<Vec<(char, u32)>, ApiError> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let keysym = match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                RETURN
            }
            '\n' => RETURN,
            '\t' => TAB,
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                return Err(ApiError::invalid(
                    "text may hold no control character but newline and tab",
                ));
            }
            c => layout::keysym(c),
        };
        out.push((c, keysym));
    }
    Ok(out)
}

/// On VNC, how long an act waits between naming a character's key and pressing it
/// ([`unkeyed`]).
pub(crate) const NEW_KEY_MS: u64 = 150;

/// The characters of `syms` that a VNC server's keyboard may have no key for, each once: all but
/// the US layout's. Such a server gives the character a key as it is first pressed, and the
/// program may read that press before it has the new keys: the character is lost, without a word.
/// Released first ([`NEW_KEY_MS`] ahead), a key that isn't down does nothing, but x11vnc makes
/// it: in Chromium on a busy machine it lost 9 of 780 characters without this, and none of 780
/// with it. TigerVNC makes the key at the press alone, and still loses one now and then.
fn unkeyed(syms: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut out = Vec::new();
    for sym in syms {
        if layout::character(sym).is_some_and(|c| layout::us_key(c).is_none())
            && !out.contains(&sym)
        {
            out.push(sym);
        }
    }
    out
}

/// How an act typed: `keysym` on VNC; on RDP `scancode` when every character went as a
/// US key (or Return or Tab), `unicode` when none did, `mixed` otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Keysym,
    Scancode,
    Unicode,
    Mixed,
}

/// How a session types an act's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keys {
    /// VNC: each character's keysym.
    Vnc,
    /// RDP: a character the US layout has as its key, with Shift_L around a shifted one, and any
    /// other as a Unicode event.
    Rdp,
    /// RDP to Windows: each character as a Unicode event, whatever the session's layout. Windows
    /// keeps the layout an account signed in with, so where its person signed in with a German one,
    /// US keys type `yebra` for `zebra`, and a password wrong.
    Windows,
}

impl Keys {
    /// The keysym that types `c` (`sym`), and whether Shift_L goes around it.
    fn of(self, c: char, sym: u32) -> (u32, bool) {
        match self {
            Self::Vnc => (sym, false),
            Self::Rdp => (sym, layout::us_key(c).is_some_and(|(_, s)| s)),
            // Return and Tab stay keys.
            Self::Windows if c.is_control() => (sym, false),
            Self::Windows => (UNICODE_KEYSYM + c as u32, false),
        }
    }
}

/// A character as X's Unicode keysym, which the adapter types as the character it is, even one
/// that has a key.
const UNICODE_KEYSYM: u32 = 0x0100_0000;

impl Method {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Keysym => "keysym",
            Self::Scancode => "scancode",
            Self::Unicode => "unicode",
            Self::Mixed => "mixed",
        }
    }

    /// On RDP, from how many characters were US keys and how many weren't.
    fn rdp(us: usize, other: usize) -> Option<Self> {
        match (us, other) {
            (0, 0) => None,
            (_, 0) => Some(Self::Scancode),
            (0, _) => Some(Self::Unicode),
            _ => Some(Self::Mixed),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The coordinate maps

/// The size of a session's whole-screen image: the screen fit into the profile.
pub(crate) fn image_of(screen: (u16, u16), profile: (u16, u16)) -> (u32, u32) {
    fit(
        screen.0.into(),
        screen.1.into(),
        profile.0.into(),
        profile.1.into(),
    )
}

/// One axis of a point in `space` on the screen: its bound in the space is checked first.
fn axis_to_screen(
    name: &str,
    v: u64,
    space: Space,
    image: u32,
    screen: u32,
) -> Result<u32, ApiError> {
    let (bound, side) = match space {
        Space::Image => (u64::from(image), image),
        Space::Screen => (u64::from(screen), screen),
        Space::Norm1000 => (1000, 1000),
    };
    if v >= bound {
        let space = match space {
            Space::Image => "image",
            Space::Screen => "screen",
            Space::Norm1000 => "norm1000",
        };
        return Err(ApiError::new(
            Code::OutOfBounds,
            format!("{name} is {v}; the {space} space's {name} must be less than {bound}",),
        ));
    }
    Ok(match space {
        Space::Screen => v as u32,
        _ => to_screen(v as u32, side, screen),
    })
}

/// A point in `space` on a `screen`-sized screen whose image is `image`.
pub(crate) fn point_to_screen(
    (x, y): (u64, u64),
    space: Space,
    image: (u32, u32),
    screen: (u16, u16),
) -> Result<(u16, u16), ApiError> {
    let xs = axis_to_screen("x", x, space, image.0, screen.0.into())?;
    let ys = axis_to_screen("y", y, space, image.1, screen.1.into())?;
    Ok((xs as u16, ys as u16))
}

/// A region in `space`: the screen rectangle from the map of its first pixel to the map of its
/// last, inclusive. It must lie within the space.
pub(crate) fn region_to_screen(
    r: Region,
    space: Space,
    image: (u32, u32),
    screen: (u16, u16),
) -> Result<Rect, ApiError> {
    let first = point_to_screen((r.x, r.y), space, image, screen)?;
    let last = point_to_screen(
        (r.x + r.width - 1, r.y + r.height - 1),
        space,
        image,
        screen,
    )
    .map_err(|e| {
        ApiError::new(
            e.code,
            format!(
                "the region's last pixel is outside the space: {}",
                e.message
            ),
        )
    })?;
    Ok(Rect {
        x: first.0,
        y: first.1,
        width: last.0 - first.0 + 1,
        height: last.1 - first.1 + 1,
    })
}

/// A screen point on the whole-screen image (the cursor's report).
pub(crate) fn screen_to_image(p: (u16, u16), image: (u32, u32), screen: (u16, u16)) -> (u32, u32) {
    (
        to_image(p.0.into(), screen.0.into(), image.0),
        to_image(p.1.into(), screen.1.into(), image.1),
    )
}

/// A screen rectangle on the whole-screen image, as `x`, `y`, `width` and `height`: from the image
/// pixel of its first screen pixel to that of its last, inclusive.
pub(crate) fn rect_to_image(r: Rect, image: (u32, u32), screen: (u16, u16)) -> [u32; 4] {
    let first = screen_to_image((r.x, r.y), image, screen);
    let last = screen_to_image(
        (
            r.x.saturating_add(r.width.saturating_sub(1)),
            r.y.saturating_add(r.height.saturating_sub(1)),
        ),
        image,
        screen,
    );
    [
        first.0,
        first.1,
        last.0.saturating_sub(first.0) + 1,
        last.1.saturating_sub(first.1) + 1,
    ]
}

// ---------------------------------------------------------------------------------------------
// Plans

/// One input or wait of a plan, in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Move(u16, u16),
    Button(u8, bool),
    Wheel(WheelStep),
    Key(u32, bool),
    Wait(u64),
    /// Waits until the screen shows a change after the last input, at most this many ms: the
    /// focus a key moved has moved ([`KEY_SEEN_MS`]).
    Seen(u64),
    /// Types the act's vault secret ([`Typed`]), as `type` types text there.
    Secret(Keys),
}

/// A press of a plan that may land on a page its agent never saw ([`unseen`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Press {
    /// The first op of its action, before which the screen is looked at.
    op: usize,
    /// Its action, in the act's order.
    action: usize,
    /// Where it presses, in screen pixels.
    at: (u16, u16),
}

/// The policy class of an act.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Pointer,
    Keyboard,
    /// An act that types a vault secret: `secret.type`.
    Secret,
}

/// The field an act's `type_secret` types into, and the secret, by name: what the policy decides
/// and the approval shows. Never the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SecretField {
    pub(crate) name: String,
    /// In screen pixels.
    pub(crate) region: Rect,
}

/// A secret's keys, as `type_secret` types them: each keysym, with [`SHIFTED`] set when Shift_L
/// goes around it. Zeroed when dropped; its `Debug` gives its length alone.
pub(crate) struct Typed(zeroize::Zeroizing<Vec<u32>>);

/// [`Typed`]'s flag for a character typed with Shift_L around it.
const SHIFTED: u32 = 1 << 31;

impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Typed({})", self.0.len())
    }
}

impl Typed {
    /// A secret's value as keys, as `type` types text ([`Keys::of`]). A value that holds a
    /// control character (a tab would move the focus) is refused, without showing it.
    pub(crate) fn of(name: &str, value: &[u8], how: Keys) -> Result<Self, ApiError> {
        let refused = || {
            ApiError::invalid(format!(
                "the secret {name} holds a character type_secret can't type"
            ))
        };
        let text = std::str::from_utf8(value).map_err(|_| refused())?;
        let mut keys = zeroize::Zeroizing::new(Vec::with_capacity(text.chars().count()));
        for c in text.chars() {
            if c.is_control() {
                return Err(refused());
            }
            let (sym, shifted) = how.of(c, layout::keysym(c));
            keys.push(if shifted { sym | SHIFTED } else { sym });
        }
        if keys.is_empty() {
            return Err(refused());
        }
        Ok(Self(keys))
    }
}

/// A checked act: what it sends, and what the policy and the result say of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) ops: Vec<Op>,
    /// How many actions it has.
    pub(crate) actions: usize,
    pub(crate) class: Class,
    /// The summary: `context.command`, and the approval's `command`.
    pub(crate) summary: String,
    pub(crate) method: Option<Method>,
    /// The act's settle: its timeout clamped to the wait cap less the act's
    /// own waits and dwells, and at run time to what its waits after keys leave of that.
    pub(crate) settle: Terms,
    /// The wait cap less the act's own waits: what its waits after keys and its settle share.
    pub(crate) room: Duration,
    /// What its waits after keys ([`Op::Seen`]) may take in all.
    pub(crate) seen: Duration,
    /// `settle.ignore`, in screen pixels.
    pub(crate) ignore: Vec<Rect>,
    /// Where its pointer actions act, in screen pixels: the stale check's targets.
    pub(crate) targets: Vec<(u16, u16)>,
    /// Where it starts with the pointer, when a pointer action comes before any key: the window
    /// there is the act's (`context.window`, `xwindow.rs`), the one it clicks in.
    pub(crate) start: Option<(u16, u16)>,
    /// Each action, as a decision of the act's rest needs it.
    pub(crate) steps: Vec<Step>,
    /// Where the window the act is in may have changed since it was decided: before the op at
    /// `.0`, action `.1` and those after it are decided again in the window then ([`Redecide`]).
    pub(crate) points: Vec<(usize, usize)>,
    /// Its presses after its first action, in their order.
    pub(crate) presses: Vec<Press>,
    /// The field and the secret its `type_secret` types: then it is the act's only action.
    pub(crate) secret: Option<SecretField>,
    /// What its watchers are shown of it as it goes.
    pub(crate) shown: Shown,
}

/// What an act shows its watchers as it goes, each by the index of the op
/// it goes just before, in op order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Shown {
    /// Each action's `Act`, before its first press, wheel notch or key.
    pub(crate) acts: Vec<(usize, Act)>,
    /// Each pointer action that presses or scrolls, by its first op and its point: where Follow
    /// along shows it first ([`FOLLOW_PACE`]).
    pub(crate) targets: Vec<(usize, (u16, u16))>,
}

impl Shown {
    /// `act` of `kind`, before the op at `op`.
    fn act(&mut self, op: usize, kind: ActKind, fill: impl FnOnce(&mut Act)) {
        let mut act = Act::new(kind);
        fill(&mut act);
        self.acts.push((op, act));
    }
}

/// One action of a plan: its part of the summary, whether it is a key's, and where its targets
/// start in the plan's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) part: String,
    pub(crate) keyboard: bool,
    pub(crate) targets: usize,
}

/// What a decision of an act's rest knows of it: its class, summary, targets, and where it starts
/// with the pointer (as [`Plan`]'s).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rest {
    pub(crate) class: Class,
    pub(crate) summary: String,
    pub(crate) targets: Vec<(u16, u16)>,
    pub(crate) start: Option<(u16, u16)>,
}

impl Plan {
    /// The act of a plan's `steps` and `targets` from action `from` on, as a new act.
    pub(crate) fn rest_of(steps: &[Step], targets: &[(u16, u16)], from: usize) -> Rest {
        let steps = steps.get(from..).unwrap_or_default();
        let first = steps.first().map_or(targets.len(), |s| s.targets);
        let keyboard = steps.iter().any(|s| s.keyboard);
        // As compile's `start`: the first target of a pointer action before any key.
        let mut start = None;
        for (i, s) in steps.iter().enumerate() {
            if s.keyboard {
                break;
            }
            let end = steps.get(i + 1).map_or(targets.len(), |n| n.targets);
            if s.targets < end {
                start = targets.get(s.targets).copied();
                break;
            }
        }
        let parts: Vec<String> = steps.iter().map(|s| s.part.clone()).collect();
        Rest {
            class: if keyboard {
                Class::Keyboard
            } else {
                Class::Pointer
            },
            summary: summary(&parts),
            targets: targets.get(first..).unwrap_or_default().to_vec(),
            start,
        }
    }
}

/// Decides an act's rest again where the window it is in may have changed (`Plan::points`):
/// `Some(why)` when it doesn't go on, which the act's result says (`stopped`).
pub(crate) trait Redecide: Send {
    fn rest(
        &mut self,
        from: usize,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + '_>>;
}

/// Checks each action's meaning against the session as it is (its screen, its image, the
/// pointer's position), and makes the plan. `keys` is how it types text. `cap` bounds the
/// total wait.
pub(crate) fn compile(
    args: &ActArgs,
    screen: (u16, u16),
    profile: (u16, u16),
    pointer: Option<(u16, u16)>,
    keys: Keys,
    cap: Duration,
) -> Result<Plan, ApiError> {
    let image = image_of(screen, profile);
    let mut ops = Vec::new();
    let mut parts = Vec::new();
    let mut targets = Vec::new();
    let mut class = Class::Pointer;
    let mut pointer = pointer;
    // Whether the plan has placed the pointer yet. Until it has, an action at the pointer acts
    // at the session's position as the act is checked, which the summary names: the plan moves
    // there first, so that what runs is what was decided even when another act moves the
    // pointer between this act's check and its run.
    let mut placed = false;
    let mut total_wait = 0u64;
    // Keys the act holds at this point, in press order: Shift_L isn't added around a shifted
    // character while a modifier is among them.
    let mut held: Vec<u32> = Vec::new();
    let (mut typed, mut us, mut other) = (false, 0usize, 0usize);
    let mut start = None;
    let mut keyed = false;
    let mut steps: Vec<Step> = Vec::with_capacity(args.actions.len());
    let mut points = Vec::new();
    let mut presses = Vec::new();
    // Whether an action since the last point may have changed the window the act is in: a
    // click, a button, a drag, a key, or a typed Return or Tab, the page or the focus they move;
    // or a wait, while which a page an earlier act opened may load (the act after a click that
    // returned at once).
    let mut moved = false;
    let mut secret = None;
    let mut shown = Shown::default();
    for (i, a) in args.actions.iter().enumerate() {
        let before = targets.len();
        let first = ops.len();
        // A point: the window may have changed, or this action acts at a point of its own,
        // which may be in another window. Not before a wait: after it.
        let own = (a.x.is_some() && a.y.is_some()) || a.kind == ActionType::Drag;
        if i > 0 && a.kind != ActionType::Wait && (moved || own) {
            points.push((ops.len(), i));
            moved = false;
        }
        let what = format!("actions[{i}] ({})", a.kind.name());
        let fields = a.kind.fields();
        if let Some(f) = a.present().into_iter().find(|f| !fields.contains(f)) {
            return Err(ApiError::invalid(format!("{what} takes no {f}")));
        }
        let at = match (a.x, a.y) {
            (Some(x), Some(y)) => Some(point_to_screen((x, y), args.space, image, screen)?),
            (None, None) => None,
            _ => {
                return Err(ApiError::invalid(format!("{what}: x and y come together")));
            }
        };
        let required = |name: &str, present: bool| {
            if present {
                Ok(())
            } else {
                Err(ApiError::invalid(format!("{what} needs {name}")))
            }
        };
        // A pointer action acts at x, y, or where the pointer is: that point is a target.
        let mut here =
            |at: Option<(u16, u16)>, ops: &mut Vec<Op>| -> Result<(u16, u16), ApiError> {
                match (at, pointer) {
                    (Some(p), _) | (None, Some(p)) => {
                        if at.is_some() || !placed {
                            ops.push(Op::Move(p.0, p.1));
                        }
                        pointer = Some(p);
                        placed = true;
                        targets.push(p);
                        Ok(p)
                    }
                    (None, None) => Err(ApiError::invalid("no pointer position yet: give x and y")),
                }
            };
        let button = a.button.unwrap_or_default();
        match a.kind {
            ActionType::Move => {
                required("x and y", at.is_some())?;
                let (x, y) = here(at, &mut ops)?;
                parts.push(format!("move {x},{y}"));
            }
            ActionType::Click => {
                let (x, y) = here(at, &mut ops)?;
                let count = a.count.unwrap_or(1);
                if count == 3 && keys == Keys::Windows && args.actions.get(i + 1).is_some_and(over)
                {
                    return Err(ApiError::invalid(JOINS_TEXT));
                }
                shown.targets.push((first, (x, y)));
                shown.act(ops.len(), ActKind::Click, |s| {
                    s.at = Some((x, y));
                    s.button = Some(button.bit());
                    s.count = Some(count as u16);
                });
                for n in 0..count {
                    if n > 0 {
                        ops.push(Op::Wait(CLICK_GAP_MS));
                        total_wait += CLICK_GAP_MS;
                    }
                    ops.push(Op::Button(button.bit(), true));
                    ops.push(Op::Button(button.bit(), false));
                }
                let next = args.actions.get(i + 1).map(|n| n.kind);
                if matches!(
                    next,
                    Some(ActionType::Key | ActionType::KeyDown | ActionType::Type)
                ) {
                    ops.push(Op::Seen(CLICK_SEEN_MS));
                }
                parts.push(format!("click {x},{y} {} x{count}", button.name()));
            }
            ActionType::Down | ActionType::Up => {
                let (x, y) = here(at, &mut ops)?;
                let down = a.kind == ActionType::Down;
                shown.targets.push((first, (x, y)));
                let kind = if down { ActKind::Down } else { ActKind::Up };
                shown.act(ops.len(), kind, |s| {
                    s.at = Some((x, y));
                    s.button = Some(button.bit());
                });
                ops.push(Op::Button(button.bit(), down));
                parts.push(format!("{} {x},{y} {}", a.kind.name(), button.name()));
            }
            ActionType::Drag => {
                let path = a.path.as_deref().unwrap_or_default();
                required("path", !path.is_empty())?;
                let dwell = a.dwell_ms.unwrap_or(50);
                let points = path
                    .iter()
                    .map(|p| point_to_screen((p.x, p.y), args.space, image, screen))
                    .collect::<Result<Vec<_>, _>>()?;
                targets.extend_from_slice(&points);
                let (start, last) = (points[0], points[points.len() - 1]);
                shown.targets.push((first, start));
                ops.push(Op::Move(start.0, start.1));
                shown.act(ops.len(), ActKind::Drag, |s| {
                    s.button = Some(button.bit());
                    s.path = Some(points.clone());
                });
                ops.push(Op::Button(button.bit(), true));
                for p in &points[1..] {
                    ops.push(Op::Wait(dwell));
                    ops.push(Op::Move(p.0, p.1));
                }
                ops.push(Op::Wait(dwell));
                ops.push(Op::Button(button.bit(), false));
                pointer = Some(last);
                placed = true;
                total_wait += dwell * points.len() as u64;
                parts.push(format!(
                    "drag {},{} to {},{} {} ({} points)",
                    start.0,
                    start.1,
                    last.0,
                    last.1,
                    button.name(),
                    points.len()
                ));
            }
            ActionType::Scroll => {
                let (dx, dy) = (a.dx.unwrap_or(0), a.dy.unwrap_or(0));
                if dx == 0 && dy == 0 {
                    return Err(ApiError::invalid(format!(
                        "{what} doesn't move: give dx or dy"
                    )));
                }
                let (x, y) = here(at, &mut ops)?;
                shown.targets.push((first, (x, y)));
                shown.act(ops.len(), ActKind::Scroll, |s| {
                    s.at = Some((x, y));
                    s.dx = (dx != 0).then_some(dx);
                    s.dy = (dy != 0).then_some(dy);
                });
                let vertical = if dy > 0 {
                    WheelStep::Down
                } else {
                    WheelStep::Up
                };
                let horizontal = if dx > 0 {
                    WheelStep::Right
                } else {
                    WheelStep::Left
                };
                ops.extend((0..dy.unsigned_abs()).map(|_| Op::Wheel(vertical)));
                ops.extend((0..dx.unsigned_abs()).map(|_| Op::Wheel(horizontal)));
                parts.push(format!("scroll {x},{y} dx={dx} dy={dy}"));
            }
            ActionType::Key => {
                let on_vnc = keys == Keys::Vnc;
                let keys = a.keys.as_deref().unwrap_or_default();
                required("keys", a.keys.is_some())?;
                let mut syms = chord(keys)?;
                let mut shift = held.contains(&SHIFT_L);
                for k in &mut syms {
                    if shift && on_vnc {
                        *k = under_shift(*k);
                    }
                    shift |= *k == SHIFT_L;
                }
                shown.act(ops.len(), ActKind::Key, |s| {
                    s.keys = Some(chord_label(keys))
                });
                ops.extend(syms.iter().map(|&k| Op::Key(k, true)));
                ops.extend(syms.iter().rev().map(|&k| Op::Key(k, false)));
                // A chord or a key that isn't text may move the focus (Ctrl+L to the address bar,
                // Return to the next page, Tab to the next field) a moment after it goes: the
                // act's next action waits until the screen shows it, as a person's hands do. Not
                // after a key that only edits, before a wait of the act's own, nor after its last
                // action.
                let next = args.actions.get(i + 1).map(|n| n.kind);
                if moves_focus(&syms) && next.is_some_and(|k| k != ActionType::Wait) {
                    ops.push(Op::Seen(KEY_SEEN_MS));
                }
                class = Class::Keyboard;
                parts.push(format!("key {keys}"));
            }
            ActionType::KeyDown | ActionType::KeyUp => {
                let key = a.key.as_deref().unwrap_or_default();
                required("key", a.key.is_some())?;
                let mut sym = key_name(key)?;
                let down = a.kind == ActionType::KeyDown;
                if keys == Keys::Vnc {
                    let shifted = under_shift(sym);
                    // A release is the press's, whether or not Shift is still held.
                    if (down && held.contains(&SHIFT_L)) || (!down && held.contains(&shifted)) {
                        sym = shifted;
                    }
                }
                let kind = if down {
                    ActKind::KeyDown
                } else {
                    ActKind::KeyUp
                };
                shown.act(ops.len(), kind, |s| s.keys = Some(chord_label(key)));
                if down {
                    held.push(sym);
                } else if let Some(i) = held.iter().rposition(|&k| k == sym) {
                    held.remove(i);
                }
                ops.push(Op::Key(sym, down));
                class = Class::Keyboard;
                parts.push(format!("{} {key}", a.kind.name()));
            }
            ActionType::Type => {
                let text = a.text.as_deref().unwrap_or_default();
                required("text", a.text.is_some())?;
                // Under a held modifier each is the key it is on, as in a chord.
                let chord = held.iter().any(|&k| modifier(k));
                let keys = match keys {
                    Keys::Windows if chord => Keys::Rdp,
                    keys => keys,
                };
                // How many characters, never the text: the screen shows what it shows.
                let count = text.chars().count() as u16;
                shown.act(ops.len(), ActKind::Type, |s| s.count = Some(count));
                let syms = text_keysyms(text)?;
                if keys == Keys::Vnc {
                    let new = unkeyed(syms.iter().map(|&(_, sym)| sym));
                    if !new.is_empty() {
                        ops.extend(new.into_iter().map(|sym| Op::Key(sym, false)));
                        ops.push(Op::Wait(NEW_KEY_MS));
                        total_wait += NEW_KEY_MS;
                    }
                }
                for (c, sym) in syms {
                    let (sym, shifted) = keys.of(c, sym);
                    let shifted = shifted && !chord;
                    let key = keys != Keys::Windows && layout::us_key(c).is_some();
                    if key || sym == RETURN || sym == TAB {
                        us += 1;
                    } else {
                        other += 1;
                    }
                    if shifted {
                        ops.push(Op::Key(SHIFT_L, true));
                    }
                    ops.push(Op::Key(sym, true));
                    ops.push(Op::Key(sym, false));
                    if shifted {
                        ops.push(Op::Key(SHIFT_L, false));
                    }
                }
                typed = true;
                class = Class::Keyboard;
                parts.push(format!(
                    "type {}",
                    serde_json::to_string(text).expect("a string serializes")
                ));
            }
            ActionType::TypeSecret => {
                // Alone: the person confirms one secret into one field, the act's every input.
                if args.actions.len() > 1 {
                    return Err(ApiError::invalid(format!(
                        "{what} is its act's only action: send the others in acts of their own"
                    )));
                }
                let name = a.secret.clone().unwrap_or_default();
                required("ref", a.secret.is_some())?;
                let region = a
                    .region
                    .ok_or_else(|| ApiError::invalid(format!("{what} needs region")))?;
                let field = region_to_screen(region, args.space, image, screen)?;
                // A click at the field's centre gives it the focus, so that the secret goes
                // into the field the person confirmed, whatever had the focus before.
                let centre = (
                    field.x + (field.width - 1) / 2,
                    field.y + (field.height - 1) / 2,
                );
                let (x, y) = here(Some(centre), &mut ops)?;
                shown.targets.push((first, (x, y)));
                shown.act(ops.len(), ActKind::Click, |s| {
                    s.at = Some((x, y));
                    s.button = Some(Button::Left.bit());
                    s.count = Some(1);
                });
                ops.push(Op::Button(Button::Left.bit(), true));
                ops.push(Op::Button(Button::Left.bit(), false));
                shown.act(ops.len(), ActKind::TypeSecret, |_| {});
                ops.push(Op::Secret(keys));
                class = Class::Secret;
                parts.push(format!(
                    "type_secret {} into {},{} {}x{} (clicked at {x},{y})",
                    serde_json::to_string(&name).expect("a string serializes"),
                    field.x,
                    field.y,
                    field.width,
                    field.height
                ));
                secret = Some(SecretField {
                    name,
                    region: field,
                });
            }
            ActionType::Wait => {
                required("ms", a.ms.is_some())?;
                let ms = a.ms.unwrap_or(0);
                ops.push(Op::Wait(ms));
                total_wait += ms;
                parts.push(format!("wait {ms}ms"));
            }
        }
        if start.is_none() && !keyed {
            start = targets.get(before).copied();
        }
        keyed |= class != Class::Pointer;
        let keyboard = matches!(
            a.kind,
            ActionType::Key
                | ActionType::KeyDown
                | ActionType::KeyUp
                | ActionType::Type
                | ActionType::TypeSecret
        );
        moved |= match a.kind {
            ActionType::Click
            | ActionType::Down
            | ActionType::Up
            | ActionType::Drag
            | ActionType::Key
            | ActionType::KeyDown
            | ActionType::KeyUp
            | ActionType::TypeSecret => true,
            ActionType::Type => a
                .text
                .as_deref()
                .is_some_and(|t| t.contains(['\n', '\r', '\t'])),
            ActionType::Wait => true,
            ActionType::Move | ActionType::Scroll => false,
        };
        if i > 0
            && matches!(
                a.kind,
                ActionType::Click | ActionType::Down | ActionType::Drag
            )
        {
            presses.push(Press {
                op: first,
                action: i,
                at: targets[before],
            });
        }
        steps.push(Step {
            part: parts.last().cloned().unwrap_or_default(),
            keyboard,
            targets: before,
        });
    }
    let cap_ms = cap.as_millis() as u64;
    if total_wait > cap_ms {
        return Err(ApiError::invalid(format!(
            "the act waits {total_wait} ms in all; a call may wait at most {cap_ms} ms"
        )));
    }
    // The waits after keys that move the focus are the edge's own, so they never refuse an act.
    // They share what the act's waits leave of the cap with its settle: in all, they take the
    // part the settle's timeout doesn't, or half when that is less, and the settle gets what they
    // didn't take (`Desk::act_with`), so that the act returns before its host stops waiting for
    // it, and its screenshot comes after a settle of its own.
    let room = crate::settle::act_timeout(Duration::MAX, cap, Duration::from_millis(total_wait));
    let settle = args.settle.terms(Until::ChangeThenQuiet, room);
    let seen = if ops.iter().any(|op| matches!(op, Op::Seen(_))) {
        room.saturating_sub(settle.timeout).max(room / 2)
    } else {
        Duration::ZERO
    };
    let method = match (typed, keys) {
        (false, _) => None,
        (true, Keys::Vnc) => Some(Method::Keysym),
        (true, _) => Method::rdp(us, other),
    };
    let ignore = ignore_to_screen(&args.settle.ignore, args.space, image, screen)?;
    Ok(Plan {
        ops,
        actions: args.actions.len(),
        class,
        summary: summary(&parts),
        method,
        settle,
        room,
        seen,
        ignore,
        targets,
        start,
        steps,
        points,
        presses,
        secret,
        shown,
    })
}

/// The parts joined by `; `, whole: a person confirms what they read here, and a policy matches it,
/// so that nothing at an act's end goes unseen. A request bounds it: 32 texts of 4,096 characters,
/// about 512 KiB (`the_longest_act_is_held_whole_and_recorded_in_every_place` says what each place
/// it goes to makes of that).
pub(crate) fn summary(parts: &[String]) -> String {
    parts.join("; ")
}

// ---------------------------------------------------------------------------------------------
// Observations

/// A picture's tile hashes, shared; its `Debug` gives their count.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Tiles(pub(crate) Arc<Vec<u64>>);

impl std::fmt::Debug for Tiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tiles({})", self.0.len())
    }
}

/// A lane's base: the screen and tile hashes of the newest observation
/// returned in it, and whether the next act is checked against its tiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Base {
    pub(crate) frame: u64,
    pub(crate) screen: (u16, u16),
    pub(crate) tiles: Tiles,
    /// The tiles active when it was taken, on its screen's grid: the states they show then are
    /// what they blink between (`Memory::bound_step`).
    pub(crate) active: TileSet,
    pub(crate) armed: bool,
    /// Its image's SHA-256, in hex; `None` when it returned no image.
    pub(crate) sha256: Option<String>,
    /// Its image's media type: `image/png`, or `image/jpeg` for one over `max_bytes` as a PNG.
    pub(crate) mime_type: Option<&'static str>,
}

impl Base {
    /// What an `evidence` or `approval` event's `based_on` says of it.
    pub(crate) fn based_on(&self) -> Value {
        json!({"frame": self.frame, "sha256": self.sha256, "mime_type": self.mime_type})
    }
}

/// Why an act stopped before a press on a page its agent never saw ([`unseen`]).
pub(crate) const UNSEEN: &str = "the screen became a page you haven't seen, and this would have \
     pressed something on it";

/// How long an act waits before a press for a page it never saw to become one it did.
const PAGE_DRAWN: Duration = Duration::from_millis(500);

/// A whole screen: its size, its tiles' hashes and how its cells look ([`salsa_ipc::frame::CELL`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Look {
    pub(crate) screen: (u16, u16),
    pub(crate) tiles: Tiles,
    pub(crate) cells: Cells,
}

/// A picture's cell hashes, shared; its `Debug` gives their count.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Cells(pub(crate) Arc<Vec<u16>>);

impl std::fmt::Debug for Cells {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cells({})", self.0.len())
    }
}

/// What an act's lane has seen, which the act is checked against.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sight<'a> {
    pub(crate) base: &'a Base,
    pub(crate) blinks: &'a Blinks,
    /// The screens it was shown, the newest last.
    pub(crate) looks: &'a [Look],
}

/// How many tiles a screen differs in, at least, from every one its agent was shown, to be
/// another page ([`unseen`]).
const ANOTHER_PAGE: usize = 8;

/// How far from the point of a press, each way, is what it presses: a word of its label, without
/// the line above or below.
const PRESSED: (u16, u16) = (12, 6);

/// How much lighter or darker half a cell may be, of 255, and look the same: Chromium smooths a
/// page's text in greys instead of colours after a dialog over it closed. In 1,108 later presses of
/// recorded runs, what was seen before was 13 off at most, a visited link's new colour among it,
/// and what another page had there 22 at least.
const LOOKS_SAME: u8 = 18;

/// How unlike two cells ([`salsa_ipc::frame::Observation::cells`]) are: by their halves' lightness,
/// the most.
fn unlike(a: Option<&u16>, b: Option<&u16>) -> u8 {
    let (Some(a), Some(b)) = (a, b) else {
        return u8::MAX;
    };
    let ([a1, a2], [b1, b2]) = (a.to_be_bytes(), b.to_be_bytes());
    a1.abs_diff(b1).max(a2.abs_diff(b2))
}

/// Whether a press at `at` on the screen `now` would land on a page none of `looks` showed. Each
/// of them shows something else at the place itself ([`PRESSED`]), and differs in
/// [`ANOTHER_PAGE`] tiles or more: so neither a page it was shown before is one, with a link's
/// new colour, a typed field or a focus ring since, nor what a press itself changed there. The
/// tiles of `moving` are no sign.
pub(crate) fn unseen(looks: &[Look], now: &Look, at: (u16, u16), moving: &TileSet) -> bool {
    if moving.tile_at(at).is_none_or(|i| moving.contains(i)) {
        return false;
    }
    let place = Rect {
        x: at.0.saturating_sub(PRESSED.0),
        y: at.1.saturating_sub(PRESSED.1),
        width: 2 * PRESSED.0,
        height: 2 * PRESSED.1,
    };
    let (width, height) = now.screen;
    let same_place = |look: &Look| {
        salsa_ipc::frame::cells_of(place, width, height)
            .all(|i| unlike(look.cells.0.get(i), now.cells.0.get(i)) <= LOOKS_SAME)
    };
    let same_page = |look: &Look| {
        let differ = |&i: &usize| !moving.contains(i) && look.tiles.0.get(i) != now.tiles.0.get(i);
        let tiles = 0..now.tiles.0.len();
        tiles.filter(differ).nth(ANOTHER_PAGE - 1).is_none()
    };
    !looks
        .iter()
        .any(|look| look.screen == now.screen && (same_place(look) || same_page(look)))
}

/// The states each tile, by index, was seen blinking in: a caret's on and off.
pub(crate) type Blinks = std::collections::HashMap<usize, Vec<u64>>;

/// The most states a tile is kept blinking in: a caret has two, and Chromium's on dev-vnc four, a
/// pixel beside it being one of two whites in each. A tile seen in more animates; it doesn't blink.
pub(crate) const BLINK_STATES: usize = 8;
/// How long a hold watches a screen that changed in the last second for tiles that blink
/// (`Desk::approval_screen`): at least the first, more than a caret's on or off (Chromium's
/// 0.6 s); then while a tile that changed hasn't come back, up to the second, a caret's
/// whole blink and more.
const BLINK_WATCH: (Duration, Duration) = (Duration::from_millis(800), Duration::from_millis(1600));
/// How often the watch reads the tiles.
const BLINK_POLL: Duration = Duration::from_millis(100);
/// How long after an act's window a hold takes its screen (`Desk::approval_screen`), so that what
/// the act makes a page draw late is in the screen the person confirms: a spell checker's
/// underline under what a `type` typed, which Chromium draws about a second after the act's
/// screen.
const HOLD_AFTER_ACT: Duration = Duration::from_millis(2000);

/// The screen as a confirmed act's step is read against it (`Memory::bound_step`), at its hold or
/// its turn: its size, its tile hashes and the tiles active.
#[derive(Clone, Copy)]
pub(crate) struct Now<'a> {
    pub(crate) screen: (u16, u16),
    pub(crate) tiles: &'a [u64],
    pub(crate) active: &'a TileSet,
}

/// The stale refusal's messages.
pub(crate) const STALE_TILES: &str = "the screen changed under the act's target since your last \
     look at it; nothing ran: look at this screen and act again";
pub(crate) const STALE_DISPLAY: &str = "the screen's size changed since your last look at it; \
     nothing ran: look at this screen and act again";

/// The refusals of a confirmed act whose binding no longer holds.
pub(crate) const STALE_STEP: &str = "the act's step changed after it was held for confirmation (a \
     newer screen, another act, or a person's control); nothing ran: look at this screen and act \
     again, which asks for a new confirmation";
pub(crate) const STALE_SCREEN: &str = "the screen changed under the act after it was held for \
     confirmation; nothing ran: look at this screen and act again, which asks for a new \
     confirmation";
/// The same refusals of an act a grace hold held, whose binding is checked
/// as a confirmed act's: no one confirmed it, and acting again holds it for its grace again.
pub(crate) const STALE_STEP_GRACE: &str = "the act's step changed while it was held for its grace \
     (a newer screen, another act, or a person's control); nothing ran: look at this screen and \
     act again, which holds it for its grace again";
pub(crate) const STALE_SCREEN_GRACE: &str = "the screen changed under the act while it was held \
     for its grace; nothing ran: look at this screen and act again, which holds it for its grace \
     again";

/// What an approval of an act binds: the lane's step when it was held (its F
/// the newest look that changed more than what only blinks: `Memory::bound_step`), the screen's size,
/// and the hash of each bound tile in the approval's screen. Its `Debug` gives no hash, and no hash
/// leaves the gateway.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Bound {
    pub(crate) step: String,
    pub(crate) screen: (u16, u16),
    /// Each bound tile's index on the screen's grid, and its hash.
    pub(crate) tiles: Vec<(usize, u64)>,
    /// `binds: "screen"`: every tile but those active at the hold (every tile, when all of them
    /// were); else the tiles under the targets, less the active ones.
    pub(crate) whole: bool,
    /// The act's targets at the hold, in screen pixels: the confirmed act runs only at these.
    pub(crate) targets: Vec<(u16, u16)>,
    /// The bound tiles the hold's watch saw blink: each one's states, its hash at the hold among
    /// them, which it may show at the turn.
    pub(crate) blinks: Vec<(usize, Vec<u64>)>,
}

impl std::fmt::Debug for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bound")
            .field("step", &self.step)
            .field("screen", &self.screen)
            .field("tiles", &self.tiles.len())
            .field("whole", &self.whole)
            .field("targets", &self.targets.len())
            .finish()
    }
}

impl Bound {
    /// `binds`, as the approval's item names it.
    pub(crate) fn binds(&self) -> &'static str {
        if self.whole { "screen" } else { "targets" }
    }
}

/// An approval's binding of an act whose `targets` (screen pixels) act on a
/// picture of `screen` with tile `hashes`: the tile under each target less the `active` ones, when
/// one remains; else every tile but the active ones; and when every tile is active, every tile.
/// It is never empty while `hashes` isn't. Nothing the agent sends narrows it.
#[cfg(test)]
pub(crate) fn bind(
    step: String,
    screen: (u16, u16),
    hashes: &[u64],
    targets: &[(u16, u16)],
    active: &TileSet,
) -> Bound {
    bind_with(step, screen, hashes, targets, None, active)
}

/// [`bind`], and with a `type_secret`'s `field` (screen pixels), every tile of the field too, less
/// the active ones: the secret goes only into the field the
/// person saw.
pub(crate) fn bind_with(
    step: String,
    screen: (u16, u16),
    hashes: &[u64],
    targets: &[(u16, u16)],
    field: Option<Rect>,
    active: &TileSet,
) -> Bound {
    // The active tiles on this screen's grid: none when the record's grid is another size's.
    let mut still = TileSet::empty(screen);
    still.union(active);
    let mut tiles: Vec<(usize, u64)> = Vec::new();
    let add = |i: usize, tiles: &mut Vec<(usize, u64)>| {
        if !still.contains(i)
            && !tiles.iter().any(|&(t, _)| t == i)
            && let Some(&h) = hashes.get(i)
        {
            tiles.push((i, h));
        }
    };
    for &p in targets {
        if let Some(i) = still.tile_at(p) {
            add(i, &mut tiles);
        }
    }
    if let Some(field) = field {
        let mut own = TileSet::empty(screen);
        own.add_rect(field);
        for i in (0..hashes.len()).filter(|&i| own.contains(i)) {
            add(i, &mut tiles);
        }
    }
    let whole = tiles.is_empty();
    if whole {
        tiles = hashes
            .iter()
            .enumerate()
            .filter(|&(i, _)| !still.contains(i))
            .map(|(i, &h)| (i, h))
            .collect();
    }
    if tiles.is_empty() {
        // Every tile is active at the hold: bind them all, so that the act runs only on the
        // picture the person saw, never on a binding of nothing.
        tiles = hashes.iter().copied().enumerate().collect();
    }
    Bound {
        step,
        screen,
        tiles,
        whole,
        targets: targets.to_vec(),
        blinks: Vec::new(),
    }
}

/// A confirmed act's binding, and its lane's step before the act counts as a confirmation binds it
/// (`Memory::bound_step`, given the screen then), read at its turn.
#[derive(Clone, Copy)]
pub(crate) struct Confirmed<'a> {
    pub(crate) bound: &'a Bound,
    pub(crate) step: &'a (dyn Fn(Now<'_>) -> String + Send + Sync),
    /// The states its tiles were seen blinking in: by the lane's looks and holds
    /// (`Memory::blinks`), and by its own hold's watch ([`Bound::blinks`]).
    pub(crate) blinks: &'a Blinks,
}

/// An observation, as the edge returns it: the image's PNG or JPEG travels beside it.
/// Its `Debug` never gives the image's bytes ([`Image`]'s doesn't).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Seen {
    pub(crate) frame: u64,
    pub(crate) screen: (u16, u16),
    /// The image, a PNG or a JPEG; `None` when it was left out.
    pub(crate) image: Option<Image>,
    pub(crate) omitted: Option<Omitted>,
    /// The screen rectangle the image shows; `None` for the whole screen.
    pub(crate) region: Option<Rect>,
    /// The pointer on the whole-screen image.
    pub(crate) cursor: Option<(u32, u32)>,
    pub(crate) age_ms: u32,
    /// How long a vnc desktop has left Salsa's question unanswered ([`crate::hub_alive`]), in ms.
    pub(crate) silent_ms: Option<u64>,
    /// How it settled; `None` when it didn't.
    pub(crate) settle: Option<Settled>,
    /// The session's pending events it took, `display_changed` first.
    pub(crate) events: Vec<Event>,
    pub(crate) active_regions: Vec<ActiveRegion>,
    /// The session's image profile: a `display_changed`'s image.
    pub(crate) profile: (u16, u16),
    /// The picture's tile hashes at `frame`: the lane's base.
    pub(crate) tiles: Tiles,
    /// How the picture's cells look at `frame` ([`Look`]).
    pub(crate) cells: Cells,
    /// The tiles active when it was taken, on its screen's grid ([`Base::active`]).
    pub(crate) active: TileSet,
    /// The image's SHA-256, in hex, hashed once when it came.
    pub(crate) sha256: Option<String>,
}

impl Event {
    /// The event's object: four members, the unused ones `null`.
    pub(crate) fn json(&self, profile: (u16, u16)) -> Value {
        match *self {
            Self::DisplayChanged(screen) => {
                let (w, h) = image_of(screen, profile);
                json!({
                    "type": self.name(),
                    "rect": null,
                    "screen": {"width": screen.0, "height": screen.1},
                    "image": {"width": w, "height": h},
                })
            }
            Self::UnsolicitedChange(r) => json!({
                "type": self.name(),
                "rect": r,
                "screen": null,
                "image": null,
            }),
        }
    }
}

impl Seen {
    /// The screen it showed, if it showed all of it.
    pub(crate) fn look(&self) -> Option<Look> {
        (self.region.is_none() && self.image.is_some()).then(|| Look {
            screen: self.screen,
            tiles: self.tiles.clone(),
            cells: self.cells.clone(),
        })
    }

    /// The Observation (MCP's `structuredContent`; REST's body with `data`).
    pub(crate) fn json(&self, with_data: bool) -> Value {
        let image = self.image.as_ref().map(|i| {
            let mut image = json!({
                "width": i.width,
                "height": i.height,
                "mime_type": i.format.media_type(),
                "bytes": i.data.len(),
                "sha256": self.sha256,
            });
            if with_data {
                image["data"] = base64::engine::general_purpose::STANDARD
                    .encode(&i.data)
                    .into();
            }
            image
        });
        json!({
            "frame": self.frame,
            "screen": {"width": self.screen.0, "height": self.screen.1},
            "image": image,
            "omitted": self.omitted.map(Omitted::name),
            "region": self.region,
            "cursor": self.cursor.map(|(x, y)| json!({"x": x, "y": y})),
            "age_ms": self.age_ms,
            "silent_ms": self.silent_ms,
            "settle": self.settle.map(|s| s.json()),
            "events": self.events.iter().map(|e| e.json(self.profile)).collect::<Vec<_>>(),
            "active_regions": self.active_regions.iter().map(ActiveRegion::json).collect::<Vec<_>>(),
        })
    }

    /// The lane's base it makes, armed.
    pub(crate) fn base(&self) -> Base {
        Base {
            frame: self.frame,
            screen: self.screen,
            tiles: self.tiles.clone(),
            active: self.active.clone(),
            armed: true,
            sha256: self.sha256.clone(),
            mime_type: self.image.as_ref().map(|i| i.format.media_type()),
        }
    }

    /// The image in base64 and its media type, for MCP's image item.
    pub(crate) fn image_base64(&self) -> Option<(String, &'static str)> {
        self.image.as_ref().map(|i| {
            (
                base64::engine::general_purpose::STANDARD.encode(&i.data),
                i.format.media_type(),
            )
        })
    }
}

// ---------------------------------------------------------------------------------------------
// The session

/// An agent's desktop session's state, shared by its calls.
pub(crate) struct Desk {
    pub(crate) rdp: bool,
    /// The image profile, fixed at open.
    pub(crate) profile: (u16, u16),
    hub: Hub,
    /// The newest frame composed, and when: settles and drains wake on it.
    composed: watch::Receiver<Option<(u64, Instant)>>,
    /// The screen record.
    screen: Arc<Screen>,
    /// The open's settle, from its first picture until the open takes it: its watcher and the
    /// first picture's arrival.
    opening: Mutex<Option<(Watcher, Instant)>>,
    /// The open's hold on full rate: from the session's start to its first picture. The
    /// open's settle ([`Desk::opening`]) holds it of its own.
    open_hold: Mutex<Option<crate::hub_floor::Hold>>,
    state: Mutex<State>,
    /// Acts run one at a time, in arrival order.
    acts: Arc<tokio::sync::Mutex<()>>,
    /// Cancelled when the session ends: acts stop, and release what they hold.
    ended: CancellationToken,
    /// Why calls fail once it ended: a kill's refusal; else `session_expired`.
    end_error: Mutex<Option<ApiError>>,
    /// Calls in progress: the session doesn't idle out while there are any.
    busy: Arc<AtomicUsize>,
    /// The input lease's revoke: cancelled when the lease leaves the agent,
    /// with the refusal acts get until it comes back.
    revoke: Mutex<Revoke>,
    /// The session's `fail_closed` N, for the refusal of an act while input is frozen.
    freeze_after_s: u32,
    /// The fields a `type_secret` typed into, blanked in every image of the screen the edge
    /// takes until they are gone: the desktop's, which every
    /// agent session on it shares.
    blanks: Blanks,
    /// The session's records, on their way to its recording: where a blank ended is marked there,
    /// and what a screen greyed.
    records: tokio::sync::mpsc::UnboundedSender<crate::calls::Rec>,
    /// What the recording's last `secret_blanks` said is greyed, and the fields typed since.
    greyed: Mutex<Greyed>,
    /// The typings begun on this desk, counted once their blank is kept ([`Desk::unread_blank`]):
    /// a screen whose blanks were read before one isn't recorded, as it may lack the field its
    /// `secret_typed` marks.
    typings: AtomicU64,
    pub(crate) handle: String,
}

/// What a desk's recording marks as greyed ([`salsa_rec::blanks`]).
#[derive(Debug, Default)]
struct Greyed {
    /// What its last `secret_blanks` said: the fields where a screen had them, and where what the
    /// typings drew was found; nothing before one.
    fields: Vec<Rect>,
    inks: Vec<Rect>,
    /// The fields typed since, where typed, until their end: a mark between the agent's screens
    /// ([`Desk::inks_greyed`]) greys them as their `secret_typed` did.
    typed: Vec<Rect>,
}

/// A field a `type_secret` typed into: blanked in the screen's images wherever it is until it is
/// gone, from the tiles as they were once it was typed (after the act's settle, when it had one).
/// It is found by what is around it ([`Blank::around`]), never by what it shows, so that its dots
/// shown as text, its text selected or drawn again in other colours stay blanked: in place, or
/// moved with what is around it (a form that moved, a terminal's lines that scrolled; the field is
/// blanked there, and its new prompt in the field's old place shows). It is gone when the screen's
/// size changes, or when what is around it is nowhere (the page or the dialog went, the terminal
/// scrolled it off). Nothing printed beside it ends it: a form's answer under it, its focus ring
/// gone. A field with nothing around it to tell (fewer than two blocks of it are the screen's
/// alone) stays in place until more than half the tiles around it ([`ring`]) changed, or every
/// tile of the field itself changed and one around it did too.
///
/// What the typing drew (its [`Ink`]s: an echo, dots), in the field or wherever its keys went (a
/// terminal's cursor), is blanked wherever `salsa frame` finds it, or what was around it, for as
/// long as the desktop's blanks are kept ([`DesktopBlanks`]): after its field is gone, and after a
/// terminal scrolled it or a form moved it, so that the secret never shows.
///
/// The blanks are the desktop's ([`Blanks`]): a new session on it, or one reopened, blanks what an
/// earlier one typed, on any node, and after a restart of the server too ([`DesktopBlanks`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Blank {
    /// The typing's, at random, so that no other node's is the same: its act alone takes its
    /// tiles and what it drew.
    typing: u64,
    /// In screen pixels, where it was typed.
    pub(crate) field: Rect,
    pub(crate) screen: (u16, u16),
    /// The field's own tiles, and their hashes once it was typed.
    own: Vec<(usize, u64)>,
    /// The tiles around the field, and their hashes once it was typed.
    ring: Vec<(usize, u64)>,
    /// What was around the field once it was typed ([`salsa_ipc::frame::TileHashes::around`]):
    /// where it is found, the field is.
    pub(crate) around: Option<Ink>,
    /// Whether the field is blanked: until it is gone.
    pub(crate) pinned: bool,
    /// Where the field is now, from where it was typed: as the newest look found it.
    pub(crate) moved: (i32, i32),
    /// What the typing drew, in the field or wherever its keys went.
    pub(crate) inks: Vec<Ink>,
}

impl Blank {
    /// Where the field is on a screen of `size` whose tiles are `hashes`, what was around it
    /// found at `around` (`None`: not looked for): its offset from where it was typed, the
    /// best-matched place; `None` when it is gone.
    fn place(
        &self,
        size: (u16, u16),
        hashes: &[u64],
        around: Option<&[(i32, i32)]>,
    ) -> Option<(i32, i32)> {
        if size != self.screen {
            return None;
        }
        // What was around it found: the field is there, whatever it shows and whatever changed
        // beside it (a form's answer printed under it, its focus ring gone).
        if let Some(places) = around {
            return places.first().copied();
        }
        let changed = |tiles: &[(usize, u64)]| {
            tiles
                .iter()
                .filter(|&&(i, h)| hashes.get(i) != Some(&h))
                .count()
        };
        let (ring, own) = (changed(&self.ring), changed(&self.own));
        let gone = ring * 2 > self.ring.len()
            || (!self.own.is_empty() && own == self.own.len() && ring > 0);
        (!gone).then_some((0, 0))
    }

    /// The field where it is now, clipped to the screen: `None` when none of it is on it.
    fn now(&self) -> Option<Rect> {
        let (x0, y0) = (
            i32::from(self.field.x) + self.moved.0,
            i32::from(self.field.y) + self.moved.1,
        );
        let x1 = (x0 + i32::from(self.field.width)).min(self.screen.0.into());
        let y1 = (y0 + i32::from(self.field.height)).min(self.screen.1.into());
        let (x0, y0) = (x0.max(0), y0.max(0));
        (x0 < x1 && y0 < y1).then(|| Rect {
            x: x0 as u16,
            y: y0 as u16,
            width: (x1 - x0) as u16,
            height: (y1 - y0) as u16,
        })
    }
}

/// A desktop's blanks ([`Blank`]), which every agent session on it shares.
pub(crate) type Blanks = Arc<DesktopBlanks>;

/// The `held` kind a desktop's blanks are kept under in the store, by the hash of its target's
/// name ([`DesktopBlanks`]).
const BLANKS_KIND: &str = "desktop-blanks";
/// The version of what [`DesktopBlanks`] keeps in the store, which an edge reads only of its own.
const BLANKS_VERSION: u32 = 1;
/// How long a desktop's blanks are kept in the store after they last changed.
const BLANKS_KEPT_S: i64 = 30 * 24 * 3600;

/// A desktop's blanks, kept where the edge finds them after a restart and every node of it finds
/// them at once: the store, when the edge has one, sealed with the edge's key (as a sign-in's
/// state, `crate::db`), under the hash of the desktop target's name.
/// What is kept is each field, whether it is pinned,
/// its tiles and what is around it, and its inks' boxes and block hashes: never a value.
///
/// The store's are the blanks: every observation reads them ([`Self::read`]), and every change is
/// made to them as the store has them, in one transaction ([`Self::change`]), so that a session on
/// any node blanks what one on another typed since, and no node's older copy takes the place of a
/// newer typing's blank. None left removes them.
///
/// Without a store they are this edge's memory alone. While the store fails, a change that
/// couldn't be written is kept in memory, joins what the store has when it is read, and is
/// written with the next change; the log says so.
#[derive(Debug, Default)]
pub(crate) struct DesktopBlanks {
    /// As last read or changed.
    here: Mutex<Here>,
    /// The store and the id they are kept under there.
    store: Option<(crate::db::Db, [u8; 32])>,
}

/// [`DesktopBlanks`] as this edge last had them.
#[derive(Debug, Default)]
struct Here {
    list: Vec<Blank>,
    /// Whether a change of them couldn't be written to the store.
    unwritten: bool,
}

/// A typing's blank while the store writes it ([`Desk::unread_blank`]). Dropped before the write
/// was awaited to its end, its call was dropped and nothing will be typed: once written, the
/// blank is taken out again, and the field's earlier blanks are as they were.
struct Unread {
    blanks: Blanks,
    typing: u64,
    /// The write, which gives the field's blanks as they were before it; none once it was
    /// awaited.
    write: Option<tokio::task::JoinHandle<Vec<Blank>>>,
}

impl Drop for Unread {
    fn drop(&mut self) {
        let (Some(write), Ok(runtime)) = (self.write.take(), tokio::runtime::Handle::try_current())
        else {
            return;
        };
        let (blanks, typing) = (self.blanks.clone(), self.typing);
        runtime.spawn(async move {
            let Ok(earlier) = write.await else {
                return;
            };
            blanks
                .change(move |blanks| {
                    blanks.retain(|b| b.typing != typing);
                    for (at, was) in earlier.iter().enumerate() {
                        match blanks.iter_mut().find(|b| b.typing == was.typing) {
                            Some(b) => *b = was.clone(),
                            None => blanks.insert(at.min(blanks.len()), was.clone()),
                        }
                    }
                })
                .await;
        });
    }
}

/// What [`DesktopBlanks`] keeps in the store.
#[derive(Serialize, Deserialize)]
struct KeptBlanks {
    version: u32,
    blanks: Vec<Blank>,
}

impl DesktopBlanks {
    /// The blanks of the desktop target `target`, kept in `db`.
    pub(crate) fn kept(db: Option<crate::db::Db>, target: &str) -> Self {
        Self {
            store: db.map(|db| (db, Sha256::digest(target.as_bytes()).into())),
            ..Self::default()
        }
    }

    /// The blanks now, as the store has them, with any this edge couldn't write; as this edge
    /// last had them when the store can't be read.
    async fn read(&self) -> Vec<Blank> {
        let Some((db, id)) = &self.store else {
            return lock(&self.here).list.clone();
        };
        let (db, id) = (db.clone(), *id);
        let got = tokio::task::spawn_blocking(move || {
            salsa_control::shared::Shared::peek(&db, BLANKS_KIND, &id)
        })
        .await;
        let mut here = lock(&self.here);
        match got {
            Ok(Ok(found)) => {
                let now = salsa_control::store::now();
                let live = found.filter(|&(_, ends_at)| ends_at > now);
                let kept = kept_blanks(live.map(|(body, _)| body));
                here.list = if here.unwritten {
                    joined(kept, &here.list)
                } else {
                    kept
                };
            }
            Ok(Err(e)) => {
                tracing::warn!(error = %format!("{e:#}"), "couldn't read a desktop's blanks");
            }
            Err(e) => tracing::warn!(error = %e, "couldn't read a desktop's blanks"),
        }
        here.list.clone()
    }

    /// Makes the change `change` to the blanks, as the store has them, and keeps what it made
    /// there: what `change` returns. While the store fails it is made to this edge's.
    async fn change<T, F>(&self, change: F) -> T
    where
        T: Send + 'static,
        F: Fn(&mut Vec<Blank>) -> T + Send + Sync + 'static,
    {
        let Some((db, id)) = &self.store else {
            return change(&mut lock(&self.here).list);
        };
        let change = Arc::new(change);
        let unwritten = {
            let here = lock(&self.here);
            here.unwritten.then(|| here.list.clone())
        };
        let now = salsa_control::store::now();
        let changing = change.clone();
        let changed = db
            .held_update(BLANKS_KIND, *id, now, move |body| {
                let mut list = kept_blanks(body);
                if let Some(here) = &unwritten {
                    list = joined(list, here);
                }
                let out = changing(&mut list);
                let body = (!list.is_empty()).then(|| {
                    let kept = KeptBlanks {
                        version: BLANKS_VERSION,
                        blanks: list.clone(),
                    };
                    let body = serde_json::to_vec(&kept).expect("blanks encode");
                    (body, now + BLANKS_KEPT_S)
                });
                (body, (out, list))
            })
            .await;
        let mut here = lock(&self.here);
        match changed {
            Ok((out, list)) => {
                *here = Here {
                    list,
                    unwritten: false,
                };
                out
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "couldn't keep a desktop's blanks");
                here.unwritten = true;
                change(&mut here.list)
            }
        }
    }
}

/// The blanks in `body`, as [`DesktopBlanks`] keeps them in the store: none when there is none,
/// or it isn't this edge's to read.
fn kept_blanks(body: Option<Vec<u8>>) -> Vec<Blank> {
    let Some(body) = body else {
        return Vec::new();
    };
    match serde_json::from_slice::<KeptBlanks>(&body) {
        Ok(kept) if kept.version == BLANKS_VERSION => kept.blanks,
        _ => {
            tracing::warn!("a desktop's blanks in the store aren't this edge's to read");
            Vec::new()
        }
    }
}

/// The blanks `kept`, with `here`'s in the place of theirs, and those `kept` hasn't after.
fn joined(mut kept: Vec<Blank>, here: &[Blank]) -> Vec<Blank> {
    for b in here {
        match kept.iter_mut().find(|k| k.typing == b.typing) {
            Some(k) => *k = b.clone(),
            None => kept.push(b.clone()),
        }
    }
    kept
}

/// `r` as a recording's event has a field ([`salsa_rec::blanks::Field::json`]).
fn region_json(r: Rect) -> Value {
    salsa_rec::blanks::Field {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    }
    .json()
}

/// The blanks of an observation: the fields where they are now, and the inks.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Blanking {
    pub(crate) fields: Vec<Rect>,
    pub(crate) inks: Vec<Ink>,
}

/// The blanks `blanks` placed on the screen `now`, what was around each found at `arounds`' places
/// ([`Desk::blanking`]): the observation's blanks, and the fields blanked no longer.
fn place_blanks(
    blanks: &mut Vec<Blank>,
    now: Option<&salsa_ipc::frame::TileHashes>,
    arounds: &[(u64, Ink)],
) -> (Blanking, Vec<Rect>) {
    let pinned: Vec<(u64, Rect)> = blanks
        .iter()
        .filter(|b| b.pinned)
        .map(|b| (b.typing, b.field))
        .collect();
    if let Some(now) = now {
        for b in blanks.iter_mut().filter(|b| b.pinned) {
            let around = arounds
                .iter()
                .position(|(t, _)| *t == b.typing)
                .and_then(|n| now.places.get(n))
                .map(Vec::as_slice);
            match b.place((now.width, now.height), &now.hashes, around) {
                Some(at) => b.moved = at,
                None => b.pinned = false,
            }
        }
    }
    blanks.retain(|b| b.pinned || !b.inks.is_empty());
    while blanks.len() > 1 && blanks.iter().map(|b| b.inks.len()).sum::<usize>() > MAX_BLANKS {
        let oldest = blanks.iter().position(|b| !b.pinned).unwrap_or(0);
        blanks.remove(oldest);
    }
    let gone = pinned
        .into_iter()
        .filter(|&(typing, _)| !blanks.iter().any(|b| b.typing == typing && b.pinned))
        .map(|(_, field)| field)
        .collect();
    let mut out = Blanking::default();
    for b in blanks.iter() {
        if b.pinned
            && let Some(field) = b.now()
        {
            out.fields.push(field);
        }
        out.inks.extend(b.inks.iter().cloned());
    }
    (out, gone)
}

/// The tiles around `field` on a `screen`-sized grid, less the field's own: those that touch
/// a tile of the field, side or corner.
pub(crate) fn ring(field: Rect, screen: (u16, u16)) -> Vec<usize> {
    let mut own = TileSet::empty(screen);
    own.add_rect(field);
    let (cols, rows) = salsa_ipc::frame::grid(screen.0, screen.1);
    let mut out = Vec::new();
    for i in (0..cols * rows).filter(|&i| own.contains(i)) {
        let (c, r) = ((i % cols) as i64, (i / cols) as i64);
        for (dc, dr) in [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            let (nc, nr) = (c + dc, r + dr);
            if nc < 0 || nr < 0 || nc >= cols as i64 || nr >= rows as i64 {
                continue;
            }
            let n = nr as usize * cols + nc as usize;
            if !own.contains(n) && !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out.sort_unstable();
    out
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A `type_secret`'s value, revealed by the vault only when the act's turn has come and its
/// checks passed: a future that isn't polled before then.
pub(crate) type Reveal<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<salsa_ipc::Secret, ApiError>> + Send + 'a>,
>;

/// The revoke in force: its token, which the act in progress watches, and while the agent
/// doesn't hold the lease, the refusal of an act.
#[derive(Debug, Default)]
struct Revoke {
    token: CancellationToken,
    refusal: Option<ApiError>,
}

impl std::fmt::Debug for Desk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Desk")
            .field("rdp", &self.rdp)
            .field("profile", &self.profile)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct State {
    /// The screen's size, as the newest observation found it.
    screen: Option<(u16, u16)>,
    /// The pointer's last position the session sent, in screen pixels.
    pointer: Option<(u16, u16)>,
}

/// Counts a call in progress while it lives.
struct Busy(Arc<AtomicUsize>);

impl Busy {
    fn new(n: &Arc<AtomicUsize>) -> Self {
        n.fetch_add(1, Ordering::SeqCst);
        Self(n.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How an act's inputs went ([`Desk::run`]): when the last went, how long its waits after keys
/// took, and when its rest wasn't decided to go on, the action it stopped before and why.
#[derive(Debug)]
pub(crate) struct Ran {
    pub(crate) last: Instant,
    pub(crate) waited: Duration,
    pub(crate) halted: Option<(usize, String)>,
}

/// What an act did.
#[derive(Debug)]
pub(crate) struct Acted {
    /// How many of its actions ran: all of them unless it `stopped`.
    pub(crate) actions: usize,
    pub(crate) method: Option<Method>,
    pub(crate) seen: Option<Seen>,
    /// The act's safety checks, when it ran under a confirmation.
    pub(crate) acknowledged: Option<Vec<SafetyCheck>>,
    /// Why it stopped before its other actions: the window they would act in changed, and they
    /// weren't decided to go on there.
    pub(crate) stopped: Option<String>,
}

impl Acted {
    /// `ActResult` and MCP's members of it.
    pub(crate) fn json(&self, with_data: bool) -> Value {
        json!({
            "actions": self.actions,
            "method_used": self.method.map(Method::name),
            "observation": self.seen.as_ref().map(|s| s.json(with_data)),
            "acknowledged": self.acknowledged.as_ref().map(|checks| {
                checks.iter().map(SafetyCheck::acknowledged).collect::<Vec<_>>()
            }),
            "stopped": self.stopped,
        })
    }
}

impl Desk {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        handle: String,
        rdp: bool,
        profile: (u16, u16),
        hub: Hub,
        composed: watch::Receiver<Option<(u64, Instant)>>,
        screen: Arc<Screen>,
        freeze_after_s: u32,
        blanks: Blanks,
        records: tokio::sync::mpsc::UnboundedSender<crate::calls::Rec>,
    ) -> Self {
        let open_hold = Mutex::new(Some(screen.full_rate.hold()));
        Self {
            rdp,
            profile,
            hub,
            composed,
            screen,
            opening: Mutex::default(),
            open_hold,
            state: Mutex::default(),
            acts: Arc::default(),
            ended: CancellationToken::new(),
            end_error: Mutex::new(None),
            busy: Arc::default(),
            revoke: Mutex::default(),
            freeze_after_s,
            blanks,
            records,
            greyed: Mutex::default(),
            typings: AtomicU64::new(0),
            handle,
        }
    }

    /// The blanks now: the fields still on the screen, where they are, read from its tiles and
    /// where what is around them is now, when there are any (a screen that can't be read keeps
    /// them where they were), and every ink. At most [`MAX_BLANKS`] inks: the oldest blank that is
    /// no longer pinned goes first. A field that is blanked no longer is marked in the session's
    /// recording, `secret_field_gone` ([`salsa_rec::blanks`]). The desktop's blanks as the store
    /// has them, and what changed is kept there ([`DesktopBlanks`]).
    pub(crate) async fn blanking(&self) -> Blanking {
        let blanks = self.blanks.read().await;
        if blanks.is_empty() {
            return Blanking::default();
        }
        let arounds: Vec<(u64, Ink)> = blanks
            .iter()
            .filter(|b| b.pinned)
            .filter_map(|b| Some((b.typing, b.around.clone()?)))
            .take(MAX_BLANKS)
            .collect();
        let find = arounds.iter().map(|(_, a)| a.clone()).collect();
        let now = self.frame_answer(self.hub.tiles(None, find)).await.ok();
        let mut placed = blanks.clone();
        let (out, mut gone) = place_blanks(&mut placed, now.as_ref(), &arounds);
        let out = if placed == blanks {
            out
        } else {
            // Placed again as the store has them now, which another session may have changed.
            let out;
            (out, gone) = self
                .blanks
                .change(move |blanks| place_blanks(blanks, now.as_ref(), &arounds))
                .await;
            out
        };
        for field in gone {
            self.field_gone(field);
        }
        out
    }

    /// Marks in the session's recording that the field typed at `field` is blanked no longer.
    fn field_gone(&self, field: Rect) {
        lock(&self.greyed).typed.retain(|&f| f != field);
        self.record_event(&json!({
            "event": salsa_rec::blanks::SECRET_FIELD_GONE,
            "region": region_json(field),
        }));
    }

    /// Marks in the session's recording what a screen taken for the agent greyed, `fields` and
    /// `inks` (where `salsa frame` painted what the typings drew), when it isn't what the last
    /// such mark said (`secret_blanks`, [`salsa_rec::blanks`]): the players grey the same.
    fn screen_greyed(&self, fields: Vec<Rect>, inks: Vec<Rect>) {
        let mut greyed = lock(&self.greyed);
        // The screen read the blanks after every typing begun: it has their fields.
        greyed.typed.clear();
        self.mark_greyed(&mut greyed, fields, inks);
    }

    /// Marks in the session's recording that `salsa frame` greys what the typings drew at `inks`
    /// now, found again as the picture changed between the agent's screens:
    /// with the fields the last mark had, where it had
    /// them, and those typed since, where typed. At most as many inks as a screen's mark has.
    pub(crate) fn inks_greyed(&self, mut inks: Vec<Rect>) {
        inks.truncate(salsa_ipc::frame::MAX_INKS_PAINTED);
        let mut greyed = lock(&self.greyed);
        let mut fields = greyed.fields.clone();
        for &f in &std::mem::take(&mut greyed.typed) {
            if !fields.contains(&f) {
                fields.push(f);
            }
        }
        fields.truncate(MAX_BLANKS);
        self.mark_greyed(&mut greyed, fields, inks);
    }

    /// Records `secret_blanks` of `fields` and `inks`, unless it is what the last one said.
    fn mark_greyed(&self, greyed: &mut Greyed, fields: Vec<Rect>, inks: Vec<Rect>) {
        if (&greyed.fields, &greyed.inks) == (&fields, &inks) {
            return;
        }
        self.record_event(&json!({
            "event": salsa_rec::blanks::SECRET_BLANKS,
            "fields": fields.iter().copied().map(region_json).collect::<Vec<_>>(),
            "inks": inks.iter().copied().map(region_json).collect::<Vec<_>>(),
        }));
        (greyed.fields, greyed.inks) = (fields, inks);
    }

    fn record_event(&self, event: &Value) {
        let _ = self.records.send(crate::calls::Rec {
            kind: salsa_rec::kind::EVENT,
            payload: event.to_string().into_bytes(),
            reply_of: None,
        });
    }

    /// Asks `salsa frame` to keep the screen as it is before a `type_secret` types into `field`,
    /// which what it draws is told from (and its audit track greys the field from now): whether
    /// it did (it answered, with a picture).
    async fn keep_before(&self, field: Rect) -> bool {
        self.frame_answer(self.hub.tiles(Some(Typing::Before(field)), Vec::new()))
            .await
            .is_ok_and(|now| now.width > 0)
    }

    /// Takes the field of the typing `typing` with its tiles and those around it as they are now,
    /// what is around it, and what the typing drew since the screen kept before it (when `kept`),
    /// in it or wherever the keys went: its blank, which pins it again (the act's settle takes them
    /// anew). A screen that can't be read leaves it as it was. It is kept in the store
    /// ([`DesktopBlanks`]).
    async fn blank(&self, typing: u64, field: Rect, kept: bool) {
        let ask = kept.then_some(Typing::Drew(field));
        let Ok(now) = self.frame_answer(self.hub.tiles(ask, Vec::new())).await else {
            return;
        };
        let screen = (now.width, now.height);
        let hashed = |tiles: Vec<usize>| -> Vec<(usize, u64)> {
            tiles
                .into_iter()
                .filter_map(|i| now.hashes.get(i).map(|&h| (i, h)))
                .collect()
        };
        let mut own = TileSet::empty(screen);
        own.add_rect(field);
        let own = hashed((0..now.hashes.len()).filter(|&i| own.contains(i)).collect());
        let ring = hashed(ring(field, screen));
        let (around, inks) = (now.around, now.inks);
        self.blanks
            .change(move |blanks| {
                let Some(b) = blanks.iter_mut().find(|b| b.typing == typing) else {
                    return;
                };
                b.screen = screen;
                b.own.clone_from(&own);
                b.ring.clone_from(&ring);
                b.around.clone_from(&around);
                b.pinned = true;
                b.moved = (0, 0);
                // A later reading that finds nothing drawn (the typing's echo not yet on the
                // screen read first, then gone) keeps what an earlier one found.
                if !inks.is_empty() {
                    b.inks.clone_from(&inks);
                }
            })
            .await;
    }

    /// A blank of `field` before its typing, read from no tiles: it stays until the screen's size
    /// changes, or the act's end reads it. It takes the place of the field's earlier blank, if
    /// any, keeping that one's inks as inks of their own. Its typing's number. It is kept in the
    /// store ([`DesktopBlanks`]), where every session on the desktop finds it.
    async fn unread_blank(&self, field: Rect) -> u64 {
        let typing = getrandom::u64().expect("the OS random number generator works");
        let blank = Blank {
            typing,
            field,
            screen: self.screen.size(),
            own: Vec::new(),
            ring: Vec::new(),
            around: None,
            pinned: true,
            moved: (0, 0),
            inks: Vec::new(),
        };
        // Written by a task of its own, which a dropped call doesn't stop part-way: [`Unread`]
        // takes the blank out again then, as nothing was typed.
        let blanks = self.blanks.clone();
        let mut unread = Unread {
            blanks: self.blanks.clone(),
            typing,
            write: Some(tokio::spawn(async move {
                blanks
                    .change(move |blanks| {
                        let earlier: Vec<Blank> = blanks
                            .iter()
                            .filter(|b| b.field == field)
                            .cloned()
                            .collect();
                        for b in blanks.iter_mut().filter(|b| b.field == field) {
                            // The field's earlier value's echo, wherever it is, stays blanked:
                            // no longer as its field.
                            b.pinned = false;
                        }
                        blanks.retain(|b| b.pinned || !b.inks.is_empty());
                        blanks.push(blank.clone());
                        earlier
                    })
                    .await
            })),
        };
        if let Some(write) = unread.write.as_mut() {
            let _ = write.await;
        }
        unread.write = None;
        {
            // As the players have it: one more than MAX_BLANKS ends the oldest.
            let mut greyed = lock(&self.greyed);
            if !greyed.typed.contains(&field) {
                if greyed.typed.len() == MAX_BLANKS {
                    greyed.typed.remove(0);
                }
                greyed.typed.push(field);
            }
        }
        // Counted once the blank is there: a screen that read the blanks before it isn't recorded.
        self.typings.fetch_add(1, Ordering::SeqCst);
        typing
    }

    /// The fields blanked: the tests'.
    #[cfg(test)]
    pub(crate) fn blanks(&self) -> Vec<Blank> {
        lock(&self.blanks.here).list.clone()
    }

    /// The fields blanked, as the store has them now: the tests'.
    #[cfg(test)]
    pub(crate) async fn blanks_read(&self) -> Vec<Blank> {
        self.blanks.read().await
    }

    /// The refusal of an act while the recording has frozen input.
    fn behind(&self) -> ApiError {
        ApiError::new(
            Code::RecordingBehind,
            format!(
                "the session's recording is {} s behind: actions are held until it catches up; \
                 try again",
                self.freeze_after_s
            ),
        )
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The hub, for the session's task.
    pub(crate) fn hub(&self) -> &Hub {
        &self.hub
    }

    /// Whether a call is in progress.
    pub(crate) fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst) > 0
    }

    /// The screen's size, as the newest observation found it.
    pub(crate) fn screen(&self) -> Option<(u16, u16)> {
        self.state().screen
    }

    /// The pointer's position, once an act set it.
    pub(crate) fn pointer(&self) -> Option<(u16, u16)> {
        self.state().pointer
    }

    /// The refusal of an act the lease stopped.
    fn refusal(&self) -> ApiError {
        self.revoke_state().refusal.clone().unwrap_or_else(|| {
            crate::lease::revoked(&self.handle, salsa_proto::control::LeaseState::Person)
        })
    }

    /// The error of a call once the session ended.
    fn gone(&self) -> ApiError {
        self.end_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| crate::agent::expired(&self.handle))
    }

    /// Ends the session's calls: acts stop and release what they hold, within a second; later
    /// calls fail with `error` (a kill's refusal), else `session_expired`.
    pub(crate) async fn end(&self, error: Option<ApiError>) {
        if let Some(error) = error {
            *self.end_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(error);
        }
        self.ended.cancel();
        // An act in progress releases what it holds, then lets the lock go.
        let _ = tokio::time::timeout(Duration::from_secs(1), self.acts.lock()).await;
    }

    fn revoke_state(&self) -> std::sync::MutexGuard<'_, Revoke> {
        self.revoke.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The lease left the agent: acts are refused with `refusal`, and the
    /// one in progress runs no further action and releases what it holds. Returns once it has,
    /// at most `wait` later.
    pub(crate) async fn revoke(&self, refusal: ApiError, wait: Duration) {
        {
            let mut r = self.revoke_state();
            r.refusal = Some(refusal);
            r.token.cancel();
        }
        // An act in progress releases what it holds, then lets the turn go; one waiting for its
        // turn sees the refusal and lets it go too.
        let _ = tokio::time::timeout(wait, self.acts.lock()).await;
    }

    /// The session's open holds full rate no longer: it has its first picture, or (for
    /// tests) it opened and settled already.
    pub(crate) fn open_settled(&self) {
        self.open_hold
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }

    /// For tests: an act in progress, which holds the acts' turn until the guard is dropped.
    #[cfg(test)]
    pub(crate) async fn acting(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.acts.clone().lock_owned().await
    }

    /// The lease moved between `paused` and `person`: acts are refused with `refusal` now.
    pub(crate) fn set_refusal(&self, refusal: ApiError) {
        self.revoke_state().refusal = Some(refusal);
    }

    /// The agent holds the lease again: acts run.
    pub(crate) fn restore(&self) {
        *self.revoke_state() = Revoke::default();
    }

    /// The newest-frame receiver a settle or a drain wakes on: what it holds now is seen.
    fn composed(&self) -> watch::Receiver<Option<(u64, Instant)>> {
        let mut c = self.composed.clone();
        c.borrow_and_update();
        c
    }

    /// Waits for the first picture after `Opened`, at most [`FIRST_PICTURE`]. The
    /// open's settle ([`Desk::opening`]) is measured from its arrival.
    pub(crate) async fn first_picture(&self) -> Result<(), ApiError> {
        // Watching from before it: no Done between the first picture and the settle is missed.
        let watcher = self.screen.watch(Instant::now(), TileSet::default());
        let mut composed = self.composed.clone();
        let first = tokio::time::timeout(FIRST_PICTURE, composed.wait_for(Option::is_some))
            .await
            .map(|r| r.map(|v| v.map(|(_, at)| at).expect("waited for Some")));
        let at = match first {
            Ok(Ok(at)) => at,
            // The hub ended: the adapter or a display process failed while it opened.
            Ok(Err(_)) => {
                return Err(ApiError::new(
                    Code::Internal,
                    "the desktop session failed while it opened",
                ));
            }
            Err(_) => {
                return Err(ApiError::new(
                    Code::TargetUnavailable,
                    "the desktop sent no picture within 10 s",
                ));
            }
        };
        *self.opening.lock().unwrap_or_else(|e| e.into_inner()) = Some((watcher, at));
        // The screen is the first picture's until an observation says otherwise: a resumed
        // session takes an act
        // before any observe, on REST, and its screen is the one to check it against.
        let size = self.screen.size();
        if size.0 > 0 && size.1 > 0 {
            self.state().screen.get_or_insert(size);
        }
        // The open's settle, which comes next, holds full rate of its own.
        self.open_settled();
        Ok(())
    }

    /// The open's settle: `quiet` for [`OPEN_QUIET`] (on a Windows server
    /// [`OPEN_QUIET_WINDOWS`]) from the first picture's arrival, taking the screen anyway at min([`OPEN_SETTLE`], `cap`) after it. `None`
    /// when this session's open settled already (a reuse).
    pub(crate) async fn opening(&self, cap: Duration) -> Result<Option<Settled>, ApiError> {
        let _full_rate = self.screen.full_rate.hold();
        let Some((watcher, at)) = self
            .opening
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        else {
            return Ok(None);
        };
        let terms = Terms {
            until: Until::Quiet,
            min: Duration::ZERO,
            quiet: if self.screen.windows() {
                OPEN_QUIET_WINDOWS
            } else {
                OPEN_QUIET
            },
            timeout: OPEN_SETTLE.min(cap),
        };
        let mut composed = self.composed();
        tokio::select! {
            s = crate::settle::settle(&self.screen, &mut composed, &watcher, terms, at) => Ok(Some(s)),
            () = self.ended.cancelled() => Err(self.gone()),
        }
    }

    /// An observation of the screen: `args`' region mapped to the screen, the
    /// pointer drawn when asked. With `settle`, it settles first (`quiet` by
    /// default, its timeout clamped to `cap`). Sets the session's screen.
    pub(crate) async fn observe(
        &self,
        args: &ObserveArgs,
        cap: Duration,
    ) -> Result<Seen, ApiError> {
        let _busy = Busy::new(&self.busy);
        if self.ended.is_cancelled() {
            return Err(self.gone());
        }
        let State { screen, .. } = *self.state();
        let space = |name: &str| match screen {
            Some(screen) => Ok((image_of(screen, self.profile), screen)),
            // Before the first observation the screen is unknown: the open takes one first.
            None => Err(ApiError::new(
                Code::Internal,
                format!("the session has no screen yet for {name}"),
            )),
        };
        let region = match args.region {
            Some(r) => {
                let (image, screen) = space("a region")?;
                Some(region_to_screen(r, args.space, image, screen)?)
            }
            None => None,
        };
        let settled = match &args.settle {
            Some(settle) => {
                let ignore = if settle.ignore.is_empty() {
                    Vec::new()
                } else {
                    let (image, screen) = space("settle.ignore")?;
                    ignore_to_screen(&settle.ignore, args.space, image, screen)?
                };
                // An observe's settle leaves out only its ignore tiles: what already animates
                // holds it, unless the agent ignores it. It runs at full rate.
                let _full_rate = self.screen.full_rate.hold();
                // From the picture there is now: what it lacked isn't a change to settle on.
                let _current = self.screen.full_rate.current().await;
                let start = Instant::now();
                let excluded = TileSet::of_rects(self.screen.size(), &ignore);
                let watcher = self.screen.watch(start, excluded);
                let terms = settle.terms(Until::Quiet, cap);
                let mut composed = self.composed();
                Some(tokio::select! {
                    s = crate::settle::settle(&self.screen, &mut composed, &watcher, terms, start) => s,
                    () = self.ended.cancelled() => return Err(self.gone()),
                })
            }
            None => None,
        };
        let mut seen = self.take(region, args).await?;
        seen.settle = settled;
        Ok(seen)
    }

    /// Asks `salsa frame` for the screen (`region` in screen pixels), as `args` say.
    async fn take(&self, region: Option<Rect>, args: &ObserveArgs) -> Result<Seen, ApiError> {
        self.take_as(region, args, true).await
    }

    /// An approval's screen and its binding: a fresh observation of the
    /// whole screen at the session's image profile, as `observe` with no arguments takes it, but
    /// taking none of the session's pending events, and no sooner than [`HOLD_AFTER_ACT`] after
    /// the desk's last act; the caller returns it in no lane. Then a
    /// watch of what blinks on it ([`Desk::blinks`]), the lane's step (`step`, read against the
    /// screen and given what the watch saw) and the binding of the act's `targets` (screen
    /// pixels) on its tiles, less those active once the screen is taken, with the states the
    /// watch saw bound tiles blinking in.
    pub(crate) async fn approval_screen(
        &self,
        targets: &[(u16, u16)],
        field: Option<Rect>,
        step: impl FnOnce(Now<'_>, &Blinks) -> String,
    ) -> Result<(Seen, Bound), ApiError> {
        let _busy = Busy::new(&self.busy);
        if self.ended.is_cancelled() {
            return Err(self.gone());
        }
        if let Some(acted) = self.screen.acted() {
            tokio::select! {
                () = tokio::time::sleep_until(acted + HOLD_AFTER_ACT) => {}
                () = self.ended.cancelled() => return Err(self.gone()),
            }
        }
        // What blinks is watched at full rate.
        let _full_rate = self.screen.full_rate.hold();
        let seen = self.take_as(None, &ObserveArgs::default(), false).await?;
        if seen.tiles.0.is_empty() || seen.screen.0 == 0 || seen.screen.1 == 0 {
            return Err(ApiError::new(
                Code::Internal,
                "the session has no picture yet to confirm an act on",
            ));
        }
        let active = self.screen.active(Instant::now());
        let blinks = self.blinks(seen.screen, &seen.tiles.0).await?;
        let now = Now {
            screen: seen.screen,
            tiles: &seen.tiles.0,
            active: &active,
        };
        let mut bound = bind_with(
            step(now, &blinks),
            seen.screen,
            &seen.tiles.0,
            targets,
            field,
            &active,
        );
        bound.blinks = bound
            .tiles
            .iter()
            .filter_map(|&(i, _)| blinks.get(&i).map(|states| (i, states.clone())))
            .collect();
        bound.blinks.sort_unstable();
        Ok((seen, bound))
    }

    /// What blinks on a screen of size `screen` that showed tile hashes `held`, as a hold watches
    /// it: nothing when no tile changed in the last
    /// [`crate::settle::RECENT`] (a caret blinks more often); else its tiles are read every [`BLINK_POLL`] for [`BLINK_WATCH`]'s
    /// first, and on while a tile that changed hasn't come back, up to its second. Each tile that
    /// changed and came back to its state in `held`, in at most [`BLINK_STATES`] states: those
    /// states, `held`'s first. A caret blinks so; text typed or a page drawn doesn't come back.
    async fn blinks(&self, screen: (u16, u16), held: &[u64]) -> Result<Blinks, ApiError> {
        let start = Instant::now();
        let mut blinks = Blinks::new();
        let since = start.checked_sub(crate::settle::RECENT).unwrap_or(start);
        let quiet = TileSet::empty(screen);
        if self.screen.last_change_since(since, &quiet).is_none() {
            return Ok(blinks);
        }
        let mut back = std::collections::HashSet::new();
        loop {
            tokio::select! {
                () = tokio::time::sleep(BLINK_POLL) => {}
                () = self.ended.cancelled() => return Err(self.gone()),
            }
            let now = self.frame_answer(self.hub.tiles(None, Vec::new())).await?;
            if (now.width, now.height) != screen || now.hashes.len() != held.len() {
                return Ok(Blinks::new());
            }
            for (i, (&hash, &was)) in now.hashes.iter().zip(held).enumerate() {
                if hash != was {
                    let states = blinks.entry(i).or_insert_with(|| vec![was]);
                    if !states.contains(&hash) {
                        states.push(hash);
                    }
                } else if blinks.contains_key(&i) {
                    back.insert(i);
                }
            }
            let waited = start.elapsed();
            if waited >= BLINK_WATCH.1
                || waited >= BLINK_WATCH.0 && blinks.keys().all(|i| back.contains(i))
            {
                break;
            }
        }
        blinks.retain(|i, states| back.contains(i) && states.len() <= BLINK_STATES);
        Ok(blinks)
    }

    /// [`Desk::take`]; with `events`, it takes the session's pending events.
    async fn take_as(
        &self,
        region: Option<Rect>,
        args: &ObserveArgs,
        events: bool,
    ) -> Result<Seen, ApiError> {
        // Both before the picture is taken, which then holds what the answers brought; and at once,
        // so that a look after a pause costs one round trip and not two.
        let alive = async {
            if events && !self.rdp {
                self.screen.alive.look().await
            } else {
                None
            }
        };
        let (silent, _current) = tokio::join!(alive, self.screen.full_rate.current());
        let typings = self.typings.load(Ordering::SeqCst);
        let Blanking { fields, inks } = self.blanking().await;
        let greyed = fields.clone();
        let pointer = self.state().pointer;
        let request = ObserveRequest {
            id: 0,
            region,
            box_width: self.profile.0,
            box_height: self.profile.1,
            cursor: pointer.filter(|_| args.draw_cursor),
            max_bytes: args.max_bytes.min(MAX_OBSERVE_BYTES),
            unless_frame: args.if_changed_since,
            blank: fields,
            inks,
        };
        let o = tokio::select! {
            a = self.frame_answer(self.hub.observe(request)) => a?,
            () = self.ended.cancelled() => return Err(self.gone()),
        };
        // What the agent is shown greyed, the recording marks; a screen read before a typing
        // began may lack its field, which its `secret_typed` greys until the next one.
        if o.image.is_some() && self.typings.load(Ordering::SeqCst) == typings {
            // As many as `salsa frame` paints, which keeps the mark within the recorder's bound.
            let fields = greyed.into_iter().take(MAX_BLANKS).collect();
            let inks = o.inks.iter().take(salsa_ipc::frame::MAX_INKS_PAINTED);
            self.screen_greyed(fields, inks.copied().collect());
        }
        let mut seen = self.seen(o, events);
        seen.silent_ms = silent.map(|d| d.as_millis() as u64);
        Ok(seen)
    }

    /// `salsa frame`'s answer to a hub query, within [`OBSERVE_WAIT`].
    async fn frame_answer<T>(
        &self,
        query: impl std::future::Future<Output = Option<T>>,
    ) -> Result<T, ApiError> {
        match tokio::time::timeout(OBSERVE_WAIT, query).await {
            Ok(Some(answer)) => Ok(answer),
            Ok(None) => Err(self.gone()),
            Err(_) => Err(ApiError::new(
                Code::Internal,
                "salsa frame didn't answer within 5 s",
            )),
        }
    }

    /// `salsa frame`'s answer as the edge returns it; it sets the session's screen, and takes
    /// the session's pending events.
    fn seen(&self, o: Observation, events: bool) -> Seen {
        let pictured = o.width > 0 && o.height > 0;
        let screen = (o.width, o.height);
        let now = Instant::now();
        let (events, active_regions) = if pictured && events {
            (
                self.screen.take_events(screen),
                self.screen.active_regions(now),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        // On this screen's grid: none when the record's is another size's.
        let mut active = TileSet::empty(screen);
        active.union(&self.screen.active(now));
        let mut s = self.state();
        if pictured {
            s.screen = Some(screen);
        }
        let image = image_of(screen, self.profile);
        let cursor = s
            .pointer
            .filter(|_| pictured)
            .map(|p| screen_to_image(p, image, screen));
        let sha256 = o
            .image
            .as_ref()
            .map(|png| salsa_ipc::hex(&Sha256::digest(&png.data)));
        Seen {
            frame: o.frame,
            screen,
            sha256,
            image: o.image,
            omitted: o.omitted,
            // The region as clamped, which is the one asked for: it lay within the screen.
            region: o.region,
            cursor,
            age_ms: o.age_ms,
            silent_ms: None,
            settle: None,
            events,
            active_regions,
            profile: self.profile,
            tiles: Tiles(Arc::new(o.tiles)),
            cells: Cells(Arc::new(o.cells)),
            active,
        }
    }

    /// Checks an act against the session as it is now.
    pub(crate) fn compile(&self, args: &ActArgs, cap: Duration) -> Result<Plan, ApiError> {
        let State { screen, pointer } = *self.state();
        let screen =
            screen.ok_or_else(|| ApiError::new(Code::Internal, "the session has no screen yet"))?;
        let keys = match self.rdp {
            false => Keys::Vnc,
            true if self.screen.windows() => Keys::Windows,
            true => Keys::Rdp,
        };
        compile(args, screen, self.profile, pointer, keys, cap)
    }

    /// The screen an act returns, without settling: the whole screen or the crop around the
    /// pointer; `None` for `return: none`. A replay takes it so.
    pub(crate) async fn returned(&self, ret: Return) -> Result<Option<Seen>, ApiError> {
        let _busy = Busy::new(&self.busy);
        if ret == Return::None {
            return Ok(None);
        }
        let State { screen, pointer } = *self.state();
        let region = match (ret, screen, pointer) {
            (Return::Crop, Some(screen), Some(p)) => Some(crop(screen, p)),
            _ => None,
        };
        let args = ObserveArgs {
            space: Space::Screen,
            ..ObserveArgs::default()
        };
        self.take(region, &args).await.map(Some)
    }

    /// Runs a checked act, one at a time per session, in arrival order; then returns the screen
    /// `ret` asks for, once it settled. Dropping the call stops the act at its next step, and
    /// what it holds is released. Not stale-checked, and not decided again part-way: the tests'.
    #[cfg(test)]
    pub(crate) async fn act(self: &Arc<Self>, plan: Plan, ret: Return) -> Result<Acted, ApiError> {
        self.act_with(plan, ret, None, None, None, None, None, || {})
            .await
    }

    /// [`Desk::act`], checked against `sight`'s base at its turn when given (an
    /// MCP lane's), calling `started` once its turn has come and it isn't stale, just before its
    /// inputs may go: from then on the act may have acted, even if the call goes away or its
    /// screen fails. A stale act fails with `stale_observation` having sent nothing. With
    /// `confirmed`, the binding of the approval it runs under is checked after the stale check,
    /// or with `template` that the screen still shows the field template's
    /// tiles. With `redecide`, the act's rest is decided again at each of its
    /// plan's `points`, and the act stops where it isn't to go on ([`Acted::stopped`]).
    /// A `type_secret` act takes its value from `secret` once
    /// those checks pass, just before its inputs go; from before its first key, its field is
    /// blanked ([`Blank`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn act_with(
        self: &Arc<Self>,
        plan: Plan,
        ret: Return,
        sight: Option<Sight<'_>>,
        confirmed: Option<Confirmed<'_>>,
        template: Option<&crate::field_templates::FieldTemplate>,
        redecide: Option<Box<dyn Redecide>>,
        secret: Option<Reveal<'_>>,
        started: impl FnOnce(),
    ) -> Result<Acted, ApiError> {
        let _busy = Busy::new(&self.busy);
        if self.ended.is_cancelled() {
            return Err(self.gone());
        }
        let turn = tokio::select! {
            t = self.acts.clone().lock_owned() => t,
            () = self.ended.cancelled() => return Err(self.gone()),
        };
        // Full rate from its turn to the end of its settle, so that the host's frames
        // held back by the ack floor come before its drain.
        let full_rate = self.screen.full_rate.hold();
        drop(self.screen.full_rate.current().await);
        // The lease, checked again once its turn came: an act that waited through a revoke runs
        // nothing.
        let revoke = {
            let r = self.revoke_state();
            if let Some(refusal) = &r.refusal {
                return Err(refusal.clone());
            }
            r.token.clone()
        };
        // And the recording: while it has frozen input, an act runs nothing.
        let mut frozen = self.hub.frozen.subscribe();
        if *frozen.borrow_and_update() {
            return Err(self.behind());
        }
        // Then staleness, before any input and before `started`: a stale act is never
        // remembered. Its drain and tile check take time, during which a
        // revoke or a freeze stops the act as one before its turn does: nothing runs.
        if let Some(Sight { base, blinks, .. }) = sight {
            tokio::select! {
                checked = self.stale_check(base, blinks, &plan) => checked?,
                () = self.ended.cancelled() => return Err(self.gone()),
                () = revoke.cancelled() => return Err(self.refusal()),
                Ok(_) = frozen.wait_for(|f| *f) => return Err(self.behind()),
            }
        }
        // Then a confirmed act's binding: its step, the screen's size and,
        // after a drain, its bound tiles. Stopped alike.
        if let Some(confirmed) = confirmed {
            tokio::select! {
                checked = Box::pin(self.bound_check(confirmed, &plan.targets)) => checked?,
                () = self.ended.cancelled() => return Err(self.gone()),
                () = revoke.cancelled() => return Err(self.refusal()),
                Ok(_) = frozen.wait_for(|f| *f) => return Err(self.behind()),
            }
        }
        // Or a type_secret that runs under a field template: the screen still shows its tiles.
        if let Some(template) = template {
            tokio::select! {
                checked = Box::pin(self.template_check(template)) => checked?,
                () = self.ended.cancelled() => return Err(self.gone()),
                () = revoke.cancelled() => return Err(self.refusal()),
                Ok(_) = frozen.wait_for(|f| *f) => return Err(self.behind()),
            }
        }
        // A type_secret's screen as it is before it types, kept by `salsa frame`, from which its
        // blank takes what the typing drew ([`Blank`]).
        let kept = match &plan.secret {
            Some(f) => tokio::select! {
                kept = self.keep_before(f.region) => kept,
                () = self.ended.cancelled() => return Err(self.gone()),
                () = revoke.cancelled() => return Err(self.refusal()),
                Ok(_) = frozen.wait_for(|f| *f) => return Err(self.behind()),
            },
            None => false,
        };
        // Then a type_secret's value, which the vault marks typed as it releases it: only once
        // nothing but the act's inputs is left. Stopped alike.
        let typed = match (&plan.secret, secret) {
            (None, _) => None,
            (Some(_), None) => {
                return Err(ApiError::new(
                    Code::Internal,
                    "a type_secret act came with no secret",
                ));
            }
            (Some(field), Some(reveal)) => {
                let value = tokio::select! {
                    value = reveal => value?,
                    () = self.ended.cancelled() => return Err(self.gone()),
                    () = revoke.cancelled() => return Err(self.refusal()),
                    Ok(_) = frozen.wait_for(|f| *f) => return Err(self.behind()),
                };
                let secret = plan.ops.iter().find_map(|op| match op {
                    Op::Secret(keys) => Some(*keys),
                    _ => None,
                });
                let keys = secret.expect("a secret's plan types it");
                Some(Typed::of(&field.name, value.expose(), keys)?)
            }
        };
        // The act runs in a task of its own, so that a call that goes away still releases.
        let stop = self.ended.child_token();
        let _dropped = stop.clone().drop_guard();
        // A freeze stops it as a revoke does.
        let froze = CancellationToken::new();
        let freezing = {
            let (stop, froze) = (stop.clone(), froze.clone());
            tokio::spawn(async move {
                tokio::select! {
                    f = frozen.wait_for(|f| *f) => if f.is_ok() {
                        froze.cancel();
                        stop.cancel();
                    },
                    () = stop.cancelled() => {}
                }
            })
        };
        // A revoke stops it as an end does.
        let revoking = {
            let (stop, revoke) = (stop.clone(), revoke.clone());
            tokio::spawn(async move {
                tokio::select! {
                    () = revoke.cancelled() => stop.cancel(),
                    () = stop.cancelled() => {}
                }
            })
        };
        let desk = self.clone();
        let looks = sight.map(|s| s.looks.to_vec()).unwrap_or_default();
        let Plan {
            ops,
            mut actions,
            method,
            mut settle,
            room,
            seen,
            ignore,
            points,
            presses,
            secret: field,
            shown,
            ..
        } = plan;
        // A field a secret goes into is blanked before its first key (unread, until the act's
        // end reads it): an observation taken beside the act, on any node, never shows what typing
        // draws, and a call dropped while the act's task types still leaves it blanked.
        let field = match field {
            Some(f) => Some((self.unread_blank(f.region).await, f.region)),
            None => None,
        };
        // The act's window and its settle's watcher, from its first input:
        // animations already running leave it out; one it starts holds it.
        let t_first = Instant::now();
        let watcher = self
            .screen
            .watch(t_first, self.screen.excluded(t_first, &ignore, true));
        let window = self.screen.window(t_first);
        // No await between `started` and the spawn: a call dropped before it sends nothing.
        started();
        let ran = tokio::spawn(async move {
            let mut redecide = redecide;
            let ran = desk
                .run(
                    &ops,
                    &stop,
                    seen,
                    &points,
                    (&presses, &looks),
                    redecide.as_deref_mut(),
                    typed.as_ref(),
                    &shown,
                )
                .await;
            drop(turn);
            ran
        })
        .await
        .unwrap_or(None);
        // The field's blank reads the tiles now, typed, even when the act stopped part-way.
        if let Some((typing, field)) = field {
            self.blank(typing, field, kept).await;
        }
        revoking.abort();
        freezing.abort();
        let revoked = revoke.is_cancelled() && !self.ended.is_cancelled();
        // Stopped early, the window closes 1 s after now, when dropped.
        let Some(Ran {
            last,
            waited,
            halted,
        }) = ran
        else {
            if revoked {
                return Err(self.refusal());
            }
            if froze.is_cancelled() && !self.ended.is_cancelled() {
                return Err(self.behind());
            }
            return Err(self.gone());
        };
        let stopped = halted.map(|(from, why)| {
            actions = from;
            why
        });
        // Every action went before a revoke: the result, with no screen.
        if revoked || ret == Return::None {
            // A type_secret's field still takes the screen once it settled, as with a screen to
            // return: read at once, what the typing drew may not be drawn yet (a browser paints
            // its field's echo after the keys), and an ink that missed some of it never blanks
            // the rest once the field is gone.
            if let (Some((typing, field)), false) = (field, revoked) {
                settle.timeout = settle.timeout.min(room.saturating_sub(waited));
                let mut composed = self.composed();
                tokio::select! {
                    _ = crate::settle::settle(&self.screen, &mut composed, &watcher, settle, last) => {
                        self.blank(typing, field, kept).await;
                    }
                    () = self.ended.cancelled() => return Err(self.gone()),
                }
            }
            window.close(last + AFTER_INPUT);
            full_rate.until(last + AFTER_INPUT);
            return Ok(Acted {
                actions,
                method,
                seen: None,
                acknowledged: None,
                stopped,
            });
        }
        // The settle gets what the waits after keys left of the room.
        settle.timeout = settle.timeout.min(room.saturating_sub(waited));
        let mut composed = self.composed();
        let settled = tokio::select! {
            s = crate::settle::settle(&self.screen, &mut composed, &watcher, settle, last) => s,
            () = revoke.cancelled() => {
                window.close(last + AFTER_INPUT);
                full_rate.until(last + AFTER_INPUT);
                return Ok(Acted { actions, method, seen: None, acknowledged: None, stopped });
            }
            () = self.ended.cancelled() => return Err(self.gone()),
        };
        window.close(Instant::now());
        drop(watcher);
        // The field's blank takes the settled screen's tiles, with what typing drew.
        if let Some((typing, field)) = field {
            self.blank(typing, field, kept).await;
        }
        let seen = tokio::select! {
            seen = self.returned(ret) => seen?.map(|mut seen| {
                seen.settle = Some(settled);
                seen
            }),
            () = revoke.cancelled() => None,
        };
        Ok(Acted {
            actions,
            method,
            seen,
            acknowledged: None,
            stopped,
        })
    }

    /// The stale check at an act's turn: the display check, then, when the
    /// lane is armed, the drain and the tile check on the act's targets, less the tiles `ignore`
    /// overlaps and those active at the turn, and those whose hash in the base and now are both
    /// states the lane saw them blinking in (`blinks`: a caret that stopped in its other state).
    pub(crate) async fn stale_check(
        &self,
        base: &Base,
        blinks: &Blinks,
        plan: &Plan,
    ) -> Result<(), ApiError> {
        let stale = |message: &str| Err(ApiError::new(Code::StaleObservation, message));
        if self.screen.size() != base.screen {
            return stale(STALE_DISPLAY);
        }
        if !base.armed {
            return Ok(());
        }
        let turn = Instant::now();
        let excluded = self.screen.excluded(turn, &plan.ignore, true);
        let mut composed = self.composed();
        crate::settle::drain(&self.screen, &mut composed, &excluded, turn).await;
        let targets: Vec<usize> = plan
            .targets
            .iter()
            .filter_map(|&p| excluded.tile_at(p))
            .filter(|&i| !excluded.contains(i))
            .collect();
        if targets.is_empty() {
            return Ok(());
        }
        let now = self.frame_answer(self.hub.tiles(None, Vec::new())).await?;
        if (now.width, now.height) != base.screen {
            return stale(STALE_DISPLAY);
        }
        let blinked = |i: usize, hash: Option<&u64>| {
            hash.is_some_and(|h| blinks.get(&i).is_some_and(|s| s.contains(h)))
        };
        if targets.iter().any(|&i| {
            let (now, was) = (now.hashes.get(i), base.tiles.0.get(i));
            now != was && !(blinked(i, now) && blinked(i, was))
        }) {
            return stale(STALE_TILES);
        }
        Ok(())
    }

    /// A confirmed act's check at its turn: the plan's `targets` are the
    /// hold's; after a drain (until no change outside the tiles active now for 100 ms, at most
    /// 300 ms), the lane's step before it counts, read against the screen then, is the approval's;
    /// the picture's size is the bound one; and each bound tile's hash now is the approval's, or
    /// that hash and the one now are both states it was seen blinking in, by the hold's watch or
    /// the lane's looks.
    async fn bound_check(
        &self,
        confirmed: Confirmed<'_>,
        targets: &[(u16, u16)],
    ) -> Result<(), ApiError> {
        let stale = |message: &str| Err(ApiError::new(Code::StaleObservation, message));
        let bound = confirmed.bound;
        if bound.tiles.is_empty() {
            // A binding of nothing would check nothing: `bind` never makes one, and none runs.
            return stale(STALE_SCREEN);
        }
        if targets != bound.targets.as_slice() {
            // The plan acts elsewhere than the places the person saw marked (an action without
            // x, y after the pointer moved): its bound tiles aren't the ones it acts on.
            return stale(STALE_SCREEN);
        }
        let (screen, hashes) = self.tiles_now().await?;
        let active = self.screen.active(Instant::now());
        let now = Now {
            screen,
            tiles: &hashes,
            active: &active,
        };
        if (confirmed.step)(now) != bound.step {
            return stale(STALE_STEP);
        }
        // A bound tile changed only where it was seen blinking, at the hold and now: a caret
        // stopped, or caught, in its other state.
        let blinked =
            |i: usize, hash: u64| confirmed.blinks.get(&i).is_some_and(|s| s.contains(&hash));
        if screen != bound.screen
            || bound.tiles.iter().any(|&(i, hash)| {
                hashes
                    .get(i)
                    .is_none_or(|&now| now != hash && !(blinked(i, hash) && blinked(i, now)))
            })
        {
            return stale(STALE_SCREEN);
        }
        Ok(())
    }

    /// The screen's size and tile hashes as they are now, after a drain.
    async fn tiles_now(&self) -> Result<((u16, u16), Vec<u64>), ApiError> {
        let turn = Instant::now();
        let excluded = self.screen.excluded(turn, &[], true);
        let mut composed = self.composed();
        crate::settle::drain(&self.screen, &mut composed, &excluded, turn).await;
        let now = self.frame_answer(self.hub.tiles(None, Vec::new())).await?;
        Ok(((now.width, now.height), now.hashes))
    }

    /// The first of the target's `templates` (by name) that holds a `type_secret`'s `field` and
    /// whose tiles the screen shows now: what the
    /// decision's `context.template` names.
    pub(crate) async fn template_of<'t>(
        &self,
        templates: &'t [crate::field_templates::FieldTemplate],
        field: Rect,
    ) -> Result<Option<&'t crate::field_templates::FieldTemplate>, ApiError> {
        let size = self.screen.size();
        if !templates.iter().any(|t| t.holds(field, size)) {
            return Ok(None);
        }
        let (screen, hashes) = self.tiles_now().await?;
        Ok(templates
            .iter()
            .find(|t| t.holds(field, screen) && t.shows(screen, &hashes)))
    }

    /// A `type_secret` that runs under a template rather than a confirmation: at its turn, the
    /// screen still shows the template's tiles.
    async fn template_check(
        &self,
        template: &crate::field_templates::FieldTemplate,
    ) -> Result<(), ApiError> {
        let (screen, hashes) = self.tiles_now().await?;
        if template.shows(screen, &hashes) {
            return Ok(());
        }
        Err(ApiError::new(
            Code::StaleObservation,
            format!(
                "the field no longer shows as the field template {} does; nothing was typed: \
                 look at this screen and act again",
                template.name
            ),
        ))
    }

    /// Sends the ops, with their waits, and releases what is held at the end: when the last
    /// input went, and how long the waits after keys ([`Op::Seen`]) took, at most `seen` in all.
    /// `None` if `stop` ended it first (it released what it held too).
    /// At each of `points`, `redecide` decides the act's rest again: when it says why not, the
    /// act ends there, as if it had no more actions, with the action it stopped before and why.
    /// Its watchers are sent what `shown` has, as it goes; while one has Follow along on, each
    /// target first, [`FOLLOW_PACE`] ahead of its action.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run(
        &self,
        ops: &[Op],
        stop: &CancellationToken,
        seen: Duration,
        points: &[(usize, usize)],
        (presses, looks): (&[Press], &[Look]),
        mut redecide: Option<&mut (dyn Redecide + '_)>,
        typed: Option<&Typed>,
        shown: &Shown,
    ) -> Option<Ran> {
        let mut waited = Duration::ZERO;
        let mut pointer = self.pointer().unwrap_or((0, 0));
        let mut buttons = 0u8;
        // What is held, in press order: a key's keysym, or a button's bit.
        let mut held: Vec<Op> = Vec::new();
        let mut last = Instant::now();
        let mut stopped = false;
        let mut halted = None;
        let mut acts = shown.acts.iter().peekable();
        let mut targets = shown.targets.iter().peekable();
        for (n, op) in ops.iter().enumerate() {
            if stop.is_cancelled() {
                stopped = true;
                break;
            }
            if let (Some(redecide), Some(&(_, from))) = (
                redecide.as_deref_mut(),
                points.iter().find(|(at, _)| *at == n),
            ) {
                let why = tokio::select! {
                    why = redecide.rest(from) => why,
                    () = stop.cancelled() => {
                        stopped = true;
                        break;
                    }
                };
                if let Some(why) = why {
                    halted = Some((from, why));
                    break;
                }
            }
            if buttons == 0
                && let Some(&Press { action, at, .. }) = presses.iter().find(|p| p.op == n)
            {
                let strange = tokio::select! {
                    strange = self.unseen_at(looks, at) => strange,
                    () = stop.cancelled() => {
                        stopped = true;
                        break;
                    }
                };
                if strange {
                    halted = Some((action, UNSEEN.to_owned()));
                    break;
                }
            }
            if let Some(&(x, y)) = targets.next_if(|(at, _)| *at == n).map(|(_, p)| p)
                && self.hub.follow.load(Ordering::Relaxed)
            {
                let mut target = Act::new(ActKind::Target);
                target.at = Some((x, y));
                self.hub.send(crate::hub::Cmd::Act(Box::new(target))).await;
                tokio::select! {
                    () = tokio::time::sleep(FOLLOW_PACE) => {}
                    () = stop.cancelled() => {
                        stopped = true;
                        break;
                    }
                }
            }
            while let Some((_, act)) = acts.next_if(|(at, _)| *at == n) {
                self.hub
                    .send(crate::hub::Cmd::Act(Box::new(act.clone())))
                    .await;
            }
            match *op {
                Op::Move(x, y) => {
                    pointer = (x, y);
                    self.state().pointer = Some(pointer);
                    self.pointer_input(pointer, buttons, None).await;
                }
                Op::Button(bit, down) => {
                    if down {
                        buttons |= bit;
                        held.push(Op::Button(bit, true));
                    } else {
                        buttons &= !bit;
                        if let Some(i) = held.iter().rposition(|h| *h == Op::Button(bit, true)) {
                            held.remove(i);
                        }
                    }
                    self.pointer_input(pointer, buttons, None).await;
                }
                Op::Wheel(step) => self.pointer_input(pointer, buttons, Some(step)).await,
                Op::Key(keysym, down) => {
                    if down {
                        held.push(Op::Key(keysym, true));
                    } else if let Some(i) = held.iter().rposition(|h| *h == Op::Key(keysym, true)) {
                        held.remove(i);
                    }
                    // An agent's keys are keysyms alone (design §1, "Agents").
                    self.hub
                        .input(ToAdapter::KeySym {
                            keysym,
                            down,
                            code: None,
                        })
                        .await;
                }
                Op::Secret(how) => {
                    let keys = typed.map_or(&[][..], |t| t.0.as_slice());
                    let new = if how == Keys::Vnc {
                        unkeyed(keys.iter().copied())
                    } else {
                        Vec::new()
                    };
                    for &keysym in &new {
                        let up = ToAdapter::KeySym {
                            keysym,
                            down: false,
                            code: None,
                        };
                        self.hub.input(up).await;
                    }
                    if !new.is_empty() {
                        tokio::time::sleep(Duration::from_millis(NEW_KEY_MS)).await;
                    }
                    // Each character pressed and released, Shift_L around a shifted one, as
                    // `type` types: nothing is held between them, so a stop between two
                    // releases nothing.
                    for &k in keys {
                        if stop.is_cancelled() {
                            stopped = true;
                            break;
                        }
                        let keysym = k & !SHIFTED;
                        let shifted = k & SHIFTED != 0;
                        let key = |keysym, down| ToAdapter::KeySym {
                            keysym,
                            down,
                            code: None,
                        };
                        if shifted {
                            self.hub.input(key(SHIFT_L, true)).await;
                        }
                        self.hub.input(key(keysym, true)).await;
                        self.hub.input(key(keysym, false)).await;
                        if shifted {
                            self.hub.input(key(SHIFT_L, false)).await;
                        }
                    }
                    if stopped {
                        break;
                    }
                }
                Op::Wait(ms) => {
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_millis(ms)) => {}
                        () = stop.cancelled() => {
                            stopped = true;
                            break;
                        }
                    }
                }
                Op::Seen(ms) => {
                    if waited >= seen {
                        continue;
                    }
                    // A change after the key, but not of a tile changing anyway: one active, or
                    // changed in the last second (a field's blinking caret); then the screen
                    // still for KEY_SEEN_QUIET, so that a frame of something already moving
                    // across it isn't taken for the key's effect.
                    let since = Instant::now();
                    let mut excluded = self.screen.excluded(since, &[], true);
                    excluded.union(
                        &self.screen.changed_since(
                            since.checked_sub(crate::settle::RECENT).unwrap_or(since),
                        ),
                    );
                    let watcher = self.screen.watch(since, excluded);
                    let mut composed = self.composed();
                    let terms = crate::settle::Terms {
                        until: crate::settle::Until::ChangeThenQuiet,
                        min: Duration::ZERO,
                        quiet: KEY_SEEN_QUIET,
                        timeout: Duration::from_millis(ms).min(seen.saturating_sub(waited)),
                    };
                    tokio::select! {
                        _ = crate::settle::settle(&self.screen, &mut composed, &watcher, terms, since) => {}
                        () = stop.cancelled() => {
                            stopped = true;
                            break;
                        }
                    }
                    waited += since.elapsed();
                }
            }
            last = Instant::now();
        }
        // Releases, in reverse order of the presses.
        for h in held.into_iter().rev() {
            match h {
                Op::Button(bit, _) => {
                    buttons &= !bit;
                    self.pointer_input(pointer, buttons, None).await;
                }
                Op::Key(keysym, _) => {
                    self.hub
                        .input(ToAdapter::KeySym {
                            keysym,
                            down: false,
                            code: None,
                        })
                        .await;
                }
                _ => {}
            }
            last = Instant::now();
        }
        (!stopped).then_some(Ran {
            last,
            waited,
            halted,
        })
    }

    /// Whether the act is about to press at `at` on a page its agent was never shown
    /// ([`unseen`]), once the screen holds still: a page half drawn is none it was shown either.
    async fn unseen_at(&self, looks: &[Look], at: (u16, u16)) -> bool {
        if looks.is_empty() {
            return false;
        }
        let until = Instant::now() + PAGE_DRAWN;
        loop {
            let turn = Instant::now();
            let moving = self.screen.excluded(turn, &[], true);
            let mut composed = self.composed();
            crate::settle::drain(&self.screen, &mut composed, &moving, turn).await;
            // The hashes alone: no image fits in no bytes. No answer is no reason to stop: the
            // press goes.
            let request = ObserveRequest {
                id: 0,
                region: Some(Rect {
                    x: at.0,
                    y: at.1,
                    width: 1,
                    height: 1,
                }),
                box_width: 1,
                box_height: 1,
                cursor: None,
                max_bytes: 0,
                unless_frame: None,
                blank: Vec::new(),
                inks: Vec::new(),
            };
            let Ok(o) = self.frame_answer(self.hub.observe(request)).await else {
                return false;
            };
            let now = Look {
                screen: (o.width, o.height),
                tiles: Tiles(Arc::new(o.tiles)),
                cells: Cells(Arc::new(o.cells)),
            };
            // A picture half drawn after a resize has no hashes: not one to judge.
            if now.tiles.0.is_empty() || !unseen(looks, &now, at, &moving) {
                return false;
            }
            if Instant::now() >= until {
                return true;
            }
            tokio::time::sleep(crate::settle::DRAIN_QUIET).await;
        }
    }

    async fn pointer_input(&self, (x, y): (u16, u16), buttons: u8, wheel: Option<WheelStep>) {
        self.hub
            .input(ToAdapter::Pointer(PointerInput {
                x,
                y,
                buttons,
                wheel,
                relative: None,
            }))
            .await;
    }
}

/// `return: crop`'s rectangle: half the screen's width and height, centred on the pointer,
/// moved inside the screen.
pub(crate) fn crop(screen: (u16, u16), pointer: (u16, u16)) -> Rect {
    let (w, h) = ((screen.0 / 2).max(1), (screen.1 / 2).max(1));
    let x = i32::from(pointer.0) - i32::from(w / 2);
    let y = i32::from(pointer.1) - i32::from(h / 2);
    Rect {
        x: x.clamp(0, i32::from(screen.0 - w)) as u16,
        y: y.clamp(0, i32::from(screen.1 - h)) as u16,
        width: w,
        height: h,
    }
}

#[cfg(test)]
#[path = "desktop_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "desktop_testing.rs"]
pub(crate) mod testing;

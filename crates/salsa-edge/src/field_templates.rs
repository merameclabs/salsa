//! A target's field templates: the fields an agent's
//! `type_secret` may type into without a person's confirmation, where a policy allows it
//! (`design/agent-surface.md` §8's template-hash match).
//!
//! - **Registered from a confirmation:** an admin names a confirmed (or used) `type_secret`
//!   approval of the target (`admin_field_template_put`), and its binding becomes the template: the
//!   field the person saw marked, the screen's size, and the hashes of the tiles the approval bound
//!   (the field's own 64-px tiles, which hold what is around it, less those that animated). What
//!   a person once confirmed is the right field is what an agent may then type into alone.
//! - **The match:** an act's field matches a template when the template's field holds it, the
//!   screen is the template's size, and every bound tile hashes as it did. Its name is the
//!   decision's `context.template` (`""` for none), and the act's turn checks it again after its
//!   stale check: a field that changed types nothing, and the vault releases nothing.
//! - **Kept in the store,** sealed with the instance's key, so every node matches them
//!   ([`salsa_control::field_templates`]). A row that doesn't open is passed over (logged), as a
//!   store that fails is: no template, so the act is held for a person, or refused.

use salsa_control::field_templates::{FieldTemplateRow, MAX_TEMPLATES};
use salsa_control::policy::Action;
use salsa_ipc::keys::Precondition;
use salsa_ipc::picture::Rect;
use serde_json::{Value, json};

use crate::AppState;
use crate::approvals::{Approval, Status};

/// One template, opened.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FieldTemplate {
    pub(crate) name: String,
    /// The field, in screen pixels.
    pub(crate) field: Rect,
    pub(crate) screen: (u16, u16),
    /// Each bound tile's index on the screen's grid, and its hash.
    pub(crate) tiles: Vec<(usize, u64)>,
    /// The approval it was registered from.
    pub(crate) approval: String,
    /// Unix seconds.
    pub(crate) created_at: i64,
    /// Its strong tag, quotes included ([`etag`]); `""` until it is written.
    pub(crate) etag: String,
}

/// Its `Debug` gives no hash.
impl std::fmt::Debug for FieldTemplate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FieldTemplate")
            .field("name", &self.name)
            .field("field", &self.field)
            .field("screen", &self.screen)
            .field("tiles", &self.tiles.len())
            .finish_non_exhaustive()
    }
}

/// Why an approval doesn't make a template.
const NOT_TYPE_SECRET: &str = "isn't an approval of a type_secret on this target";
const NOT_CONFIRMED: &str = "wasn't confirmed: a template is a field a person confirmed";

impl FieldTemplate {
    /// The template `name` of the field a person confirmed in `approval`, an approval of a
    /// `type_secret` on `target`: its field, its screen's size and its bound tiles.
    pub(crate) fn of_approval(
        name: &str,
        target: &str,
        approval: &Approval,
        now: i64,
    ) -> Result<Self, &'static str> {
        let screen = approval.screen.as_ref();
        let (Action::SecretType, Some(screen), true) =
            (approval.action, screen, approval.target == target)
        else {
            return Err(NOT_TYPE_SECRET);
        };
        if !matches!(approval.status, Status::Confirmed | Status::Used) {
            return Err(NOT_CONFIRMED);
        }
        let r = approval.call.region;
        let field = Rect {
            x: u16::try_from(r.x).map_err(|_| NOT_TYPE_SECRET)?,
            y: u16::try_from(r.y).map_err(|_| NOT_TYPE_SECRET)?,
            width: u16::try_from(r.width).map_err(|_| NOT_TYPE_SECRET)?,
            height: u16::try_from(r.height).map_err(|_| NOT_TYPE_SECRET)?,
        };
        if screen.bound.tiles.is_empty() {
            return Err(NOT_TYPE_SECRET);
        }
        Ok(Self {
            name: name.to_owned(),
            field,
            screen: screen.bound.screen,
            tiles: screen.bound.tiles.clone(),
            approval: approval.id.clone(),
            created_at: now,
            etag: String::new(),
        })
    }

    /// Whether an act's `field` on a screen of `screen` is within this template's field.
    pub(crate) fn holds(&self, field: Rect, screen: (u16, u16)) -> bool {
        screen == self.screen
            && field.x >= self.field.x
            && field.y >= self.field.y
            && field.right() <= self.field.right()
            && field.bottom() <= self.field.bottom()
    }

    /// Whether a picture of `screen` with tile `hashes` shows every bound tile as it was.
    pub(crate) fn shows(&self, screen: (u16, u16), hashes: &[u64]) -> bool {
        screen == self.screen
            && !self.tiles.is_empty()
            && self
                .tiles
                .iter()
                .all(|&(i, hash)| hashes.get(i) == Some(&hash))
    }

    /// The API's `FieldTemplate`: never a hash.
    pub(crate) fn json(&self) -> Value {
        let f = self.field;
        json!({
            "name": self.name,
            "field": {"x": f.x, "y": f.y, "width": f.width, "height": f.height},
            "screen": {"width": self.screen.0, "height": self.screen.1},
            "tiles": self.tiles.len(),
            "approval": self.approval,
            "created_at": salsa_control::store::rfc3339(self.created_at),
            "etag": self.etag,
        })
    }

    /// The sealed part.
    fn body(&self) -> Vec<u8> {
        let f = self.field;
        json!({
            "field": [f.x, f.y, f.width, f.height],
            "screen": [self.screen.0, self.screen.1],
            "tiles": self.tiles,
            "approval": self.approval,
        })
        .to_string()
        .into_bytes()
    }

    fn of_body(row: &FieldTemplateRow, body: &[u8]) -> Option<Self> {
        use serde_json::from_value as of;
        let b: Value = serde_json::from_slice(body).ok()?;
        let [x, y, width, height]: [u16; 4] = of(b["field"].clone()).ok()?;
        Some(Self {
            name: row.name.clone(),
            field: Rect {
                x,
                y,
                width,
                height,
            },
            screen: of(b["screen"].clone()).ok()?,
            tiles: of(b["tiles"].clone()).ok()?,
            approval: b["approval"].as_str()?.to_owned(),
            created_at: row.created_at,
            etag: etag(&row.body),
        })
    }
}

/// A template's strong tag (for `If-Match`): `"` + the first 32 hex digits of SHA-256 over its
/// sealed body + `"`. Every write seals anew (a fresh nonce), so every write has a tag of its own.
fn etag(sealed: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(sealed);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("\"{}\"", &hex[..32])
}

/// Whether `precondition` holds of the template there now (its sealed body, if any).
fn holds(precondition: &Precondition, now: Option<&[u8]>) -> Result<(), NotPut> {
    match (precondition, now) {
        (Precondition::Absent, Some(_)) => Err(NotPut::Exists),
        (Precondition::Exists | Precondition::Etag(_), None) => Err(NotPut::NotFound),
        (Precondition::Etag(tag), Some(body)) if *tag != etag(body) => Err(NotPut::Stale),
        _ => Ok(()),
    }
}

/// What seals a template's body: its target and name.
fn aad(target: &str, name: &str) -> Vec<u8> {
    [
        b"salsa field template v1\0".as_slice(),
        target.as_bytes(),
        b"\0",
        name.as_bytes(),
    ]
    .concat()
}

/// A template's body as sealed for its target `target` and name `name`, sealed again for the name
/// `to` the target is renamed to: `None` when it doesn't open.
pub(crate) fn reseal(
    sealer: &crate::mcp::state::Sealer,
    target: &str,
    to: &str,
    name: &str,
    sealed: &[u8],
) -> Option<Vec<u8>> {
    let body = sealer.open_bytes(&aad(target, name), sealed)?;
    Some(sealer.seal_bytes(&aad(to, name), &body))
}

/// The target's templates, by name: none when the store fails (logged), and a row that doesn't
/// open is passed over.
pub(crate) async fn of_target(state: &AppState, target: &str) -> Vec<FieldTemplate> {
    let on = target.to_owned();
    let rows = match state.db.run(move |s| s.field_templates(&on)).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!(target = %target, error = %format!("{e:#}"), "field templates: the store failed");
            return Vec::new();
        }
    };
    rows.into_iter()
        .filter_map(|row| {
            let opened = state
                .sealer
                .open_bytes(&aad(&row.target, &row.name), &row.body)
                .and_then(|body| FieldTemplate::of_body(&row, &body));
            if opened.is_none() {
                tracing::warn!(target = %row.target, template = %row.name, "field templates: a row that doesn't open is passed over");
            }
            opened
        })
        .collect()
}

/// Why a template wasn't written or removed.
#[derive(Debug)]
pub(crate) enum NotPut {
    /// The target has [`MAX_TEMPLATES`] already.
    Full,
    /// `If-None-Match: *`, and one of that name exists.
    Exists,
    /// `If-Match`, and there is none of that name.
    NotFound,
    /// `If-Match` names another tag than its current one.
    Stale,
    Store(anyhow::Error),
}

/// Writes `template` for `target` under `precondition`, replacing one of its name: it as written
/// (its tag), and whether it replaced one.
pub(crate) async fn put(
    state: &AppState,
    target: &str,
    template: FieldTemplate,
    precondition: Precondition,
) -> Result<(FieldTemplate, bool), NotPut> {
    let row = FieldTemplateRow {
        target: target.to_owned(),
        name: template.name.clone(),
        body: state
            .sealer
            .seal_bytes(&aad(target, &template.name), &template.body()),
        created_at: template.created_at,
    };
    let tag = etag(&row.body);
    let replaced = state
        .db
        .run(move |s| {
            s.put_field_template_if(&row, |now, count| {
                holds(&precondition, now)?;
                if now.is_none() && count >= MAX_TEMPLATES {
                    return Err(NotPut::Full);
                }
                Ok(())
            })
        })
        .await
        .map_err(NotPut::Store)??;
    Ok((
        FieldTemplate {
            etag: tag,
            ..template
        },
        replaced,
    ))
}

/// Removes the target's template `name` under `precondition` (`If-Match`): whether there was one.
pub(crate) async fn remove(
    state: &AppState,
    target: &str,
    name: &str,
    precondition: Precondition,
) -> Result<bool, NotPut> {
    let (target, name) = (target.to_owned(), name.to_owned());
    state
        .db
        .run(move |s| {
            s.remove_field_template_if(&target, &name, |body| holds(&precondition, Some(body)))
        })
        .await
        .map_err(NotPut::Store)?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A template sealed for its target's old name opens for its new one once
    /// sealed again, and no longer for the old; one that doesn't open isn't.
    #[test]
    fn a_renamed_target_s_template_is_sealed_again_for_its_new_name() {
        let sealer = crate::mcp::state::Sealer::new();
        let sealed = sealer.seal_bytes(&aad("web-1", "login"), b"the body");
        let again = reseal(&sealer, "web-1", "app", "login", &sealed).unwrap();
        assert_eq!(
            sealer.open_bytes(&aad("app", "login"), &again).as_deref(),
            Some(b"the body".as_slice())
        );
        assert_eq!(sealer.open_bytes(&aad("web-1", "login"), &again), None);
        assert_eq!(reseal(&sealer, "db", "app", "login", &sealed), None);
    }
}

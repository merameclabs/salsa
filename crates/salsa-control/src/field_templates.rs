//! A target's field templates: the fields an agent's
//! `type_secret` may type into without a person's confirmation, where a policy allows it. One row
//! per target and name in the store's `field_templates`, removed with its target.
//!
//! - **What a row holds:** the target, the template's name, when it was registered, and its body
//!   sealed by the edge (the field, the screen's size and the tile hashes that must be as they
//!   were): the store never sees a hash in the clear.
//! - **Every node reads them:** an act on any node finds its target's templates here.

use anyhow::Result;

use crate::db::{OptionalExtension, params};
use crate::store::Store;

/// The most templates of one target.
pub const MAX_TEMPLATES: usize = 64;

/// One template's row: its body as the edge sealed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldTemplateRow {
    pub target: String,
    pub name: String,
    pub body: Vec<u8>,
    /// Unix seconds.
    pub created_at: i64,
}

impl Store {
    /// Writes the template `row`, replacing the target's template of that name, if `check` passes
    /// on what is there now (the body of the one of that name, if any, and how many the target
    /// has), in one transaction: whether it replaced one, or `check`'s refusal. A target that
    /// isn't in the store fails (its rows go with it).
    pub fn put_field_template_if<R>(
        &mut self,
        row: &FieldTemplateRow,
        check: impl FnOnce(Option<&[u8]>, usize) -> std::result::Result<(), R>,
    ) -> Result<std::result::Result<bool, R>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let bodies: Vec<(String, Vec<u8>)> = tx
            .prepare_cached("SELECT name, body FROM field_templates WHERE target = ?1")?
            .query_map([&row.target], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let now = bodies.iter().find(|(n, _)| *n == row.name).map(|(_, b)| b);
        if let Err(refused) = check(now.map(Vec::as_slice), bodies.len()) {
            return Ok(Err(refused));
        }
        let replaced = now.is_some();
        tx.execute(
            "DELETE FROM field_templates WHERE target = ?1 AND name = ?2",
            params![row.target, row.name],
        )?;
        tx.execute(
            "INSERT INTO field_templates (target, name, body, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![row.target, row.name, row.body, row.created_at],
        )?;
        tx.commit()?;
        Ok(Ok(replaced))
    }

    /// The target's templates, by name.
    pub fn field_templates(&self, target: &str) -> Result<Vec<FieldTemplateRow>> {
        let mut rows = self.conn.prepare_cached(
            "SELECT target, name, body, created_at FROM field_templates WHERE target = ?1 \
             ORDER BY name",
        )?;
        let rows = rows
            .query_map([target], |r| {
                Ok(FieldTemplateRow {
                    target: r.get(0)?,
                    name: r.get(1)?,
                    body: r.get(2)?,
                    created_at: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Removes the target's template `name` if `check` passes on its body, in one transaction:
    /// whether there was one, or `check`'s refusal.
    pub fn remove_field_template_if<R>(
        &mut self,
        target: &str,
        name: &str,
        check: impl FnOnce(&[u8]) -> std::result::Result<(), R>,
    ) -> Result<std::result::Result<bool, R>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let body: Option<Vec<u8>> = tx
            .query_row(
                "SELECT body FROM field_templates WHERE target = ?1 AND name = ?2",
                params![target, name],
                |r| r.get(0),
            )
            .optional()?;
        let Some(body) = body else {
            return Ok(Ok(false));
        };
        if let Err(refused) = check(&body) {
            return Ok(Err(refused));
        }
        tx.execute(
            "DELETE FROM field_templates WHERE target = ?1 AND name = ?2",
            params![target, name],
        )?;
        tx.commit()?;
        Ok(Ok(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(target: &str, name: &str, body: &[u8]) -> FieldTemplateRow {
        FieldTemplateRow {
            target: target.into(),
            name: name.into(),
            body: body.to_vec(),
            created_at: 1_700_000_000,
        }
    }

    #[test]
    fn a_targets_templates_are_put_listed_replaced_and_removed_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for t in ["vnc-a", "vnc-b"] {
            let input = crate::inventory::tests::input(t);
            store.add_target(&input.check().unwrap(), false, 1).unwrap();
        }
        let any = |_: Option<&[u8]>, _: usize| Ok::<(), ()>(());
        let put = |s: &mut Store, r: FieldTemplateRow| s.put_field_template_if(&r, any).unwrap();
        assert_eq!(put(&mut store, row("vnc-a", "otp", b"1")), Ok(false));
        assert_eq!(put(&mut store, row("vnc-a", "login", b"2")), Ok(false));
        assert_eq!(put(&mut store, row("vnc-b", "otp", b"3")), Ok(false));
        // The check sees the body of the one of that name and the target's count; refused, nothing
        // is written. The same name again replaces it.
        let seen = store
            .put_field_template_if(&row("vnc-a", "otp", b"4"), |now, n| {
                Err::<(), _>((now.map(<[u8]>::to_vec), n))
            })
            .unwrap();
        assert_eq!(seen, Err((Some(b"1".to_vec()), 2)));
        assert_eq!(put(&mut store, row("vnc-a", "otp", b"4")), Ok(true));
        let names = |s: &Store, t: &str| {
            s.field_templates(t)
                .unwrap()
                .into_iter()
                .map(|r| (r.name, r.body))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&store, "vnc-a"),
            [
                ("login".into(), b"2".to_vec()),
                ("otp".into(), b"4".to_vec())
            ]
        );
        let refuse = |b: &[u8]| Err::<(), _>(b.to_vec());
        assert_eq!(
            store
                .remove_field_template_if("vnc-a", "login", refuse)
                .unwrap(),
            Err(b"2".to_vec())
        );
        let gone = |_: &[u8]| Ok::<(), ()>(());
        assert_eq!(
            store
                .remove_field_template_if("vnc-a", "login", gone)
                .unwrap(),
            Ok(true)
        );
        assert_eq!(
            store
                .remove_field_template_if("vnc-a", "login", gone)
                .unwrap(),
            Ok(false)
        );
        assert_eq!(names(&store, "vnc-a"), [("otp".into(), b"4".to_vec())]);
        // A target's templates go with it; another's stay.
        store.remove_target("vnc-a").unwrap();
        assert!(names(&store, "vnc-a").is_empty());
        assert_eq!(names(&store, "vnc-b"), [("otp".into(), b"3".to_vec())]);
        // A target the store hasn't has none.
        assert!(
            store
                .put_field_template_if(&row("nowhere", "otp", b"5"), any)
                .is_err()
        );
    }
}

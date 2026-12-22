//! The web client, built into the `salsa` binary.
//!
//! [`FILES`] is every regular file under the workspace's `web/dist` when this crate was built:
//! `(path, bytes)`, the path relative to `web/dist` with `/` separators (`app/index.html`,
//! `app/assets/index-BUh_UGKy.js`), sorted bytewise. It is empty when `web/dist` had no
//! `app/index.html`
//! (`just release` builds the client first). Only the `salsa` binary crate depends on this one;
//! the edge takes the table as a value.

#[cfg(test)]
mod collect;

include!(concat!(env!("OUT_DIR"), "/files.rs"));

/// How many files [`FILES`] holds, and their total size in bytes.
pub fn totals() -> (usize, u64) {
    let bytes = FILES.iter().map(|(_, b)| b.len() as u64).sum();
    (FILES.len(), bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_sorted_and_holds_the_app_or_nothing() {
        assert!(FILES.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(FILES.is_empty() || FILES.iter().any(|(p, _)| *p == "app/index.html"));
        let (n, bytes) = totals();
        assert_eq!(n, FILES.len());
        assert_eq!(
            bytes,
            FILES.iter().map(|(_, b)| b.len() as u64).sum::<u64>()
        );
    }
}

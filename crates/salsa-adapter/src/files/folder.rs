//! Looking at the target's folders: `List`, `Stat` and `MakeFolder`.
//!
//! - **A page** is cut from the whole folder, read at once and sorted: folders first, then by name,
//!   upper and lower case together. The folder read last is kept for [`KEPT`], so its next pages
//!   come at once; a page asked for later reads it again, and goes on after the same name.
//! - **A symlink** is shown as what it points to, a broken one as [`FileKind::Other`].
//! - **Uploads on their way** (`fs::is_temp`) are left out.

use std::cmp::Ordering;

use salsa_ipc::{FileEntry, FileKind};

use super::*;
use crate::fs::{folder_error, is_temp, join};
use crate::sftp::Named;

/// The most entries read of a folder.
pub(super) const MAX_ENTRIES: usize = 100_000;
/// The most symlinks of a folder followed to what they point to; the others are shown as `Other`.
const MAX_LINKS: usize = 10_000;
/// How long a folder is kept for its next pages.
const KEPT: Duration = Duration::from_secs(30);

/// A folder as it was read.
pub(super) struct Listed {
    path: String,
    entries: Vec<FileEntry>,
    cut: bool,
    at: Instant,
}

/// The listing's order.
fn order(a: &FileEntry, b: &FileEntry) -> Ordering {
    let key = |e: &FileEntry| (e.kind != FileKind::Folder, e.name.to_lowercase());
    key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name))
}

/// The `next` of a page that ends where `given` does: how many of those entries have the last one's
/// name (names that aren't UTF-8 may be shown alike), whether it is a folder, and the name.
fn cursor(given: &[FileEntry]) -> Option<String> {
    let last = given.last()?;
    let same = given
        .iter()
        .rev()
        .take_while(|e| order(e, last).is_eq())
        .count();
    let kind = if last.kind == FileKind::Folder {
        'd'
    } else {
        'f'
    };
    Some(format!("{same}{kind}{}", last.name))
}

/// Where a page after the cursor `after` starts.
fn start(entries: &[FileEntry], after: &str) -> Option<usize> {
    let at = after.find(['d', 'f'])?;
    let same: usize = after[..at].parse().ok()?;
    let last = FileEntry {
        name: after[at + 1..].to_owned(),
        kind: if after[at..].starts_with('d') {
            FileKind::Folder
        } else {
            FileKind::File
        },
        size: None,
        modified_at: None,
        usable: true,
    };
    let first = entries.partition_point(|e| order(e, &last).is_lt());
    let alike = entries[first..]
        .iter()
        .take_while(|e| order(e, &last).is_eq())
        .count();
    Some(first + same.min(alike))
}

/// The page of `listed` after `after`, of at most `limit` entries.
fn page(listed: &Listed, after: Option<&str>, limit: u32) -> Result<FileAnswer, JobError> {
    let from = match after {
        None => 0,
        Some(after) => start(&listed.entries, after)
            .ok_or_else(|| precondition("`after` isn't a page's `next`"))?,
    };
    let to = from
        .saturating_add(limit.max(1) as usize)
        .min(listed.entries.len());
    let next = (to < listed.entries.len())
        .then(|| cursor(&listed.entries[..to]))
        .flatten();
    Ok(FileAnswer::Listing {
        path: listed.path.clone(),
        entries: listed.entries[from..to].to_vec(),
        next,
        cut: listed.cut,
    })
}

/// The answer to `step` if it is for a further page of the folder read last.
pub(super) fn next_page(listed: &Mutex<Option<Listed>>, step: &FileStep) -> Option<FileAnswer> {
    let FileStep::List {
        path,
        after: Some(after),
        limit,
    } = step
    else {
        return None;
    };
    let listed = lock(listed);
    let listed = listed
        .as_ref()
        .filter(|l| l.path == *path && l.at.elapsed() < KEPT)?;
    page(listed, Some(after), *limit).ok()
}

/// An entry for `name`, with the attributes of what it is (a symlink's target's), if known.
fn entry(name: &[u8], attrs: Option<&Attrs>) -> FileEntry {
    let utf8 = std::str::from_utf8(name);
    FileEntry {
        name: String::from_utf8_lossy(name).into_owned(),
        kind: match attrs.and_then(Attrs::file_type) {
            Some(sftp::S_IFREG) => FileKind::File,
            Some(sftp::S_IFDIR) => FileKind::Folder,
            _ => FileKind::Other,
        },
        size: attrs.filter(|a| a.is_regular()).and_then(|a| a.size),
        modified_at: attrs.and_then(Attrs::mtime).map(i64::from),
        usable: utf8.is_ok_and(|n| !n.contains(['/', '\0'])),
    }
}

/// What the folder at `path` holds, each symlink with the attributes of what it points to, uploads
/// on their way left out; and whether there is more than it lists.
pub(super) async fn read<W: sftp::Wire>(
    s: &mut Sftp<W>,
    path: &[u8],
) -> sftp::Result<(Vec<(Named, bool)>, bool)> {
    let h = s.open_folder(path).await?;
    let read = s.read_folder(&h, MAX_ENTRIES).await;
    s.let_go(h).await?;
    let (names, cut) = read?;
    let mut names: Vec<(Named, bool)> = names
        .into_iter()
        .filter(|n| !is_temp(&n.name))
        .map(|n| (n, false))
        .collect();
    // A server that sends no type with a name is asked for it too.
    let unknown: Vec<usize> = names
        .iter()
        .enumerate()
        .filter(|(_, (n, _))| matches!(n.attrs.file_type(), Some(sftp::S_IFLNK) | None))
        .map(|(i, _)| i)
        .take(MAX_LINKS)
        .collect();
    let paths: Vec<Vec<u8>> = unknown
        .iter()
        .map(|&i| join(path, &names[i].0.name))
        .collect();
    for (i, attrs) in unknown.into_iter().zip(s.stat_all(&paths).await?) {
        let (name, link) = &mut names[i];
        *link = name.attrs.file_type() == Some(sftp::S_IFLNK);
        name.attrs = attrs.unwrap_or(Attrs {
            permissions: Some(sftp::S_IFLNK),
            ..Attrs::default()
        });
    }
    Ok((names, cut))
}

/// The path a person's path means: an empty one is where their browsing starts.
async fn resolve<W: sftp::Wire>(s: &mut Sftp<W>, path: &str) -> sftp::Result<Vec<u8>> {
    if path.is_empty() {
        s.default_folder().await
    } else {
        s.realpath(path.as_bytes()).await
    }
}

/// `path`, in a message.
fn named(path: &str) -> &str {
    if path.is_empty() {
        "the home folder"
    } else {
        path
    }
}

/// Answers a `List`, `Stat` or `MakeFolder`.
pub(super) async fn look<W: sftp::Wire>(
    s: &mut Sftp<W>,
    listed: &Mutex<Option<Listed>>,
    step: FileStep,
) -> Result<FileAnswer, JobError> {
    match step {
        FileStep::List { path, after, limit } => {
            let real = resolve(s, &path)
                .await
                .map_err(|e| folder_error(e, named(&path)))?;
            let shown = String::from_utf8_lossy(&real).into_owned();
            let (names, cut) = match read(s, &real).await {
                Ok(r) => r,
                Err(e) => return Err(not_listed(s, &real, e).await),
            };
            let mut entries: Vec<FileEntry> = names
                .iter()
                .map(|(n, _)| entry(&n.name, Some(&n.attrs)))
                .collect();
            entries.sort_by(order);
            let now = Listed {
                path: shown,
                entries,
                cut,
                at: Instant::now(),
            };
            let answer = page(&now, after.as_deref(), limit);
            *lock(listed) = Some(now);
            answer
        }
        FileStep::Stat { path } => {
            let real = resolve(s, &path)
                .await
                .map_err(|e| sftp_error(e, named(&path)))?;
            let attrs = s.stat(&real).await.map_err(|e| sftp_error(e, &path))?;
            let name = crate::fs::split(&real).1;
            Ok(FileAnswer::Stat {
                path: String::from_utf8_lossy(&real).into_owned(),
                entry: entry(name, Some(&attrs)),
            })
        }
        FileStep::MakeFolder { path } => {
            *lock(listed) = None;
            make(s, &path).await
        }
        _ => Err(out_of_order("a look")),
    }
}

/// Why `path` couldn't be listed: servers say only "failure" of what isn't a folder.
async fn not_listed<W: sftp::Wire>(s: &mut Sftp<W>, path: &[u8], e: sftp::Error) -> JobError {
    let shown = String::from_utf8_lossy(path);
    match s.stat(path).await {
        Ok(a) if !a.is_folder() => {
            precondition(format!("{shown} is {}, not a folder", kind_of(&a)))
        }
        _ => folder_error(e, &shown),
    }
}

/// Makes the folder `path`, and those above it that aren't there.
async fn make<W: sftp::Wire>(s: &mut Sftp<W>, path: &str) -> Result<FileAnswer, JobError> {
    if path.is_empty() {
        return Err(precondition("a folder needs a name"));
    }
    // The folders still to make, the one asked for first.
    let mut missing: Vec<&[u8]> = vec![path.as_bytes()];
    while let Some(next) = missing.last().copied() {
        let refused = match s.make_folder(next, &Attrs::mode(0o755)).await {
            Ok(()) => {
                missing.pop();
                continue;
            }
            Err(e @ sftp::Error::Status { .. }) => e,
            Err(e) => return Err(sftp_error(e, path)),
        };
        let shown = String::from_utf8_lossy(next);
        match s.stat(next).await {
            Ok(a) if a.is_folder() => {
                missing.pop();
            }
            Ok(a) => {
                return Err(precondition(format!(
                    "{shown} is {}, not a folder",
                    kind_of(&a)
                )));
            }
            Err(e) if e.code() == Some(sftp::FX_NO_SUCH_FILE) => {
                let (parent, name) = crate::fs::split(next);
                match s.stat(parent).await {
                    Ok(a) if !a.is_folder() => {
                        return Err(precondition(format!(
                            "{} is {}, not a folder",
                            String::from_utf8_lossy(parent),
                            kind_of(&a)
                        )));
                    }
                    Err(_) if !name.is_empty() && parent != b"." => missing.push(parent),
                    _ => return Err(sftp_error(refused, &shown)),
                }
            }
            Err(e) => return Err(sftp_error(e, &shown)),
        }
    }
    let real = s
        .realpath(path.as_bytes())
        .await
        .map_err(|e| sftp_error(e, path))?;
    Ok(FileAnswer::Made {
        path: String::from_utf8_lossy(&real).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(names: &[(&str, FileKind)]) -> Listed {
        let mut entries: Vec<FileEntry> = names
            .iter()
            .map(|(name, kind)| FileEntry {
                name: (*name).to_owned(),
                kind: *kind,
                size: None,
                modified_at: None,
                usable: true,
            })
            .collect();
        entries.sort_by(order);
        Listed {
            path: "/x".into(),
            entries,
            cut: false,
            at: Instant::now(),
        }
    }

    /// Every page of `l`, `limit` entries each, one after the other.
    fn pages(l: &Listed, limit: u32) -> Vec<String> {
        let (mut names, mut after) = (Vec::new(), None);
        loop {
            let FileAnswer::Listing { entries, next, .. } =
                page(l, after.as_deref(), limit).unwrap()
            else {
                panic!("not a listing");
            };
            assert!(entries.len() <= limit as usize);
            names.extend(entries.into_iter().map(|e| e.name));
            match next {
                Some(n) => after = Some(n),
                None => return names,
            }
        }
    }

    #[test]
    fn a_folder_s_pages_hold_each_entry_once_in_order() {
        use FileKind::{File, Folder, Other};
        // Two names that aren't UTF-8 are shown alike; a name may begin as a cursor does.
        let l = listed(&[
            ("b.txt", File),
            ("A.txt", File),
            ("zoo", Folder),
            ("Docs", Folder),
            ("\u{FFFD}", File),
            ("\u{FFFD}", File),
            ("\u{FFFD}", File),
            ("2fdx", File),
            ("pipe", Other),
            ("a.txt", File),
        ]);
        let whole = [
            "Docs", "zoo", "2fdx", "A.txt", "a.txt", "b.txt", "pipe", "\u{FFFD}", "\u{FFFD}",
            "\u{FFFD}",
        ];
        for limit in 1..=11 {
            assert_eq!(pages(&l, limit), whole, "{limit} a page");
        }
        // A page goes on after a name that is gone meanwhile.
        let gone = listed(&[("a", File), ("c", File)]);
        let Ok(FileAnswer::Listing { entries, .. }) = page(&gone, Some("1fb"), 10) else {
            panic!("not a listing");
        };
        assert_eq!(entries[0].name, "c");
        for bad in ["", "x", "fa", "-1fa"] {
            assert!(page(&gone, Some(bad), 10).is_err(), "{bad:?}");
        }
    }
}

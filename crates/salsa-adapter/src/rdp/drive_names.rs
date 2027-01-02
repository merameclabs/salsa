//! The names and paths of the drive ([`super::drive`]): what the host may ask for, and the
//! patterns its directory listings filter with.

use ironrdp_rdpdr::pdu::efs::NtStatus;

/// The longest name, in UTF-16 units: a Windows file system's.
pub const MAX_NAME: usize = 255;
/// The deepest path taken, and the longest, in UTF-16 units with a separator before each part.
/// Every written file keeps its own.
pub const MAX_DEPTH: usize = 64;
pub const MAX_PATH: usize = 1024;

/// What a name takes of [`MAX_PATH`].
pub fn units(name: &str) -> usize {
    1 + name.encode_utf16().count()
}

/// A path's parts, from the drive's root. Backslashes separate them, and the slashes an xrdp host
/// opens with; what Windows allows in no name is refused, and with it `name:stream`, as on a disk
/// without named streams.
pub fn parts(path: &str) -> Result<Vec<&str>, NtStatus> {
    let parts: Vec<&str> = path.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    if parts.len() > MAX_DEPTH || parts.iter().map(|p| units(p)).sum::<usize>() > MAX_PATH {
        return Err(NtStatus::OBJECT_NAME_INVALID);
    }
    for part in &parts {
        let bad = |c: char| c.is_control() || "<>:\"|?*".contains(c);
        if *part == "."
            || *part == ".."
            || part.contains(bad)
            || part.encode_utf16().count() > MAX_NAME
        {
            return Err(NtStatus::OBJECT_NAME_INVALID);
        }
    }
    Ok(parts)
}

/// How names are compared: as Windows does, whatever their case.
pub fn key(name: &str) -> String {
    name.to_lowercase()
}

/// A file a program keeps for itself beside the one a person saves: it isn't shown to them.
pub fn is_scratch(path: &str) -> bool {
    let name = key(path.rsplit('/').next().unwrap_or(path));
    name.starts_with("~$")
        || name.starts_with(".~lock.")
        || name.ends_with(".tmp")
        || name == "desktop.ini"
        || name == "thumbs.db"
}

/// Whether `name` matches a listing's `pattern`: `*` and `?`, and the three that Windows puts in
/// their place for MS-DOS's rules (MS-FSCC 2.1.4.4): `<` for `*`, `>` for `?`, `"` for `.`.
pub fn matches(pattern: &str, name: &str) -> bool {
    // What a program means by all.
    if pattern.is_empty() || pattern == "*" || pattern == "*.*" {
        return true;
    }
    let pattern: Vec<char> = key(pattern).chars().take(MAX_NAME + 1).collect();
    let name: Vec<char> = key(name).chars().collect();
    let (mut p, mut n) = (0, 0);
    // Where the last star was, and how much of the name it has taken.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*' | '<') => {
                star = Some((p, n));
                p += 1;
                continue;
            }
            Some('?' | '>') => {
                (p, n) = (p + 1, n + 1);
                continue;
            }
            Some(&c) if c == name[n] || (c == '"' && name[n] == '.') => {
                (p, n) = (p + 1, n + 1);
                continue;
            }
            _ => {}
        }
        let Some((at, taken)) = star else {
            return false;
        };
        star = Some((at, taken + 1));
        (p, n) = (at + 1, taken + 1);
    }
    pattern[p..].iter().all(|c| "*<>\"".contains(*c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_parted_or_refused() {
        assert_eq!(parts("").unwrap(), Vec::<&str>::new());
        assert_eq!(parts("\\").unwrap(), Vec::<&str>::new());
        assert_eq!(parts("/a/b").unwrap(), ["a", "b"]);
        assert_eq!(
            parts("\\a b\\ünï 名.txt").unwrap(),
            vec!["a b", "ünï 名.txt"]
        );
        for bad in [
            "\\..\\x", "/../x", "\\.", "\\a:b", "\\a*", "\\a\u{1}", "\\a\"b",
        ] {
            assert!(parts(bad).is_err(), "{bad:?}");
        }
        assert!(parts(&"\\a".repeat(MAX_DEPTH + 1)).is_err());
        assert!(parts(&"名".repeat(MAX_NAME + 1)).is_err());
        let long = format!("\\{}", "n".repeat(MAX_NAME));
        assert!(parts(&long.repeat(4)).is_ok());
        assert!(parts(&long.repeat(5)).is_err());
        assert!(parts(&"名".repeat(MAX_NAME)).is_ok());
    }

    #[test]
    fn patterns_match_as_in_windows() {
        for (pattern, name, want) in [
            ("*", "a", true),
            ("*.*", "noext", true),
            ("*.txt", "A.TXT", true),
            ("*.txt", "a.txt.zip", false),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("r*p*t.docx", "Report.docx", true),
            ("<.txt", "a.b.txt", true),
            ("a\"txt", "a.txt", true),
            ("report.docx", "Report.docx", true),
            ("report", "Report.docx", false),
        ] {
            assert_eq!(matches(pattern, name), want, "{pattern} {name}");
        }
        // No pattern takes long.
        assert!(!matches(&"*a".repeat(120), &"a".repeat(119)));
    }

    #[test]
    fn a_programs_own_files_are_known() {
        for name in [
            "~$doc.docx",
            "x/~WRD0001.tmp",
            ".~lock.a.odt#",
            "a/Thumbs.db",
        ] {
            assert!(is_scratch(name), "{name}");
        }
        for name in ["doc.docx", "a.tmp/b", "template"] {
            assert!(!is_scratch(name), "{name}");
        }
    }
}

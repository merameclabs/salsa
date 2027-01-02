//! A Windows computer's paths as SFTP carries them: the rules alone, with no call to Windows, so
//! that tests on any system run them.
//!
//! - `/` is the top, whose folders are the drives; `/C:/Users/alice` is `C:\Users\alice`. A path
//!   a person typed as Windows writes it (`C:\Users\alice`) is taken too.
//! - A path reaches Windows in its verbatim form (`\\?\C:\Users\alice`): longer than 260
//!   characters, and with nothing in it that Windows reads as something else (`CON`, a trailing
//!   dot). So `.` and `..` are worked out here.
//! - `\` and `:` inside a name are refused always: another folder, and a file's hidden streams.

/// Why a path names nothing here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bad(pub String);

/// The longest name Windows' file systems take, in UTF-16 units.
const MAX_NAME: usize = 255;

/// The names DOS gave devices, which Windows still keeps from files, with any extension.
const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// Whether `text` starts with a drive, `C:`, that a separator or nothing follows.
fn has_drive(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && matches!(b.get(2), None | Some(b'/' | b'\\'))
}

/// The verbatim path of `wire`, relative to `home` (a path as SFTP carries it); `None` for the top.
pub fn local(wire: &str, home: &str) -> Result<Option<String>, Bad> {
    let bad = || Bad(format!("{wire} isn't a path on this computer"));
    let typed;
    let whole = if has_drive(wire) {
        typed = format!("/{}", wire.replace('\\', "/"));
        typed.clone()
    } else if wire.starts_with('/') {
        wire.to_owned()
    } else {
        format!("{home}/{wire}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in whole.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let Some((drive, rest)) = parts.split_first() else {
        return Ok(None);
    };
    if drive.len() != 2 || !has_drive(drive) {
        return Err(bad());
    }
    let mut out = format!(r"\\?\{}", drive.to_ascii_uppercase());
    for name in rest {
        if name
            .chars()
            .any(|c| c < ' ' || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
            || name.encode_utf16().count() > MAX_NAME
        {
            return Err(Bad(format!("Windows takes no file named {name}")));
        }
        out.push('\\');
        out.push_str(name);
    }
    if rest.is_empty() {
        // The drive's own folder, not the folder a program is in on that drive.
        out.push('\\');
    }
    Ok(Some(out))
}

/// How SFTP carries the local path `local`; `None` for one that is on no drive (a network share).
pub fn wire(local: &str) -> Option<String> {
    let plain = local.strip_prefix(r"\\?\").unwrap_or(local);
    if !has_drive(plain) {
        return None;
    }
    let path = plain.replace('\\', "/");
    Some(format!("/{}", path.trim_end_matches('/')))
}

/// Refuses a name that programs on Windows can't open once it is made: a device's, or one that
/// ends with a dot or a space.
pub fn creatable(name: &str) -> Result<(), Bad> {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|port| {
        stem.strip_prefix(port).is_some_and(|n| {
            let mut n = n.chars();
            matches!(n.next(), Some('1'..='9' | '¹' | '²' | '³')) && n.next().is_none()
        })
    });
    if numbered || DEVICES.contains(&stem.as_str()) {
        return Err(Bad(format!("Windows keeps the name {name} for a device")));
    }
    if name.ends_with(['.', ' ']) {
        return Err(Bad(format!(
            "Windows takes no name that ends with a dot or a space: {name:?}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/C:/Users/alice";

    fn at(wire: &str) -> Option<String> {
        local(wire, HOME).unwrap()
    }

    #[test]
    fn a_path_reaches_windows_verbatim() {
        let is = |wire: &str, want: &str| assert_eq!(at(wire).as_deref(), Some(want), "{wire}");
        is("/C:/Users/alice/a b.txt", r"\\?\C:\Users\alice\a b.txt");
        is("/c:/x/", r"\\?\C:\x");
        is("/C:", r"\\?\C:\");
        is("/C:/", r"\\?\C:\");
        // As a person types it.
        is(r"C:\Users\bob", r"\\?\C:\Users\bob");
        is("D:", r"\\?\D:\");
        // Relative: from the person's own folder.
        is("", r"\\?\C:\Users\alice");
        is(".", r"\\?\C:\Users\alice");
        is(
            "Downloads/ünï 名.txt",
            r"\\?\C:\Users\alice\Downloads\ünï 名.txt",
        );
        is("../bob", r"\\?\C:\Users\bob");
        let long = format!("/C:/{}", ["a".repeat(200), "b".repeat(200)].join("/"));
        assert!(at(&long).unwrap().len() > 400);
        for top in ["/", "//", "/..", "/C:/..", "/C:/../../.."] {
            assert_eq!(at(top), None, "{top}");
        }
    }

    #[test]
    fn a_path_that_means_something_else_to_windows_is_refused() {
        for wire in [
            "/etc/passwd",
            "/CC:/x",
            r"\\server\share\x",
            r"/C:/a\..\b",
            "/C:/a.txt:hidden",
            "/C:/a.txt::$DATA",
            "/C:/?/x",
            "/C:/a\u{1}b",
            "/C:x",
            "C:x",
            r"/\\?\C:\x",
        ] {
            assert!(
                local(wire, HOME).is_err(),
                "{wire:?}: {:?}",
                local(wire, HOME)
            );
        }
        assert!(local(&format!("/C:/{}", "a".repeat(256)), HOME).is_err());
    }

    #[test]
    fn a_local_path_is_carried_with_slashes() {
        assert_eq!(wire(r"C:\Users\alice").as_deref(), Some(HOME));
        assert_eq!(wire(r"\\?\C:\Users\alice").as_deref(), Some(HOME));
        assert_eq!(wire(r"\\?\C:\").as_deref(), Some("/C:"));
        assert_eq!(wire(r"\\?\UNC\server\share"), None);
        assert_eq!(wire(r"\\server\share"), None);
        for path in ["/C:", "/D:/a/b c"] {
            assert_eq!(wire(&at(path).unwrap()).as_deref(), Some(path));
        }
    }

    #[test]
    fn names_windows_keeps_are_not_made() {
        for name in [
            "CON",
            "con.txt",
            "Aux.tar.gz",
            "NUL",
            "nul .txt",
            "COM1",
            "lpt9.doc",
            "COM²",
            "a.",
            "a ",
            "...",
        ] {
            assert!(creatable(name).is_err(), "{name:?}");
        }
        for name in [
            "CONSOLE",
            "com",
            "COM0",
            "COM10",
            ".profile",
            "a.con",
            "ünï 名.txt",
        ] {
            assert_eq!(creatable(name), Ok(()), "{name:?}");
        }
    }
}

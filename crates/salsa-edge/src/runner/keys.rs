//! Vendors' key names as Salsa's (the SDK's `salsa_sdk.keys`): a name lowercased
//! through [`KEYS`], else as given (Salsa refuses a name it doesn't know, and says so); a chord's
//! keys joined with `+`, a `+` key as `plus`.

/// Vendor names that differ from Salsa's.
const KEYS: [(&str, &str); 27] = [
    ("arrowleft", "left"),
    ("arrowright", "right"),
    ("arrowup", "up"),
    ("arrowdown", "down"),
    ("option", "alt"),
    ("control_l", "ctrl"),
    ("control_r", "ctrl"),
    ("shift_l", "shift"),
    ("shift_r", "shift"),
    ("alt_l", "alt"),
    ("alt_r", "alt"),
    ("super_l", "super"),
    ("super_r", "super"),
    ("meta_l", "meta"),
    ("meta_r", "meta"),
    ("kp_enter", "return"),
    ("minus", "-"),
    ("equal", "="),
    ("period", "."),
    ("comma", ","),
    ("slash", "/"),
    ("backslash", "\\"),
    ("semicolon", ";"),
    ("apostrophe", "'"),
    ("grave", "`"),
    ("bracketleft", "["),
    ("bracketright", "]"),
];

/// One key's Salsa name. A single character keeps its case (`A` types a capital).
pub(crate) fn salsa_key(name: &str) -> String {
    if name == "+" {
        return "plus".into();
    }
    if name.chars().count() == 1 {
        return name.into();
    }
    let lower = name.to_lowercase();
    KEYS.iter()
        .find(|(k, _)| *k == lower)
        .map_or_else(|| name.to_owned(), |(_, v)| (*v).to_owned())
}

/// A vendor's `ctrl+s` or `ctrl+shift++` as its key names: `+` separates, and a `+` key is the
/// one an empty part leaves.
pub(crate) fn split_chord(text: &str) -> Vec<String> {
    let parts: Vec<&str> = text.split('+').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        if parts[i].is_empty() {
            out.push("+".to_owned());
            i += 2;
            continue;
        }
        out.push(parts[i].to_owned());
        i += 1;
    }
    out
}

/// The keys of one chord, pressed together, as Salsa's `key {keys}`.
pub(crate) fn chord(names: &[String]) -> String {
    names
        .iter()
        .map(|n| salsa_key(n))
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_split_and_name_keys_as_salsa_does() {
        assert_eq!(split_chord("ctrl+s"), ["ctrl", "s"]);
        assert_eq!(split_chord("ctrl+shift++"), ["ctrl", "shift", "+"]);
        assert_eq!(split_chord("+"), ["+"]);
        assert_eq!(chord(&split_chord("Control_L+ArrowUp")), "ctrl+up");
        assert_eq!(chord(&split_chord("ctrl++")), "ctrl+plus");
        assert_eq!(salsa_key("Return"), "Return");
        assert_eq!(salsa_key("A"), "A");
    }
}

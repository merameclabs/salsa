//! An rdp account's user, in the forms the gateway takes: the edge checks a vaulted target's
//! user with these, and the adapter the user a person types at the sign-in prompt.

/// The most bytes in an rdp user.
pub const MAX_RDP_USER: usize = 256;

/// An NTLM user in one of its forms (`USER`, `DOMAIN\USER`, `USER@DOMAIN`), 1–256 bytes with no
/// control character: its user and domain, split at a `\` (exactly one, both sides non-empty).
/// `None` for any other form.
pub fn ntlm_user(user: &str) -> Option<(String, String)> {
    if user.is_empty() || user.len() > MAX_RDP_USER || user.chars().any(char::is_control) {
        return None;
    }
    match user.split_once('\\') {
        None => Some((user.to_owned(), String::new())),
        Some((domain, name)) if !domain.is_empty() && !name.is_empty() && !name.contains('\\') => {
            Some((name.to_owned(), domain.to_owned()))
        }
        Some(_) => None,
    }
}

/// A Kerberos account's user part: `user` is `USER` or `USER@REALM` with that realm equal to
/// `realm` case-insensitively, 1–256 bytes with no `\` and no control character. `None` for any
/// other form.
pub fn kerberos_user<'a>(user: &'a str, realm: &str) -> Option<&'a str> {
    if user.is_empty()
        || user.len() > MAX_RDP_USER
        || user.contains('\\')
        || user.chars().any(char::is_control)
    {
        return None;
    }
    let name = match user.split_once('@') {
        None => user,
        Some((name, r)) if r.eq_ignore_ascii_case(realm) => name,
        Some(_) => return None,
    };
    (!name.is_empty() && !name.contains('@')).then_some(name)
}

//! `requestState`: a held call's approval, sealed for its retry.
//!
//! - **Sealed** with ChaCha20-Poly1305 under the edge's sealing key, a random 96-bit nonce per
//!   state, and the associated data [`AAD`]. The key is the keys process's, derived from the
//!   instance key and the same on every node: a state one node made, any node
//!   opens, and after a restart too. Until the keys process gives it (and in tests) it is a key
//!   made at start, in memory alone.
//! - **Its plaintext binds** the approval's id, the principal id, the run, the handle, the tool,
//!   the arguments hash, `exp` (the approval's `expires_at`) and the mode it was made for (`url` or
//!   `form`). Nothing secret: the client holds it, opaque.
//! - **Its form:** unpadded base64url of nonce ‖ ciphertext, at most [`MAX_STATE`] characters.
//! - **The checks** ([`Sealer::open`]), in order, each with its reason: `malformed`, `tampered`,
//!   `principal`, `call`, `expired`; the caller checks the last, `used`.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What an approval binds: a held call, made again, finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub principal: String,
    pub run: String,
    /// `""` for `session_open`.
    pub handle: String,
    pub tool: &'static str,
    /// The arguments hash, in hex.
    pub args: String,
}

/// The associated data every state is sealed with.
const AAD: &[u8] = b"salsa requestState v1";

/// The most characters a `requestState` has.
pub const MAX_STATE: usize = 1024;

/// The elicitation mode a state was made for: how its retry's answer is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Url,
    Form,
}

/// A state's plaintext.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plain {
    pub approval: String,
    pub principal: String,
    pub run: String,
    pub handle: String,
    pub tool: String,
    pub args: String,
    /// The approval's `expires_at`, Unix milliseconds.
    pub exp: u64,
    pub mode: Mode,
}

impl Plain {
    /// The state of `approval`, which binds `binding` and expires at `exp`, for `mode`.
    pub fn new(approval: &str, binding: &Binding, exp: u64, mode: Mode) -> Self {
        Self {
            approval: approval.to_owned(),
            principal: binding.principal.clone(),
            run: binding.run.clone(),
            handle: binding.handle.clone(),
            tool: binding.tool.to_owned(),
            args: binding.args.clone(),
            exp,
            mode,
        }
    }
}

/// Why a state was refused, in the checks' order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Malformed,
    Tampered,
    Principal,
    Call,
    Expired,
    Used,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::Tampered => "tampered",
            Self::Principal => "principal",
            Self::Call => "call",
            Self::Expired => "expired",
            Self::Used => "used",
        }
    }
}

/// The edge's sealing key: the instance's ([`Sealer::set_key`]), or one made at start. It is
/// never written, logged or sent.
pub struct Sealer {
    key: std::sync::RwLock<LessSafeKey>,
    /// Derived from the same key: [`Sealer::tag`]'s.
    mac: std::sync::RwLock<ring::hmac::Key>,
    /// Derived from the same key: the clipboard's audit HMACs' ([`Sealer::clipboard_hmac`]).
    clip: std::sync::RwLock<ring::hmac::Key>,
}

/// [`Sealer::tag`]'s key: derived from the sealing key, so that no key both seals and tags.
fn mac_key(key: &[u8]) -> ring::hmac::Key {
    let derive = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    let tag = ring::hmac::sign(&derive, b"salsa edge tag key v1");
    ring::hmac::Key::new(ring::hmac::HMAC_SHA256, tag.as_ref())
}

impl std::fmt::Debug for Sealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sealer")
    }
}

impl Default for Sealer {
    fn default() -> Self {
        Self::new()
    }
}

impl Sealer {
    /// A new random key.
    pub fn new() -> Self {
        let mut bytes = zeroize::Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *bytes).expect("the OS random number generator works");
        let key = UnboundKey::new(&CHACHA20_POLY1305, &*bytes).expect("a 32-byte key");
        Self {
            key: std::sync::RwLock::new(LessSafeKey::new(key)),
            mac: std::sync::RwLock::new(mac_key(&*bytes)),
            clip: std::sync::RwLock::new(crate::clipboard::hmac_key(&*bytes)),
        }
    }

    /// Seals and opens with `key` from now on: the instance's, from the keys process. False when
    /// it isn't 32 bytes.
    pub fn set_key(&self, key: &[u8]) -> bool {
        let Ok(aead) = UnboundKey::new(&CHACHA20_POLY1305, key) else {
            return false;
        };
        *self.mac.write().unwrap_or_else(|e| e.into_inner()) = mac_key(key);
        *self.clip.write().unwrap_or_else(|e| e.into_inner()) = crate::clipboard::hmac_key(key);
        *self.key.write().unwrap_or_else(|e| e.into_inner()) = LessSafeKey::new(aead);
        true
    }

    /// A keyed digest of `data` for `purpose`: how the store finds a short secret (a Teams link
    /// code) by an id that, unlike its SHA-256, can't be worked back to the secret without the
    /// key. The same on every node once [`Self::set_key`] has the instance's.
    pub fn tag(&self, purpose: &[u8], data: &[u8]) -> [u8; 32] {
        let mac = self.mac.read().unwrap_or_else(|e| e.into_inner());
        let mut context = ring::hmac::Context::with_key(&mac);
        context.update(purpose);
        context.update(b"\0");
        context.update(data);
        context
            .sign()
            .as_ref()
            .try_into()
            .expect("HMAC-SHA256 is 32 bytes")
    }

    /// The HMAC-SHA256 of a clipboard format's bytes under the installation's clipboard key, in
    /// lowercase hex: the same on every node once [`Self::set_key`] has the
    /// instance's, and what `salsa audit clipboard` computes from the instance key.
    pub fn clipboard_hmac(&self, data: &[u8]) -> String {
        let key = self.clip.read().unwrap_or_else(|e| e.into_inner());
        salsa_ipc::hex(ring::hmac::sign(&key, data).as_ref())
    }

    /// `plain` sealed with the associated data `aad`: the nonce, then the ciphertext and its tag.
    pub fn seal_bytes(&self, aad: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).expect("the OS random number generator works");
        let mut sealed = plain.to_vec();
        self.key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut sealed,
            )
            .expect("a sealed thing fits ChaCha20-Poly1305's limits");
        let mut out = nonce.to_vec();
        out.extend_from_slice(&sealed);
        out
    }

    /// What [`Self::seal_bytes`] sealed with `aad`: `None` when it doesn't open.
    pub fn open_bytes(&self, aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        if sealed.len() < NONCE_LEN + CHACHA20_POLY1305.tag_len() {
            return None;
        }
        let (nonce, sealed) = sealed.split_at(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut sealed = sealed.to_vec();
        let opened = self
            .key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .open_in_place(nonce, Aad::from(aad), &mut sealed)
            .ok()?
            .len();
        sealed.truncate(opened);
        Some(sealed)
    }

    /// Seals `plain`.
    pub fn seal(&self, plain: &Plain) -> String {
        let plain = serde_json::to_vec(plain).expect("a state serializes");
        URL_SAFE_NO_PAD.encode(self.seal_bytes(AAD, &plain))
    }

    /// Checks 1–5 of `value`, a retry's `requestState`, for `call`'s binding at Unix milliseconds
    /// `now`: its plaintext, or the first reason that refuses it.
    pub fn open(&self, value: &Value, call: &Binding, now: u64) -> Result<Plain, Reason> {
        // 1. A string, at most MAX_STATE characters, of base64url.
        let text = value.as_str().ok_or(Reason::Malformed)?;
        if text.len() > MAX_STATE {
            return Err(Reason::Malformed);
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(text)
            .map_err(|_| Reason::Malformed)?;
        if bytes.len() < NONCE_LEN + CHACHA20_POLY1305.tag_len() {
            return Err(Reason::Malformed);
        }
        // 2. It opens under the key.
        let opened = self.open_bytes(AAD, &bytes).ok_or(Reason::Tampered)?;
        let plain: Plain = serde_json::from_slice(&opened).map_err(|_| Reason::Tampered)?;
        // 3. Its principal is the caller's.
        if plain.principal != call.principal {
            return Err(Reason::Principal);
        }
        // 4. Its run, handle, tool and arguments hash are the call's.
        if plain.run != call.run
            || plain.handle != call.handle
            || plain.tool != call.tool
            || plain.args != call.args
        {
            return Err(Reason::Call);
        }
        // 5. It hasn't expired.
        if now >= plain.exp {
            return Err(Reason::Expired);
        }
        Ok(plain)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn plain() -> Plain {
        Plain {
            approval: "ap-0123456789abcdef01234567".into(),
            principal: "ct-0123456789abcdef01234567/for:u-0123456789abcdef01234567".into(),
            run: "6f1c7a0e-run".into(),
            handle: "sh-0123456789abcdef01234567".into(),
            tool: "shell_run".into(),
            args: "ab".repeat(32),
            exp: 1_793_880_300_000,
            mode: Mode::Form,
        }
    }

    #[test]
    fn request_state_is_sealed_and_bound() {
        let sealer = Sealer::new();
        let p = plain();
        let call = Binding {
            principal: p.principal.clone(),
            run: p.run.clone(),
            handle: p.handle.clone(),
            tool: "shell_run",
            args: p.args.clone(),
        };
        let now = p.exp - 1;
        let state = sealer.seal(&p);
        assert!(state.len() <= MAX_STATE, "{} characters", state.len());
        assert!(
            state
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        // Opaque: nothing of the plaintext shows, and two seals of one state differ.
        for part in [&p.approval, &p.principal, &p.handle, &p.args] {
            assert!(!state.contains(part.as_str()));
        }
        assert_ne!(sealer.seal(&p), state);
        // It opens for its call, with its mode.
        assert_eq!(sealer.open(&json!(state), &call, now).unwrap(), p);

        // The checks, in order: each failure, given that the earlier checks pass.
        let refuse =
            |value: Value, call: &Binding, now: u64| sealer.open(&value, call, now).unwrap_err();
        // 1. malformed: not a string, too long, not base64url, too short.
        assert_eq!(refuse(json!(5), &call, now), Reason::Malformed);
        assert_eq!(refuse(json!(null), &call, now), Reason::Malformed);
        assert_eq!(
            refuse(json!("A".repeat(1025)), &call, now),
            Reason::Malformed
        );
        assert_eq!(
            refuse(json!("not+base64/url="), &call, now),
            Reason::Malformed
        );
        assert_eq!(refuse(json!("AAAA"), &call, now), Reason::Malformed);
        // 2. tampered: a changed byte, or another key's (a restart's).
        let mut bytes = URL_SAFE_NO_PAD.decode(&state).unwrap();
        let mid = bytes.len() / 2;
        bytes[mid] ^= 1;
        assert_eq!(
            refuse(json!(URL_SAFE_NO_PAD.encode(&bytes)), &call, now),
            Reason::Tampered
        );
        assert_eq!(
            refuse(json!(Sealer::new().seal(&p)), &call, now),
            Reason::Tampered
        );
        // A state sealed without the associated data doesn't open either.
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).unwrap();
        let mut sealed = serde_json::to_vec(&p).unwrap();
        sealer
            .key
            .read()
            .unwrap()
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::empty(),
                &mut sealed,
            )
            .unwrap();
        let mut other_aad = nonce.to_vec();
        other_aad.extend_from_slice(&sealed);
        assert_eq!(
            refuse(json!(URL_SAFE_NO_PAD.encode(other_aad)), &call, now),
            Reason::Tampered
        );
        // 3. principal.
        let other = Binding {
            principal: "dev".into(),
            ..call.clone()
        };
        assert_eq!(refuse(json!(state), &other, now), Reason::Principal);
        // 4. call: its run, handle, tool or arguments.
        for other in [
            Binding {
                run: String::new(),
                ..call.clone()
            },
            Binding {
                handle: "sh-111111111111111111111111".into(),
                ..call.clone()
            },
            Binding {
                tool: "fs_write",
                ..call.clone()
            },
            Binding {
                args: "cd".repeat(32),
                ..call.clone()
            },
        ] {
            assert_eq!(refuse(json!(state), &other, now), Reason::Call);
        }
        // A principal mismatch comes before a call mismatch.
        let both = Binding {
            principal: "dev".into(),
            args: "cd".repeat(32),
            ..call.clone()
        };
        assert_eq!(refuse(json!(state), &both, now), Reason::Principal);
        // 5. expired, at exp.
        assert_eq!(refuse(json!(state), &call, p.exp), Reason::Expired);
        // A call mismatch comes before the expiry.
        let late = Binding {
            tool: "fs_write",
            ..call.clone()
        };
        assert_eq!(refuse(json!(state), &late, p.exp + 1), Reason::Call);
        // 6. used is the caller's: the reasons' names, in order.
        let reasons = [
            Reason::Malformed,
            Reason::Tampered,
            Reason::Principal,
            Reason::Call,
            Reason::Expired,
            Reason::Used,
        ];
        assert_eq!(
            reasons.map(Reason::as_str),
            [
                "malformed",
                "tampered",
                "principal",
                "call",
                "expired",
                "used"
            ]
        );
    }
}

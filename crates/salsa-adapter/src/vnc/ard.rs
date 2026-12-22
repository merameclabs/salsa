//! Apple Remote Desktop authentication: VNC security type 30, which macOS Screen Sharing offers.
//!
//! The server sends a Diffie-Hellman generator (u16), the key length in bytes (u16), the prime
//! and its public key (each that long, big-endian). The client answers with 128 bytes, its user
//! name and its password in 64 bytes each, NUL-terminated and filled out with random bytes,
//! encrypted with AES-128-ECB under the MD5 of the shared secret; then its own public key. A
//! SecurityResult follows, as after VNC authentication.
//!
//! ARD authenticates the client only: like VNC authentication, it keeps the password from a
//! passive eavesdropper, not from a server in the middle.

use md5::{Digest, Md5};
use num_bigint::BigUint;
use zeroize::Zeroizing;

use aes::Aes128;
use aes::cipher::{BlockCipherEncrypt, KeyInit};

use salsa_ipc::FailCode;

use crate::{Failure, fail};

/// The shortest and longest key the client takes: 1024 bits, as macOS sends, to 4096.
pub const MIN_KEY_BYTES: usize = 128;
pub const MAX_KEY_BYTES: usize = 512;
/// The client's private exponent: 256 bits, twice the strength of the largest group it takes.
pub const PRIVATE_BYTES: usize = 32;
/// The longest user name or password: 63 bytes, and a NUL.
pub const MAX_FIELD: usize = 63;

/// What the server sent: its generator, prime and public key.
#[derive(Clone)]
pub struct Params {
    pub generator: u16,
    pub prime: Vec<u8>,
    pub server_public: Vec<u8>,
}

/// The client's answer: the credentials' ciphertext, then its public key, as written.
pub struct Answer {
    pub ciphertext: [u8; 128],
    pub client_public: Vec<u8>,
}

/// The key length the server announced, before the prime and key are read: out of bounds is
/// `target_unsupported`.
pub fn check_key_len(len: u16) -> Result<usize, Failure> {
    let len = usize::from(len);
    if !(MIN_KEY_BYTES..=MAX_KEY_BYTES).contains(&len) {
        return Err(fail(
            FailCode::TargetUnsupported,
            format!(
                "the VNC server's ARD key is {} bits; Salsa takes 1024 to 4096",
                len * 8
            ),
        ));
    }
    Ok(len)
}

/// The user name and password fit ARD's fields: at most 63 bytes each, with no NUL.
pub fn check_credentials(user: &str, password: &[u8]) -> Result<(), Failure> {
    let fits = |b: &[u8]| b.len() <= MAX_FIELD && !b.contains(&0);
    if !fits(user.as_bytes()) || !fits(password) {
        return Err(fail(
            FailCode::AuthFailed,
            "ARD authentication takes a user and a password of at most 63 bytes each",
        ));
    }
    Ok(())
}

/// The answer to `params`, with the private exponent `private` and the fields' filler `fill`:
/// each random in use, fixed in tests. Credentials ARD can't carry are `auth_failed`, and a key
/// the group can't have `target_protocol`.
pub fn answer(
    params: &Params,
    private: &[u8; PRIVATE_BYTES],
    user: &str,
    password: &[u8],
    fill: &[u8; 128],
) -> Result<Answer, Failure> {
    check_credentials(user, password)?;
    let len = params.prime.len();
    let violation = |what: &str| fail(FailCode::TargetProtocol, format!("the ARD {what}"));
    let p = BigUint::from_bytes_be(&params.prime);
    if params.generator < 2 {
        return Err(violation("generator is under 2"));
    }
    // An odd prime, filling its length: what a server's group is.
    if params.prime.first() == Some(&0) || !p.bit(0) {
        return Err(violation("prime isn't an odd number of the key's length"));
    }
    let one = BigUint::from(1u8);
    let p_less_one = &p - &one;
    let y = BigUint::from_bytes_be(&params.server_public);
    if y <= one || y >= p_less_one {
        return Err(violation("server key is out of range"));
    }
    // The exponent and the secret live as big numbers only for the handshake: num-bigint can't
    // zeroize them, so their bytes, the hash and the plaintext are what is wiped.
    let x = BigUint::from_bytes_be(private);
    let client_public = BigUint::from(params.generator).modpow(&x, &p);
    let shared = y.modpow(&x, &p);
    if shared <= one || shared == p_less_one {
        return Err(violation("shared secret is degenerate"));
    }
    let shared = Zeroizing::new(padded(&shared, len));
    let key = Zeroizing::new(<[u8; 16]>::from(Md5::digest(&*shared)));
    let mut plain = Zeroizing::new(*fill);
    for (field, value) in plain.chunks_mut(64).zip([user.as_bytes(), password]) {
        field[..value.len()].copy_from_slice(value);
        field[value.len()] = 0;
    }
    let cipher = Aes128::new(&(*key).into());
    let mut ciphertext = [0u8; 128];
    let (blocks, _) = plain.as_chunks::<16>();
    for (out, block) in ciphertext.as_chunks_mut::<16>().0.iter_mut().zip(blocks) {
        let mut b = aes::Block::from(*block);
        cipher.encrypt_block(&mut b);
        out.copy_from_slice(&b);
    }
    Ok(Answer {
        ciphertext,
        client_public: padded(&client_public, len),
    })
}

/// `n` big-endian in `len` bytes, zeros first. `n` is under the prime, so it fits.
pub fn padded(n: &BigUint, len: usize) -> Vec<u8> {
    let bytes = n.to_bytes_be();
    let mut out = vec![0u8; len.saturating_sub(bytes.len())];
    out.extend_from_slice(&bytes);
    out
}

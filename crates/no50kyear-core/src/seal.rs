// SPDX-License-Identifier: MIT OR Apache-2.0

//! Secrets kept in the database, sealed with the instance key (plan 8.1,
//! FINAL-project §9: "secrets and connector credentials encrypted at rest
//! with a key outside the database").
//!
//! The key is 32 bytes in a file of the server (`instance.key_file`), as 64
//! hexadecimal digits; whoever has the database alone reads no secret. A
//! sealed value is `v1:` and the hexadecimal digits of a random 24-byte
//! nonce followed by the XChaCha20-Poly1305 ciphertext. What it is sealed
//! for (`purpose`, e.g. the workspace of a connection) is the associated
//! data: a value copied to another place does not open there.
//!
//! No I/O here: the file is read by the program that starts the server.

use std::fmt;

use chacha20poly1305::aead::{Aead, Generate, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

const PREFIX: &str = "v1:";
const NONCE: usize = 24;

/// The instance key. Never printed.
#[derive(Clone)]
pub struct Key([u8; 32]);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Key {
    /// A new random key.
    pub fn generate() -> Key {
        let key = chacha20poly1305::Key::generate();
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&key);
        Key(bytes)
    }

    /// The key as the file holds it: 64 hexadecimal digits, white space
    /// around them allowed.
    pub fn from_text(text: &str) -> Option<Key> {
        let bytes = from_hex(text.trim())?;
        <[u8; 32]>::try_from(bytes.as_slice()).ok().map(Key)
    }

    /// What the file holds.
    pub fn to_text(&self) -> String {
        to_hex(&self.0)
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new_from_slice(&self.0).expect("a key of 32 bytes")
    }

    /// `secret` sealed for `purpose`.
    pub fn seal(&self, purpose: &str, secret: &str) -> String {
        let nonce = XNonce::generate();
        let sealed = self
            .cipher()
            .encrypt(
                &nonce,
                Payload {
                    msg: secret.as_bytes(),
                    aad: purpose.as_bytes(),
                },
            )
            .expect("sealing does not fail for a message of this size");
        let mut out = String::with_capacity(PREFIX.len() + 2 * (NONCE + sealed.len()));
        out.push_str(PREFIX);
        out.push_str(&to_hex(&nonce));
        out.push_str(&to_hex(&sealed));
        out
    }

    /// The secret of a sealed value, if it was sealed with this key for
    /// `purpose` and not changed since.
    pub fn open(&self, purpose: &str, sealed: &str) -> Option<String> {
        let bytes = from_hex(sealed.strip_prefix(PREFIX)?)?;
        if bytes.len() < NONCE {
            return None;
        }
        let (nonce, sealed) = bytes.split_at(NONCE);
        let nonce = XNonce::try_from(nonce).ok()?;
        let plain = self
            .cipher()
            .decrypt(
                &nonce,
                Payload {
                    msg: sealed,
                    aad: purpose.as_bytes(),
                },
            )
            .ok()?;
        String::from_utf8(plain).ok()
    }
}

fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[usize::from(b >> 4)] as char);
        out.push(DIGITS[usize::from(b & 15)] as char);
    }
    out
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let digit = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    text.as_bytes()
        .chunks(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_secret_opens_with_its_key_and_purpose_only() {
        let key = Key::generate();
        let sealed = key.seal("connection/4", "s3cret token");
        assert!(sealed.starts_with("v1:"));
        assert!(!sealed.contains("s3cret"));
        assert_eq!(
            key.open("connection/4", &sealed).as_deref(),
            Some("s3cret token")
        );
        // Another purpose, another key, a changed byte: nothing.
        assert_eq!(key.open("connection/5", &sealed), None);
        assert_eq!(Key::generate().open("connection/4", &sealed), None);
        let mut changed = sealed.clone().into_bytes();
        let last = changed.len() - 1;
        changed[last] = if changed[last] == b'0' { b'1' } else { b'0' };
        assert_eq!(
            key.open("connection/4", &String::from_utf8(changed).unwrap()),
            None
        );
        // Each sealing has its own nonce.
        assert_ne!(sealed, key.seal("connection/4", "s3cret token"));
    }

    #[test]
    fn the_key_file_is_64_hex_digits() {
        let key = Key::generate();
        let text = key.to_text();
        assert_eq!(text.len(), 64);
        let again = Key::from_text(&format!("  {text}\n")).unwrap();
        assert_eq!(again.0, key.0);
        assert!(Key::from_text("abc").is_none());
        assert!(Key::from_text(&"zz".repeat(32)).is_none());
        assert!(Key::from_text(&"ab".repeat(31)).is_none());
        assert_eq!(format!("{key:?}"), "Key(…)");
    }
}

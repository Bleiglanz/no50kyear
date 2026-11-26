// SPDX-License-Identifier: MIT OR Apache-2.0

//! Passwords: argon2id with the parameters OWASP names as the minimum
//! (19 MiB, 2 passes, 1 lane — the defaults of the `argon2` crate).

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use no50kyear_core::error::{Error, FieldError};

pub const MIN_CHARS: usize = 10;
/// Hashing cost grows with the length; nobody types more than this.
pub const MAX_BYTES: usize = 1024;

/// The only rule is the length: no character classes, no forced changes.
pub fn check(password: &str) -> Result<(), Error> {
    if password.chars().count() < MIN_CHARS {
        return Err(Error::not_valid(vec![
            FieldError::new("password", "auth.password_too_short").param("min", MIN_CHARS),
        ]));
    }
    if password.len() > MAX_BYTES {
        return Err(Error::not_valid(vec![
            FieldError::new("password", "auth.password_too_long").param("max", MAX_BYTES),
        ]));
    }
    Ok(())
}

/// The PHC string for `meta.usr.password_hash`. Takes some 20 ms of CPU;
/// call it from `spawn_blocking` inside the server.
pub fn hash(password: &str) -> String {
    Argon2::default()
        .hash_password(password.as_bytes())
        .expect("argon2 with default parameters")
        .to_string()
}

/// False for a wrong password and for a hash that cannot be read.
pub fn verify(hash: &str, password: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

/// A password to hand out once: 20 characters without look-alikes.
pub fn generate() -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    (0..20)
        .map(|_| ALPHABET[rand::random_range(0..ALPHABET.len())] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_is_argon2id_salted_and_verifies_its_password_only() {
        let (a, b) = (hash("correct horse"), hash("correct horse"));
        assert!(a.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{a}");
        assert_ne!(a, b, "two hashes of one password differ by their salt");
        assert!(verify(&a, "correct horse"));
        assert!(!verify(&a, "correct horse "));
        assert!(!verify("not a hash", "correct horse"));
        assert!(!verify("", ""));
    }

    #[test]
    fn only_the_length_is_checked() {
        assert_eq!(
            check("short").unwrap_err().fields[0].code,
            "auth.password_too_short"
        );
        assert!(check("ten chars!").is_ok());
        assert!(check("ääääääääää").is_ok(), "characters, not bytes");
        assert_eq!(
            check(&"x".repeat(1025)).unwrap_err().fields[0].code,
            "auth.password_too_long"
        );
    }

    #[test]
    fn generated_passwords_pass_the_check() {
        let p = generate();
        assert_eq!(p.len(), 20);
        assert!(check(&p).is_ok());
        assert_ne!(p, generate());
    }
}

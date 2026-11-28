//! PKCE (RFC 7636, S256) and the OAuth `state`, from the OS CSPRNG.

use sha2::{Digest, Sha256};

/// 64 random bytes give an 86-character verifier (RFC 7636 allows 43–128).
const VERIFIER_BYTES: usize = 64;
/// 16 random bytes give a 22-character state.
const STATE_BYTES: usize = 16;

/// One login attempt's secrets. Never logged: no `Debug`.
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl Pkce {
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut verifier = [0u8; VERIFIER_BYTES];
        let mut state = [0u8; STATE_BYTES];
        getrandom::fill(&mut verifier)?;
        getrandom::fill(&mut state)?;
        let verifier = base64url(&verifier);
        Ok(Self {
            challenge: challenge(&verifier),
            verifier,
            state: base64url(&state),
        })
    }
}

/// `BASE64URL(SHA256(verifier))`, without padding.
pub fn challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

/// Base64url without padding (RFC 4648 §5). Its alphabet is a subset of the
/// verifier's unreserved characters `[A-Za-z0-9-._~]`.
pub fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (u32::from(b) << (16 - 8 * i)));
        // 1 byte → 2 characters, 2 → 3, 3 → 4.
        for i in 0..=chunk.len() {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 0x3f) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc7636_appendix_b() {
        let random = [
            116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187, 186, 22, 212,
            37, 77, 105, 214, 191, 240, 91, 88, 5, 88, 83, 132, 141, 121,
        ];
        let verifier = base64url(&random);
        assert_eq!(verifier, "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(challenge(&verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn base64url_rfc4648_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg"),
            ("fo", "Zm8"),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg"),
            ("fooba", "Zm9vYmE"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64url(input.as_bytes()), expected, "{input:?}");
        }
        assert_eq!(base64url(&[0xfb, 0xff, 0xbf]), "-_-_");
    }

    #[test]
    fn generated_values_follow_rfc7636() {
        let unreserved = |c: char| c.is_ascii_alphanumeric() || "-._~".contains(c);
        let a = Pkce::generate().unwrap();
        let b = Pkce::generate().unwrap();

        assert_eq!(a.verifier.len(), 86);
        assert!((43..=128).contains(&a.verifier.len()));
        assert!(a.verifier.chars().all(unreserved), "{}", a.verifier);
        assert_eq!(a.challenge, challenge(&a.verifier));
        assert_eq!(a.challenge.len(), 43);
        assert_eq!(a.state.len(), 22);
        assert!(a.state.chars().all(unreserved));

        assert_ne!(a.verifier, b.verifier);
        assert_ne!(a.state, b.state);
    }
}

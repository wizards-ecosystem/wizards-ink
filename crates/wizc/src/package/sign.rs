#[cfg(not(target_family = "wasm"))]
use ct_codecs::Encoder;
use ct_codecs::{Base64, Decoder};
#[cfg(not(target_family = "wasm"))]
use ed25519_compact::{KeyPair, PublicKey, Seed, Signature};

const PUBLIC: &str = "ed25519:";
#[cfg(not(target_family = "wasm"))]
const SEED: &str = "ed25519-seed:";

fn decode<const N: usize>(prefix: &str, text: &str) -> Option<[u8; N]> {
    let bytes = Base64::decode_to_vec(text.strip_prefix(prefix)?, None).ok()?;
    bytes.try_into().ok()
}

pub(super) fn is_key(text: &str) -> bool {
    decode::<32>(PUBLIC, text).is_some()
}

pub(super) fn is_signature(text: &str) -> bool {
    decode::<64>(PUBLIC, text).is_some()
}

#[cfg(not(target_family = "wasm"))]
pub struct Signer(KeyPair);

#[cfg(not(target_family = "wasm"))]
impl std::fmt::Debug for Signer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Signer({})", self.public())
    }
}

#[cfg(not(target_family = "wasm"))]
impl Signer {
    /// Reads `ed25519-seed:<base64 of 32 bytes>`; the text is never echoed.
    pub fn parse(text: &str) -> Option<Self> {
        let seed = decode::<32>(SEED, text.trim())?;
        Some(Self(KeyPair::from_seed(Seed::new(seed))))
    }

    pub fn public(&self) -> String {
        encode(&self.0.pk[..])
    }

    pub(super) fn sign(&self, message: &[u8]) -> String {
        encode(&self.0.sk.sign(message, None)[..])
    }
}

/// The key-file text for `seed`.
#[cfg(not(target_family = "wasm"))]
pub fn seed_text(seed: &[u8; 32]) -> String {
    let body = Base64::encode_to_string(seed).expect("base64 encodes any bytes");
    format!("{SEED}{body}\n")
}

#[cfg(not(target_family = "wasm"))]
fn encode(bytes: &[u8]) -> String {
    let body = Base64::encode_to_string(bytes).expect("base64 encodes any bytes");
    format!("{PUBLIC}{body}")
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn verify(key: &str, message: &[u8], signature: &str) -> bool {
    let (Some(key), Some(signature)) = (decode::<32>(PUBLIC, key), decode::<64>(PUBLIC, signature))
    else {
        return false;
    };
    PublicKey::new(key)
        .verify(message, &Signature::new(signature))
        .is_ok()
}

/// What a publisher signs: the release's name, version, tree digest and `wzi.toml` digest.
#[cfg(not(target_family = "wasm"))]
pub(super) fn release_message(name: &str, version: &str, tree: &str, manifest: &str) -> Vec<u8> {
    format!("{name}\0{version}\0{tree}\0{manifest}").into_bytes()
}

#[cfg(not(target_family = "wasm"))]
pub(super) struct Owner<'row> {
    pub(super) publisher: &'row str,
    pub(super) since: &'row str,
}

/// What the registry key signs: a package's owner rows, in order.
#[cfg(not(target_family = "wasm"))]
pub(super) fn owners_message(name: &str, owners: &[Owner<'_>]) -> Vec<u8> {
    let mut message = format!("wizzy.owners-v1\0{name}");
    for owner in owners {
        message.push('\0');
        message.push_str(owner.publisher);
        message.push('\0');
        message.push_str(owner.since);
    }
    message.into_bytes()
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    const SEED_TEXT: &str = "ed25519-seed:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";

    #[test]
    fn rfc_8032_test_vector_1_signs_and_verifies() {
        let seed = (0..32)
            .map(|at| {
                u8::from_str_radix(
                    &"9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60"
                        [at * 2..at * 2 + 2],
                    16,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let text = format!(
            "ed25519-seed:{}",
            ct_codecs::Base64::encode_to_string(&seed).unwrap()
        );
        let signer = Signer::parse(&text).expect("a seed");
        let signature = signer.sign(b"");
        let hex = |text: &str| {
            decode::<64>(PUBLIC, text)
                .unwrap()
                .iter()
                .fold(String::new(), |mut hex, byte| {
                    let _ = write!(hex, "{byte:02x}");
                    hex
                })
        };
        assert_eq!(
            hex(&signature),
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        );
        assert!(verify(&signer.public(), b"", &signature));
    }

    #[test]
    fn a_signature_binds_the_key_and_the_message() {
        let signer = Signer::parse(SEED_TEXT).expect("a seed");
        let other = Signer::parse("ed25519-seed:AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=")
            .expect("a seed");
        let message = release_message("kit", "1.0.0", &"ab".repeat(32), &"cd".repeat(32));
        let signature = signer.sign(&message);
        assert!(is_key(&signer.public()) && is_signature(&signature));
        assert!(verify(&signer.public(), &message, &signature));
        assert!(!verify(&other.public(), &message, &signature));
        assert!(!verify(
            &signer.public(),
            &release_message("kit", "1.0.1", &"ab".repeat(32), &"cd".repeat(32)),
            &signature
        ));
        assert!(!verify(
            &signer.public(),
            &release_message("kit", "1.0.0", &"ab".repeat(32), &"ef".repeat(32)),
            &signature
        ));
        assert!(!verify(&signer.public(), &message, "ed25519:AAAA"));
    }

    #[test]
    fn a_malformed_seed_is_refused() {
        for text in [
            "",
            "ed25519-seed:",
            "ed25519-seed:AAAA",
            "ed25519:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=",
        ] {
            assert!(Signer::parse(text).is_none(), "{text}");
        }
    }
}

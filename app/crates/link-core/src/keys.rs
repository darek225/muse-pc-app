//! Ed25519 key helpers shared by the device and the CLI client
//! (Slice E frame signing). Key files hold the 32 secret bytes as
//! hex; secrets are never logged, printed, or audited — only the
//! pubkey (and its fingerprint) ever leaves this module.

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

pub fn pubkey_hex(key: &SigningKey) -> String {
    to_hex(&key.verifying_key().to_bytes())
}

/// Derive the default link_id from a device pubkey (hex string):
/// `link-<first 16 hex of SHA-256(raw pubkey bytes)>`. When the
/// input is not valid hex, the string's own bytes are hashed.
pub fn derive_link_id(pubkey_hex_str: &str) -> String {
    use sha2::{Digest, Sha256};
    let bytes = from_hex(pubkey_hex_str).unwrap_or_else(|| pubkey_hex_str.as_bytes().to_vec());
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest_hex = to_hex(&hasher.finalize());
    format!("link-{}", &digest_hex[..16])
}

/// Load the keypair at `path` (hex secret), generating and
/// persisting a fresh one when the file is absent or unreadable.
/// Returns None only when a new key cannot be persisted.
pub fn load_or_create_signing_key(path: &std::path::Path) -> Option<SigningKey> {
    if let Ok(text) = std::fs::read_to_string(path) {
        if let Some(bytes) = from_hex(text.trim()) {
            if bytes.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                return Some(SigningKey::from_bytes(&arr));
            }
        }
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let sk = SigningKey::generate(&mut rand::rngs::OsRng);
    std::fs::write(path, to_hex(&sk.to_bytes())).ok()?;
    Some(sk)
}

/// Hex Ed25519 signature over `payload` bytes.
pub fn sign_hex(key: &SigningKey, payload: &[u8]) -> String {
    to_hex(&key.sign(payload).to_bytes())
}

/// Verify a hex signature by the key behind `pubkey_hex` over
/// `payload` bytes.
pub fn verify_hex(pubkey: &str, payload: &[u8], sig_hex: &str) -> bool {
    let Some(pk) = from_hex(pubkey).filter(|b| b.len() == 32) else {
        return false;
    };
    let Some(sig) = from_hex(sig_hex).filter(|b| b.len() == 64) else {
        return false;
    };
    let mut pk_arr = [0u8; 32];
    pk_arr.copy_from_slice(&pk);
    let mut sig_arr = [0u8; 64];
    sig_arr.copy_from_slice(&sig);
    let Ok(vk) = VerifyingKey::from_bytes(&pk_arr) else {
        return false;
    };
    let signature = ed25519_dalek::Signature::from_bytes(&sig_arr);
    use ed25519_dalek::Verifier;
    vk.verify(payload, &signature).is_ok()
}

/// Short audit-safe fingerprint of a pubkey (first 16 hex chars).
pub fn fingerprint(pubkey: &str) -> String {
    pubkey.chars().take(16).collect()
}

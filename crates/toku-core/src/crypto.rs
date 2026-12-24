//! Client-side encryption for sync ops.
//!
//! Implements AES-256-GCM encryption with Argon2id key derivation, per
//! ADR-010 (supersedes ADR-006/008). Client-side encryption is **mandatory**
//! for hosted/sync mode: the `fields` JSON is encrypted before leaving the
//! device and the server only ever stores opaque ciphertext (zero-knowledge).
//! Local-only single-device usage never uploads and so needs no key.
//!
//! # Key derivation
//!
//! Passphrase → Argon2id (m=64MB, t=3, p=1) → 256-bit AES key.
//! Salt is 128-bit random, generated once per library.
//!
//! # Encryption envelope
//!
//! Each op's `fields` JSON is encrypted with AES-256-GCM using a random
//! 96-bit nonce. Additional Authenticated Data (AAD) binds the envelope
//! version, entity type, entity ID, and op type to prevent payload swapping.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::Argon2;
use base64::prelude::*;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::TokuError;
use crate::sync::{EntityType, OpType};

pub mod recovery_kit;

mod key_hierarchy;
pub use key_hierarchy::*;

mod secret_key;
pub use secret_key::*;

mod srp;
pub use srp::*;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Argon2id memory cost in KiB (64 MB).
pub const ARGON2_M_COST: u32 = 65536;
/// Argon2id time cost (iterations).
pub const ARGON2_T_COST: u32 = 3;
/// Argon2id parallelism.
pub const ARGON2_P_COST: u32 = 1;

/// Current encryption envelope version.
const ENCRYPTION_ENVELOPE_VERSION: u16 = 1;

/// Algorithm identifier for the envelope.
const ALGORITHM: &str = "aes-256-gcm";

// ---------------------------------------------------------------------------
// SyncKey
// ---------------------------------------------------------------------------

/// A 256-bit AES key derived from a user passphrase.
///
/// Key material is zeroed on drop to minimize exposure in memory.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SyncKey([u8; 32]);

impl SyncKey {
    /// Derive a sync key from a passphrase and salt using Argon2id.
    ///
    /// Parameters: m=64MB, t=3, p=1 (per ADR-008).
    pub fn derive(passphrase: &str, salt: &[u8; 16]) -> Result<Self, TokuError> {
        let params = argon2::Params::new(ARGON2_M_COST, ARGON2_T_COST, ARGON2_P_COST, Some(32))
            .map_err(|e| TokuError::Crypto(format!("argon2 params: {e}")))?;
        let argon2 = Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);

        let mut key = [0u8; 32];
        argon2
            .hash_password_into(passphrase.as_bytes(), salt, &mut key)
            .map_err(|e| TokuError::Crypto(format!("key derivation failed: {e}")))?;

        Ok(Self(key))
    }

    /// Generate a random sync key (256 bits from the OS CSPRNG), for a new synced library
    /// (#273). Returns an error rather than panicking if the OS RNG is unavailable.
    pub fn generate() -> Result<Self, TokuError> {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key)
            .map_err(|e| TokuError::Crypto(format!("os rng failed for sync key: {e}")))?;
        Ok(Self(key))
    }

    /// Generate a random 128-bit salt for key derivation.
    ///
    /// Returns an error rather than panicking if the OS CSPRNG is unavailable,
    /// so callers on the crypto path can surface the failure gracefully.
    pub fn generate_salt() -> Result<[u8; 16], TokuError> {
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt)
            .map_err(|e| TokuError::Crypto(format!("os rng failed for salt: {e}")))?;
        Ok(salt)
    }

    /// Access the raw key bytes (internal use only for AES-GCM).
    fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Export the raw key bytes for keychain storage.
    ///
    /// The caller is responsible for securely storing these bytes.
    pub fn as_exported_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Reconstruct a key from raw exported bytes (e.g. loaded from the keychain
    /// or file store). Expects exactly 32 bytes.
    pub fn from_exported_bytes(bytes: &[u8]) -> Result<Self, TokuError> {
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| TokuError::Crypto("sync key must be exactly 32 bytes".to_string()))?;
        Ok(Self(arr))
    }
}

impl std::fmt::Debug for SyncKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SyncKey([REDACTED])")
    }
}

// ---------------------------------------------------------------------------
// Encrypted Envelope
// ---------------------------------------------------------------------------

/// An encrypted payload replacing `fields` in a sync op.
///
/// Per ADR-008, the envelope contains the algorithm, nonce, ciphertext,
/// and AAD string that binds the op metadata to the ciphertext.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EncryptedEnvelope {
    /// Encryption envelope version (currently 1).
    pub ev: u16,
    /// Algorithm identifier (`"aes-256-gcm"`).
    pub alg: String,
    /// Base64-encoded 96-bit random nonce.
    pub nonce: String,
    /// Base64-encoded encrypted fields JSON.
    pub ciphertext: String,
    /// Additional Authenticated Data string bound to the ciphertext.
    pub aad: String,
}

// ---------------------------------------------------------------------------
// Encrypt / Decrypt
// ---------------------------------------------------------------------------

/// Build the canonical AAD string for an op.
///
/// Binds envelope version, entity type, entity ID, and op type to the
/// ciphertext. This prevents an attacker from swapping encrypted payloads
/// between ops or changing op metadata without detection.
pub fn build_aad(
    envelope_version: u16,
    entity_type: &EntityType,
    entity_id: &uuid::Uuid,
    op_type: &OpType,
) -> String {
    format!(
        "v={},entity_type={},entity_id={},op_type={}",
        envelope_version,
        entity_type.as_str(),
        entity_id,
        op_type.as_str(),
    )
}

/// Encrypt a `fields` JSON value into an [`EncryptedEnvelope`].
///
/// Generates a random 96-bit nonce via OS CSPRNG. The AAD binds the
/// envelope version, entity type, entity ID, and op type.
pub fn encrypt_fields(
    key: &SyncKey,
    fields: &serde_json::Value,
    entity_type: &EntityType,
    entity_id: &uuid::Uuid,
    op_type: &OpType,
) -> Result<EncryptedEnvelope, TokuError> {
    let plaintext =
        serde_json::to_vec(fields).map_err(|e| TokuError::Crypto(format!("serialize: {e}")))?;

    let aad_str = build_aad(ENCRYPTION_ENVELOPE_VERSION, entity_type, entity_id, op_type);

    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|e| TokuError::Crypto(format!("cipher init: {e}")))?;

    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| TokuError::Crypto(format!("os rng failed for nonce: {e}")))?;
    let nonce = Nonce::from(nonce_bytes);

    let payload = Payload {
        msg: &plaintext,
        aad: aad_str.as_bytes(),
    };

    let ciphertext = cipher
        .encrypt(&nonce, payload)
        .map_err(|e| TokuError::Crypto(format!("encryption failed: {e}")))?;

    Ok(EncryptedEnvelope {
        ev: ENCRYPTION_ENVELOPE_VERSION,
        alg: ALGORITHM.to_string(),
        nonce: BASE64_STANDARD.encode(nonce_bytes),
        ciphertext: BASE64_STANDARD.encode(ciphertext),
        aad: aad_str,
    })
}

/// Decrypt an [`EncryptedEnvelope`] back into a `fields` JSON value.
///
/// Recomputes the expected AAD from op metadata and verifies it matches
/// the stored AAD before decryption. This ensures the envelope has not
/// been tampered with or swapped between ops.
pub fn decrypt_fields(
    key: &SyncKey,
    envelope: &EncryptedEnvelope,
    entity_type: &EntityType,
    entity_id: &uuid::Uuid,
    op_type: &OpType,
) -> Result<serde_json::Value, TokuError> {
    // Validate envelope
    if envelope.ev != ENCRYPTION_ENVELOPE_VERSION {
        return Err(TokuError::Crypto(format!(
            "unsupported envelope version: {}",
            envelope.ev
        )));
    }
    if envelope.alg != ALGORITHM {
        return Err(TokuError::Crypto(format!(
            "unsupported algorithm: {}",
            envelope.alg
        )));
    }

    // Recompute AAD and verify it matches
    let expected_aad = build_aad(envelope.ev, entity_type, entity_id, op_type);
    if envelope.aad != expected_aad {
        return Err(TokuError::Crypto(
            "AAD mismatch: op metadata may have been tampered with".to_string(),
        ));
    }

    let nonce_bytes = BASE64_STANDARD
        .decode(&envelope.nonce)
        .map_err(|e| TokuError::Crypto(format!("nonce decode: {e}")))?;
    if nonce_bytes.len() != 12 {
        return Err(TokuError::Crypto(format!(
            "invalid nonce length: {} (expected 12)",
            nonce_bytes.len()
        )));
    }
    let nonce = Nonce::try_from(nonce_bytes.as_slice())
        .map_err(|e| TokuError::Crypto(format!("invalid nonce: {e}")))?;

    let ciphertext = BASE64_STANDARD
        .decode(&envelope.ciphertext)
        .map_err(|e| TokuError::Crypto(format!("ciphertext decode: {e}")))?;

    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|e| TokuError::Crypto(format!("cipher init: {e}")))?;

    let payload = Payload {
        msg: &ciphertext,
        aad: envelope.aad.as_bytes(),
    };

    let plaintext = cipher.decrypt(&nonce, payload).map_err(|_| {
        TokuError::Crypto("decryption failed (wrong key or tampered data)".to_string())
    })?;

    serde_json::from_slice(&plaintext)
        .map_err(|e| TokuError::Crypto(format!("deserialize decrypted fields: {e}")))
}

// ---------------------------------------------------------------------------
// At-rest DB key verifier
// ---------------------------------------------------------------------------

/// Constant plaintext sealed to build an at-rest DB key verifier.
const DB_VERIFIER_PLAINTEXT: &[u8] = b"toku-db-key-verifier-v1";

/// Fixed domain-separator AAD for the DB key verifier.
const DB_VERIFIER_AAD: &str = "kind=db-verifier,v=1";

/// Build a verifier token that proves knowledge of the derived at-rest DB key
/// **without** persisting the key or the passphrase.
///
/// The token is `base64(nonce || AES-256-GCM(key, DB_VERIFIER_PLAINTEXT))`.
/// It is stored in `config.toml` under `[encryption]` so a wrong passphrase is
/// rejected *before* the encrypted database is ever opened, and so the config
/// can confirm it matches the key that unlocks the DB.
pub fn make_db_verifier(key: &SyncKey) -> Result<String, TokuError> {
    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|e| TokuError::Crypto(format!("cipher init: {e}")))?;

    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| TokuError::Crypto(format!("os rng failed for nonce: {e}")))?;
    let nonce = Nonce::from(nonce_bytes);

    let payload = Payload {
        msg: DB_VERIFIER_PLAINTEXT,
        aad: DB_VERIFIER_AAD.as_bytes(),
    };
    let ciphertext = cipher
        .encrypt(&nonce, payload)
        .map_err(|e| TokuError::Crypto(format!("verifier seal failed: {e}")))?;

    let mut out = Vec::with_capacity(nonce_bytes.len() + ciphertext.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(BASE64_STANDARD.encode(out))
}

/// True when `key` unseals the stored `verifier` token, i.e. the passphrase the
/// key was derived from matches the one that created the verifier. Never panics;
/// any malformed token or wrong key returns `false`.
pub fn verify_db_key(key: &SyncKey, verifier: &str) -> bool {
    let Ok(raw) = BASE64_STANDARD.decode(verifier) else {
        return false;
    };
    if raw.len() < 12 {
        return false;
    }
    let (nonce_bytes, ciphertext) = raw.split_at(12);
    let Ok(nonce) = Nonce::try_from(nonce_bytes) else {
        return false;
    };
    let Ok(cipher) = Aes256Gcm::new_from_slice(key.as_bytes()) else {
        return false;
    };
    let payload = Payload {
        msg: ciphertext,
        aad: DB_VERIFIER_AAD.as_bytes(),
    };
    match cipher.decrypt(&nonce, payload) {
        Ok(pt) => pt == DB_VERIFIER_PLAINTEXT,
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// Sync key check value (#273)
// ---------------------------------------------------------------------------

/// Version prefix of the sync key check value this build makes and reads.
const SYNC_KEY_CHECK_PREFIX: &str = "kc1.";

/// Constant plaintext sealed under the sync key to build its check value.
const SYNC_KEY_CHECK_PLAINTEXT: &[u8] = b"toku-sync-key-check-v1";

/// Whether a sync key belongs to a library, judged from the library's check value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheck {
    /// The key unseals the check value for this library.
    Verified,
    /// A different key or library, or a damaged check value.
    Mismatch,
    /// The check value was made by a newer toku (an unknown version prefix).
    NewerVersion,
}

fn sync_key_check_aad(library_id: &uuid::Uuid) -> String {
    format!("kind=sync-key-check,v=1,library={library_id}")
}

/// Make the non-secret check value published with a synced library: `kc1.` +
/// `base64(nonce || AES-256-GCM(key, constant))`, with the library id in the associated data,
/// so it proves a key belongs to *this* library without revealing the key (research R3).
pub fn make_sync_key_check(key: &SyncKey, library_id: &uuid::Uuid) -> Result<String, TokuError> {
    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|e| TokuError::Crypto(format!("cipher init: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| TokuError::Crypto(format!("os rng failed for nonce: {e}")))?;
    let aad = sync_key_check_aad(library_id);
    let ciphertext = cipher
        .encrypt(
            &Nonce::from(nonce_bytes),
            Payload {
                msg: SYNC_KEY_CHECK_PLAINTEXT,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|e| TokuError::Crypto(format!("key check seal failed: {e}")))?;
    let mut out = Vec::with_capacity(nonce_bytes.len() + ciphertext.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(format!(
        "{SYNC_KEY_CHECK_PREFIX}{}",
        BASE64_STANDARD.encode(out)
    ))
}

/// Judge whether `key` belongs to the library with `library_id`, from its check value. Never
/// panics: malformed input is a [`KeyCheck::Mismatch`]; an unknown `kcN.` version is
/// [`KeyCheck::NewerVersion`], so it's reported as "made by a newer toku", not as a wrong key.
pub fn verify_sync_key_check(key: &SyncKey, library_id: &uuid::Uuid, check: &str) -> KeyCheck {
    let Some(encoded) = check.strip_prefix(SYNC_KEY_CHECK_PREFIX) else {
        let newer = check
            .strip_prefix("kc")
            .and_then(|rest| rest.split_once('.'))
            .is_some_and(|(version, _)| version.parse::<u32>().is_ok_and(|v| v > 1));
        return if newer {
            KeyCheck::NewerVersion
        } else {
            KeyCheck::Mismatch
        };
    };
    let Ok(raw) = BASE64_STANDARD.decode(encoded) else {
        return KeyCheck::Mismatch;
    };
    if raw.len() < 12 {
        return KeyCheck::Mismatch;
    }
    let (nonce_bytes, ciphertext) = raw.split_at(12);
    let (Ok(nonce), Ok(cipher)) = (
        Nonce::try_from(nonce_bytes),
        Aes256Gcm::new_from_slice(key.as_bytes()),
    ) else {
        return KeyCheck::Mismatch;
    };
    let aad = sync_key_check_aad(library_id);
    match cipher.decrypt(
        &nonce,
        Payload {
            msg: ciphertext,
            aad: aad.as_bytes(),
        },
    ) {
        Ok(plain) if plain == SYNC_KEY_CHECK_PLAINTEXT => KeyCheck::Verified,
        _ => KeyCheck::Mismatch,
    }
}

// ---------------------------------------------------------------------------
// Snapshot encryption
// ---------------------------------------------------------------------------

/// AAD string binding a snapshot envelope to its purpose and version.
///
/// Snapshots are not tied to a single op's metadata, so the AAD is a fixed
/// domain separator rather than the per-op binding used by [`build_aad`].
const SNAPSHOT_AAD: &str = "kind=snapshot,v=1";

/// Encrypt a serialized library snapshot into an [`EncryptedEnvelope`].
///
/// Used by the hosted-sync snapshot flow so the server only ever stores
/// ciphertext (zero-knowledge). `snapshot_json` is the already-serialized
/// `LibrarySnapshot`; the returned envelope replaces it on the wire.
pub fn encrypt_snapshot(
    key: &SyncKey,
    snapshot_json: &str,
) -> Result<EncryptedEnvelope, TokuError> {
    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|e| TokuError::Crypto(format!("cipher init: {e}")))?;

    let mut nonce_bytes = [0u8; 12];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|e| TokuError::Crypto(format!("os rng failed for nonce: {e}")))?;
    let nonce = Nonce::from(nonce_bytes);

    let payload = Payload {
        msg: snapshot_json.as_bytes(),
        aad: SNAPSHOT_AAD.as_bytes(),
    };

    let ciphertext = cipher
        .encrypt(&nonce, payload)
        .map_err(|e| TokuError::Crypto(format!("snapshot encryption failed: {e}")))?;

    Ok(EncryptedEnvelope {
        ev: ENCRYPTION_ENVELOPE_VERSION,
        alg: ALGORITHM.to_string(),
        nonce: BASE64_STANDARD.encode(nonce_bytes),
        ciphertext: BASE64_STANDARD.encode(ciphertext),
        aad: SNAPSHOT_AAD.to_string(),
    })
}

/// Decrypt a snapshot [`EncryptedEnvelope`] back into its serialized JSON.
///
/// Verifies the envelope version, algorithm, and the fixed snapshot AAD
/// before decryption.
pub fn decrypt_snapshot(key: &SyncKey, envelope: &EncryptedEnvelope) -> Result<String, TokuError> {
    if envelope.ev != ENCRYPTION_ENVELOPE_VERSION {
        return Err(TokuError::Crypto(format!(
            "unsupported envelope version: {}",
            envelope.ev
        )));
    }
    if envelope.alg != ALGORITHM {
        return Err(TokuError::Crypto(format!(
            "unsupported algorithm: {}",
            envelope.alg
        )));
    }
    if envelope.aad != SNAPSHOT_AAD {
        return Err(TokuError::Crypto(
            "AAD mismatch: snapshot envelope is not bound to a snapshot".to_string(),
        ));
    }

    let nonce_bytes = BASE64_STANDARD
        .decode(&envelope.nonce)
        .map_err(|e| TokuError::Crypto(format!("nonce decode: {e}")))?;
    if nonce_bytes.len() != 12 {
        return Err(TokuError::Crypto(format!(
            "invalid nonce length: {} (expected 12)",
            nonce_bytes.len()
        )));
    }
    let nonce = Nonce::try_from(nonce_bytes.as_slice())
        .map_err(|e| TokuError::Crypto(format!("invalid nonce: {e}")))?;

    let ciphertext = BASE64_STANDARD
        .decode(&envelope.ciphertext)
        .map_err(|e| TokuError::Crypto(format!("ciphertext decode: {e}")))?;

    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|e| TokuError::Crypto(format!("cipher init: {e}")))?;

    let payload = Payload {
        msg: &ciphertext,
        aad: envelope.aad.as_bytes(),
    };

    let plaintext = cipher.decrypt(&nonce, payload).map_err(|_| {
        TokuError::Crypto("snapshot decryption failed (wrong key or tampered data)".to_string())
    })?;

    String::from_utf8(plaintext)
        .map_err(|e| TokuError::Crypto(format!("snapshot is not valid UTF-8: {e}")))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn test_entity_type() -> EntityType {
        EntityType::Book
    }

    fn test_entity_id() -> uuid::Uuid {
        uuid::Uuid::parse_str("01972123-abcd-7000-8000-000000000001").unwrap()
    }

    fn test_op_type() -> OpType {
        OpType::Update
    }

    fn test_fields() -> serde_json::Value {
        serde_json::json!({"title": "Dune", "rating": 9})
    }

    fn test_key_and_salt() -> (SyncKey, [u8; 16]) {
        let salt: [u8; 16] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let key = SyncKey::derive("test-passphrase", &salt).unwrap();
        (key, salt)
    }

    // --- Key derivation ---

    #[test]
    fn key_derivation_is_stable() {
        let salt: [u8; 16] = [42; 16];
        let key1 = SyncKey::derive("my passphrase", &salt).unwrap();
        let key2 = SyncKey::derive("my passphrase", &salt).unwrap();
        assert_eq!(
            key1.0, key2.0,
            "same passphrase + salt must produce same key"
        );
    }

    #[test]
    fn different_passphrase_different_key() {
        let salt: [u8; 16] = [42; 16];
        let key1 = SyncKey::derive("passphrase-a", &salt).unwrap();
        let key2 = SyncKey::derive("passphrase-b", &salt).unwrap();
        assert_ne!(key1.0, key2.0);
    }

    #[test]
    fn different_salt_different_key() {
        let salt1: [u8; 16] = [1; 16];
        let salt2: [u8; 16] = [2; 16];
        let key1 = SyncKey::derive("same-passphrase", &salt1).unwrap();
        let key2 = SyncKey::derive("same-passphrase", &salt2).unwrap();
        assert_ne!(key1.0, key2.0);
    }

    #[test]
    fn generate_salt_produces_random_bytes() {
        let salt1 = SyncKey::generate_salt().unwrap();
        let salt2 = SyncKey::generate_salt().unwrap();
        assert_ne!(salt1, salt2, "two salts should not be equal");
    }

    // --- DB key verifier ---

    #[test]
    fn db_verifier_accepts_matching_key() {
        let (key, _) = test_key_and_salt();
        let verifier = make_db_verifier(&key).unwrap();
        assert!(verify_db_key(&key, &verifier));
    }

    #[test]
    fn db_verifier_rejects_wrong_key() {
        let salt: [u8; 16] = [7; 16];
        let key = SyncKey::derive("correct-passphrase", &salt).unwrap();
        let wrong = SyncKey::derive("wrong-passphrase", &salt).unwrap();
        let verifier = make_db_verifier(&key).unwrap();
        assert!(!verify_db_key(&wrong, &verifier));
    }

    #[test]
    fn db_verifier_rejects_malformed_token() {
        let (key, _) = test_key_and_salt();
        assert!(!verify_db_key(&key, ""));
        assert!(!verify_db_key(&key, "not-base64!!!"));
        assert!(!verify_db_key(&key, "c2hvcnQ=")); // "short" — < 12 bytes
    }

    #[test]
    fn db_verifier_uses_random_nonce() {
        let (key, _) = test_key_and_salt();
        let a = make_db_verifier(&key).unwrap();
        let b = make_db_verifier(&key).unwrap();
        assert_ne!(a, b, "random nonce ⇒ distinct tokens");
        assert!(verify_db_key(&key, &a));
        assert!(verify_db_key(&key, &b));
    }

    #[test]
    fn key_debug_does_not_leak() {
        let (key, _) = test_key_and_salt();
        let debug = format!("{:?}", key);
        assert!(debug.contains("REDACTED"));
        assert!(!debug.contains("0x"));
    }

    // --- Round-trip encryption/decryption ---

    #[test]
    fn encrypt_decrypt_round_trip() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let envelope = encrypt_fields(
            &key,
            &fields,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        assert_eq!(envelope.ev, 1);
        assert_eq!(envelope.alg, "aes-256-gcm");
        assert!(!envelope.nonce.is_empty());
        assert!(!envelope.ciphertext.is_empty());

        let decrypted = decrypt_fields(
            &key,
            &envelope,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        assert_eq!(decrypted, fields);
    }

    #[test]
    fn round_trip_with_complex_fields() {
        let (key, _) = test_key_and_salt();
        let fields = serde_json::json!({
            "title": "Les Misérables",
            "description": "A novel with unicode: 日本語 🎉",
            "page_count": 1488,
            "rating": null,
            "tags": ["classic", "french"],
        });

        let envelope = encrypt_fields(
            &key,
            &fields,
            &EntityType::Book,
            &test_entity_id(),
            &OpType::Create,
        )
        .unwrap();

        let decrypted = decrypt_fields(
            &key,
            &envelope,
            &EntityType::Book,
            &test_entity_id(),
            &OpType::Create,
        )
        .unwrap();

        assert_eq!(decrypted, fields);
    }

    // --- Wrong key fails ---

    #[test]
    fn wrong_key_fails_decryption() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let envelope = encrypt_fields(
            &key,
            &fields,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        let wrong_salt: [u8; 16] = [99; 16];
        let wrong_key = SyncKey::derive("wrong-passphrase", &wrong_salt).unwrap();

        let result = decrypt_fields(
            &wrong_key,
            &envelope,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        );

        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("decryption failed"),
            "expected decryption error, got: {err}"
        );
    }

    // --- AAD prevents payload swapping ---

    #[test]
    fn aad_mismatch_entity_type_fails() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let envelope = encrypt_fields(
            &key,
            &fields,
            &EntityType::Book,
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        // Try to decrypt as if it were a Session op
        let result = decrypt_fields(
            &key,
            &envelope,
            &EntityType::Session,
            &test_entity_id(),
            &test_op_type(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn aad_mismatch_entity_id_fails() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let envelope = encrypt_fields(
            &key,
            &fields,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        let different_id = uuid::Uuid::parse_str("01972123-abcd-7000-8000-999999999999").unwrap();
        let result = decrypt_fields(
            &key,
            &envelope,
            &test_entity_type(),
            &different_id,
            &test_op_type(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn aad_mismatch_op_type_fails() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let envelope = encrypt_fields(
            &key,
            &fields,
            &test_entity_type(),
            &test_entity_id(),
            &OpType::Update,
        )
        .unwrap();

        let result = decrypt_fields(
            &key,
            &envelope,
            &test_entity_type(),
            &test_entity_id(),
            &OpType::Create,
        );
        assert!(result.is_err());
    }

    // --- Nonce uniqueness ---

    #[test]
    fn nonces_are_unique_across_10000_ops() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();
        let mut nonces = HashSet::new();

        for _ in 0..10_000 {
            let envelope = encrypt_fields(
                &key,
                &fields,
                &test_entity_type(),
                &test_entity_id(),
                &test_op_type(),
            )
            .unwrap();
            assert!(
                nonces.insert(envelope.nonce.clone()),
                "nonce collision detected"
            );
        }

        assert_eq!(nonces.len(), 10_000);
    }

    // --- Ciphertext tampering ---

    #[test]
    fn tampered_ciphertext_fails() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let mut envelope = encrypt_fields(
            &key,
            &fields,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        // Flip one byte in the ciphertext
        let mut ct_bytes = BASE64_STANDARD.decode(&envelope.ciphertext).unwrap();
        ct_bytes[0] ^= 0xFF;
        envelope.ciphertext = BASE64_STANDARD.encode(&ct_bytes);

        let result = decrypt_fields(
            &key,
            &envelope,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn tampered_nonce_fails() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let mut envelope = encrypt_fields(
            &key,
            &fields,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        // Flip one byte in the nonce
        let mut nonce_bytes = BASE64_STANDARD.decode(&envelope.nonce).unwrap();
        nonce_bytes[0] ^= 0xFF;
        envelope.nonce = BASE64_STANDARD.encode(&nonce_bytes);

        let result = decrypt_fields(
            &key,
            &envelope,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        );
        assert!(result.is_err());
    }

    // --- Envelope validation ---

    #[test]
    fn unsupported_envelope_version_rejected() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let mut envelope = encrypt_fields(
            &key,
            &fields,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        envelope.ev = 99;
        let result = decrypt_fields(
            &key,
            &envelope,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        );
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("unsupported envelope version")
        );
    }

    #[test]
    fn unsupported_algorithm_rejected() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let mut envelope = encrypt_fields(
            &key,
            &fields,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        envelope.alg = "chacha20".to_string();
        let result = decrypt_fields(
            &key,
            &envelope,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        );
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("unsupported algorithm")
        );
    }

    #[test]
    fn invalid_nonce_length_rejected() {
        let (key, _) = test_key_and_salt();
        let fields = test_fields();

        let mut envelope = encrypt_fields(
            &key,
            &fields,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        // Set nonce to wrong length (8 bytes instead of 12)
        envelope.nonce = BASE64_STANDARD.encode([0u8; 8]);
        let result = decrypt_fields(
            &key,
            &envelope,
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        );
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("invalid nonce length")
        );
    }

    // --- AAD format ---

    #[test]
    fn aad_format_is_canonical() {
        let aad = build_aad(1, &EntityType::Book, &test_entity_id(), &OpType::Update);
        assert_eq!(
            aad,
            "v=1,entity_type=book,entity_id=01972123-abcd-7000-8000-000000000001,op_type=update"
        );
    }

    // --- All entity types encrypt/decrypt ---

    #[test]
    fn all_entity_types_round_trip() {
        let (key, _) = test_key_and_salt();
        let fields = serde_json::json!({"value": "test"});

        let entity_types = [
            EntityType::Book,
            EntityType::Session,
            EntityType::Progress,
            EntityType::Tag,
            EntityType::Note,
            EntityType::Review,
            EntityType::Setting,
        ];

        for et in &entity_types {
            let envelope =
                encrypt_fields(&key, &fields, et, &test_entity_id(), &OpType::Create).unwrap();

            let decrypted =
                decrypt_fields(&key, &envelope, et, &test_entity_id(), &OpType::Create).unwrap();

            assert_eq!(decrypted, fields, "round trip failed for {et}");
        }
    }

    // --- Snapshot encryption ---

    #[test]
    fn snapshot_round_trip() {
        let (key, _) = test_key_and_salt();
        let snapshot = r#"{"version":1,"library":{"books":[]}}"#;

        let envelope = encrypt_snapshot(&key, snapshot).unwrap();
        assert_eq!(envelope.alg, ALGORITHM);
        // Ciphertext must not leak the plaintext.
        assert!(!envelope.ciphertext.contains("books"));

        let decrypted = decrypt_snapshot(&key, &envelope).unwrap();
        assert_eq!(decrypted, snapshot);
    }

    #[test]
    fn snapshot_wrong_key_fails() {
        let (key, _) = test_key_and_salt();
        let envelope = encrypt_snapshot(&key, "{\"a\":1}").unwrap();

        let other = SyncKey::derive("different-passphrase", &[9u8; 16]).unwrap();
        assert!(decrypt_snapshot(&other, &envelope).is_err());
    }

    #[test]
    fn snapshot_tampered_ciphertext_fails() {
        let (key, _) = test_key_and_salt();
        let mut envelope = encrypt_snapshot(&key, "{\"a\":1}").unwrap();

        let mut raw = BASE64_STANDARD.decode(&envelope.ciphertext).unwrap();
        raw[0] ^= 0xff;
        envelope.ciphertext = BASE64_STANDARD.encode(&raw);

        assert!(decrypt_snapshot(&key, &envelope).is_err());
    }

    #[test]
    fn snapshot_rejects_op_envelope_aad() {
        let (key, _) = test_key_and_salt();
        // An op envelope must not be decryptable as a snapshot (AAD mismatch).
        let op_envelope = encrypt_fields(
            &key,
            &test_fields(),
            &test_entity_type(),
            &test_entity_id(),
            &test_op_type(),
        )
        .unwrap();

        assert!(decrypt_snapshot(&key, &op_envelope).is_err());
    }

    // -- Sync key generation and check value (#273) ---------------------------------------

    #[test]
    fn generated_sync_keys_are_32_random_bytes_and_redacted() {
        let a = SyncKey::generate().unwrap();
        let b = SyncKey::generate().unwrap();
        assert_eq!(a.as_exported_bytes().len(), 32);
        assert_ne!(a.as_exported_bytes(), b.as_exported_bytes());
        assert_eq!(format!("{a:?}"), "SyncKey([REDACTED])");
    }

    fn library(n: u8) -> uuid::Uuid {
        uuid::Uuid::from_bytes([n; 16])
    }

    #[test]
    fn sync_key_check_verifies_its_key_and_library_only() {
        let key = SyncKey::generate().unwrap();
        let check = make_sync_key_check(&key, &library(1)).unwrap();
        assert!(check.starts_with("kc1."));
        assert_eq!(
            verify_sync_key_check(&key, &library(1), &check),
            KeyCheck::Verified
        );

        let other = SyncKey::generate().unwrap();
        assert_eq!(
            verify_sync_key_check(&other, &library(1), &check),
            KeyCheck::Mismatch
        );
        assert_eq!(
            verify_sync_key_check(&key, &library(2), &check),
            KeyCheck::Mismatch
        );
    }

    #[test]
    fn sync_key_check_rejects_malformed_input_without_panicking() {
        let key = SyncKey::generate().unwrap();
        for bad in ["", "kc1.", "kc1.!!!", "kc1.AAAA", "nonsense", "kc1"] {
            assert_eq!(
                verify_sync_key_check(&key, &library(1), bad),
                KeyCheck::Mismatch,
                "{bad}"
            );
        }
    }

    #[test]
    fn sync_key_check_from_a_newer_toku_is_not_a_mismatch() {
        let key = SyncKey::generate().unwrap();
        assert_eq!(
            verify_sync_key_check(&key, &library(1), "kc2.AAAAAAAA"),
            KeyCheck::NewerVersion
        );
    }

    #[test]
    fn independent_of_db_key() {
        // The sync key check and the at-rest DB verifier are different constructions: neither
        // token verifies as the other, so one key can never be mistaken for the other kind.
        let key = SyncKey::generate().unwrap();
        let check = make_sync_key_check(&key, &library(1)).unwrap();
        let db_verifier = make_db_verifier(&key).unwrap();
        assert!(!verify_db_key(&key, check.trim_start_matches("kc1.")));
        assert_eq!(
            verify_sync_key_check(&key, &library(1), &format!("kc1.{db_verifier}")),
            KeyCheck::Mismatch
        );
    }
}

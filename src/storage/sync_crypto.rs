//! Zero-knowledge cryptography for multi-device vault sync:
//! - 256-bit 24-word BIP-39 Sync Key generation & validation
//! - HKDF-SHA256 domain-separated `vault_enc_key` and `vault_blob_id` derivation
//! - XChaCha20-Poly1305 authenticated vault blob encryption with canonical header AAD
//! - Argon2id + XChaCha20-Poly1305 1-paste PIN-protected Device Pairing Codes

use argon2::{Algorithm, Argon2, Params, Version};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use bip39::{Language, Mnemonic};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

pub const SYNC_BLOB_SCHEMA_VERSION: u32 = 1;
pub const SYNC_BLOB_KDF: &str = "hkdf-sha256-bip39";
pub const PAIRING_CODE_PREFIX: &str = "rsterm-sync-v1:";
pub const PAIRING_SCHEMA_VERSION: u32 = 1;
pub const PAIRING_TRANSPORT_WEBDAV: &str = "webdav";

const HKDF_INFO_VAULT_KEY: &[u8] = b"rsterm-sync-v1-vault-key";
const HKDF_INFO_BLOB_ID: &[u8] = b"rsterm-sync-v1-blob-id";
const PAIRING_AAD: &[u8] = b"rsterm-pairing-v1";
const PAIRING_BINARY_VERSION: u8 = 1;
const PAIRING_SALT_LEN: usize = 16;
const XCHACHA_NONCE_LEN: usize = 24;
const POLY1305_TAG_LEN: usize = 16;
const MAX_SYNC_BLOB_BYTES: usize = 32 * 1024 * 1024;
const MAX_PAIRING_CODE_BYTES: usize = 16 * 1024;

// Argon2id parameters protecting the 6-digit one-time pairing PIN (64 MiB, 3 iterations, 1 lane).
const PAIRING_ARGON2_M_COST_KIB: u32 = 65_536;
const PAIRING_ARGON2_T_COST: u32 = 3;
const PAIRING_ARGON2_P_COST: u32 = 1;

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SyncCryptoError {
    #[error("The operating system could not supply secure randomness.")]
    Random,
    #[error("Invalid 24-word recovery phrase: {0}")]
    InvalidMnemonic(String),
    #[error("Key derivation failed.")]
    KeyDerivation,
    #[error("Sync blob format is invalid: {0}")]
    InvalidBlob(String),
    #[error("Unsupported sync blob schema version {0}.")]
    UnsupportedSchema(u32),
    #[error("Sync blob could not be authenticated. Check your 24-word Sync Key.")]
    AuthenticationFailed,
    #[error("Invalid pairing code: {0}")]
    InvalidPairingCode(String),
    #[error("Pairing PIN is incorrect or the pairing code was corrupted.")]
    PairingDecryptFailed,
}

/// Domain-separated keys derived from a 256-bit Sync Key via HKDF-SHA256.
pub struct DerivedSyncKeys {
    vault_enc_key: Zeroizing<[u8; 32]>,
    vault_blob_id: String,
}

impl DerivedSyncKeys {
    pub fn from_entropy(entropy: &[u8; 32]) -> Result<Self, SyncCryptoError> {
        let hk = Hkdf::<Sha256>::new(None, entropy);
        let mut vault_enc_key = Zeroizing::new([0u8; 32]);
        hk.expand(HKDF_INFO_VAULT_KEY, vault_enc_key.as_mut())
            .map_err(|_| SyncCryptoError::KeyDerivation)?;
        let mut blob_id_raw = [0u8; 16];
        hk.expand(HKDF_INFO_BLOB_ID, &mut blob_id_raw)
            .map_err(|_| SyncCryptoError::KeyDerivation)?;
        let vault_blob_id = hex_lower(&blob_id_raw);
        Ok(Self {
            vault_enc_key,
            vault_blob_id,
        })
    }

    pub fn vault_enc_key(&self) -> &[u8; 32] {
        &self.vault_enc_key
    }

    pub fn vault_blob_id(&self) -> &str {
        &self.vault_blob_id
    }

    /// Deterministic remote filename (`rsterm-<blob_id>.enc`) so independent sync chains
    /// never collide in a shared WebDAV folder.
    pub fn blob_filename(&self) -> String {
        format!("rsterm-{}.enc", self.vault_blob_id)
    }
}

/// Generates 256 bits of CSPRNG entropy and its standard 24-word BIP-39 English phrase.
pub fn generate_sync_key() -> Result<(Zeroizing<[u8; 32]>, Vec<String>), SyncCryptoError> {
    let mut entropy = Zeroizing::new([0u8; 32]);
    getrandom::fill(entropy.as_mut()).map_err(|_| SyncCryptoError::Random)?;
    let words = entropy_to_words(&entropy)?;
    Ok((entropy, words))
}

/// Encodes 32 bytes of entropy into 24 BIP-39 English words.
pub fn entropy_to_words(entropy: &[u8; 32]) -> Result<Vec<String>, SyncCryptoError> {
    let mnemonic = Mnemonic::from_entropy_in(Language::English, entropy)
        .map_err(|err| SyncCryptoError::InvalidMnemonic(err.to_string()))?;
    Ok(mnemonic.words().map(str::to_owned).collect())
}

/// Encodes 32 bytes of entropy into a space-delimited 24-word BIP-39 English phrase.
pub fn entropy_to_phrase(entropy: &[u8; 32]) -> Result<Zeroizing<String>, SyncCryptoError> {
    let words = entropy_to_words(entropy)?;
    Ok(Zeroizing::new(words.join(" ")))
}

/// Parses and validates a 24-word BIP-39 English recovery phrase back into its 256-bit entropy.
pub fn parse_sync_phrase(phrase: &str) -> Result<Zeroizing<[u8; 32]>, SyncCryptoError> {
    let normalized = phrase
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ");
    let mnemonic = Mnemonic::parse_in(Language::English, normalized)
        .map_err(|err| SyncCryptoError::InvalidMnemonic(err.to_string()))?;
    if mnemonic.word_count() != 24 {
        return Err(SyncCryptoError::InvalidMnemonic(format!(
            "expected 24 words, got {}",
            mnemonic.word_count()
        )));
    }
    let (raw, len) = mnemonic.to_entropy_array();
    if len != 32 {
        return Err(SyncCryptoError::InvalidMnemonic(
            "expected 256-bit entropy".into(),
        ));
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&raw[..32]);
    Ok(out)
}

/// Canonical plaintext envelope header bound as AAD to the XChaCha20-Poly1305 ciphertext.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VaultBlobHeader {
    pub schema_version: u32,
    pub kdf: String,
    pub nonce_b64: String,
    pub device_id: String,
    pub updated_at_ms: i64,
}

/// Outer encrypted vault blob uploaded to the remote sync transport.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EncryptedVaultBlob {
    pub schema_version: u32,
    pub kdf: String,
    pub nonce_b64: String,
    pub device_id: String,
    pub updated_at_ms: i64,
    pub ciphertext_b64: String,
}

impl EncryptedVaultBlob {
    pub fn header(&self) -> VaultBlobHeader {
        VaultBlobHeader {
            schema_version: self.schema_version,
            kdf: self.kdf.clone(),
            nonce_b64: self.nonce_b64.clone(),
            device_id: self.device_id.clone(),
            updated_at_ms: self.updated_at_ms,
        }
    }
}

/// Encrypts canonical JSON plaintext into an `EncryptedVaultBlob` using `XChaCha20-Poly1305`
/// with the canonical JSON header bytes bound as AAD.
pub fn encrypt_vault_blob(
    keys: &DerivedSyncKeys,
    device_id: &str,
    updated_at_ms: i64,
    plaintext_json: &[u8],
) -> Result<Vec<u8>, SyncCryptoError> {
    let mut nonce = [0u8; XCHACHA_NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|_| SyncCryptoError::Random)?;
    let header = VaultBlobHeader {
        schema_version: SYNC_BLOB_SCHEMA_VERSION,
        kdf: SYNC_BLOB_KDF.to_owned(),
        nonce_b64: STANDARD.encode(nonce),
        device_id: device_id.to_owned(),
        updated_at_ms,
    };
    let aad =
        serde_json::to_vec(&header).map_err(|err| SyncCryptoError::InvalidBlob(err.to_string()))?;
    let cipher = XChaCha20Poly1305::new_from_slice(keys.vault_enc_key())
        .map_err(|_| SyncCryptoError::KeyDerivation)?;
    let ciphertext = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext_json,
                aad: &aad,
            },
        )
        .map_err(|_| SyncCryptoError::AuthenticationFailed)?;
    let envelope = EncryptedVaultBlob {
        schema_version: header.schema_version,
        kdf: header.kdf,
        nonce_b64: header.nonce_b64,
        device_id: header.device_id,
        updated_at_ms: header.updated_at_ms,
        ciphertext_b64: STANDARD.encode(ciphertext),
    };
    serde_json::to_vec(&envelope).map_err(|err| SyncCryptoError::InvalidBlob(err.to_string()))
}

/// Authenticates and decrypts an `EncryptedVaultBlob` JSON payload, returning `(header, plaintext_json)`.
pub fn decrypt_vault_blob(
    keys: &DerivedSyncKeys,
    raw_blob: &[u8],
) -> Result<(VaultBlobHeader, Zeroizing<Vec<u8>>), SyncCryptoError> {
    if raw_blob.len() > MAX_SYNC_BLOB_BYTES {
        return Err(SyncCryptoError::InvalidBlob(
            "remote blob exceeds 32 MiB safety limit".into(),
        ));
    }
    let envelope: EncryptedVaultBlob = serde_json::from_slice(raw_blob)
        .map_err(|err| SyncCryptoError::InvalidBlob(err.to_string()))?;
    if envelope.schema_version != SYNC_BLOB_SCHEMA_VERSION {
        return Err(SyncCryptoError::UnsupportedSchema(envelope.schema_version));
    }
    if envelope.kdf != SYNC_BLOB_KDF {
        return Err(SyncCryptoError::InvalidBlob(format!(
            "unsupported KDF {:?}",
            envelope.kdf
        )));
    }
    let nonce_vec = STANDARD
        .decode(&envelope.nonce_b64)
        .map_err(|_| SyncCryptoError::InvalidBlob("invalid nonce encoding".into()))?;
    let nonce: [u8; XCHACHA_NONCE_LEN] = nonce_vec
        .try_into()
        .map_err(|_| SyncCryptoError::InvalidBlob("invalid nonce length".into()))?;
    let ciphertext = STANDARD
        .decode(&envelope.ciphertext_b64)
        .map_err(|_| SyncCryptoError::InvalidBlob("invalid ciphertext encoding".into()))?;

    let header = envelope.header();
    let aad =
        serde_json::to_vec(&header).map_err(|err| SyncCryptoError::InvalidBlob(err.to_string()))?;
    let cipher = XChaCha20Poly1305::new_from_slice(keys.vault_enc_key())
        .map_err(|_| SyncCryptoError::KeyDerivation)?;
    let plaintext = cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &ciphertext,
                aad: &aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| SyncCryptoError::AuthenticationFailed)?;
    Ok((header, plaintext))
}

/// Generates a uniform random 6-digit numeric PIN (`000000`..=`999999`) for one-time device pairing.
pub fn generate_pairing_pin() -> Result<Zeroizing<String>, SyncCryptoError> {
    const MODULUS: u32 = 1_000_000;
    const LIMIT: u32 = u32::MAX - (u32::MAX % MODULUS);
    loop {
        let mut buf = [0u8; 4];
        getrandom::fill(&mut buf).map_err(|_| SyncCryptoError::Random)?;
        let value = u32::from_le_bytes(buf);
        if value < LIMIT {
            return Ok(Zeroizing::new(format!("{:06}", value % MODULUS)));
        }
    }
}

/// Secret bootstrap payload encrypted inside a 1-paste `rsterm-sync-v1:<base64url>` pairing code.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PairingPayload {
    pub schema_version: u32,
    pub transport: String,
    pub webdav_url: String,
    pub username: String,
    pub app_password: String,
    pub entropy_b64: String,
}

impl Drop for PairingPayload {
    fn drop(&mut self) {
        self.app_password.zeroize();
        self.entropy_b64.zeroize();
    }
}

impl PairingPayload {
    pub fn new_webdav(
        webdav_url: String,
        username: String,
        app_password: String,
        entropy: &[u8; 32],
    ) -> Self {
        Self {
            schema_version: PAIRING_SCHEMA_VERSION,
            transport: PAIRING_TRANSPORT_WEBDAV.to_owned(),
            webdav_url,
            username,
            app_password,
            entropy_b64: STANDARD.encode(entropy),
        }
    }

    pub fn decode_entropy(&self) -> Result<Zeroizing<[u8; 32]>, SyncCryptoError> {
        let bytes = STANDARD
            .decode(&self.entropy_b64)
            .map_err(|_| SyncCryptoError::InvalidPairingCode("invalid entropy encoding".into()))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| SyncCryptoError::InvalidPairingCode("invalid entropy length".into()))?;
        Ok(Zeroizing::new(arr))
    }
}

fn derive_pairing_key(
    pin: &str,
    salt: &[u8; PAIRING_SALT_LEN],
) -> Result<Zeroizing<[u8; 32]>, SyncCryptoError> {
    let trimmed = pin.trim();
    if trimmed.len() < 6 {
        return Err(SyncCryptoError::InvalidPairingCode(
            "PIN must be at least 6 characters".into(),
        ));
    }
    let params = Params::new(
        PAIRING_ARGON2_M_COST_KIB,
        PAIRING_ARGON2_T_COST,
        PAIRING_ARGON2_P_COST,
        Some(32),
    )
    .map_err(|_| SyncCryptoError::KeyDerivation)?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(trimmed.as_bytes(), salt, key.as_mut())
        .map_err(|_| SyncCryptoError::KeyDerivation)?;
    Ok(key)
}

/// Encrypts a `PairingPayload` using Argon2id(pin, salt) + XChaCha20-Poly1305 into a single
/// copy-pasteable `rsterm-sync-v1:<base64url>` pairing code.
pub fn encode_pairing_code(
    payload: &PairingPayload,
    pin: &str,
) -> Result<Zeroizing<String>, SyncCryptoError> {
    let mut salt = [0u8; PAIRING_SALT_LEN];
    let mut nonce = [0u8; XCHACHA_NONCE_LEN];
    getrandom::fill(&mut salt).map_err(|_| SyncCryptoError::Random)?;
    getrandom::fill(&mut nonce).map_err(|_| SyncCryptoError::Random)?;
    let key = derive_pairing_key(pin, &salt)?;
    let plaintext = Zeroizing::new(
        serde_json::to_vec(payload)
            .map_err(|err| SyncCryptoError::InvalidPairingCode(err.to_string()))?,
    );
    let cipher = XChaCha20Poly1305::new_from_slice(key.as_ref())
        .map_err(|_| SyncCryptoError::KeyDerivation)?;
    let ciphertext = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext.as_slice(),
                aad: PAIRING_AAD,
            },
        )
        .map_err(|_| SyncCryptoError::KeyDerivation)?;
    let mut packed =
        Vec::with_capacity(1 + PAIRING_SALT_LEN + XCHACHA_NONCE_LEN + ciphertext.len());
    packed.push(PAIRING_BINARY_VERSION);
    packed.extend_from_slice(&salt);
    packed.extend_from_slice(&nonce);
    packed.extend_from_slice(&ciphertext);
    let encoded = URL_SAFE_NO_PAD.encode(&packed);
    Ok(Zeroizing::new(format!("{PAIRING_CODE_PREFIX}{encoded}")))
}

/// Decrypts and validates a `rsterm-sync-v1:<base64url>` pairing code using the 6-digit PIN.
pub fn decode_pairing_code(code: &str, pin: &str) -> Result<PairingPayload, SyncCryptoError> {
    let trimmed = code.trim();
    if trimmed.len() > MAX_PAIRING_CODE_BYTES {
        return Err(SyncCryptoError::InvalidPairingCode(
            "pairing code is too large".into(),
        ));
    }
    let Some(b64) = trimmed.strip_prefix(PAIRING_CODE_PREFIX) else {
        return Err(SyncCryptoError::InvalidPairingCode(format!(
            "pairing code must start with \"{PAIRING_CODE_PREFIX}\""
        )));
    };
    let packed = URL_SAFE_NO_PAD
        .decode(b64.trim())
        .map_err(|_| SyncCryptoError::InvalidPairingCode("malformed base64url payload".into()))?;
    let min_len = 1 + PAIRING_SALT_LEN + XCHACHA_NONCE_LEN + POLY1305_TAG_LEN;
    if packed.len() < min_len {
        return Err(SyncCryptoError::InvalidPairingCode(
            "pairing code is truncated".into(),
        ));
    }
    if packed[0] != PAIRING_BINARY_VERSION {
        return Err(SyncCryptoError::InvalidPairingCode(format!(
            "unsupported pairing format version {}",
            packed[0]
        )));
    }
    let salt: [u8; PAIRING_SALT_LEN] = packed[1..1 + PAIRING_SALT_LEN]
        .try_into()
        .map_err(|_| SyncCryptoError::InvalidPairingCode("invalid salt".into()))?;
    let nonce_start = 1 + PAIRING_SALT_LEN;
    let nonce: [u8; XCHACHA_NONCE_LEN] = packed[nonce_start..nonce_start + XCHACHA_NONCE_LEN]
        .try_into()
        .map_err(|_| SyncCryptoError::InvalidPairingCode("invalid nonce".into()))?;
    let ciphertext = &packed[nonce_start + XCHACHA_NONCE_LEN..];

    let key = derive_pairing_key(pin, &salt)?;
    let cipher = XChaCha20Poly1305::new_from_slice(key.as_ref())
        .map_err(|_| SyncCryptoError::KeyDerivation)?;
    let plaintext = cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: ciphertext,
                aad: PAIRING_AAD,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| SyncCryptoError::PairingDecryptFailed)?;
    let payload: PairingPayload = serde_json::from_slice(&plaintext)
        .map_err(|err| SyncCryptoError::InvalidPairingCode(err.to_string()))?;
    if payload.schema_version != PAIRING_SCHEMA_VERSION {
        return Err(SyncCryptoError::InvalidPairingCode(format!(
            "unsupported pairing schema version {}",
            payload.schema_version
        )));
    }
    if payload.transport != PAIRING_TRANSPORT_WEBDAV {
        return Err(SyncCryptoError::InvalidPairingCode(format!(
            "unsupported sync transport {:?}",
            payload.transport
        )));
    }
    let _ = payload.decode_entropy()?;
    Ok(payload)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bip39_generation_validation_and_deterministic_hkdf_derivation() {
        let (entropy, words) = generate_sync_key().expect("generate 24-word sync key");
        assert_eq!(words.len(), 24);
        let phrase = words.join(" ");
        let parsed = parse_sync_phrase(&phrase).expect("parse valid 24-word phrase");
        assert_eq!(*parsed, *entropy);

        // Case-insensitive and extra-whitespace tolerant parsing
        let messy = format!("  {}  ", words.join("   ").to_uppercase());
        assert_eq!(*parse_sync_phrase(&messy).unwrap(), *entropy);

        // Reject wrong word count (12 words) and bad checksum
        assert!(parse_sync_phrase(&words[..12].join(" ")).is_err());
        let mut bad_words = words.clone();
        bad_words[0] = if bad_words[0] == "abandon" {
            "ability".into()
        } else {
            "abandon".into()
        };
        assert!(parse_sync_phrase(&bad_words.join(" ")).is_err());

        // Deterministic HKDF derivation
        let keys_a = DerivedSyncKeys::from_entropy(&entropy).unwrap();
        let keys_b = DerivedSyncKeys::from_entropy(&entropy).unwrap();
        assert_eq!(keys_a.vault_enc_key(), keys_b.vault_enc_key());
        assert_eq!(keys_a.vault_blob_id(), keys_b.vault_blob_id());
        assert_eq!(keys_a.vault_blob_id().len(), 32);
        assert!(keys_a.blob_filename().starts_with("rsterm-"));
        assert!(keys_a.blob_filename().ends_with(".enc"));

        // Different entropy derives distinct vault key and blob ID
        let mut other_entropy = *entropy;
        other_entropy[0] ^= 0xff;
        let keys_other = DerivedSyncKeys::from_entropy(&other_entropy).unwrap();
        assert_ne!(keys_a.vault_enc_key(), keys_other.vault_enc_key());
        assert_ne!(keys_a.vault_blob_id(), keys_other.vault_blob_id());
    }

    #[test]
    fn vault_blob_round_trip_rejects_wrong_key_and_tampered_aad() {
        let (entropy, _) = generate_sync_key().unwrap();
        let keys = DerivedSyncKeys::from_entropy(&entropy).unwrap();
        let (other_entropy, _) = generate_sync_key().unwrap();
        let wrong_keys = DerivedSyncKeys::from_entropy(&other_entropy).unwrap();

        let plaintext = br#"{"hosts":[],"snippets":[]}"#;
        let blob_bytes =
            encrypt_vault_blob(&keys, "device-alpha", 1_735_000_000_000, plaintext).unwrap();

        let (header, decrypted) = decrypt_vault_blob(&keys, &blob_bytes).unwrap();
        assert_eq!(header.schema_version, SYNC_BLOB_SCHEMA_VERSION);
        assert_eq!(header.kdf, SYNC_BLOB_KDF);
        assert_eq!(header.device_id, "device-alpha");
        assert_eq!(header.updated_at_ms, 1_735_000_000_000);
        assert_eq!(decrypted.as_slice(), plaintext);

        // Wrong key must fail authentication
        assert_eq!(
            decrypt_vault_blob(&wrong_keys, &blob_bytes),
            Err(SyncCryptoError::AuthenticationFailed)
        );

        // Tampering with any AAD-bound header field (e.g., device_id or updated_at_ms) must fail
        let mut tampered_env: EncryptedVaultBlob = serde_json::from_slice(&blob_bytes).unwrap();
        tampered_env.device_id = "device-evil".into();
        let tampered_bytes = serde_json::to_vec(&tampered_env).unwrap();
        assert_eq!(
            decrypt_vault_blob(&keys, &tampered_bytes),
            Err(SyncCryptoError::AuthenticationFailed)
        );

        let mut tampered_ts: EncryptedVaultBlob = serde_json::from_slice(&blob_bytes).unwrap();
        tampered_ts.updated_at_ms += 1;
        let tampered_ts_bytes = serde_json::to_vec(&tampered_ts).unwrap();
        assert_eq!(
            decrypt_vault_blob(&keys, &tampered_ts_bytes),
            Err(SyncCryptoError::AuthenticationFailed)
        );
    }

    #[test]
    fn pin_protected_pairing_code_round_trip_and_failure_cases() {
        let (entropy, _) = generate_sync_key().unwrap();
        let pin = generate_pairing_pin().unwrap();
        assert_eq!(pin.len(), 6);
        assert!(pin.chars().all(|c| c.is_ascii_digit()));

        let payload = PairingPayload::new_webdav(
            "https://cloud.example.com/remote.php/dav/files/alice/rsterm".into(),
            "alice".into(),
            "app-pass-xyz-123".into(),
            &entropy,
        );
        let code = encode_pairing_code(&payload, &pin).expect("encode pairing code");
        assert!(code.starts_with(PAIRING_CODE_PREFIX));

        let decoded = decode_pairing_code(&code, &pin).expect("decode pairing code");
        assert_eq!(decoded, payload);
        assert_eq!(*decoded.decode_entropy().unwrap(), *entropy);

        // Wrong PIN must be rejected
        let wrong_pin = if pin.as_str() == "000000" {
            "000001"
        } else {
            "000000"
        };
        assert_eq!(
            decode_pairing_code(&code, wrong_pin),
            Err(SyncCryptoError::PairingDecryptFailed)
        );

        // Malformed prefix / base64 / truncated token must be rejected
        assert!(matches!(
            decode_pairing_code("not-a-valid-prefix:abc", &pin),
            Err(SyncCryptoError::InvalidPairingCode(_))
        ));
        assert!(matches!(
            decode_pairing_code("rsterm-sync-v1:!!!not-base64!!!", &pin),
            Err(SyncCryptoError::InvalidPairingCode(_))
        ));
        assert!(matches!(
            decode_pairing_code("rsterm-sync-v1:AQID", &pin),
            Err(SyncCryptoError::InvalidPairingCode(_))
        ));
    }
}

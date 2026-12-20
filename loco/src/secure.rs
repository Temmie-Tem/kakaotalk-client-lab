//! SecureV3 carriage layer. Spec §3.
//!
//! The client picks a random AES-128 key, sends it RSA-OAEP(SHA-1)-wrapped
//! under the published LOCO public key, then every packet in both
//! directions travels as `len:u32le || nonce:12 || AES-GCM(ct || tag:16)`.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use rand_core::{OsRng, RngCore};
use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::{Oaep, RsaPublicKey};

use crate::frame::{DEFAULT_MAX_BODY, HEADER_SIZE};
use crate::{Error, Result};

pub const KEY_SIZE: usize = 16;
pub const NONCE_SIZE: usize = 12;
pub const TAG_SIZE: usize = 16;
pub const SECURE_TYPE_V3: u32 = 3;
pub const HANDSHAKE_SIZE: usize = 268;
pub const DEFAULT_MAX_CIPHERTEXT: u32 =
    DEFAULT_MAX_BODY + HEADER_SIZE as u32 + NONCE_SIZE as u32 + TAG_SIZE as u32;

/// 2048-bit PKCS#1 public key shipped in the macOS client (mooo `secure.go`).
/// Public protocol material, no account state.
pub const PUBLIC_KEY_DER: &[u8] = include_bytes!("loco_v3_public_key.der");

pub struct SecureV3 {
    cipher: Aes128Gcm,
    key: [u8; KEY_SIZE],
    max_ciphertext: u32,
}

impl std::fmt::Debug for SecureV3 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecureV3").field("max_ciphertext", &self.max_ciphertext).finish_non_exhaustive()
    }
}

impl SecureV3 {
    /// Fresh random session key. `max_ciphertext == 0` selects the default.
    pub fn new(max_ciphertext: u32) -> SecureV3 {
        let mut key = [0u8; KEY_SIZE];
        OsRng.fill_bytes(&mut key);
        SecureV3::with_key(key, max_ciphertext)
    }

    /// Fixed key, for tests and for a mock server side.
    pub fn with_key(key: [u8; KEY_SIZE], max_ciphertext: u32) -> SecureV3 {
        SecureV3 {
            cipher: Aes128Gcm::new(&key.into()),
            key,
            max_ciphertext: if max_ciphertext == 0 { DEFAULT_MAX_CIPHERTEXT } else { max_ciphertext },
        }
    }

    /// `wrapped_len:u32le || key_len:u32le || type:u32le || RSA-OAEP(key)`.
    pub fn handshake(&self) -> Result<Vec<u8>> {
        let public = RsaPublicKey::from_pkcs1_der(PUBLIC_KEY_DER).map_err(|_| Error::Crypto("public key"))?;
        self.handshake_with(&public)
    }

    /// Same as [`Self::handshake`] under another public key (tests, mock server).
    pub fn handshake_with(&self, public: &RsaPublicKey) -> Result<Vec<u8>> {
        let wrapped = public
            .encrypt(&mut OsRng, Oaep::new::<sha1::Sha1>(), &self.key)
            .map_err(|_| Error::Crypto("wrap key"))?;
        let mut out = Vec::with_capacity(12 + wrapped.len());
        out.extend_from_slice(&(wrapped.len() as u32).to_le_bytes());
        out.extend_from_slice(&(KEY_SIZE as u32).to_le_bytes());
        out.extend_from_slice(&SECURE_TYPE_V3.to_le_bytes());
        out.extend_from_slice(&wrapped);
        Ok(out)
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; NONCE_SIZE];
        OsRng.fill_bytes(&mut nonce);
        self.encrypt_with_nonce(plaintext, nonce)
    }

    /// Deterministic variant. A nonce must never repeat under one key.
    pub fn encrypt_with_nonce(&self, plaintext: &[u8], nonce: [u8; NONCE_SIZE]) -> Result<Vec<u8>> {
        let sealed_len = (NONCE_SIZE + plaintext.len() + TAG_SIZE) as u64;
        if sealed_len > self.max_ciphertext as u64 {
            return Err(Error::CiphertextTooLarge);
        }
        let sealed = self
            .cipher
            .encrypt(Nonce::from_slice(&nonce), plaintext)
            .map_err(|_| Error::Crypto("seal"))?;
        let mut out = Vec::with_capacity(4 + NONCE_SIZE + sealed.len());
        out.extend_from_slice(&((NONCE_SIZE + sealed.len()) as u32).to_le_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    /// Opens exactly one envelope (length prefix included).
    pub fn decrypt(&self, envelope: &[u8]) -> Result<Vec<u8>> {
        if envelope.len() < 4 + NONCE_SIZE + TAG_SIZE {
            return Err(Error::InvalidEnvelope);
        }
        let length = u32::from_le_bytes(envelope[..4].try_into().unwrap());
        if length > self.max_ciphertext {
            return Err(Error::CiphertextTooLarge);
        }
        if length as u64 + 4 != envelope.len() as u64 {
            return Err(Error::InvalidEnvelope);
        }
        let nonce = Nonce::from_slice(&envelope[4..4 + NONCE_SIZE]);
        self.cipher.decrypt(nonce, &envelope[4 + NONCE_SIZE..]).map_err(|_| Error::InvalidEnvelope)
    }

    pub fn max_ciphertext(&self) -> u32 {
        self.max_ciphertext
    }
}

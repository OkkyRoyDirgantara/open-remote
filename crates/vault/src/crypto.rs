//! The vault file is encrypted with a random data key (AES-256-GCM). The
//! data key is stored wrapped with a key derived from the master password
//! (Argon2id), so changing the password only re-wraps the data key.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::VaultError;

pub const KEY_SIZE: usize = 32;
const NONCE_SIZE: usize = 12;

pub const AD_DATA_KEY: &[u8] = b"openremote/vault/data-key/v1";
pub const AD_DATA: &[u8] = b"openremote/vault/data/v1";

/// The Argon2id parameters a vault's password key is derived with. They are
/// stored in the file so they can be raised later.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KdfParams {
    pub alg: String,
    pub time: u32,
    /// KiB
    pub memory: u32,
    pub threads: u32,
    #[serde(with = "crate::b64")]
    pub salt: Vec<u8>,
}

impl KdfParams {
    /// What new vaults (and password changes) use: about half a second on a
    /// laptop.
    pub fn new_default() -> Result<Self, VaultError> {
        Ok(KdfParams { alg: "argon2id".into(), time: 3, memory: 64 * 1024, threads: 4, salt: random_bytes(16)? })
    }

    pub fn derive(&self, password: &str) -> Result<Zeroizing<[u8; KEY_SIZE]>, VaultError> {
        if self.alg != "argon2id" {
            return Err(VaultError::Corrupt(format!("algoritma kunci tidak dikenal: {}", self.alg)));
        }
        if self.time == 0 || self.memory < 8 * 1024 || self.threads == 0 || self.salt.len() < 8 {
            return Err(VaultError::Corrupt("parameter kunci vault tidak valid".into()));
        }
        let params = argon2::Params::new(self.memory, self.time, self.threads, Some(KEY_SIZE))
            .map_err(|e| VaultError::Corrupt(e.to_string()))?;
        let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        let mut out = Zeroizing::new([0u8; KEY_SIZE]);
        argon
            .hash_password_into(password.as_bytes(), &self.salt, out.as_mut())
            .map_err(|e| VaultError::Corrupt(e.to_string()))?;
        Ok(out)
    }
}

pub fn random_bytes(n: usize) -> Result<Vec<u8>, VaultError> {
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).map_err(|e| VaultError::Io(std::io::Error::other(e.to_string())))?;
    Ok(b)
}

/// Encrypts `plain` with `key`; `ad` binds the ciphertext to its purpose.
/// The result is nonce || ciphertext.
pub fn seal(key: &[u8], plain: &[u8], ad: &[u8]) -> Result<Vec<u8>, VaultError> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| VaultError::Corrupt("kunci tidak valid".into()))?;
    let nonce = random_bytes(NONCE_SIZE)?;
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad: ad })
        .map_err(|_| VaultError::Corrupt("enkripsi gagal".into()))?;
    let mut out = nonce;
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Opens what [`seal`] made. A wrong key and a damaged file look the same.
pub fn open(key: &[u8], sealed: &[u8], ad: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    if sealed.len() < NONCE_SIZE {
        return Err(VaultError::Decrypt);
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| VaultError::Decrypt)?;
    let (nonce, ct) = sealed.split_at(NONCE_SIZE);
    cipher
        .decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: ad })
        .map(Zeroizing::new)
        .map_err(|_| VaultError::Decrypt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_roundtrip_and_tamper() {
        let key = random_bytes(KEY_SIZE).unwrap();
        let s = seal(&key, b"halo", AD_DATA).unwrap();
        assert_eq!(&open(&key, &s, AD_DATA).unwrap()[..], b"halo");
        assert!(open(&key, &s, AD_DATA_KEY).is_err(), "other purpose");
        let mut bad = s.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(open(&key, &bad, AD_DATA).is_err(), "tampered");
    }

    #[test]
    fn derive_is_deterministic() {
        let mut p = KdfParams::new_default().unwrap();
        p.memory = 8 * 1024;
        p.time = 1;
        assert_eq!(*p.derive("rahasia").unwrap(), *p.derive("rahasia").unwrap());
        assert_ne!(*p.derive("rahasia").unwrap(), *p.derive("rahasib").unwrap());
    }
}

//! OpenRemote's local vault: hosts, groups, keychain, proxies, snippets,
//! port forwarding rules, trusted host keys, session history and the
//! activity log, kept in one file encrypted with a key that only the master
//! password (or a key remembered in the OS keychain) opens. Nothing leaves
//! this device.

mod crypto;
pub mod grant;
pub mod model;
pub mod ops;
mod store;

pub use grant::{Endpoint, Grant, KnownKey, ProxyRoute, SessionKind, SessionRequest, TypedLogin};
pub use model::*;
pub use ops::*;
pub use store::{ImportSummary, MIN_PASSWORD_LENGTH, Vault};

/// Errors of the vault, with messages for the user (Indonesian, like the
/// rest of the app).
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("vault terkunci")]
    Locked,
    #[error("vault belum dibuat")]
    NoVault,
    #[error("vault sudah ada")]
    Exists,
    #[error("kata sandi salah")]
    WrongPassword,
    #[error("tidak dapat membuka data: kunci salah atau file rusak")]
    Decrypt,
    #[error("{message}")]
    Invalid { field: &'static str, message: String },
    #[error("{0} tidak ditemukan")]
    NotFound(&'static str),
    /// The host has no stored login: the user must type one.
    #[error("host ini membutuhkan login")]
    CredentialsRequired,
    #[error("{0}")]
    Conflict(String),
    #[error("file vault rusak: {0}")]
    Corrupt(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

impl VaultError {
    pub fn invalid(field: &'static str, message: impl Into<String>) -> Self {
        VaultError::Invalid { field, message: message.into() }
    }

    /// The form field this error is about, if any.
    pub fn field(&self) -> Option<&'static str> {
        match self {
            VaultError::Invalid { field, .. } => Some(field),
            _ => None,
        }
    }
}

pub type Result<T, E = VaultError> = std::result::Result<T, E>;

/// Serde helper: bytes as standard base64.
pub(crate) mod b64 {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        STANDARD.decode(s.as_bytes()).map_err(serde::de::Error::custom)
    }
}

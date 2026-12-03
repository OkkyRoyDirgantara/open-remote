//! Secrets kept in the OS keychain (Secret Service, macOS Keychain, Windows
//! Credential Manager): the vault key for "remember on this device", and
//! the app proxy's password. Without a keychain these features are off.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const SERVICE: &str = "OpenRemote";

fn entry(key: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, key).ok()
}

pub fn get(key: &str) -> Option<String> {
    entry(key)?.get_password().ok()
}

pub fn set(key: &str, value: &str) -> bool {
    entry(key).is_some_and(|e| e.set_password(value).is_ok())
}

pub fn delete(key: &str) {
    if let Some(e) = entry(key) {
        let _ = e.delete_credential();
    }
}

/// The remembered vault key for the vault at `path`.
fn vault_key_name(path: &std::path::Path) -> String {
    format!("vault-key:{}", path.display())
}

pub fn remembered_vault_key(path: &std::path::Path) -> Option<Vec<u8>> {
    STANDARD.decode(get(&vault_key_name(path))?).ok()
}

pub fn remember_vault_key(path: &std::path::Path, key: &[u8]) -> bool {
    set(&vault_key_name(path), &STANDARD.encode(key))
}

pub fn forget_vault_key(path: &std::path::Path) {
    delete(&vault_key_name(path));
}

/// Where a secret goes when there is no keychain: a file only this user
/// can read, in the app's folder (like MyRemote's saved login).
fn secret_file(key: &str) -> std::path::PathBuf {
    let name: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect();
    crate::state::config_dir().join("secrets").join(name)
}

/// A secret of the AI features (API keys, MCP tokens): from the keychain,
/// or the file it fell back to.
pub fn load(key: &str) -> Option<String> {
    get(key).or_else(|| std::fs::read_to_string(secret_file(key)).ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Keeps a secret in the keychain, or (without one) in a private file.
pub fn store(key: &str, value: &str) -> Result<(), String> {
    if set(key, value) && get(key).as_deref() == Some(value) {
        let _ = std::fs::remove_file(secret_file(key));
        return Ok(());
    }
    let path = secret_file(key);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    use std::io::Write;
    opts.open(&path).and_then(|mut f| f.write_all(value.as_bytes())).map_err(|e| e.to_string())
}

pub fn remove(key: &str) {
    delete(key);
    let _ = std::fs::remove_file(secret_file(key));
}

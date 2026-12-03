//! The vault file: creating, unlocking, saving, backups.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::crypto::{self, AD_DATA, AD_DATA_KEY, KEY_SIZE, KdfParams};
use crate::model::Data;
use crate::{Result, VaultError};

const FILE_FORMAT: &str = "openremote-vault";
const FILE_VERSION: u32 = 1;
/// The shortest master password accepted.
pub const MIN_PASSWORD_LENGTH: usize = 8;
/// History and activity changes are written at most this often (see
/// [`Vault::note`] and [`Vault::flush`]).
const NOTE_WRITE_EVERY: Duration = Duration::from_secs(3);

/// The vault file.
#[derive(Clone, Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u32,
    kdf: KdfParams,
    /// The data key sealed with the password key.
    #[serde(with = "crate::b64")]
    data_key: Vec<u8>,
    /// The vault (JSON) sealed with the data key.
    #[serde(with = "crate::b64")]
    data: Vec<u8>,
    saved_at: DateTime<Utc>,
}

struct Open {
    env: Envelope,
    key: Zeroizing<Vec<u8>>,
    data: Data,
    dirty: bool,
    written: Instant,
}

/// The vault at a path, open (unlocked) or not.
pub struct Vault {
    path: PathBuf,
    open: Mutex<Option<Open>>,
}

/// What a backup holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub hosts: usize,
    pub groups: usize,
    pub keychain: usize,
    pub snippets: usize,
    pub proxies: usize,
    pub forwards: usize,
}

fn check_password(p: &str) -> Result<()> {
    if p.chars().count() < MIN_PASSWORD_LENGTH {
        return Err(VaultError::invalid("password", format!("Kata sandi minimal {MIN_PASSWORD_LENGTH} karakter")));
    }
    Ok(())
}

fn wrap_key(key: &[u8], password: &str) -> Result<Envelope> {
    let kdf = KdfParams::new_default()?;
    let pk = kdf.derive(password)?;
    let data_key = crypto::seal(pk.as_ref(), key, AD_DATA_KEY)?;
    Ok(Envelope { format: FILE_FORMAT.into(), version: FILE_VERSION, kdf, data_key, data: vec![], saved_at: Utc::now() })
}

fn read_envelope(path: &Path) -> Result<Envelope> {
    let b = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(VaultError::NoVault),
        Err(e) => return Err(e.into()),
    };
    let env: Envelope = serde_json::from_slice(&b).map_err(|_| VaultError::Corrupt("bukan file vault OpenRemote".into()))?;
    if env.format != FILE_FORMAT {
        return Err(VaultError::Corrupt("bukan file vault OpenRemote".into()));
    }
    if env.version > FILE_VERSION {
        return Err(VaultError::Corrupt("file dibuat oleh versi OpenRemote yang lebih baru".into()));
    }
    Ok(env)
}

/// Opens `env`'s data key with `password`, and its data with that key.
fn unwrap(env: &Envelope, password: &str) -> Result<(Zeroizing<Vec<u8>>, Data)> {
    let pk = env.kdf.derive(password)?;
    let key = crypto::open(pk.as_ref(), &env.data_key, AD_DATA_KEY).map_err(|_| VaultError::WrongPassword)?;
    let data = decode(&key, &env.data)?;
    Ok((key, data))
}

fn decode(key: &[u8], sealed: &[u8]) -> Result<Data> {
    let plain = crypto::open(key, sealed, AD_DATA)?;
    let mut d: Data = serde_json::from_slice(&plain).map_err(|e| VaultError::Corrupt(e.to_string()))?;
    d.normalize();
    Ok(d)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("vault")));
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if path.exists() {
        // The previous version stays next to it, in case the new one is lost.
        let _ = std::fs::copy(path, path.with_extension("bak"));
    }
    std::fs::rename(&tmp, path)
}

impl Open {
    fn write(&mut self, path: &Path) -> Result<()> {
        let plain = Zeroizing::new(serde_json::to_vec(&self.data).map_err(|e| VaultError::Corrupt(e.to_string()))?);
        let mut env = self.env.clone();
        env.data = crypto::seal(&self.key, &plain, AD_DATA)?;
        env.saved_at = Utc::now();
        let out = serde_json::to_vec_pretty(&env).map_err(|e| VaultError::Corrupt(e.to_string()))?;
        write_atomic(path, &out)?;
        self.env = env;
        self.dirty = false;
        self.written = Instant::now();
        Ok(())
    }
}

impl Vault {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Vault { path: path.into(), open: Mutex::new(None) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether a vault file is there.
    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    pub fn is_unlocked(&self) -> bool {
        self.open.lock().unwrap().is_some()
    }

    /// Makes a new, empty vault protected by `password` and opens it.
    pub fn create(&self, password: &str) -> Result<()> {
        check_password(password)?;
        let mut g = self.open.lock().unwrap();
        if self.exists() {
            return Err(VaultError::Exists);
        }
        let key = Zeroizing::new(crypto::random_bytes(KEY_SIZE)?);
        let env = wrap_key(&key, password)?;
        let mut data = Data::default();
        data.normalize();
        let mut o = Open { env, key, data, dirty: true, written: Instant::now() };
        o.write(&self.path)?;
        *g = Some(o);
        Ok(())
    }

    /// Opens the vault with the master password.
    pub fn unlock(&self, password: &str) -> Result<()> {
        let env = read_envelope(&self.path)?;
        let (key, data) = unwrap(&env, password)?;
        *self.open.lock().unwrap() = Some(Open { env, key, data, dirty: false, written: Instant::now() });
        Ok(())
    }

    /// Opens the vault with a data key remembered on this device.
    pub fn unlock_with_key(&self, key: &[u8]) -> Result<()> {
        let env = read_envelope(&self.path)?;
        let data = decode(key, &env.data).map_err(|_| VaultError::WrongPassword)?;
        *self.open.lock().unwrap() = Some(Open { env, key: Zeroizing::new(key.to_vec()), data, dirty: false, written: Instant::now() });
        Ok(())
    }

    /// A copy of the open vault's data key (to remember it in the OS
    /// keychain).
    pub fn data_key(&self) -> Option<Zeroizing<Vec<u8>>> {
        self.open.lock().unwrap().as_ref().map(|o| o.key.clone())
    }

    /// Writes pending changes and forgets the key and the data.
    /// Encrypts data the app keeps beside the vault file (the assistant's
    /// chats) with the vault's key; `ad` names what it is.
    pub fn seal_extra(&self, ad: &str, plain: &[u8]) -> Result<Vec<u8>> {
        let key = self.data_key().ok_or(VaultError::Locked)?;
        crypto::seal(&key, plain, ad.as_bytes())
    }

    /// Opens what [`Vault::seal_extra`] sealed.
    pub fn open_extra(&self, ad: &str, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let key = self.data_key().ok_or(VaultError::Locked)?;
        crypto::open(&key, sealed, ad.as_bytes())
    }

    pub fn lock(&self) -> Result<()> {
        let mut g = self.open.lock().unwrap();
        let res = match g.as_mut() {
            Some(o) if o.dirty => o.write(&self.path),
            _ => Ok(()),
        };
        *g = None;
        res
    }

    /// Writes pending history and activity changes now.
    pub fn flush(&self) -> Result<()> {
        let mut g = self.open.lock().unwrap();
        match g.as_mut() {
            Some(o) if o.dirty => o.write(&self.path),
            _ => Ok(()),
        }
    }

    /// Re-wraps the data key with a new password.
    pub fn change_password(&self, current: &str, next: &str) -> Result<()> {
        check_password(next)?;
        let env = read_envelope(&self.path)?;
        let (key, _) = unwrap(&env, current).map_err(|e| match e {
            VaultError::WrongPassword => VaultError::invalid("current", "Kata sandi saat ini salah"),
            e => e,
        })?;
        let mut g = self.open.lock().unwrap();
        let o = g.as_mut().ok_or(VaultError::Locked)?;
        if *key != *o.key {
            return Err(VaultError::Conflict("vault di disk berbeda dengan yang terbuka".into()));
        }
        o.env = wrap_key(&key, next)?;
        o.write(&self.path)
    }

    /// Reads the open data.
    pub fn read<T>(&self, f: impl FnOnce(&Data) -> T) -> Result<T> {
        let g = self.open.lock().unwrap();
        let o = g.as_ref().ok_or(VaultError::Locked)?;
        Ok(f(&o.data))
    }

    /// A copy of the open data.
    pub fn snapshot(&self) -> Result<Data> {
        self.read(|d| d.clone())
    }

    /// Changes the items: `f` works on a copy, which is kept and written
    /// only when `f` succeeds, so a failed change leaves the vault as it was.
    pub fn update<T>(&self, f: impl FnOnce(&mut Data) -> Result<T>) -> Result<T> {
        let mut g = self.open.lock().unwrap();
        let o = g.as_mut().ok_or(VaultError::Locked)?;
        let mut work = o.data.clone();
        let out = f(&mut work)?;
        let prev = std::mem::replace(&mut o.data, work);
        if let Err(e) = o.write(&self.path) {
            o.data = prev;
            return Err(e);
        }
        Ok(out)
    }

    /// Changes history or the activity log; written soon (see [`flush`]).
    pub fn note<T>(&self, f: impl FnOnce(&mut Data) -> T) -> Option<T> {
        let mut g = self.open.lock().unwrap();
        let o = g.as_mut()?;
        let out = f(&mut o.data);
        o.dirty = true;
        if o.written.elapsed() >= NOTE_WRITE_EVERY {
            let _ = o.write(&self.path);
        }
        Some(out)
    }

    /// Writes a copy of the vault file (encrypted with the current master
    /// password) to `to`.
    pub fn export(&self, to: &Path) -> Result<()> {
        let mut g = self.open.lock().unwrap();
        let o = g.as_mut().ok_or(VaultError::Locked)?;
        o.write(&self.path)?;
        std::fs::copy(&self.path, to)?;
        Ok(())
    }

    /// Replaces the open vault's items with those of the backup at `from`,
    /// opened with that backup's master password. The current master
    /// password, history and activity log stay.
    pub fn import(&self, from: &Path, password: &str) -> Result<ImportSummary> {
        let env = match read_envelope(from) {
            Err(VaultError::NoVault) => return Err(VaultError::NotFound("File")),
            r => r?,
        };
        let (_, src) = unwrap(&env, password).map_err(|e| match e {
            VaultError::WrongPassword => VaultError::invalid("password", "Kata sandi cadangan salah"),
            e => e,
        })?;
        let summary = ImportSummary {
            hosts: src.hosts.len(),
            groups: src.groups.len(),
            keychain: src.credentials.iter().filter(|c| c.in_keychain).count(),
            snippets: src.snippets.len(),
            proxies: src.proxies.len(),
            forwards: src.forwards.len(),
        };
        self.update(move |d| {
            d.groups = src.groups;
            d.hosts = src.hosts;
            d.credentials = src.credentials;
            d.proxies = src.proxies;
            d.snippets = src.snippets;
            d.forwards = src.forwards;
            d.known_hosts = src.known_hosts;
            d.log("vault.import", "", format!("{} host dipulihkan dari cadangan", summary.hosts));
            Ok(())
        })?;
        Ok(summary)
    }

    /// Deletes the vault file (a forgotten master password), and its .bak.
    pub fn reset(&self) -> Result<()> {
        let mut g = self.open.lock().unwrap();
        *g = None;
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let _ = std::fs::remove_file(self.path.with_extension("bak"));
        Ok(())
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_unlock_change_password() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.json");
        let v = Vault::new(&path);
        assert!(matches!(v.create("pendek"), Err(VaultError::Invalid { .. })));
        v.create("rahasia-sekali").unwrap();
        assert!(matches!(v.create("rahasia-sekali"), Err(VaultError::Exists)));
        v.update(|d| {
            d.log("test", "", "x");
            Ok(())
        })
        .unwrap();
        let key = v.data_key().unwrap();
        v.lock().unwrap();
        assert!(matches!(v.snapshot(), Err(VaultError::Locked)));

        assert!(matches!(v.unlock("salah-sandi"), Err(VaultError::WrongPassword)));
        v.unlock("rahasia-sekali").unwrap();
        assert_eq!(v.read(|d| d.activity.len()).unwrap(), 1);

        v.change_password("rahasia-sekali", "sandi-baru-123").unwrap();
        v.lock().unwrap();
        assert!(v.unlock("rahasia-sekali").is_err());
        v.unlock("sandi-baru-123").unwrap();
        v.lock().unwrap();
        // The remembered data key survives a password change.
        v.unlock_with_key(&key).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("\"test\""), "file is encrypted");
    }

    #[test]
    fn export_import() {
        let dir = tempfile::tempdir().unwrap();
        let a = Vault::new(dir.path().join("a.json"));
        a.create("sandi-vault-a").unwrap();
        a.update(|d| {
            crate::ops::create_snippet(d, "uptime", "uptime")?;
            Ok(())
        })
        .unwrap();
        let backup = dir.path().join("backup.orvault");
        a.export(&backup).unwrap();

        let b = Vault::new(dir.path().join("b.json"));
        b.create("sandi-vault-b").unwrap();
        assert!(matches!(b.import(&backup, "sandi-vault-b"), Err(VaultError::Invalid { field: "password", .. })));
        let s = b.import(&backup, "sandi-vault-a").unwrap();
        assert_eq!(s.snippets, 1);
        assert_eq!(b.read(|d| d.snippets[0].name.clone()).unwrap(), "uptime");
    }
}

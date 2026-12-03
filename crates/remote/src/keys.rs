//! SSH keys: making new pairs, reading the public half of a private key,
//! and installing a public key on a host (like ssh-copy-id).

use anyhow::{Result, anyhow, bail};
use russh::keys::ssh_key::{Algorithm, LineEnding, PrivateKey};

/// A new key pair.
#[derive(Clone, Debug)]
pub struct Pair {
    /// OpenSSH private key (encrypted when a passphrase was given).
    pub private_key: String,
    /// "ssh-ed25519 AAAA… comment"
    pub public_key: String,
    pub fingerprint: String,
}

/// Makes a key pair: kind "ed25519" or "rsa".
pub fn generate(kind: &str, passphrase: &str, comment: &str) -> Result<Pair> {
    let alg = match kind {
        "ed25519" => Algorithm::Ed25519,
        "rsa" => Algorithm::Rsa { hash: None },
        _ => bail!("jenis kunci tidak dikenal: {kind}"),
    };
    let mut rng = rand::rng();
    let mut key = PrivateKey::random(&mut rng, alg).map_err(|e| anyhow!("gagal membuat kunci: {e}"))?;
    key.set_comment(comment);
    let public_key = key.public_key().to_openssh().map_err(|e| anyhow!("{e}"))?;
    let fingerprint = key.public_key().fingerprint(Default::default()).to_string();
    let key = if passphrase.is_empty() { key } else { key.encrypt(&mut rng, passphrase).map_err(|e| anyhow!("gagal mengenkripsi kunci: {e}"))? };
    let private_key = key.to_openssh(LineEnding::LF).map_err(|e| anyhow!("{e}"))?.to_string();
    Ok(Pair { private_key, public_key, fingerprint })
}

/// The public key (OpenSSH line) of a private key in any format russh
/// reads, opened with `passphrase` when it is encrypted.
pub fn public_key_of(private_key: &str, passphrase: &str) -> Result<String> {
    let pass = (!passphrase.is_empty()).then_some(passphrase);
    let key = russh::keys::decode_secret_key(private_key.trim(), pass).map_err(|e| {
        let m = e.to_string();
        if pass.is_none() && m.to_lowercase().contains("encrypt") {
            anyhow!("private key terenkripsi: isi passphrase-nya")
        } else {
            anyhow!("private key tidak dapat dibaca: {m}")
        }
    })?;
    key.public_key().to_openssh().map_err(|e| anyhow!("{e}"))
}

/// Checks an OpenSSH public key line and returns it trimmed to one line.
pub fn authorized_line(public_key: &str) -> Result<String> {
    let line = public_key.lines().map(str::trim).find(|l| !l.is_empty()).ok_or_else(|| anyhow!("public key kosong"))?;
    russh::keys::ssh_key::PublicKey::from_openssh(line).map_err(|_| anyhow!("public key tidak valid"))?;
    Ok(line.to_string())
}

/// A shell command that adds `line` to ~/.ssh/authorized_keys once.
pub fn install_command(line: &str) -> String {
    let quoted = format!("'{}'", line.replace('\'', "'\\''"));
    format!(
        "umask 077; mkdir -p ~/.ssh && touch ~/.ssh/authorized_keys && (grep -qxF {quoted} ~/.ssh/authorized_keys || echo {quoted} >> ~/.ssh/authorized_keys) && echo OK"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_and_read_back() {
        let p = generate("ed25519", "", "uji@openremote").unwrap();
        assert!(p.public_key.starts_with("ssh-ed25519 "));
        assert_eq!(public_key_of(&p.private_key, "").unwrap().split_whitespace().nth(1), p.public_key.split_whitespace().nth(1));
        let e = generate("ed25519", "rahasia", "").unwrap();
        assert!(public_key_of(&e.private_key, "").is_err());
        assert!(public_key_of(&e.private_key, "rahasia").is_ok());
        assert_eq!(authorized_line(&format!("\n{}\n", p.public_key)).unwrap(), p.public_key);
        assert!(install_command("ssh-ed25519 AAA it's").contains("'ssh-ed25519 AAA it'\\''s'"));
    }
}

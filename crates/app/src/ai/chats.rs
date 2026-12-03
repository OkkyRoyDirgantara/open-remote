//! The assistant's chats, kept beside the vault file and encrypted with the
//! vault's key (so they open only while the vault is open). Screenshots are
//! not kept.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use or_ai::Message;
use or_vault::Vault;
use serde::{Deserialize, Serialize};

const AD: &str = "openremote-chat-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    /// The provider's id.
    pub provider: String,
    pub model: String,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
    pub messages: Vec<Message>,
    /// Why the last answer stopped early, if it did.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub updated: DateTime<Utc>,
}

fn dir(vault: &Vault) -> PathBuf {
    vault.path().parent().map(|p| p.join("chats")).unwrap_or_else(|| PathBuf::from("chats"))
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn save(vault: &Vault, chat: &Chat) -> Result<(), String> {
    if !valid(&chat.id) {
        return Err("chat tidak valid".into());
    }
    let mut c = chat.clone();
    c.messages = or_ai::strip_images(&c.messages);
    let plain = serde_json::to_vec(&c).map_err(|e| e.to_string())?;
    let sealed = vault.seal_extra(AD, &plain).map_err(|e| e.to_string())?;
    let d = dir(vault);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let path = d.join(format!("{}.bin", chat.id));
    let tmp = d.join(format!(".{}.tmp", chat.id));
    std::fs::write(&tmp, sealed).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| e.to_string())
}

pub fn load(vault: &Vault, id: &str) -> Option<Chat> {
    if !valid(id) {
        return None;
    }
    let sealed = std::fs::read(dir(vault).join(format!("{id}.bin"))).ok()?;
    let plain = vault.open_extra(AD, &sealed).ok()?;
    serde_json::from_slice(&plain).ok()
}

/// The chats, newest first (those another vault key sealed are skipped).
pub fn list(vault: &Vault) -> Vec<Summary> {
    let mut out: Vec<Summary> = std::fs::read_dir(dir(vault))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let id = name.strip_suffix(".bin")?;
            load(vault, id).map(|c| Summary { id: c.id, title: c.title, updated: c.updated })
        })
        .collect();
    out.sort_by_key(|c| std::cmp::Reverse(c.updated));
    out
}

pub fn delete(vault: &Vault, id: &str) {
    if valid(id) {
        let _ = std::fs::remove_file(dir(vault).join(format!("{id}.bin")));
    }
}

/// A title from the first message.
pub fn title_of(text: &str) -> String {
    let t: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut s: String = t.chars().take(60).collect();
    if t.chars().count() > 60 {
        s.push('…');
    }
    if s.is_empty() { "Tanpa judul".into() } else { s }
}

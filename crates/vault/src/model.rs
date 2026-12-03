//! What the vault holds.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type Id = Uuid;

/// Everything in the vault file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    pub groups: Vec<Group>,
    pub hosts: Vec<Host>,
    pub credentials: Vec<Credential>,
    pub proxies: Vec<Proxy>,
    pub snippets: Vec<Snippet>,
    pub forwards: Vec<Forward>,
    pub known_hosts: Vec<KnownHost>,
    pub sessions: Vec<SessionRecord>,
    pub activity: Vec<Activity>,
    pub next_event_id: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    /// Follow the group (the app's own proxy setting at the top).
    #[default]
    Inherit,
    Direct,
    Proxy,
}

/// A folder of hosts; groups nest.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Group {
    pub id: Id,
    #[serde(default)]
    pub parent_id: Option<Id>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    #[serde(default)]
    pub proxy_id: Option<Id>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Ssh,
    Rdp,
    Vnc,
}

impl Protocol {
    pub const ALL: [Protocol; 3] = [Protocol::Ssh, Protocol::Rdp, Protocol::Vnc];

    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Ssh => 22,
            Protocol::Rdp => 3389,
            Protocol::Vnc => 5900,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Protocol::Ssh => "SSH",
            Protocol::Rdp => "RDP",
            Protocol::Vnc => "VNC",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Protocol::Ssh => "ssh",
            Protocol::Rdp => "rdp",
            Protocol::Vnc => "vnc",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostKeyPolicy {
    /// Trust on first use: the first key seen is recorded, a later change is
    /// refused.
    #[default]
    Tofu,
    /// Only keys trusted beforehand (Known hosts) are accepted.
    Strict,
}

/// A protocol's client options (each protocol reads the ones it knows).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProtocolOptions {
    /// SSH, RDP, VNC: connect through this host's SSH server (one hop).
    pub jump_host_id: Option<Id>,
    /// SSH
    pub host_key_policy: HostKeyPolicy,
    /// SSH: run after the shell opens.
    pub startup_snippet_id: Option<Id>,
    /// RDP: any | nla | tls
    pub security: String,
    /// RDP: accept any TLS certificate.
    pub ignore_cert: bool,
    /// RDP
    pub domain: String,
    /// RDP: width x height ("" or "auto": the window's size).
    pub resolution: String,
    /// VNC: look only, send no input.
    pub view_only: bool,
}

/// One protocol of a host: its port, client options and the login it uses
/// (a keychain entry or one stored with the host).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostProtocol {
    pub protocol: Protocol,
    pub port: u16,
    #[serde(default)]
    pub options: ProtocolOptions,
    #[serde(default)]
    pub credential_id: Option<Id>,
}

/// One machine with the protocols it is reached with.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Host {
    pub id: Id,
    pub name: String,
    pub address: String,
    #[serde(default)]
    pub group_id: Option<Id>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub description: String,
    pub protocols: Vec<HostProtocol>,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    #[serde(default)]
    pub proxy_id: Option<Id>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Host {
    pub fn protocol(&self, p: Protocol) -> Option<&HostProtocol> {
        self.protocols.iter().find(|x| x.protocol == p)
    }

    pub fn has(&self, p: Protocol) -> bool {
        self.protocol(p).is_some()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    #[default]
    Password,
    PrivateKey,
}

/// A login: a keychain entry, or one stored with a host or a proxy
/// (`in_keychain` false).
#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    pub id: Id,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: CredentialKind,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub passphrase: String,
    #[serde(default)]
    pub public_key: String,
    pub in_keychain: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("username", &self.username)
            .field("in_keychain", &self.in_keychain)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    #[default]
    Socks5,
    Socks4,
    Http,
}

impl ProxyKind {
    pub fn label(self) -> &'static str {
        match self {
            ProxyKind::Socks5 => "SOCKS5",
            ProxyKind::Socks4 => "SOCKS4",
            ProxyKind::Http => "HTTP CONNECT",
        }
    }
}

/// A SOCKS or HTTP proxy hosts and groups may go through.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Proxy {
    pub id: Id,
    pub name: String,
    pub kind: ProxyKind,
    pub address: String,
    pub port: u16,
    #[serde(default)]
    pub credential_id: Option<Id>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A saved script.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snippet {
    pub id: Id,
    pub name: String,
    pub script: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForwardKind {
    /// A port here reaches a destination seen from the host.
    #[default]
    Local,
    /// A port on the host reaches a destination seen from here.
    Remote,
    /// A SOCKS proxy here whose connections leave from the host.
    Dynamic,
}

impl ForwardKind {
    pub fn label(self) -> &'static str {
        match self {
            ForwardKind::Local => "Lokal",
            ForwardKind::Remote => "Remote",
            ForwardKind::Dynamic => "Dinamis (SOCKS)",
        }
    }
}

/// A port forwarding rule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Forward {
    pub id: Id,
    pub host_id: Id,
    pub name: String,
    pub kind: ForwardKind,
    pub bind_address: String,
    pub bind_port: u16,
    #[serde(default)]
    pub dest_host: String,
    #[serde(default)]
    pub dest_port: u16,
    pub updated_at: DateTime<Utc>,
}

impl Forward {
    /// "127.0.0.1:8080 -> db:5432"
    pub fn describe(&self) -> String {
        let bind = format!("{}:{}", self.bind_address, self.bind_port);
        match self.kind {
            ForwardKind::Local => format!("L {bind} → {}:{}", self.dest_host, self.dest_port),
            ForwardKind::Remote => format!("R {bind} (host) → {}:{}", self.dest_host, self.dest_port),
            ForwardKind::Dynamic => format!("D {bind} (SOCKS)"),
        }
    }
}

/// A trusted SSH host key.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnownHost {
    pub id: Id,
    pub host_id: Id,
    pub key_type: String,
    pub fingerprint: String,
    #[serde(with = "crate::b64")]
    pub public_key: Vec<u8>,
    pub trusted_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionStatus {
    #[default]
    Active,
    Closed,
    Failed,
}

/// One connection in the history.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: Id,
    #[serde(default)]
    pub host_id: Option<Id>,
    pub host_name: String,
    pub host_address: String,
    /// ssh | sftp | rdp | vnc
    pub protocol: String,
    /// terminal | tunnel | exec
    pub purpose: String,
    pub status: SessionStatus,
    #[serde(default)]
    pub close_reason: String,
    #[serde(default)]
    pub bytes_in: u64,
    #[serde(default)]
    pub bytes_out: u64,
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub ended_at: Option<DateTime<Utc>>,
}

/// An entry of the activity log.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Activity {
    pub id: i64,
    pub action: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub detail: String,
    pub created_at: DateTime<Utc>,
}

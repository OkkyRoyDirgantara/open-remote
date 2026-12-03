//! What a session needs to connect: the host with its login, the jump host
//! and proxy on the way. Built from the vault for each connection and kept
//! in memory only.

use uuid::Uuid;

use crate::model::*;
use crate::{Result, VaultError};

/// The kind of session asked for. SFTP rides on the host's SSH entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionKind {
    Ssh,
    Sftp,
    Rdp,
    Vnc,
}

impl SessionKind {
    pub fn host_protocol(self) -> Protocol {
        match self {
            SessionKind::Ssh | SessionKind::Sftp => Protocol::Ssh,
            SessionKind::Rdp => Protocol::Rdp,
            SessionKind::Vnc => Protocol::Vnc,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            SessionKind::Ssh => "ssh",
            SessionKind::Sftp => "sftp",
            SessionKind::Rdp => "rdp",
            SessionKind::Vnc => "vnc",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SessionKind::Ssh => "SSH",
            SessionKind::Sftp => "SFTP",
            SessionKind::Rdp => "RDP",
            SessionKind::Vnc => "VNC",
        }
    }
}

/// A login typed when connecting, used instead of (or without) a stored
/// one.
#[derive(Clone, Default)]
pub struct TypedLogin {
    pub username: String,
    pub password: String,
}

#[derive(Clone)]
pub struct SessionRequest {
    pub host_id: Id,
    pub kind: SessionKind,
    /// A keychain entry to log in with instead of the stored login.
    pub credential_id: Option<Id>,
    pub typed: Option<TypedLogin>,
}

/// A trusted host key.
#[derive(Clone, Debug)]
pub struct KnownKey {
    pub key_type: String,
    pub fingerprint: String,
    pub public_key: Vec<u8>,
}

/// One server to connect to, with its login.
#[derive(Clone)]
pub struct Endpoint {
    pub host_id: Id,
    pub host_name: String,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub private_key: String,
    pub passphrase: String,
    pub options: ProtocolOptions,
    pub known_keys: Vec<KnownKey>,
}

impl Endpoint {
    pub fn addr(&self) -> String {
        if self.address.contains(':') { format!("[{}]:{}", self.address, self.port) } else { format!("{}:{}", self.address, self.port) }
    }

    pub fn has_secret(&self) -> bool {
        !self.password.is_empty() || !self.private_key.is_empty()
    }
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint").field("host", &self.host_name).field("addr", &self.addr()).field("username", &self.username).finish_non_exhaustive()
    }
}

/// How the first hop is reached.
#[derive(Clone, Debug, PartialEq)]
pub enum ProxyRoute {
    /// The app's own proxy setting.
    App,
    Direct,
    Proxy { name: String, kind: ProxyKind, address: String, port: u16, username: String, password: String },
}

/// Everything a session needs to connect.
#[derive(Clone, Debug)]
pub struct Grant {
    pub session_id: Id,
    pub kind: SessionKind,
    pub endpoint: Endpoint,
    /// The SSH server to connect through, if any.
    pub jump: Option<Endpoint>,
    pub proxy: ProxyRoute,
}

/// How `host` reaches its first hop: its own choice, else the nearest group
/// that made one, else the app's setting.
pub fn route_of(d: &Data, host: &Host) -> ProxyRoute {
    let (mut mode, mut proxy) = (host.proxy_mode, host.proxy_id);
    if mode == ProxyMode::Inherit {
        for g in d.group_path(host.group_id).into_iter().rev() {
            if g.proxy_mode != ProxyMode::Inherit {
                (mode, proxy) = (g.proxy_mode, g.proxy_id);
                break;
            }
        }
    }
    match (mode, proxy.and_then(|id| d.proxy(id))) {
        (ProxyMode::Direct, _) => ProxyRoute::Direct,
        (ProxyMode::Proxy, Some(p)) => {
            let login = p.credential_id.and_then(|c| d.credential(c));
            ProxyRoute::Proxy {
                name: p.name.clone(),
                kind: p.kind,
                address: p.address.clone(),
                port: p.port,
                username: login.map(|c| c.username.clone()).unwrap_or_default(),
                password: login.map(|c| c.secret.clone()).unwrap_or_default(),
            }
        }
        _ => ProxyRoute::App,
    }
}

fn endpoint(d: &Data, host: &Host, hp: &HostProtocol) -> Endpoint {
    let mut e = Endpoint {
        host_id: host.id,
        host_name: host.name.clone(),
        address: host.address.clone(),
        port: hp.port,
        username: String::new(),
        password: String::new(),
        private_key: String::new(),
        passphrase: String::new(),
        options: hp.options.clone(),
        known_keys: d
            .known_keys(host.id)
            .into_iter()
            .map(|k| KnownKey { key_type: k.key_type.clone(), fingerprint: k.fingerprint.clone(), public_key: k.public_key.clone() })
            .collect(),
    };
    if let Some(c) = hp.credential_id.and_then(|c| d.credential(c)) {
        apply_credential(&mut e, c);
    }
    e
}

fn apply_credential(e: &mut Endpoint, c: &Credential) {
    if !c.username.is_empty() {
        e.username = c.username.clone();
    }
    e.password.clear();
    e.private_key.clear();
    e.passphrase.clear();
    match c.kind {
        CredentialKind::Password => e.password = c.secret.clone(),
        CredentialKind::PrivateKey => {
            e.private_key = c.secret.clone();
            e.passphrase = c.passphrase.clone();
        }
    }
}

/// Builds the grant for a session. The login comes from (in order) a typed
/// password, the keychain entry asked for, or the one stored with the host;
/// without any, [`VaultError::CredentialsRequired`].
pub fn grant(d: &Data, req: &SessionRequest) -> Result<Grant> {
    let host = d.host(req.host_id).ok_or(VaultError::NotFound("Host"))?;
    let proto = req.kind.host_protocol();
    let hp = host
        .protocol(proto)
        .ok_or_else(|| VaultError::invalid("protocol", format!("Host ini tidak memiliki {}", proto.label())))?;
    let mut ep = endpoint(d, host, hp);
    if let Some(cid) = req.credential_id {
        let c = d.credential(cid).filter(|c| c.in_keychain).ok_or(VaultError::NotFound("Entri keychain"))?;
        apply_credential(&mut ep, c);
    }
    if let Some(t) = &req.typed {
        if !t.username.trim().is_empty() {
            ep.username = t.username.trim().to_string();
        }
        if !t.password.is_empty() {
            ep.password = t.password.clone();
            ep.private_key.clear();
            ep.passphrase.clear();
        }
    }
    // SSH and RDP need a username and a secret. VNC needs only a password,
    // and may go without one when the user leaves it empty in the prompt.
    let missing = if proto == Protocol::Vnc { !ep.has_secret() && req.typed.is_none() } else { ep.username.is_empty() || !ep.has_secret() };
    if missing {
        return Err(VaultError::CredentialsRequired);
    }

    let mut first = host;
    let jump = match hp.options.jump_host_id {
        None => None,
        Some(jid) => {
            let jh = d.host(jid).ok_or_else(|| VaultError::invalid("jump", "Jump host tidak ditemukan"))?;
            let jp = jh.protocol(Protocol::Ssh).ok_or_else(|| VaultError::invalid("jump", "Jump host tidak memiliki SSH"))?;
            let je = endpoint(d, jh, jp);
            if !je.has_secret() || je.username.is_empty() {
                return Err(VaultError::invalid("jump", format!("Simpan login SSH untuk jump host {} terlebih dahulu", jh.name)));
            }
            first = jh;
            Some(je)
        }
    };
    Ok(Grant { session_id: Uuid::new_v4(), kind: req.kind, endpoint: ep, jump, proxy: route_of(d, first) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::*;

    fn host(d: &mut Data, name: &str, auth: AuthInput, jump: Option<Id>, group: Option<Id>) -> Id {
        let mut options = ProtocolOptions::default();
        options.jump_host_id = jump;
        create_host(d, &HostInput {
            name: name.into(),
            address: "10.0.0.1".into(),
            group_id: group,
            protocols: vec![ProtocolInput { protocol: Protocol::Ssh, port: 22, options, auth }],
            ..Default::default()
        })
        .unwrap()
    }

    fn login(u: &str, p: &str) -> AuthInput {
        AuthInput::Inline(LoginInput { username: u.into(), secret: p.into(), ..Default::default() })
    }

    #[test]
    fn logins_and_jump() {
        let mut d = Data::default();
        let bare = host(&mut d, "bare", AuthInput::None, None, None);
        let req = |id, typed: Option<(&str, &str)>| SessionRequest {
            host_id: id,
            kind: SessionKind::Ssh,
            credential_id: None,
            typed: typed.map(|(u, p)| TypedLogin { username: u.into(), password: p.into() }),
        };
        assert!(matches!(grant(&d, &req(bare, None)), Err(VaultError::CredentialsRequired)));
        let g = grant(&d, &req(bare, Some(("root", "pw")))).unwrap();
        assert_eq!((g.endpoint.username.as_str(), g.endpoint.password.as_str()), ("root", "pw"));

        let jump = host(&mut d, "bastion", login("ops", "j"), None, None);
        let inner = host(&mut d, "inner", login("app", "i"), Some(jump), None);
        let g = grant(&d, &req(inner, None)).unwrap();
        assert_eq!(g.jump.as_ref().unwrap().username, "ops");
        let behind_bare = host(&mut d, "x", login("a", "b"), Some(bare), None);
        assert!(matches!(grant(&d, &req(behind_bare, None)), Err(VaultError::Invalid { field: "jump", .. })));
    }

    #[test]
    fn proxy_inherits_from_groups() {
        let mut d = Data::default();
        let px = create_proxy(&mut d, &ProxyInput { name: "kantor".into(), kind: ProxyKind::Socks5, address: "10.9.9.9".into(), port: 1080, username: "u".into(), password: "p".into(), clear_login: false }).unwrap();
        let top = create_group(&mut d, &GroupInput { name: "A".into(), proxy_mode: ProxyMode::Proxy, proxy_id: Some(px), ..Default::default() }).unwrap();
        let sub = create_group(&mut d, &GroupInput { name: "B".into(), parent_id: Some(top), ..Default::default() }).unwrap();
        let h = host(&mut d, "h", login("a", "b"), None, Some(sub));
        let r = route_of(&d, d.host(h).unwrap());
        assert!(matches!(r, ProxyRoute::Proxy { ref username, port: 1080, .. } if username == "u"));
        delete_proxy(&mut d, px).unwrap();
        assert_eq!(route_of(&d, d.host(h).unwrap()), ProxyRoute::App);
    }
}

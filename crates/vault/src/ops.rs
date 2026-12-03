//! Changes to the vault's items, with the checks a form needs. Every
//! function works on [`Data`] inside [`crate::Vault::update`].

use base64::Engine;
use chrono::Utc;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::model::*;
use crate::{Result, VaultError};

const MAX_SESSIONS: usize = 2000;
const MAX_ACTIVITY: usize = 5000;

// --- inputs ---------------------------------------------------------------------

/// A login typed in a form. An empty `secret` keeps the stored one.
#[derive(Clone, Default)]
pub struct LoginInput {
    pub kind: CredentialKind,
    pub username: String,
    pub secret: String,
    pub passphrase: String,
    /// The private key's public half (OpenSSH line), worked out by the
    /// caller when it parsed the key.
    pub public_key: String,
}

/// Which login a host's protocol uses.
#[derive(Clone)]
pub enum AuthInput {
    /// Leave it as it is.
    Keep,
    /// None: the app asks when connecting.
    None,
    /// A keychain entry.
    Keychain(Id),
    /// A login stored with the host.
    Inline(LoginInput),
}

#[derive(Clone)]
pub struct ProtocolInput {
    pub protocol: Protocol,
    pub port: u16,
    pub options: ProtocolOptions,
    pub auth: AuthInput,
}

#[derive(Clone, Default)]
pub struct HostInput {
    pub name: String,
    pub address: String,
    pub group_id: Option<Id>,
    pub tags: Vec<String>,
    pub description: String,
    pub protocols: Vec<ProtocolInput>,
    pub proxy_mode: ProxyMode,
    pub proxy_id: Option<Id>,
}

#[derive(Clone, Default)]
pub struct GroupInput {
    pub name: String,
    pub description: String,
    pub parent_id: Option<Id>,
    pub proxy_mode: ProxyMode,
    pub proxy_id: Option<Id>,
}

#[derive(Clone, Default)]
pub struct ProxyInput {
    pub name: String,
    pub kind: ProxyKind,
    pub address: String,
    pub port: u16,
    pub username: String,
    /// Empty keeps the stored password.
    pub password: String,
    /// Removes the stored login.
    pub clear_login: bool,
}

#[derive(Clone, Default)]
pub struct ForwardInput {
    pub host_id: Option<Id>,
    pub name: String,
    pub kind: ForwardKind,
    pub bind_address: String,
    pub bind_port: u16,
    pub dest_host: String,
    pub dest_port: u16,
}

// --- lookups and bookkeeping ---------------------------------------------------------

impl Data {
    /// Fills what older or hand-made files leave out, and closes sessions
    /// that were still open when the app stopped.
    pub fn normalize(&mut self) {
        for s in &mut self.sessions {
            if s.status == SessionStatus::Active {
                s.status = SessionStatus::Closed;
                s.close_reason = "aplikasi ditutup".into();
                s.ended_at.get_or_insert(s.started_at);
            }
        }
        if self.next_event_id < 1 {
            self.next_event_id = self.activity.iter().map(|a| a.id + 1).max().unwrap_or(1);
        }
    }

    pub fn host(&self, id: Id) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    pub fn host_mut(&mut self, id: Id) -> Option<&mut Host> {
        self.hosts.iter_mut().find(|h| h.id == id)
    }

    pub fn group(&self, id: Id) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn credential(&self, id: Id) -> Option<&Credential> {
        self.credentials.iter().find(|c| c.id == id)
    }

    pub fn proxy(&self, id: Id) -> Option<&Proxy> {
        self.proxies.iter().find(|p| p.id == id)
    }

    pub fn snippet(&self, id: Id) -> Option<&Snippet> {
        self.snippets.iter().find(|s| s.id == id)
    }

    /// Keychain entries, by name.
    pub fn keychain(&self) -> Vec<&Credential> {
        let mut v: Vec<_> = self.credentials.iter().filter(|c| c.in_keychain).collect();
        v.sort_by_key(|c| c.name.to_lowercase());
        v
    }

    /// How many host protocols use a keychain entry.
    pub fn usage_count(&self, credential: Id) -> usize {
        self.hosts.iter().flat_map(|h| &h.protocols).filter(|p| p.credential_id == Some(credential)).count()
    }

    /// The groups from the top down to `id`.
    pub fn group_path(&self, id: Option<Id>) -> Vec<&Group> {
        let mut out = Vec::new();
        let mut cur = id;
        while let Some(gid) = cur {
            let Some(g) = self.group(gid) else { break };
            if out.iter().any(|x: &&Group| x.id == g.id) {
                break;
            }
            out.insert(0, g);
            cur = g.parent_id;
        }
        out
    }

    /// `id` and every group below it.
    pub fn subtree(&self, id: Id) -> Vec<Id> {
        let mut out = vec![id];
        let mut i = 0;
        while i < out.len() {
            let cur = out[i];
            let children: Vec<Id> = self.groups.iter().filter(|g| g.parent_id == Some(cur) && !out.contains(&g.id)).map(|g| g.id).collect();
            out.extend(children);
            i += 1;
        }
        out
    }

    pub fn known_keys(&self, host: Id) -> Vec<&KnownHost> {
        self.known_hosts.iter().filter(|k| k.host_id == host).collect()
    }

    /// Appends an entry to the activity log.
    pub fn log(&mut self, action: &str, target: impl Into<String>, detail: impl Into<String>) {
        self.activity.push(Activity { id: self.next_event_id, action: action.into(), target: target.into(), detail: detail.into(), created_at: Utc::now() });
        self.next_event_id += 1;
        if self.activity.len() > MAX_ACTIVITY {
            let over = self.activity.len() - MAX_ACTIVITY;
            self.activity.drain(..over);
        }
    }

    fn remove_own_credential(&mut self, id: Option<Id>) {
        if let Some(id) = id {
            self.credentials.retain(|c| c.id != id || c.in_keychain);
        }
    }
}

// --- checks --------------------------------------------------------------------------

fn required(field: &'static str, label: &str, v: &str, max: usize) -> Result<String> {
    let v = v.trim();
    if v.is_empty() {
        return Err(VaultError::invalid(field, format!("{label} wajib diisi")));
    }
    if v.chars().count() > max {
        return Err(VaultError::invalid(field, format!("{label} paling panjang {max} karakter")));
    }
    Ok(v.to_string())
}

/// A host name or an IP address (v6 with or without brackets).
pub fn check_address(field: &'static str, v: &str) -> Result<String> {
    let v = required(field, "Alamat", v, 255)?;
    let bare = v.trim_start_matches('[').trim_end_matches(']');
    if bare.parse::<std::net::IpAddr>().is_ok() {
        return Ok(bare.to_string());
    }
    let ok = v.split('.').all(|label| {
        !label.is_empty() && label.len() <= 63 && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !label.starts_with('-')
    });
    if !ok {
        return Err(VaultError::invalid(field, "Alamat harus nama host atau alamat IP"));
    }
    Ok(v.to_ascii_lowercase())
}

fn check_port(field: &'static str, p: u16) -> Result<u16> {
    if p == 0 {
        return Err(VaultError::invalid(field, "Port wajib diisi (1-65535)"));
    }
    Ok(p)
}

fn check_proxy_ref(d: &Data, mode: ProxyMode, id: Option<Id>) -> Result<Option<Id>> {
    match mode {
        ProxyMode::Proxy => {
            let id = id.ok_or_else(|| VaultError::invalid("proxy_id", "Pilih proxy"))?;
            d.proxy(id).ok_or_else(|| VaultError::invalid("proxy_id", "Proxy tidak ditemukan"))?;
            Ok(Some(id))
        }
        _ => Ok(None),
    }
}

/// Checks a login and makes the credential it becomes (`prev` is the one
/// it replaces, whose secret stays when none is typed).
fn credential_from(name: String, login: &LoginInput, in_keychain: bool, prev: Option<&Credential>, field: &'static str) -> Result<Credential> {
    let now = Utc::now();
    let mut c = match prev {
        Some(p) => p.clone(),
        None => Credential {
            id: Uuid::new_v4(),
            name: String::new(),
            kind: login.kind,
            username: String::new(),
            secret: String::new(),
            passphrase: String::new(),
            public_key: String::new(),
            in_keychain,
            created_at: now,
            updated_at: now,
        },
    };
    c.name = name;
    c.username = login.username.trim().to_string();
    if c.username.chars().count() > 255 {
        return Err(VaultError::invalid(field, "Username terlalu panjang"));
    }
    let kind_changed = c.kind != login.kind;
    c.kind = login.kind;
    if !login.secret.is_empty() {
        c.secret = login.secret.clone();
        c.passphrase = if login.kind == CredentialKind::PrivateKey { login.passphrase.clone() } else { String::new() };
        c.public_key = if login.kind == CredentialKind::PrivateKey { login.public_key.trim().to_string() } else { String::new() };
    } else if kind_changed && prev.is_some_and(|p| !p.secret.is_empty()) {
        return Err(VaultError::invalid(field, "Isi password atau private key yang baru"));
    }
    if c.kind == CredentialKind::PrivateKey && !c.secret.is_empty() && !c.secret.contains("PRIVATE KEY") {
        return Err(VaultError::invalid(field, "Private key tidak dikenali (format OpenSSH atau PEM)"));
    }
    c.updated_at = now;
    Ok(c)
}

// --- groups ----------------------------------------------------------------------------

fn check_group(d: &Data, id: Option<Id>, input: &GroupInput) -> Result<Group> {
    let name = required("name", "Nama grup", &input.name, 100)?;
    if let Some(parent) = input.parent_id {
        d.group(parent).ok_or_else(|| VaultError::invalid("parent_id", "Grup induk tidak ditemukan"))?;
        if let Some(id) = id
            && d.subtree(id).contains(&parent)
        {
            return Err(VaultError::invalid("parent_id", "Grup tidak dapat berada di dalam dirinya sendiri"));
        }
    }
    let now = Utc::now();
    Ok(Group {
        id: id.unwrap_or_else(Uuid::new_v4),
        parent_id: input.parent_id,
        name,
        description: input.description.trim().to_string(),
        proxy_mode: input.proxy_mode,
        proxy_id: check_proxy_ref(d, input.proxy_mode, input.proxy_id)?,
        created_at: id.and_then(|id| d.group(id)).map_or(now, |g| g.created_at),
        updated_at: now,
    })
}

pub fn create_group(d: &mut Data, input: &GroupInput) -> Result<Id> {
    let g = check_group(d, None, input)?;
    let id = g.id;
    d.log("group.create", &g.name, "");
    d.groups.push(g);
    Ok(id)
}

pub fn update_group(d: &mut Data, id: Id, input: &GroupInput) -> Result<()> {
    d.group(id).ok_or(VaultError::NotFound("Grup"))?;
    let g = check_group(d, Some(id), input)?;
    d.log("group.update", &g.name, "");
    *d.groups.iter_mut().find(|x| x.id == id).unwrap() = g;
    Ok(())
}

/// Deletes a group and its subgroups; their hosts move to the top.
pub fn delete_group(d: &mut Data, id: Id) -> Result<()> {
    let name = d.group(id).ok_or(VaultError::NotFound("Grup"))?.name.clone();
    let doomed = d.subtree(id);
    d.groups.retain(|g| !doomed.contains(&g.id));
    for h in &mut d.hosts {
        if h.group_id.is_some_and(|g| doomed.contains(&g)) {
            h.group_id = None;
        }
    }
    d.log("group.delete", name, format!("{} subgrup ikut dihapus", doomed.len() - 1));
    Ok(())
}

// --- hosts -----------------------------------------------------------------------------

fn check_jump(d: &Data, host: Option<Id>, p: &ProtocolInput) -> Result<()> {
    let Some(jump) = p.options.jump_host_id else { return Ok(()) };
    let bad = |m: &str| VaultError::invalid("protocols", format!("{}: {m}", p.protocol.label()));
    if Some(jump) == host {
        return Err(bad("host tidak dapat menjadi jump host bagi dirinya sendiri"));
    }
    let j = d.host(jump).ok_or_else(|| bad("jump host tidak ditemukan"))?;
    let ssh = j.protocol(Protocol::Ssh).ok_or_else(|| bad("jump host tidak memiliki SSH"))?;
    if ssh.options.jump_host_id.is_some() {
        return Err(bad("jump host tidak boleh memakai jump host lagi"));
    }
    Ok(())
}

/// Checks a host form; logins are applied by [`apply_protocols`].
fn check_host(d: &Data, id: Option<Id>, input: &HostInput) -> Result<()> {
    if input.protocols.is_empty() {
        return Err(VaultError::invalid("protocols", "Pilih minimal satu protokol"));
    }
    for (i, p) in input.protocols.iter().enumerate() {
        if input.protocols[..i].iter().any(|q| q.protocol == p.protocol) {
            return Err(VaultError::invalid("protocols", format!("Protokol {} ditulis lebih dari sekali", p.protocol.label())));
        }
        check_port("port", p.port)?;
        check_jump(d, id, p)?;
        if let AuthInput::Keychain(cid) = &p.auth
            && !d.credential(*cid).is_some_and(|c| c.in_keychain)
        {
            return Err(VaultError::invalid("auth", "Entri keychain tidak ditemukan"));
        }
        if p.protocol == Protocol::Rdp && !matches!(p.options.security.as_str(), "" | "any" | "nla" | "tls") {
            return Err(VaultError::invalid("security", "Mode keamanan RDP tidak dikenal"));
        }
    }
    if let Some(g) = input.group_id {
        d.group(g).ok_or_else(|| VaultError::invalid("group_id", "Grup tidak ditemukan"))?;
    }
    if input.tags.len() > 20 {
        return Err(VaultError::invalid("tags", "Paling banyak 20 tag"));
    }
    Ok(())
}

fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim();
        if !t.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            out.push(t.chars().take(40).collect());
        }
    }
    out
}

/// Writes the protocols of host `id` from the form, creating, updating or
/// removing the logins stored with it.
fn apply_protocols(d: &mut Data, id: Id, host_name: &str, protos: &[ProtocolInput]) -> Result<Vec<HostProtocol>> {
    let prev: Vec<HostProtocol> = d.host(id).map(|h| h.protocols.clone()).unwrap_or_default();
    let mut out = Vec::new();
    for p in protos {
        let before = prev.iter().find(|x| x.protocol == p.protocol);
        let before_cred = before.and_then(|b| b.credential_id);
        let own_before = before_cred.and_then(|c| d.credential(c)).filter(|c| !c.in_keychain).cloned();
        let credential_id = match &p.auth {
            AuthInput::Keep => before_cred,
            AuthInput::None => {
                d.remove_own_credential(own_before.map(|c| c.id));
                None
            }
            AuthInput::Keychain(cid) => {
                d.remove_own_credential(own_before.map(|c| c.id));
                Some(*cid)
            }
            AuthInput::Inline(login) => {
                let mut login = login.clone();
                if p.protocol == Protocol::Vnc {
                    login.kind = CredentialKind::Password;
                }
                if login.secret.is_empty() && login.username.trim().is_empty() && own_before.is_none() {
                    None
                } else {
                    let name = format!("{host_name} ({})", p.protocol.key());
                    let c = credential_from(name, &login, false, own_before.as_ref(), "auth")?;
                    let cid = c.id;
                    match d.credentials.iter_mut().find(|x| x.id == cid) {
                        Some(slot) => *slot = c,
                        None => d.credentials.push(c),
                    }
                    Some(cid)
                }
            }
        };
        out.push(HostProtocol { protocol: p.protocol, port: p.port, options: p.options.clone(), credential_id });
    }
    // Protocols taken off the host take their own logins along.
    for b in &prev {
        if !protos.iter().any(|p| p.protocol == b.protocol) {
            if let Some(c) = b.credential_id.and_then(|c| d.credential(c)).filter(|c| !c.in_keychain).map(|c| c.id) {
                d.remove_own_credential(Some(c));
            }
        }
    }
    out.sort_by_key(|p| p.protocol);
    Ok(out)
}

pub fn create_host(d: &mut Data, input: &HostInput) -> Result<Id> {
    check_host(d, None, input)?;
    let name = required("name", "Nama", &input.name, 100)?;
    let address = check_address("address", &input.address)?;
    let proxy_id = check_proxy_ref(d, input.proxy_mode, input.proxy_id)?;
    let id = Uuid::new_v4();
    let protocols = apply_protocols(d, id, &name, &input.protocols)?;
    let now = Utc::now();
    d.log("host.create", &name, &address);
    d.hosts.push(Host {
        id,
        name,
        address,
        group_id: input.group_id,
        tags: clean_tags(&input.tags),
        description: input.description.trim().to_string(),
        protocols,
        proxy_mode: input.proxy_mode,
        proxy_id,
        created_at: now,
        updated_at: now,
    });
    Ok(id)
}

pub fn update_host(d: &mut Data, id: Id, input: &HostInput) -> Result<()> {
    d.host(id).ok_or(VaultError::NotFound("Host"))?;
    check_host(d, Some(id), input)?;
    let name = required("name", "Nama", &input.name, 100)?;
    let address = check_address("address", &input.address)?;
    let proxy_id = check_proxy_ref(d, input.proxy_mode, input.proxy_id)?;
    let protocols = apply_protocols(d, id, &name, &input.protocols)?;
    // Another host using this one as its jump host needs its SSH.
    if !protocols.iter().any(|p| p.protocol == Protocol::Ssh)
        && d.hosts.iter().flat_map(|h| &h.protocols).any(|p| p.options.jump_host_id == Some(id))
    {
        return Err(VaultError::invalid("protocols", "Host ini dipakai sebagai jump host; SSH-nya tidak dapat dihapus"));
    }
    d.log("host.update", &name, &address);
    let h = d.host_mut(id).unwrap();
    h.name = name;
    h.address = address;
    h.group_id = input.group_id;
    h.tags = clean_tags(&input.tags);
    h.description = input.description.trim().to_string();
    h.protocols = protocols;
    h.proxy_mode = input.proxy_mode;
    h.proxy_id = proxy_id;
    h.updated_at = Utc::now();
    Ok(())
}

/// Deletes a host with its own logins, forwarding rules and trusted keys.
/// Hosts that used it as their jump host connect directly afterwards.
pub fn delete_host(d: &mut Data, id: Id) -> Result<()> {
    let h = d.host(id).ok_or(VaultError::NotFound("Host"))?.clone();
    for p in &h.protocols {
        d.remove_own_credential(p.credential_id);
    }
    d.hosts.retain(|x| x.id != id);
    d.forwards.retain(|f| f.host_id != id);
    d.known_hosts.retain(|k| k.host_id != id);
    for other in &mut d.hosts {
        for p in &mut other.protocols {
            if p.options.jump_host_id == Some(id) {
                p.options.jump_host_id = None;
            }
        }
    }
    d.log("host.delete", h.name, h.address);
    Ok(())
}

/// Copies a host ("Nama (salinan)"), with copies of its own logins.
pub fn duplicate_host(d: &mut Data, id: Id) -> Result<Id> {
    let src = d.host(id).ok_or(VaultError::NotFound("Host"))?.clone();
    let mut name = format!("{} (salinan)", src.name);
    let mut n = 2;
    while d.hosts.iter().any(|h| h.name == name) {
        name = format!("{} (salinan {n})", src.name);
        n += 1;
    }
    let mut h = src.clone();
    h.id = Uuid::new_v4();
    h.name = name.clone();
    h.created_at = Utc::now();
    h.updated_at = h.created_at;
    for p in &mut h.protocols {
        if let Some(c) = p.credential_id.and_then(|c| d.credential(c)).filter(|c| !c.in_keychain).cloned() {
            let mut copy = c;
            copy.id = Uuid::new_v4();
            copy.name = format!("{name} ({})", p.protocol.key());
            p.credential_id = Some(copy.id);
            d.credentials.push(copy);
        }
    }
    let new_id = h.id;
    d.hosts.push(h);
    d.log("host.duplicate", &name, &src.address);
    Ok(new_id)
}

/// Keeps a login typed when connecting ("Simpan login") with the host.
pub fn save_login(d: &mut Data, host: Id, protocol: Protocol, auth: AuthInput) -> Result<()> {
    let h = d.host(host).ok_or(VaultError::NotFound("Host"))?;
    let name = h.name.clone();
    let mut protos: Vec<ProtocolInput> = h
        .protocols
        .iter()
        .map(|p| ProtocolInput { protocol: p.protocol, port: p.port, options: p.options.clone(), auth: AuthInput::Keep })
        .collect();
    let p = protos.iter_mut().find(|p| p.protocol == protocol).ok_or(VaultError::NotFound("Protokol"))?;
    p.auth = auth;
    let protocols = apply_protocols(d, host, &name, &protos)?;
    let h = d.host_mut(host).unwrap();
    h.protocols = protocols;
    h.updated_at = Utc::now();
    d.log("login.save", name, protocol.label());
    Ok(())
}

// --- keychain --------------------------------------------------------------------------

pub fn create_key(d: &mut Data, name: &str, login: &LoginInput) -> Result<Id> {
    let name = required("name", "Nama", name, 100)?;
    if login.secret.is_empty() {
        return Err(VaultError::invalid("secret", match login.kind {
            CredentialKind::Password => "Password wajib diisi",
            CredentialKind::PrivateKey => "Private key wajib diisi",
        }));
    }
    let c = credential_from(name, login, true, None, "secret")?;
    let id = c.id;
    d.log("keychain.create", &c.name, "");
    d.credentials.push(c);
    Ok(id)
}

pub fn update_key(d: &mut Data, id: Id, name: &str, login: &LoginInput) -> Result<()> {
    let prev = d.credential(id).filter(|c| c.in_keychain).ok_or(VaultError::NotFound("Entri keychain"))?.clone();
    let name = required("name", "Nama", name, 100)?;
    let c = credential_from(name, login, true, Some(&prev), "secret")?;
    d.log("keychain.update", &c.name, "");
    *d.credentials.iter_mut().find(|x| x.id == id).unwrap() = c;
    Ok(())
}

/// Deletes a keychain entry; hosts that used it ask for a login again.
pub fn delete_key(d: &mut Data, id: Id) -> Result<()> {
    let c = d.credential(id).filter(|c| c.in_keychain).ok_or(VaultError::NotFound("Entri keychain"))?.clone();
    d.credentials.retain(|x| x.id != id);
    for h in &mut d.hosts {
        for p in &mut h.protocols {
            if p.credential_id == Some(id) {
                p.credential_id = None;
            }
        }
    }
    d.log("keychain.delete", c.name, "");
    Ok(())
}

// --- proxies -----------------------------------------------------------------------------

fn apply_proxy(d: &mut Data, prev: Option<&Proxy>, input: &ProxyInput) -> Result<Proxy> {
    let name = required("name", "Nama", &input.name, 100)?;
    let address = check_address("address", &input.address)?;
    let port = check_port("port", input.port)?;
    let now = Utc::now();
    let mut p = prev.cloned().unwrap_or(Proxy {
        id: Uuid::new_v4(),
        name: String::new(),
        kind: input.kind,
        address: String::new(),
        port,
        credential_id: None,
        created_at: now,
        updated_at: now,
    });
    p.name = name;
    p.kind = input.kind;
    p.address = address;
    p.port = port;
    p.updated_at = now;
    let old = p.credential_id.and_then(|c| d.credential(c)).cloned();
    let wants_login = !input.clear_login && (!input.username.trim().is_empty() || !input.password.is_empty() || old.is_some());
    if input.kind == ProxyKind::Socks4 && !input.password.is_empty() {
        return Err(VaultError::invalid("password", "SOCKS4 tidak memakai password"));
    }
    if wants_login {
        let login = LoginInput { kind: CredentialKind::Password, username: input.username.clone(), secret: input.password.clone(), ..Default::default() };
        let c = credential_from(format!("proxy {}", p.name), &login, false, old.as_ref(), "password")?;
        p.credential_id = Some(c.id);
        match d.credentials.iter_mut().find(|x| x.id == c.id) {
            Some(slot) => *slot = c,
            None => d.credentials.push(c),
        }
    } else {
        d.remove_own_credential(old.map(|c| c.id));
        p.credential_id = None;
    }
    Ok(p)
}

pub fn create_proxy(d: &mut Data, input: &ProxyInput) -> Result<Id> {
    let p = apply_proxy(d, None, input)?;
    let id = p.id;
    d.log("proxy.create", &p.name, format!("{} {}:{}", p.kind.label(), p.address, p.port));
    d.proxies.push(p);
    Ok(id)
}

pub fn update_proxy(d: &mut Data, id: Id, input: &ProxyInput) -> Result<()> {
    let prev = d.proxy(id).ok_or(VaultError::NotFound("Proxy"))?.clone();
    let p = apply_proxy(d, Some(&prev), input)?;
    d.log("proxy.update", &p.name, "");
    *d.proxies.iter_mut().find(|x| x.id == id).unwrap() = p;
    Ok(())
}

/// Deletes a proxy; hosts and groups that used it follow their group again.
pub fn delete_proxy(d: &mut Data, id: Id) -> Result<()> {
    let p = d.proxy(id).ok_or(VaultError::NotFound("Proxy"))?.clone();
    d.remove_own_credential(p.credential_id);
    d.proxies.retain(|x| x.id != id);
    for h in &mut d.hosts {
        if h.proxy_id == Some(id) {
            h.proxy_id = None;
            h.proxy_mode = ProxyMode::Inherit;
        }
    }
    for g in &mut d.groups {
        if g.proxy_id == Some(id) {
            g.proxy_id = None;
            g.proxy_mode = ProxyMode::Inherit;
        }
    }
    d.log("proxy.delete", p.name, "");
    Ok(())
}

// --- snippets ----------------------------------------------------------------------------

pub fn create_snippet(d: &mut Data, name: &str, script: &str) -> Result<Id> {
    let name = required("name", "Nama", name, 100)?;
    if script.trim().is_empty() {
        return Err(VaultError::invalid("script", "Isi snippet wajib diisi"));
    }
    let now = Utc::now();
    let id = Uuid::new_v4();
    d.log("snippet.create", &name, "");
    d.snippets.push(Snippet { id, name, script: script.to_string(), created_at: now, updated_at: now });
    Ok(id)
}

pub fn update_snippet(d: &mut Data, id: Id, name: &str, script: &str) -> Result<()> {
    let name = required("name", "Nama", name, 100)?;
    if script.trim().is_empty() {
        return Err(VaultError::invalid("script", "Isi snippet wajib diisi"));
    }
    let s = d.snippets.iter_mut().find(|s| s.id == id).ok_or(VaultError::NotFound("Snippet"))?;
    s.name = name.clone();
    s.script = script.to_string();
    s.updated_at = Utc::now();
    d.log("snippet.update", name, "");
    Ok(())
}

pub fn delete_snippet(d: &mut Data, id: Id) -> Result<()> {
    let s = d.snippet(id).ok_or(VaultError::NotFound("Snippet"))?.name.clone();
    d.snippets.retain(|x| x.id != id);
    for h in &mut d.hosts {
        for p in &mut h.protocols {
            if p.options.startup_snippet_id == Some(id) {
                p.options.startup_snippet_id = None;
            }
        }
    }
    d.log("snippet.delete", s, "");
    Ok(())
}

// --- port forwarding --------------------------------------------------------------------

fn check_forward(d: &Data, id: Id, input: &ForwardInput) -> Result<Forward> {
    let host_id = input.host_id.ok_or_else(|| VaultError::invalid("host_id", "Pilih host"))?;
    d.host(host_id).filter(|h| h.has(Protocol::Ssh)).ok_or_else(|| VaultError::invalid("host_id", "Host harus memiliki SSH"))?;
    let name = required("name", "Nama", &input.name, 100)?;
    let bind_address = if input.bind_address.trim().is_empty() { "127.0.0.1".to_string() } else { check_address("bind_address", &input.bind_address)? };
    let bind_port = check_port("bind_port", input.bind_port)?;
    let (dest_host, dest_port) = if input.kind == ForwardKind::Dynamic {
        (String::new(), 0)
    } else {
        if input.dest_host.trim().is_empty() || input.dest_port == 0 {
            return Err(VaultError::invalid("dest_host", "Tujuan wajib diisi"));
        }
        (check_address("dest_host", &input.dest_host)?, input.dest_port)
    };
    if d.forwards.iter().any(|f| f.id != id && f.kind != ForwardKind::Remote && input.kind != ForwardKind::Remote && f.bind_port == bind_port && f.bind_address == bind_address) {
        return Err(VaultError::invalid("bind_port", "Port ini sudah dipakai aturan lain"));
    }
    Ok(Forward { id, host_id, name, kind: input.kind, bind_address, bind_port, dest_host, dest_port, updated_at: Utc::now() })
}

pub fn create_forward(d: &mut Data, input: &ForwardInput) -> Result<Id> {
    let f = check_forward(d, Uuid::new_v4(), input)?;
    let id = f.id;
    d.log("forward.create", &f.name, f.describe());
    d.forwards.push(f);
    Ok(id)
}

pub fn update_forward(d: &mut Data, id: Id, input: &ForwardInput) -> Result<()> {
    if !d.forwards.iter().any(|f| f.id == id) {
        return Err(VaultError::NotFound("Aturan"));
    }
    let f = check_forward(d, id, input)?;
    d.log("forward.update", &f.name, f.describe());
    *d.forwards.iter_mut().find(|x| x.id == id).unwrap() = f;
    Ok(())
}

pub fn delete_forward(d: &mut Data, id: Id) -> Result<()> {
    let f = d.forwards.iter().find(|f| f.id == id).ok_or(VaultError::NotFound("Aturan"))?.clone();
    d.forwards.retain(|x| x.id != id);
    let what = f.describe();
    d.log("forward.delete", f.name, what);
    Ok(())
}

// --- known hosts ---------------------------------------------------------------------------

/// The key type named in an SSH public key blob, and its SHA256 fingerprint.
pub fn describe_key(blob: &[u8]) -> Result<(String, String)> {
    let bad = || VaultError::invalid("public_key", "Public key tidak valid");
    if blob.len() < 4 {
        return Err(bad());
    }
    let n = u32::from_be_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
    let kt = blob.get(4..4 + n).ok_or_else(bad)?;
    let key_type = String::from_utf8(kt.to_vec()).map_err(|_| bad())?;
    let fp = base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(blob));
    Ok((key_type, format!("SHA256:{fp}")))
}

/// Trusts a key for a host (from a scan or by hand). It replaces a trusted
/// key of the same type.
pub fn trust_key(d: &mut Data, host: Id, blob: &[u8]) -> Result<KnownHost> {
    let name = d.host(host).ok_or(VaultError::NotFound("Host"))?.name.clone();
    let (key_type, fingerprint) = describe_key(blob)?;
    d.known_hosts.retain(|k| !(k.host_id == host && k.key_type == key_type));
    let k = KnownHost { id: Uuid::new_v4(), host_id: host, key_type, fingerprint, public_key: blob.to_vec(), trusted_at: Utc::now() };
    d.log("hostkey.trust", name, format!("{} {}", k.key_type, k.fingerprint));
    d.known_hosts.push(k.clone());
    Ok(k)
}

/// Records the first key a host showed (trust on first use). A different
/// key of the same type, or any key when others are trusted, is refused.
pub fn learn_key(d: &mut Data, host: Id, blob: &[u8]) -> Result<()> {
    let (key_type, fingerprint) = describe_key(blob)?;
    let known = d.known_keys(host);
    if known.iter().any(|k| k.public_key == blob) {
        return Ok(());
    }
    if !known.is_empty() {
        return Err(VaultError::Conflict(format!("host key berbeda dengan yang dipercaya ({fingerprint})")));
    }
    let name = d.host(host).map(|h| h.name.clone()).unwrap_or_default();
    d.log("hostkey.learn", name, format!("{key_type} {fingerprint}"));
    d.known_hosts.push(KnownHost { id: Uuid::new_v4(), host_id: host, key_type, fingerprint, public_key: blob.to_vec(), trusted_at: Utc::now() });
    Ok(())
}

pub fn delete_known_host(d: &mut Data, id: Id) -> Result<()> {
    let k = d.known_hosts.iter().find(|k| k.id == id).ok_or(VaultError::NotFound("Host key"))?.clone();
    d.known_hosts.retain(|x| x.id != id);
    let name = d.host(k.host_id).map(|h| h.name.clone()).unwrap_or_default();
    d.log("hostkey.delete", name, k.fingerprint);
    Ok(())
}

// --- history ---------------------------------------------------------------------------------

pub fn session_started(d: &mut Data, rec: SessionRecord) {
    d.sessions.push(rec);
    if d.sessions.len() > MAX_SESSIONS {
        let over = d.sessions.len() - MAX_SESSIONS;
        d.sessions.drain(..over);
    }
}

pub fn session_ended(d: &mut Data, id: Id, failed: bool, reason: &str, bytes_in: u64, bytes_out: u64) {
    if let Some(s) = d.sessions.iter_mut().rev().find(|s| s.id == id) {
        s.status = if failed { SessionStatus::Failed } else { SessionStatus::Closed };
        s.close_reason = reason.to_string();
        s.bytes_in = bytes_in;
        s.bytes_out = bytes_out;
        s.ended_at = Some(Utc::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh_host(name: &str, auth: AuthInput) -> HostInput {
        HostInput {
            name: name.into(),
            address: "10.0.0.5".into(),
            protocols: vec![ProtocolInput { protocol: Protocol::Ssh, port: 22, options: Default::default(), auth }],
            ..Default::default()
        }
    }

    fn pw(user: &str, secret: &str) -> AuthInput {
        AuthInput::Inline(LoginInput { username: user.into(), secret: secret.into(), ..Default::default() })
    }

    #[test]
    fn host_logins_follow_the_host() {
        let mut d = Data::default();
        let id = create_host(&mut d, &ssh_host("web", pw("root", "s3cret"))).unwrap();
        assert_eq!(d.credentials.len(), 1);
        let cid = d.host(id).unwrap().protocols[0].credential_id.unwrap();
        // An empty secret keeps the stored one; the username changes.
        update_host(&mut d, id, &ssh_host("web", pw("admin", ""))).unwrap();
        let c = d.credential(cid).unwrap();
        assert_eq!((c.username.as_str(), c.secret.as_str()), ("admin", "s3cret"));
        let dup = duplicate_host(&mut d, id).unwrap();
        assert_eq!(d.host(dup).unwrap().name, "web (salinan)");
        assert_eq!(d.credentials.len(), 2, "the copy has its own login");
        delete_host(&mut d, id).unwrap();
        assert_eq!(d.credentials.len(), 1);
        update_host(&mut d, dup, &ssh_host("web2", AuthInput::None)).unwrap();
        assert!(d.credentials.is_empty());
    }

    #[test]
    fn checks() {
        let mut d = Data::default();
        assert_eq!(create_host(&mut d, &ssh_host("", AuthInput::None)).unwrap_err().field(), Some("name"));
        let mut h = ssh_host("x", AuthInput::None);
        h.address = "bad host!".into();
        assert_eq!(create_host(&mut d, &h).unwrap_err().field(), Some("address"));
        let a = create_host(&mut d, &ssh_host("a", AuthInput::None)).unwrap();
        let mut b = ssh_host("b", AuthInput::None);
        b.protocols[0].options.jump_host_id = Some(a);
        let b = create_host(&mut d, &b).unwrap();
        let mut c = ssh_host("c", AuthInput::None);
        c.protocols[0].options.jump_host_id = Some(b);
        assert!(create_host(&mut d, &c).is_err(), "no second hop");
        delete_host(&mut d, a).unwrap();
        assert_eq!(d.host(b).unwrap().protocols[0].options.jump_host_id, None);
    }

    #[test]
    fn groups_nest_and_delete() {
        let mut d = Data::default();
        let top = create_group(&mut d, &GroupInput { name: "Kantor".into(), ..Default::default() }).unwrap();
        let sub = create_group(&mut d, &GroupInput { name: "DB".into(), parent_id: Some(top), ..Default::default() }).unwrap();
        assert!(update_group(&mut d, top, &GroupInput { name: "Kantor".into(), parent_id: Some(sub), ..Default::default() }).is_err());
        let mut h = ssh_host("db1", AuthInput::None);
        h.group_id = Some(sub);
        let h = create_host(&mut d, &h).unwrap();
        assert_eq!(d.group_path(Some(sub)).iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Kantor", "DB"]);
        delete_group(&mut d, top).unwrap();
        assert!(d.groups.is_empty());
        assert_eq!(d.host(h).unwrap().group_id, None);
    }

    #[test]
    fn tofu() {
        let mut d = Data::default();
        let h = create_host(&mut d, &ssh_host("a", AuthInput::None)).unwrap();
        let key = |t: &str, body: &[u8]| {
            let mut b = (t.len() as u32).to_be_bytes().to_vec();
            b.extend_from_slice(t.as_bytes());
            b.extend_from_slice(body);
            b
        };
        learn_key(&mut d, h, &key("ssh-ed25519", b"one")).unwrap();
        learn_key(&mut d, h, &key("ssh-ed25519", b"one")).unwrap();
        assert!(matches!(learn_key(&mut d, h, &key("ssh-ed25519", b"two")), Err(VaultError::Conflict(_))));
        assert_eq!(d.known_hosts.len(), 1);
        assert!(d.known_hosts[0].fingerprint.starts_with("SHA256:"));
        trust_key(&mut d, h, &key("ssh-ed25519", b"two")).unwrap();
        assert_eq!(d.known_hosts.len(), 1, "replaced");
    }

    #[test]
    fn keychain_delete_unlinks() {
        let mut d = Data::default();
        let k = create_key(&mut d, "root", &LoginInput { username: "root".into(), secret: "pw".into(), ..Default::default() }).unwrap();
        let h = create_host(&mut d, &ssh_host("a", AuthInput::Keychain(k))).unwrap();
        assert_eq!(d.usage_count(k), 1);
        delete_key(&mut d, k).unwrap();
        assert_eq!(d.host(h).unwrap().protocols[0].credential_id, None);
    }
}

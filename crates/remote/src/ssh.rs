//! An SSH connection to a host, directly, through a proxy or through a jump
//! host, with the host key checked against the vault.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use or_vault::{Endpoint, Grant, HostKeyPolicy, Id};
use russh::client::{self, Handle, Msg, Session};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelStream};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::dial::{self, AppProxy};
use crate::log::ConnLog;

/// Records the first key of a host (trust on first use): host id and the
/// key's SSH wire format. An error refuses the key.
pub type LearnKey = Arc<dyn Fn(Id, &[u8]) -> Result<(), String> + Send + Sync>;

/// What connections need from the app.
#[derive(Clone)]
pub struct Context {
    pub app_proxy: AppProxy,
    /// Hosts the app proxy is not used for ("*.lan, 10.0.0.0/8, intranet").
    pub no_proxy: Vec<String>,
    pub learn_key: LearnKey,
}

impl Default for Context {
    fn default() -> Self {
        Context { app_proxy: AppProxy::None, no_proxy: Vec::new(), learn_key: Arc::new(|_, _| Ok(())) }
    }
}

/// Remote forwarding rules: (address, port) the server listens on → where
/// connections go from here.
pub type RemoteRoutes = Arc<Mutex<HashMap<(String, u32), (String, u16)>>>;

pub struct ClientHandler {
    host_id: Id,
    host_name: String,
    policy: HostKeyPolicy,
    known: Vec<or_vault::KnownKey>,
    learn: LearnKey,
    /// Why the key was refused, for the error message.
    refusal: Arc<Mutex<Option<String>>>,
    log: ConnLog,
    routes: RemoteRoutes,
}

impl client::Handler for ClientHandler {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let key = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(c) => c.public_key().clone().into(),
        };
        let blob = key.to_bytes().map_err(|e| anyhow!("host key tidak valid: {e}"))?;
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        let kt = key.algorithm().to_string();
        if self.known.iter().any(|k| k.public_key == blob) {
            self.log.ok(format!("Host key cocok dengan yang dipercaya ({kt} {fp})"));
            return Ok(true);
        }
        let refuse = |why: String| {
            *self.refusal.lock().unwrap() = Some(why);
            Ok(false)
        };
        if let Some(k) = self.known.first() {
            return refuse(format!(
                "Host key {} berbeda dengan yang dipercaya!\nDipercaya: {} {}\nDiterima:  {kt} {fp}",
                self.host_name, k.key_type, k.fingerprint
            ));
        }
        if self.policy == HostKeyPolicy::Strict {
            return refuse(format!("Host key {} belum dipercaya ({kt} {fp}); percayai dulu di Known hosts", self.host_name));
        }
        if let Err(e) = (self.learn)(self.host_id, &blob) {
            return refuse(format!("Host key {fp}: {e}"));
        }
        self.log.ok(format!("Host key baru {kt} {fp} dicatat sebagai dipercaya"));
        Ok(true)
    }

    async fn auth_banner(&mut self, banner: &str, _session: &mut Session) -> Result<(), Self::Error> {
        let b = banner.trim();
        if !b.is_empty() {
            self.log.info(format!("Pesan dari server: {}", clip(b, 500)));
        }
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let dest = self.routes.lock().unwrap().get(&(connected_address.to_string(), connected_port)).cloned().or_else(|| {
            // Servers may report the address differently ("" vs 0.0.0.0).
            self.routes.lock().unwrap().iter().find(|((_, p), _)| *p == connected_port).map(|(_, d)| d.clone())
        });
        let Some((host, port)) = dest else {
            drop(reply);
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let mut remote = channel.into_stream();
            match tokio::net::TcpStream::connect((host.as_str(), port)).await {
                Ok(mut local) => {
                    let _ = tokio::io::copy_bidirectional(&mut remote, &mut local).await;
                }
                Err(e) => log::warn!("remote forward to {host}:{port}: {e}"),
            }
        });
        Ok(())
    }
}

/// An open SSH connection.
pub struct SshConn {
    pub handle: Arc<Handle<ClientHandler>>,
    /// The jump host's connection, kept open while this one runs.
    pub jump: Option<Arc<Handle<ClientHandler>>>,
    pub routes: RemoteRoutes,
    pub host_name: String,
}

fn config() -> Arc<client::Config> {
    Arc::new(client::Config {
        inactivity_timeout: None,
        keepalive_interval: Some(Duration::from_secs(25)),
        keepalive_max: 4,
        nodelay: true,
        ..Default::default()
    })
}

/// A byte stream an SSH connection runs over (TCP or a jump host channel).
pub trait Transport: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Transport for T {}

async fn handshake<S: Transport>(
    stream: S,
    e: &Endpoint,
    ctx: &Context,
    log: &ConnLog,
    routes: RemoteRoutes,
) -> Result<Handle<ClientHandler>> {
    let refusal = Arc::new(Mutex::new(None));
    let handler = ClientHandler {
        host_id: e.host_id,
        host_name: e.host_name.clone(),
        policy: e.options.host_key_policy,
        known: e.known_keys.clone(),
        learn: ctx.learn_key.clone(),
        refusal: refusal.clone(),
        log: log.clone(),
        routes,
    };
    let stream = VersionTap { inner: stream, log: log.clone(), line: Vec::new(), seen: 0, done: false };
    let start = Instant::now();
    let mut handle = match tokio::time::timeout(dial::CONNECT_TIMEOUT, client::connect_stream(config(), stream, handler)).await {
        Err(_) => bail!("waktu habis menunggu jawaban SSH dari {} (timeout)", e.addr()),
        Ok(Err(err)) => {
            if let Some(why) = refusal.lock().unwrap().take() {
                bail!(why);
            }
            return Err(err.context(format!("SSH ke {} gagal", e.addr())));
        }
        Ok(Ok(h)) => h,
    };
    authenticate(&mut handle, e, log).await?;
    log.ok(format!("Login berhasil sebagai {} ({} ms)", e.username, start.elapsed().as_millis()));
    Ok(handle)
}

async fn authenticate(handle: &mut Handle<ClientHandler>, e: &Endpoint, log: &ConnLog) -> Result<()> {
    if e.username.is_empty() {
        bail!("username untuk {} belum diisi", e.host_name);
    }
    if !e.private_key.is_empty() {
        let pass = (!e.passphrase.is_empty()).then_some(e.passphrase.as_str());
        let key = russh::keys::decode_secret_key(&e.private_key, pass).map_err(|err| {
            if pass.is_none() && err.to_string().to_lowercase().contains("encrypt") {
                anyhow!("private key terenkripsi: isi passphrase-nya")
            } else {
                anyhow!("private key tidak dapat dibaca (passphrase salah?): {err}")
            }
        })?;
        let public = key.public_key();
        log.info(format!("Mencoba login {} dengan private key {} {}", e.username, public.algorithm().as_str(), public.fingerprint(HashAlg::Sha256)));
        let hash = handle.best_supported_rsa_hash().await.ok().flatten().flatten();
        let res = handle.authenticate_publickey(e.username.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await?;
        if res.success() {
            return Ok(());
        }
        if e.password.is_empty() {
            bail!("login dengan private key ditolak server (authentication failed)");
        }
    }
    if !e.password.is_empty() {
        log.info(format!("Mencoba login {} dengan password", e.username));
        let res = handle.authenticate_password(e.username.clone(), e.password.clone()).await?;
        if res.success() {
            return Ok(());
        }
        bail!("login ditolak: username atau password salah (authentication failed)");
    }
    bail!("tidak ada password atau private key untuk {}", e.host_name)
}

/// Opens the first hop's TCP connection (through the route's proxy).
/// `jump`: the hop is the jump host (MyRemote's log says so).
pub async fn first_hop(grant: &Grant, first: &Endpoint, ctx: &Context, log: &ConnLog, jump: bool) -> Result<tokio::net::TcpStream> {
    let app = if dial::bypassed(&first.address, &ctx.no_proxy) { AppProxy::None } else { ctx.app_proxy.clone() };
    let proxy = dial::proxy_of(&grant.proxy, &app);
    // MyRemote's route: "langsung", "lewat proxy aplikasi http h:3128" or
    // "lewat proxy Kantor, socks5 h:1080".
    let route = match &proxy {
        None => "langsung".to_string(),
        Some((name, p)) => {
            let kind = match p.kind {
                or_vault::ProxyKind::Socks5 => "socks5",
                or_vault::ProxyKind::Socks4 => "socks4",
                or_vault::ProxyKind::Http => "http",
            };
            let at = dial::join(&p.address, p.port);
            match name.strip_prefix("proxy ").filter(|_| matches!(grant.proxy, or_vault::grant::ProxyRoute::Proxy { .. })) {
                Some(n) => format!("lewat proxy {n}, {kind} {at}"),
                None => format!("lewat proxy aplikasi {kind} {at}"),
            }
        }
    };
    let what = if jump { "jump host " } else { "" };
    log.info(format!("Menghubungkan ke {what}{} ({}), {route}", first.host_name, first.addr()));
    let start = Instant::now();
    let s = dial::dial(&first.address, first.port, proxy.as_ref().map(|(_, p)| p)).await?;
    log.ok(format!("Terhubung ke {} ({} ms)", first.addr(), start.elapsed().as_millis()));
    Ok(s)
}

/// Connects to the grant's jump host, when it has one.
async fn connect_jump(grant: &Grant, ctx: &Context, log: &ConnLog) -> Result<Option<Arc<Handle<ClientHandler>>>> {
    let Some(j) = &grant.jump else { return Ok(None) };
    let tcp = first_hop(grant, j, ctx, log, true).await.with_context(|| format!("jump host {}", j.host_name))?;
    let h = handshake(tcp, j, ctx, log, Default::default()).await.with_context(|| format!("jump host {}", j.host_name))?;
    Ok(Some(Arc::new(h)))
}

/// Opens a byte stream to `host:port` through the jump host.
pub async fn via_jump(jump: &Handle<ClientHandler>, host: &str, port: u16) -> Result<ChannelStream<Msg>> {
    let ch = jump
        .channel_open_direct_tcpip(host, port as u32, "127.0.0.1", 0)
        .await
        .with_context(|| format!("jump host tidak dapat membuka {}", dial::join(host, port)))?;
    Ok(ch.into_stream())
}

/// Connects to the grant's host over SSH.
pub async fn connect(grant: &Grant, ctx: &Context, log: &ConnLog) -> Result<SshConn> {
    let e = &grant.endpoint;
    let routes: RemoteRoutes = Default::default();
    let jump = connect_jump(grant, ctx, log).await?;
    let handle = match &jump {
        Some(j) => {
            log.info(format!("Menghubungkan ke {} ({}) lewat jump host {}", e.host_name, e.addr(), grant.jump.as_ref().map_or("", |j| j.host_name.as_str())));
            let stream = via_jump(j, &e.address, e.port).await?;
            handshake(stream, e, ctx, log, routes.clone()).await?
        }
        None => {
            let tcp = first_hop(grant, e, ctx, log, false).await?;
            handshake(tcp, e, ctx, log, routes.clone()).await?
        }
    };
    Ok(SshConn { handle: Arc::new(handle), jump, routes, host_name: e.host_name.clone() })
}

/// A boxed byte stream to a non-SSH target (RDP, VNC).
pub type BoxStream = Box<dyn Transport>;

/// Opens a TCP stream to the grant's host for RDP or VNC: through the jump
/// host's SSH, or the route's proxy. The jump connection, if any, is
/// returned to be kept alive.
pub async fn open_stream(grant: &Grant, ctx: &Context, log: &ConnLog) -> Result<(BoxStream, Option<Arc<Handle<ClientHandler>>>)> {
    let e = &grant.endpoint;
    let jump = connect_jump(grant, ctx, log).await?;
    let stream: BoxStream = match &jump {
        Some(j) => {
            log.info(format!("Membuka kanal ke {} lewat jump host {}", e.addr(), grant.jump.as_ref().map_or("", |j| j.host_name.as_str())));
            Box::new(via_jump(j, &e.address, e.port).await?)
        }
        None => Box::new(first_hop(grant, e, ctx, log, false).await?),
    };
    Ok((stream, jump))
}

impl SshConn {
    pub async fn close(&self) {
        let _ = self.handle.disconnect(russh::Disconnect::ByApplication, "", "id").await;
        if let Some(j) = &self.jump {
            let _ = j.disconnect(russh::Disconnect::ByApplication, "", "id").await;
        }
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }
}

/// Fetches a server's host key without logging in, so the user can compare
/// its fingerprint before trusting it.
pub async fn scan_host_key(host: &str, port: u16, proxy: Option<&dial::ProxyConfig>) -> Result<(String, String, Vec<u8>)> {
    struct Scan(Arc<Mutex<Option<russh::keys::PublicKey>>>);
    impl client::Handler for Scan {
        type Error = anyhow::Error;
        async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
            if let PublicKeyOrCertificate::PublicKey { key, .. } = key {
                *self.0.lock().unwrap() = Some(key.clone());
            }
            Ok(false)
        }
    }
    let seen = Arc::new(Mutex::new(None));
    let tcp = dial::dial(host, port, proxy).await?;
    let _ = tokio::time::timeout(dial::CONNECT_TIMEOUT, client::connect_stream(config(), tcp, Scan(seen.clone()))).await;
    let key = seen.lock().unwrap().take().ok_or_else(|| anyhow!("server tidak mengirim host key"))?;
    Ok((key.algorithm().to_string(), key.fingerprint(HashAlg::Sha256).to_string(), key.to_bytes()?))
}

/// At most `n` characters of `s` (MyRemote's clip).
fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { s.chars().take(n).collect::<String>() + "…" }
}

/// Logs the server's identification line ("Versi server: SSH-2.0-…") as the
/// SSH client reads it, and lines a server sends before it (MyRemote's
/// versionConn).
struct VersionTap<S> {
    inner: S,
    log: ConnLog,
    line: Vec<u8>,
    seen: usize,
    done: bool,
}

impl<S> VersionTap<S> {
    fn scan(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.seen += 1;
            if b != b'\n' {
                if self.line.len() < 256 {
                    self.line.push(b);
                }
                continue;
            }
            let line = String::from_utf8_lossy(&self.line).trim().to_string();
            self.line.clear();
            if line.starts_with("SSH-") {
                self.log.info(format!("Versi server: {}", clip(&line, 200)));
                self.done = true;
                return;
            }
            if !line.is_empty() {
                self.log.warn(format!("Server mengirim: {}", clip(&line, 200)));
            }
            // The SSH client reads at most this much before giving up.
            if self.seen > 1024 {
                self.done = true;
                return;
            }
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for VersionTap<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        if !self.done && matches!(r, Poll::Ready(Ok(()))) {
            let new = buf.filled()[before..].to_vec();
            self.scan(&new);
        }
        r
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for VersionTap<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

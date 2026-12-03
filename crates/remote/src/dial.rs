//! Reaching a host's first hop: directly, or through a SOCKS5, SOCKS4 or
//! HTTP CONNECT proxy (the host's own, or the app's).

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use or_vault::{ProxyKind, ProxyRoute};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// A proxy to go through.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

impl ProxyConfig {
    pub fn describe(&self) -> String {
        format!("{} {}:{}", self.kind.label(), self.address, self.port)
    }

    /// A proxy from an environment variable value ("socks5://h:1080",
    /// "http://user:pw@h:3128").
    pub fn from_url(url: &str) -> Option<ProxyConfig> {
        let (scheme, rest) = url.split_once("://").unwrap_or(("http", url));
        let kind = match scheme.to_ascii_lowercase().as_str() {
            "socks5" | "socks5h" | "socks" => ProxyKind::Socks5,
            "socks4" | "socks4a" => ProxyKind::Socks4,
            "http" | "https" => ProxyKind::Http,
            _ => return None,
        };
        let rest = rest.trim_end_matches('/');
        let (auth, hostport) = match rest.rsplit_once('@') {
            Some((a, h)) => (Some(a), h),
            None => (None, rest),
        };
        let (host, port) = hostport.rsplit_once(':')?;
        let port = port.parse().ok()?;
        let (username, password) = match auth {
            Some(a) => match a.split_once(':') {
                Some((u, p)) => (u.to_string(), p.to_string()),
                None => (a.to_string(), String::new()),
            },
            None => Default::default(),
        };
        Some(ProxyConfig { kind, address: host.trim_matches(['[', ']']).to_string(), port, username, password })
    }

    /// The proxy named by ALL_PROXY / HTTPS_PROXY (and lowercase), if any.
    pub fn from_env() -> Option<ProxyConfig> {
        ["ALL_PROXY", "all_proxy", "HTTPS_PROXY", "https_proxy"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.trim().is_empty())
            .and_then(|v| Self::from_url(v.trim()))
    }
}

/// The app-wide proxy setting, used by hosts that do not choose their own.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum AppProxy {
    #[default]
    None,
    /// From the environment (ALL_PROXY, HTTPS_PROXY).
    System,
    Manual(ProxyConfig),
}

impl AppProxy {
    pub fn resolve(&self) -> Option<ProxyConfig> {
        match self {
            AppProxy::None => None,
            AppProxy::System => ProxyConfig::from_env(),
            AppProxy::Manual(p) => Some(p.clone()),
        }
    }
}

/// The proxy a route uses, if any.
pub fn proxy_of(route: &ProxyRoute, app: &AppProxy) -> Option<(String, ProxyConfig)> {
    match route {
        ProxyRoute::Direct => None,
        ProxyRoute::App => app.resolve().map(|p| ("proxy aplikasi".to_string(), p)),
        ProxyRoute::Proxy { name, kind, address, port, username, password } => Some((
            format!("proxy {name}"),
            ProxyConfig { kind: *kind, address: address.clone(), port: *port, username: username.clone(), password: password.clone() },
        )),
    }
}

/// Whether `host` matches a "no proxy" pattern: `*.lan` or `.lan` (a
/// domain), `10.0.0.0/8` (an IPv4 range) or a name or address.
pub fn bypassed(host: &str, patterns: &[String]) -> bool {
    let host = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    patterns.iter().map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).any(|p| {
        if let Some(suffix) = p.strip_prefix("*.").or_else(|| p.strip_prefix('.')) {
            return host == suffix || host.ends_with(&format!(".{suffix}"));
        }
        if let Some((net, bits)) = p.split_once('/')
            && let (Ok(net), Ok(bits), Ok(ip)) = (net.parse::<std::net::Ipv4Addr>(), bits.parse::<u32>(), host.parse::<std::net::Ipv4Addr>())
            && bits <= 32
        {
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            return u32::from(ip) & mask == u32::from(net) & mask;
        }
        host == p
    })
}

/// Connects to `host:port`, through `proxy` when given.
pub async fn dial(host: &str, port: u16, proxy: Option<&ProxyConfig>) -> Result<TcpStream> {
    let fut = async move {
        match proxy {
            None => {
                let s = TcpStream::connect((host, port)).await.with_context(|| format!("tidak dapat terhubung ke {}", join(host, port)))?;
                Ok::<TcpStream, anyhow::Error>(s)
            }
            Some(p) => {
                let mut s = TcpStream::connect((p.address.as_str(), p.port))
                    .await
                    .with_context(|| format!("tidak dapat terhubung ke proxy {}", p.describe()))?;
                match p.kind {
                    ProxyKind::Socks5 => socks5(&mut s, host, port, p).await?,
                    ProxyKind::Socks4 => socks4(&mut s, host, port, p).await?,
                    ProxyKind::Http => http_connect(&mut s, host, port, p).await?,
                }
                Ok(s)
            }
        }
    };
    let s: TcpStream = tokio::time::timeout(CONNECT_TIMEOUT, fut)
        .await
        .map_err(|_| anyhow!("waktu habis saat menghubungkan ke {} (timeout)", join(host, port)))??;
    let _ = s.set_nodelay(true);
    Ok(s)
}

pub fn join(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

async fn socks5(s: &mut TcpStream, host: &str, port: u16, p: &ProxyConfig) -> Result<()> {
    let auth = !p.username.is_empty();
    s.write_all(if auth { &[5, 2, 0, 2] } else { &[5, 1, 0] }).await?;
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await?;
    if r[0] != 5 {
        bail!("proxy bukan SOCKS5");
    }
    match r[1] {
        0 => {}
        2 if auth => {
            let mut m = vec![1, p.username.len() as u8];
            m.extend_from_slice(p.username.as_bytes());
            m.push(p.password.len() as u8);
            m.extend_from_slice(p.password.as_bytes());
            s.write_all(&m).await?;
            s.read_exact(&mut r).await?;
            if r[1] != 0 {
                bail!("login proxy SOCKS5 ditolak");
            }
        }
        _ => bail!("proxy SOCKS5 meminta login yang tidak didukung"),
    }
    let mut req = vec![5, 1, 0];
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            req.push(1);
            req.extend_from_slice(&ip.octets());
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            req.push(4);
            req.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            req.push(3);
            req.push(host.len() as u8);
            req.extend_from_slice(host.as_bytes());
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await?;
    if head[1] != 0 {
        bail!("proxy SOCKS5 menolak koneksi ke {} (kode {})", join(host, port), head[1]);
    }
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut n = [0u8];
            s.read_exact(&mut n).await?;
            n[0] as usize
        }
        _ => bail!("jawaban SOCKS5 tidak valid"),
    } + 2;
    let mut rest = vec![0u8; skip];
    s.read_exact(&mut rest).await?;
    Ok(())
}

async fn socks4(s: &mut TcpStream, host: &str, port: u16, p: &ProxyConfig) -> Result<()> {
    let mut req = vec![4, 1];
    req.extend_from_slice(&port.to_be_bytes());
    let ip4 = host.parse::<std::net::Ipv4Addr>().ok();
    // SOCKS4a: 0.0.0.1 and the name after the user id.
    req.extend_from_slice(&ip4.map(|i| i.octets()).unwrap_or([0, 0, 0, 1]));
    req.extend_from_slice(p.username.as_bytes());
    req.push(0);
    if ip4.is_none() {
        req.extend_from_slice(host.as_bytes());
        req.push(0);
    }
    s.write_all(&req).await?;
    let mut r = [0u8; 8];
    s.read_exact(&mut r).await?;
    if r[1] != 0x5a {
        bail!("proxy SOCKS4 menolak koneksi ke {}", join(host, port));
    }
    Ok(())
}

async fn http_connect(s: &mut TcpStream, host: &str, port: u16, p: &ProxyConfig) -> Result<()> {
    let target = join(host, port);
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if !p.username.is_empty() {
        let cred = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", p.username, p.password));
        req.push_str(&format!("Proxy-Authorization: Basic {cred}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await?;
    // Read the reply head byte by byte so nothing after it is consumed.
    let mut head = Vec::new();
    let mut b = [0u8];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).await? == 0 || head.len() > 16 * 1024 {
            bail!("jawaban proxy HTTP tidak valid");
        }
        head.push(b[0]);
    }
    let line = String::from_utf8_lossy(&head);
    let status = line.split_whitespace().nth(1).unwrap_or("");
    match status {
        "200" => Ok(()),
        "407" => bail!("proxy HTTP meminta login (407)"),
        s => bail!("proxy HTTP menolak koneksi ke {target} ({s})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_proxy_patterns() {
        let p: Vec<String> = ["*.lan", "10.0.0.0/8", "intranet"].iter().map(|s| s.to_string()).collect();
        assert!(bypassed("nas.lan", &p));
        assert!(bypassed("10.2.3.4", &p));
        assert!(bypassed("INTRANET", &p));
        assert!(!bypassed("example.com", &p));
        assert!(!bypassed("11.0.0.1", &p));
    }

    #[test]
    fn proxy_urls() {
        let p = ProxyConfig::from_url("socks5://u:pw@10.0.0.1:1080").unwrap();
        assert_eq!((p.kind, p.address.as_str(), p.port, p.username.as_str(), p.password.as_str()), (ProxyKind::Socks5, "10.0.0.1", 1080, "u", "pw"));
        let p = ProxyConfig::from_url("http://proxy.local:3128/").unwrap();
        assert_eq!((p.kind, p.port), (ProxyKind::Http, 3128));
        assert!(ProxyConfig::from_url("ftp://x:1").is_none());
    }

    /// A SOCKS5 proxy (ours, from forward.rs) in front of a TCP echo server.
    #[tokio::test]
    async fn through_http_connect() {
        let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_port = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut c, _) = echo.accept().await.unwrap();
            let mut buf = [0u8; 5];
            c.read_exact(&mut buf).await.unwrap();
            c.write_all(&buf).await.unwrap();
        });
        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = proxy.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut c, _) = proxy.accept().await.unwrap();
            let mut head = Vec::new();
            let mut b = [0u8];
            while !head.ends_with(b"\r\n\r\n") {
                c.read_exact(&mut b).await.unwrap();
                head.push(b[0]);
            }
            assert!(String::from_utf8_lossy(&head).starts_with(&format!("CONNECT 127.0.0.1:{echo_port}")));
            let mut up = TcpStream::connect(("127.0.0.1", echo_port)).await.unwrap();
            c.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            tokio::io::copy_bidirectional(&mut c, &mut up).await.ok();
        });
        let p = ProxyConfig { kind: ProxyKind::Http, address: "127.0.0.1".into(), port: proxy_port, ..Default::default() };
        let mut s = dial("127.0.0.1", echo_port, Some(&p)).await.unwrap();
        s.write_all(b"halo!").await.unwrap();
        let mut buf = [0u8; 5];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"halo!");
    }
}

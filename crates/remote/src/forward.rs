//! Port forwarding over SSH: local (-L), remote (-R) and dynamic (-D, a
//! SOCKS5/SOCKS4/HTTP CONNECT proxy here whose connections leave from the
//! host).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context as _, Result, bail};
use or_vault::{Forward, ForwardKind, Grant, Id};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use crate::log::ConnLog;
use crate::ssh::{self, ClientHandler, Context};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelState {
    Starting,
    Running,
    Failed,
    Stopped,
}

#[derive(Clone, Debug)]
pub struct TunnelStatus {
    pub rule_id: Id,
    pub state: TunnelState,
    pub message: String,
    pub connections: u32,
}

pub type OnStatus = Arc<dyn Fn(TunnelStatus) + Send + Sync>;

type Reporter = Arc<dyn Fn(TunnelState, String, u32) + Send + Sync>;

/// A running tunnel; dropping it does not stop it, [`TunnelHandle::stop`]
/// does.
pub struct TunnelHandle {
    stop: Option<oneshot::Sender<()>>,
}

impl TunnelHandle {
    pub fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

/// Starts the tunnel of `rule` on the grant's host.
pub fn start(rule: Forward, grant: Grant, ctx: Context, on_status: OnStatus) -> TunnelHandle {
    let (stop_tx, stop_rx) = oneshot::channel();
    let id = rule.id;
    let report = move |state, message: String, connections| on_status(TunnelStatus { rule_id: id, state, message, connections });
    let report: Reporter = Arc::new(report);
    crate::runtime().spawn(async move {
        report(TunnelState::Starting, "Menghubungkan…".into(), 0);
        let count = Arc::new(AtomicU32::new(0));
        let res = run(&rule, &grant, &ctx, stop_rx, &count, &report).await;
        match res {
            Ok(()) => report(TunnelState::Stopped, "Dihentikan".into(), 0),
            Err(e) => report(TunnelState::Failed, format!("{e:#}"), 0),
        }
    });
    TunnelHandle { stop: Some(stop_tx) }
}

async fn run(
    rule: &Forward,
    grant: &Grant,
    ctx: &Context,
    mut stop: oneshot::Receiver<()>,
    count: &Arc<AtomicU32>,
    report: &Reporter,
) -> Result<()> {
    let log = ConnLog::default();
    let conn = ssh::connect(grant, ctx, &log).await?;
    let bind = crate::dial::join(&rule.bind_address, rule.bind_port);
    match rule.kind {
        ForwardKind::Remote => {
            let port = conn
                .handle
                .tcpip_forward(rule.bind_address.clone(), rule.bind_port as u32)
                .await
                .context("server menolak remote forwarding (AllowTcpForwarding?)")?;
            conn.routes.lock().unwrap().insert((rule.bind_address.clone(), port), (rule.dest_host.clone(), rule.dest_port));
            report(TunnelState::Running, format!("Host mendengarkan di {}", crate::dial::join(&rule.bind_address, port as u16)), 0);
            tokio::select! {
                _ = &mut stop => {}
                _ = wait_closed(&conn) => bail!("koneksi SSH terputus"),
            }
            let _ = conn.handle.cancel_tcpip_forward(rule.bind_address.clone(), port).await;
        }
        ForwardKind::Local | ForwardKind::Dynamic => {
            let listener = TcpListener::bind((rule.bind_address.as_str(), rule.bind_port))
                .await
                .with_context(|| format!("tidak dapat membuka port {bind} di perangkat ini"))?;
            report(TunnelState::Running, format!("Mendengarkan di {bind}"), 0);
            loop {
                tokio::select! {
                    _ = &mut stop => break,
                    _ = wait_closed(&conn) => bail!("koneksi SSH terputus"),
                    acc = listener.accept() => {
                        let (sock, peer) = acc?;
                        let handle = conn.handle.clone();
                        let count = count.clone();
                        let rule = rule.clone();
                        let n = count.fetch_add(1, Ordering::Relaxed) + 1;
                        report(TunnelState::Running, format!("Mendengarkan di {bind}"), n);
                        let (report, bind) = (report.clone(), bind.clone());
                        tokio::spawn(async move {
                            let r = if rule.kind == ForwardKind::Local {
                                pipe(&handle, sock, &rule.dest_host, rule.dest_port, &peer).await
                            } else {
                                socks(&handle, sock, &peer).await
                            };
                            if let Err(e) = r {
                                log::debug!("tunnel connection: {e:#}");
                            }
                            let n = count.fetch_sub(1, Ordering::Relaxed) - 1;
                            report(TunnelState::Running, format!("Mendengarkan di {bind}"), n);
                        });
                    }
                }
            }
        }
    }
    conn.close().await;
    Ok(())
}

async fn wait_closed(conn: &ssh::SshConn) {
    while !conn.is_closed() {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

async fn pipe(handle: &russh::client::Handle<ClientHandler>, mut sock: TcpStream, host: &str, port: u16, peer: &std::net::SocketAddr) -> Result<()> {
    let ch = handle.channel_open_direct_tcpip(host, port as u32, peer.ip().to_string(), peer.port() as u32).await?;
    let mut remote = ch.into_stream();
    tokio::io::copy_bidirectional(&mut sock, &mut remote).await?;
    Ok(())
}

/// Serves one client of a dynamic tunnel: SOCKS5 (no login), SOCKS4/4a or
/// HTTP CONNECT, told apart by the first byte.
async fn socks(handle: &russh::client::Handle<ClientHandler>, mut s: TcpStream, peer: &std::net::SocketAddr) -> Result<()> {
    let mut first = [0u8];
    s.read_exact(&mut first).await?;
    let (host, port, reply): (String, u16, Vec<u8>) = match first[0] {
        5 => {
            let mut n = [0u8];
            s.read_exact(&mut n).await?;
            let mut methods = vec![0u8; n[0] as usize];
            s.read_exact(&mut methods).await?;
            if !methods.contains(&0) {
                s.write_all(&[5, 0xff]).await?;
                bail!("SOCKS5 client wants a login");
            }
            s.write_all(&[5, 0]).await?;
            let mut head = [0u8; 4];
            s.read_exact(&mut head).await?;
            if head[1] != 1 {
                s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                bail!("SOCKS5 command {} not supported", head[1]);
            }
            let host = match head[3] {
                1 => {
                    let mut a = [0u8; 4];
                    s.read_exact(&mut a).await?;
                    std::net::Ipv4Addr::from(a).to_string()
                }
                4 => {
                    let mut a = [0u8; 16];
                    s.read_exact(&mut a).await?;
                    std::net::Ipv6Addr::from(a).to_string()
                }
                3 => {
                    let mut l = [0u8];
                    s.read_exact(&mut l).await?;
                    let mut name = vec![0u8; l[0] as usize];
                    s.read_exact(&mut name).await?;
                    String::from_utf8_lossy(&name).into_owned()
                }
                _ => bail!("bad SOCKS5 address"),
            };
            let mut p = [0u8; 2];
            s.read_exact(&mut p).await?;
            (host, u16::from_be_bytes(p), vec![5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
        }
        4 => {
            let mut head = [0u8; 7];
            s.read_exact(&mut head).await?;
            let port = u16::from_be_bytes([head[1], head[2]]);
            let ip = [head[3], head[4], head[5], head[6]];
            read_cstr(&mut s).await?; // user id
            let host = if ip[0] == 0 && ip[1] == 0 && ip[2] == 0 && ip[3] != 0 {
                read_cstr(&mut s).await?
            } else {
                std::net::Ipv4Addr::from(ip).to_string()
            };
            (host, port, vec![0, 0x5a, 0, 0, 0, 0, 0, 0])
        }
        b'C' | b'c' => {
            let mut head = vec![first[0]];
            let mut b = [0u8];
            while !head.ends_with(b"\r\n\r\n") {
                if head.len() > 16 * 1024 {
                    bail!("HTTP head too large");
                }
                s.read_exact(&mut b).await?;
                head.push(b[0]);
            }
            let line = String::from_utf8_lossy(&head);
            let target = line.split_whitespace().nth(1).unwrap_or_default().to_string();
            let (h, p) = target.rsplit_once(':').unwrap_or((&target, "443"));
            (h.trim_matches(['[', ']']).to_string(), p.parse().unwrap_or(443), b"HTTP/1.1 200 Connection established\r\n\r\n".to_vec())
        }
        _ => bail!("unknown proxy protocol"),
    };
    let ch = handle.channel_open_direct_tcpip(host.as_str(), port as u32, peer.ip().to_string(), peer.port() as u32).await;
    let ch = match ch {
        Ok(c) => c,
        Err(e) => {
            let fail: &[u8] = match first[0] {
                5 => &[5, 5, 0, 1, 0, 0, 0, 0, 0, 0],
                4 => &[0, 0x5b, 0, 0, 0, 0, 0, 0],
                _ => b"HTTP/1.1 502 Bad Gateway\r\n\r\n",
            };
            let _ = s.write_all(fail).await;
            return Err(e.into());
        }
    };
    s.write_all(&reply).await?;
    let mut remote = ch.into_stream();
    tokio::io::copy_bidirectional(&mut s, &mut remote).await?;
    Ok(())
}

async fn read_cstr(s: &mut TcpStream) -> Result<String> {
    let mut out = Vec::new();
    let mut b = [0u8];
    loop {
        s.read_exact(&mut b).await?;
        if b[0] == 0 {
            break;
        }
        if out.len() > 255 {
            bail!("string too long");
        }
        out.push(b[0]);
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

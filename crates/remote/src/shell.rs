//! An interactive SSH shell: a PTY on the host whose output goes to the UI
//! and whose input comes from it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures::channel::mpsc as fmpsc;
use or_vault::Grant;
use russh::ChannelMsg;
use tokio::sync::mpsc;

use crate::log::{ConnLog, LogLine};
use crate::ssh::{self, Context};

#[derive(Debug)]
pub enum ShellEvent {
    /// A step of connecting.
    Log(LogLine),
    /// The shell is open.
    Ready,
    Output(Vec<u8>),
    /// The shell ended; `failed` when it never opened or broke off.
    Exit { reason: String, failed: bool },
}

#[derive(Debug)]
pub enum ShellInput {
    Data(Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Close,
}

/// Bytes a session moved, for the history.
#[derive(Default, Debug)]
pub struct Counters {
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
}

impl Counters {
    pub fn get(&self) -> (u64, u64) {
        (self.bytes_in.load(Ordering::Relaxed), self.bytes_out.load(Ordering::Relaxed))
    }
}

/// The UI's side of a running shell.
#[derive(Clone)]
pub struct ShellHandle {
    tx: mpsc::UnboundedSender<ShellInput>,
    pub counters: Arc<Counters>,
}

impl ShellHandle {
    pub fn write(&self, data: impl Into<Vec<u8>>) {
        let _ = self.tx.send(ShellInput::Data(data.into()));
    }

    pub fn resize(&self, cols: u32, rows: u32) {
        let _ = self.tx.send(ShellInput::Resize { cols, rows });
    }

    pub fn close(&self) {
        let _ = self.tx.send(ShellInput::Close);
    }
}

/// Opens a shell on the grant's host. Events (log, output, exit) arrive on
/// the returned receiver; `startup` is typed into the shell once it opens.
pub fn start(grant: Grant, ctx: Context, cols: u32, rows: u32, startup: Option<String>) -> (ShellHandle, fmpsc::UnboundedReceiver<ShellEvent>) {
    let (ev_tx, ev_rx) = fmpsc::unbounded();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let counters = Arc::new(Counters::default());
    let handle = ShellHandle { tx: in_tx, counters: counters.clone() };
    crate::runtime().spawn(async move {
        let log_tx = ev_tx.clone();
        let log = ConnLog::new(move |l| {
            let _ = log_tx.unbounded_send(ShellEvent::Log(l.clone()));
        });
        let (reason, failed) = match run(&grant, &ctx, cols, rows, startup, in_rx, &ev_tx, &log, &counters).await {
            Ok(reason) => (reason, false),
            Err(e) => {
                let msg = format!("{e:#}");
                log.error(msg.clone());
                if let Some(h) = crate::log::explain(&msg) {
                    log.info(h);
                }
                (msg, true)
            }
        };
        let _ = ev_tx.unbounded_send(ShellEvent::Exit { reason, failed });
    });
    (handle, ev_rx)
}

#[allow(clippy::too_many_arguments)]
async fn run(
    grant: &Grant,
    ctx: &Context,
    cols: u32,
    rows: u32,
    startup: Option<String>,
    mut input: mpsc::UnboundedReceiver<ShellInput>,
    events: &fmpsc::UnboundedSender<ShellEvent>,
    log: &ConnLog,
    counters: &Counters,
) -> anyhow::Result<String> {
    let conn = ssh::connect(grant, ctx, log).await?;
    let channel = conn.handle.channel_open_session().await?;
    // The view settles its size while connecting: ask for the latest one (as
    // MyRemote does) and keep what else came meanwhile for after the shell starts.
    let (mut cols, mut rows) = (cols, rows);
    let mut early = Vec::new();
    while let Ok(cmd) = input.try_recv() {
        match cmd {
            ShellInput::Resize { cols: c, rows: r } => (cols, rows) = (c, r),
            other => early.push(other),
        }
    }
    log.info(format!("Meminta terminal xterm-256color {cols}x{rows}"));
    channel.request_pty(false, "xterm-256color", cols.max(1), rows.max(1), 0, 0, &[]).await?;
    channel.request_shell(false).await?;
    log.ok("Shell siap");
    let _ = events.unbounded_send(ShellEvent::Ready);
    let (mut rd, wr) = channel.split();
    if let Some(s) = startup.filter(|s| !s.trim().is_empty()) {
        let mut s = s.replace("\r\n", "\n").replace('\n', "\r");
        if !s.ends_with('\r') {
            s.push('\r');
        }
        wr.data_bytes(s.into_bytes()).await?;
    }
    for cmd in early {
        match cmd {
            ShellInput::Data(d) => {
                counters.bytes_in.fetch_add(d.len() as u64, Ordering::Relaxed);
                wr.data_bytes(d).await?;
            }
            ShellInput::Resize { .. } => {}
            ShellInput::Close => {
                conn.close().await;
                return Ok("ditutup oleh pengguna".to_string());
            }
        }
    }
    let reason = loop {
        tokio::select! {
            msg = rd.wait() => match msg {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    counters.bytes_out.fetch_add(data.len() as u64, Ordering::Relaxed);
                    if events.unbounded_send(ShellEvent::Output(data.to_vec())).is_err() {
                        break "tab ditutup".to_string();
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    if exit_status != 0 {
                        log.info(format!("Shell selesai dengan kode {exit_status}"));
                    }
                }
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break "shell selesai".to_string(),
                Some(_) => {}
            },
            cmd = input.recv() => match cmd {
                Some(ShellInput::Data(d)) => {
                    counters.bytes_in.fetch_add(d.len() as u64, Ordering::Relaxed);
                    if wr.data_bytes(d).await.is_err() {
                        break "koneksi SSH terputus".to_string();
                    }
                }
                Some(ShellInput::Resize { cols, rows }) => {
                    let _ = wr.window_change(cols.max(1), rows.max(1), 0, 0).await;
                }
                Some(ShellInput::Close) | None => break "ditutup oleh pengguna".to_string(),
            },
        }
    };
    conn.close().await;
    Ok(reason)
}

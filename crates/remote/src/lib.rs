//! Connections OpenRemote opens from this machine: SSH terminals, SFTP,
//! commands, port forwarding, through jump hosts and proxies. Everything
//! runs on one Tokio runtime ([`runtime`]); the UI talks to it through
//! channels.

pub mod desktop;
pub mod dial;
pub mod exec;
pub mod forward;
pub mod keys;
pub mod log;
pub mod pointer;
pub mod rdp;
pub mod sftp;
pub mod shell;
pub mod ssh;
pub mod sshconfig;
pub mod vnc;

use once_cell::sync::Lazy;

pub use log::{ConnLog, LogLevel, LogLine};

static RUNTIME: Lazy<tokio::runtime::Runtime> = Lazy::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_name("openremote-net")
        .enable_all()
        .build()
        .expect("tokio runtime")
});

/// The runtime connections run on.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    &RUNTIME
}

/// Runs `fut` on the connection runtime; the returned receiver yields its
/// result and can be awaited from any executor (the UI's).
pub fn spawn<F, T>(fut: F) -> futures::channel::oneshot::Receiver<T>
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = futures::channel::oneshot::channel();
    RUNTIME.spawn(async move {
        let _ = tx.send(fut.await);
    });
    rx
}

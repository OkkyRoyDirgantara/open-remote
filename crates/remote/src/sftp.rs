//! SFTP on a host: listing, changing and transferring files.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, bail};
use or_vault::Grant;
use russh_sftp::client::SftpSession;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::log::ConnLog;
use crate::ssh::{self, Context, SshConn};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// Unix seconds.
    pub mtime: Option<u32>,
    pub permissions: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<Entry>,
}

/// Progress of a transfer.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub name: String,
    pub done: u64,
    pub total: u64,
}

pub type OnProgress = Arc<dyn Fn(Progress) + Send + Sync>;

/// Stops a transfer between chunks.
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed)
    }
    fn check(&self) -> Result<()> {
        if self.0.load(Ordering::Relaxed) {
            bail!("dibatalkan");
        }
        Ok(())
    }
}

/// An SFTP session on a host.
pub struct Sftp {
    conn: SshConn,
    sftp: SftpSession,
    pub home: String,
}

const CHUNK: usize = 256 * 1024;

pub fn join_remote(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub fn parent_remote(path: &str) -> Option<String> {
    if path == "/" || path.is_empty() {
        return None;
    }
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => Some("/".into()),
        Some(i) => Some(trimmed[..i].to_string()),
        None => None,
    }
}

impl Sftp {
    pub async fn open(grant: &Grant, ctx: &Context, log: &ConnLog) -> Result<Sftp> {
        let conn = ssh::connect(grant, ctx, log).await?;
        let ch = conn.handle.channel_open_session().await?;
        ch.request_subsystem(true, "sftp").await?;
        let sftp = SftpSession::new(ch.into_stream()).await.context("server tidak menyediakan SFTP")?;
        let home = sftp.canonicalize(".".to_string()).await.unwrap_or_else(|_| "/".into());
        log.ok(format!("SFTP siap di {home}"));
        Ok(Sftp { conn, sftp, home })
    }

    pub fn is_closed(&self) -> bool {
        self.conn.is_closed()
    }

    pub async fn close(&self) {
        let _ = self.sftp.close().await;
        self.conn.close().await;
    }

    /// Lists a folder: folders first, then files, by name.
    pub async fn list(&self, dir: &str) -> Result<Listing> {
        let path = self.sftp.canonicalize(dir.to_string()).await.with_context(|| format!("folder {dir} tidak ditemukan"))?;
        let mut entries = Vec::new();
        for e in self.sftp.read_dir(path.clone()).await.with_context(|| format!("tidak dapat membaca {path}"))? {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let md = e.metadata();
            let is_link = md.is_symlink();
            let mut is_dir = md.is_dir();
            let full = join_remote(&path, &name);
            if is_link && let Ok(t) = self.sftp.metadata(full.clone()).await {
                is_dir = t.is_dir();
            }
            entries.push(Entry { name, path: full, is_dir, is_link, size: md.size.unwrap_or(0), mtime: md.mtime, permissions: md.permissions });
        }
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(Listing { parent: parent_remote(&path), path, entries })
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.sftp.create_dir(path.to_string()).await.with_context(|| format!("tidak dapat membuat folder {path}"))
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.sftp.rename(from.to_string(), to.to_string()).await.with_context(|| format!("tidak dapat mengganti nama {from}"))
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        let mut md = self.sftp.metadata(path.to_string()).await?;
        let kind = md.permissions.unwrap_or(0) & !0o7777;
        md.permissions = Some(kind | (mode & 0o7777));
        md.size = None;
        md.uid = None;
        md.gid = None;
        md.user = None;
        md.group = None;
        md.atime = None;
        md.mtime = None;
        self.sftp.set_metadata(path.to_string(), md).await.with_context(|| format!("tidak dapat mengubah izin {path}"))
    }

    /// Removes a file, or a folder with everything in it.
    pub async fn remove(&self, path: &str) -> Result<()> {
        let md = self.sftp.symlink_metadata(path.to_string()).await.with_context(|| format!("{path} tidak ditemukan"))?;
        if md.is_dir() {
            let list = self.list(path).await?;
            for e in list.entries {
                Box::pin(self.remove(&e.path)).await?;
            }
            self.sftp.remove_dir(path.to_string()).await.with_context(|| format!("tidak dapat menghapus folder {path}"))
        } else {
            self.sftp.remove_file(path.to_string()).await.with_context(|| format!("tidak dapat menghapus {path}"))
        }
    }

    /// Downloads a file or folder into `local_dir`; returns the local path.
    pub async fn download(&self, remote: &str, local_dir: &Path, progress: OnProgress, cancel: Cancel) -> Result<PathBuf> {
        let name = remote.trim_end_matches('/').rsplit('/').next().unwrap_or("download").to_string();
        let target = unique_path(&local_dir.join(&name));
        self.download_to(remote, &target, &progress, &cancel).await?;
        Ok(target)
    }

    async fn download_to(&self, remote: &str, local: &Path, progress: &OnProgress, cancel: &Cancel) -> Result<()> {
        cancel.check()?;
        let md = self.sftp.metadata(remote.to_string()).await.with_context(|| format!("{remote} tidak ditemukan"))?;
        if md.is_dir() {
            tokio::fs::create_dir_all(local).await?;
            for e in self.list(remote).await?.entries {
                Box::pin(self.download_to(&e.path, &local.join(&e.name), progress, cancel)).await?;
            }
            return Ok(());
        }
        let total = md.size.unwrap_or(0);
        let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut src = self.sftp.open(remote.to_string()).await.with_context(|| format!("tidak dapat membuka {remote}"))?;
        let mut dst = tokio::fs::File::create(local).await.with_context(|| format!("tidak dapat menulis {}", local.display()))?;
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        loop {
            cancel.check()?;
            let n = src.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await?;
            done += n as u64;
            progress(Progress { name: name.clone(), done, total });
        }
        dst.flush().await?;
        Ok(())
    }

    /// Uploads a local file or folder into `remote_dir`.
    pub async fn upload(&self, local: &Path, remote_dir: &str, progress: OnProgress, cancel: Cancel) -> Result<String> {
        let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "upload".into());
        let target = join_remote(remote_dir, &name);
        self.upload_to(local, &target, &progress, &cancel).await?;
        Ok(target)
    }

    async fn upload_to(&self, local: &Path, remote: &str, progress: &OnProgress, cancel: &Cancel) -> Result<()> {
        cancel.check()?;
        let md = tokio::fs::metadata(local).await.with_context(|| format!("{} tidak ditemukan", local.display()))?;
        if md.is_dir() {
            if !self.sftp.try_exists(remote.to_string()).await.unwrap_or(false) {
                self.mkdir(remote).await?;
            }
            let mut rd = tokio::fs::read_dir(local).await?;
            while let Some(e) = rd.next_entry().await? {
                let name = e.file_name().to_string_lossy().into_owned();
                Box::pin(self.upload_to(&e.path(), &join_remote(remote, &name), progress, cancel)).await?;
            }
            return Ok(());
        }
        let total = md.len();
        let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut src = tokio::fs::File::open(local).await?;
        let mut dst = self.sftp.create(remote.to_string()).await.with_context(|| format!("tidak dapat menulis {remote}"))?;
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        loop {
            cancel.check()?;
            let n = src.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await?;
            done += n as u64;
            progress(Progress { name: name.clone(), done, total });
        }
        dst.shutdown().await?;
        Ok(())
    }

    /// A file's size and modification time (to notice changes made
    /// elsewhere while it is open in the editor).
    pub async fn stamp(&self, path: &str) -> Result<(u64, u32)> {
        let md = self.sftp.metadata(path.to_string()).await?;
        Ok((md.size.unwrap_or(0), md.mtime.unwrap_or(0)))
    }

    /// Reads a text file (up to 5 MB) for the editor.
    pub async fn read_text(&self, path: &str) -> Result<String> {
        let md = self.sftp.metadata(path.to_string()).await?;
        if md.size.unwrap_or(0) > 5 << 20 {
            bail!("file terlalu besar untuk dibuka di editor (maks 5 MB)");
        }
        let b = self.sftp.read(path.to_string()).await?;
        String::from_utf8(b).map_err(|_| anyhow::anyhow!("file ini bukan teks UTF-8"))
    }

    pub async fn write_text(&self, path: &str, text: &str) -> Result<()> {
        self.sftp.write(path.to_string(), text.as_bytes()).await.with_context(|| format!("tidak dapat menyimpan {path}"))
    }
}

/// `p`, or `p (2)`, `p (3)`… when it exists.
pub fn unique_path(p: &Path) -> PathBuf {
    if !p.exists() {
        return p.to_path_buf();
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for i in 2.. {
        let c = p.with_file_name(format!("{stem} ({i}){ext}"));
        if !c.exists() {
            return c;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(join_remote("/", "a"), "/a");
        assert_eq!(join_remote("/home/x", "a"), "/home/x/a");
        assert_eq!(parent_remote("/home/x"), Some("/home".into()));
        assert_eq!(parent_remote("/home"), Some("/".into()));
        assert_eq!(parent_remote("/"), None);
    }
}

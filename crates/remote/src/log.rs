//! The connection log: each step of connecting (route, proxy, jump host,
//! host key, login), shown while a session opens and explained when it
//! fails.

use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Ok,
    Warn,
    Error,
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub level: LogLevel,
    pub text: String,
    /// What an error most likely means (shown under it).
    pub hint: Option<String>,
    /// Milliseconds since connecting began.
    pub at_ms: u64,
}

type Sink = Arc<dyn Fn(&LogLine) + Send + Sync>;

/// Collects the steps of one connection and passes each to a sink (the UI).
#[derive(Clone)]
pub struct ConnLog {
    start: Instant,
    lines: Arc<Mutex<Vec<LogLine>>>,
    sink: Option<Sink>,
}

impl Default for ConnLog {
    fn default() -> Self {
        ConnLog { start: Instant::now(), lines: Default::default(), sink: None }
    }
}

impl ConnLog {
    pub fn new(sink: impl Fn(&LogLine) + Send + Sync + 'static) -> Self {
        ConnLog { sink: Some(Arc::new(sink)), ..Default::default() }
    }

    pub fn push(&self, level: LogLevel, text: impl Into<String>) {
        let text = text.into();
        let hint = (level == LogLevel::Error).then(|| explain(&text)).flatten().map(str::to_string);
        let line = LogLine { level, text, hint, at_ms: self.start.elapsed().as_millis() as u64 };
        log::debug!("{:?} {}", line.level, line.text);
        if let Some(s) = &self.sink {
            s(&line);
        }
        self.lines.lock().unwrap().push(line);
    }

    pub fn info(&self, t: impl Into<String>) {
        self.push(LogLevel::Info, t)
    }
    pub fn ok(&self, t: impl Into<String>) {
        self.push(LogLevel::Ok, t)
    }
    pub fn warn(&self, t: impl Into<String>) {
        self.push(LogLevel::Warn, t)
    }
    pub fn error(&self, t: impl Into<String>) {
        self.push(LogLevel::Error, t)
    }

    pub fn lines(&self) -> Vec<LogLine> {
        self.lines.lock().unwrap().clone()
    }
}

/// What a connection error most likely means, in MyRemote's words (its
/// connlog.go `explain`), checked in the same order.
pub fn explain(err: &str) -> Option<&'static str> {
    let e = err.to_lowercase();
    let hints: &[(&[&str], &str)] = &[
        (
            &["berbeda dengan yang dipercaya", "host key mismatch"],
            "Host key server berbeda dengan yang dipercaya. Server mungkin diinstal ulang, atau ada pihak lain di tengah koneksi. Hubungi admin sebelum melanjutkan.",
        ),
        (&["belum dipercaya"], "Kebijakan host key host ini ketat: percayai host key-nya dulu di Known Hosts."),
        (&["tidak ada password atau private key"], "Host ini belum punya login. Simpan login di host, atau pilih Ganti login."),
        (&["passphrase"], "Private key terkunci passphrase. Isi passphrase di login host."),
        (&["private key tidak valid", "private key tidak dapat dibaca"], "Private key tersimpan rusak atau formatnya tidak didukung."),
        (&["proxy"], "Gagal di proxy. Periksa alamat, port dan login proxy, dan apakah proxy bisa menjangkau host."),
        (
            &["no such host", "server misbehaving", "failed to lookup", "name or service not known", "nodename nor servname"],
            "Nama host tidak ditemukan di DNS. Periksa alamat host, atau DNS jaringan ini.",
        ),
        (&["connection refused"], "Host menolak koneksi di port ini. Layanan SSH tidak berjalan, atau port salah."),
        (
            &["no route to host", "network is unreachable", "host is down", "host is unreachable"],
            "Jaringan ke host tidak tersedia. Periksa koneksi internet, VPN, atau rute ke host.",
        ),
        (
            &["unable to authenticate", "authentication failed", "login ditolak"],
            "Login ditolak server. Periksa username, password atau private key. Metode yang dicoba tercatat di log.",
        ),
        (
            &["handshake ssh tidak selesai", "menunggu jawaban ssh"],
            "Port terbuka tapi server tidak menjawab sebagai SSH. Port ini mungkin bukan SSH, atau server sedang sangat sibuk.",
        ),
        (&["i/o timeout", "deadline exceeded", "timed out", "timeout", "waktu habis"], "Tidak ada balasan dari host. Host mati, diblok firewall, atau alamat salah."),
        (
            &["connection reset", "eof", "broken pipe"],
            "Server memutus koneksi saat handshake. Port ini mungkin bukan SSH, atau server membatasi koneksi (fail2ban, MaxStartups, AllowUsers).",
        ),
        (
            &["no common algorithm"],
            "Aplikasi dan server tidak punya algoritma enkripsi yang sama. Server mungkin terlalu lama, atau algoritmanya dibatasi.",
        ),
    ];
    hints.iter().find(|(keys, _)| keys.iter().any(|k| e.contains(k))).map(|(_, h)| *h)
}

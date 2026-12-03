//! RDP sessions (IronRDP): TLS + CredSSP (NLA), the remote screen, fast-path
//! input, dynamic resolution and a two-way text clipboard. Adapted from the
//! IronRDP client (MIT/Apache-2.0, Devolutions) to run over any stream, so
//! jump hosts and proxies work like for SSH.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use futures::channel::mpsc as fmpsc;
use ironrdp_cliprdr::backend::{ClipboardMessage, CliprdrBackend};
use ironrdp_cliprdr::pdu::{
    ClipboardFileAttributes, ClipboardFormat, ClipboardFormatId, ClipboardFormatName, ClipboardGeneralCapabilityFlags, FileContentsFlags, FileContentsRequest,
    FileContentsResponse, FileDescriptor, FormatDataRequest, FormatDataResponse, LockDataId, OwnedFormatDataResponse,
};
use ironrdp_connector::connection_activation::ConnectionActivationState;
use ironrdp_connector::{ConnectionResult, Credentials, DesktopSize};
use ironrdp_core::WriteBuf;
use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use ironrdp_tokio::{FramedWrite as _, split_tokio_framed};
use or_vault::Grant;
use tokio::sync::mpsc;

use crate::desktop::{ALT, Button, CONTROL, DELETE, DesktopEvent, DesktopInput, Frame};
use crate::log::ConnLog;
use crate::ssh::{self, Context};
use crate::pointer::PointerShape;
use crate::vnc::{DesktopHandle, FRAME_EVERY, syncable};

/// The size used when the window's is not known yet.
pub const DEFAULT_SIZE: (u16, u16) = (1280, 800);

/// Opens an RDP session on the grant's host, sized `width` x `height` (the
/// host's fixed resolution wins over it).
pub fn start(grant: Grant, ctx: Context, width: u16, height: u16) -> (DesktopHandle, fmpsc::UnboundedReceiver<DesktopEvent>) {
    let (ev_tx, ev_rx) = fmpsc::unbounded();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let clip_tx = in_tx.clone();
    // IronRDP's connection future is not Send: the session gets its own
    // thread and single-threaded runtime.
    std::thread::Builder::new().name("openremote-rdp".into()).spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(e) => {
                let _ = ev_tx.unbounded_send(DesktopEvent::Closed { reason: e.to_string(), failed: true });
                return;
            }
        };
        rt.block_on(async move {
        let log_tx = ev_tx.clone();
        let log = ConnLog::new(move |l| {
            let _ = log_tx.unbounded_send(DesktopEvent::Log(l.clone()));
        });
        let (reason, failed) = match run(&grant, &ctx, &log, width, height, in_rx, clip_tx, &ev_tx).await {
            Ok(r) => (r, false),
            Err(e) => {
                let msg = format!("{e:#}");
                log.error(msg.clone());
                if let Some(h) = explain(&msg).or_else(|| crate::log::explain(&msg)) {
                    log.info(h);
                }
                (msg, true)
            }
        };
        let _ = ev_tx.unbounded_send(DesktopEvent::Closed { reason, failed });
        });
    }).expect("thread");
    (DesktopHandle { tx: in_tx }, ev_rx)
}

fn explain(err: &str) -> Option<&'static str> {
    let e = err.to_lowercase();
    if e.contains("logon") || e.contains("credssp") || e.contains("authentication") || e.contains("ntlm") {
        Some("Login RDP ditolak: periksa username, password dan domain.")
    } else if e.contains("certificate") || e.contains("tls") {
        Some("Sertifikat TLS server tidak dipercaya: centang \"Terima sertifikat apa pun\" di editor host bila server memakai sertifikat self-signed.")
    } else if e.contains("negotiation") || e.contains("security protocol") {
        Some("Mode keamanan tidak cocok dengan server: coba Otomatis, NLA, atau TLS di editor host.")
    } else {
        None
    }
}

/// "1920x1080" → (1920, 1080).
pub fn parse_resolution(s: &str) -> Option<(u16, u16)> {
    let (w, h) = s.trim().split_once(['x', 'X', '×'])?;
    let (w, h): (u16, u16) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w >= 200 && h >= 200 && w <= 8192 && h <= 8192).then_some((w, h))
}

fn connector_config(grant: &Grant, width: u16, height: u16) -> Result<ironrdp_connector::Config> {
    let e = &grant.endpoint;
    let o = &e.options;
    // "DOMAIN\user" or "user@domain" in the username field also work.
    let (mut username, mut domain) = (e.username.clone(), (!o.domain.trim().is_empty()).then(|| o.domain.trim().to_string()));
    if domain.is_none()
        && let Some((d, u)) = e.username.split_once('\\')
    {
        domain = Some(d.to_string());
        username = u.to_string();
    }
    let (enable_tls, enable_credssp) = match o.security.as_str() {
        "tls" => (true, false),
        "nla" => (false, true),
        _ => (true, true),
    };
    let codecs = ironrdp_pdu::rdp::capability_sets::client_codecs_capabilities(&[]).map_err(|e| anyhow!("codec RDP: {e}"))?;
    Ok(ironrdp_connector::Config {
        desktop_size: DesktopSize { width, height },
        monitor_layout: None,
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        enable_tls,
        enable_credssp,
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword { username, password: e.password.clone() },
        domain,
        client_build: 0,
        client_name: "OpenRemote".into(),
        keyboard_type: ironrdp_pdu::gcc::KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_functional_keys_count: 12,
        keyboard_layout: 0,
        connection_type: ironrdp_pdu::gcc::ConnectionType::Lan,
        ime_file_name: String::new(),
        bitmap: Some(ironrdp_connector::BitmapConfig { lossy_compression: true, color_depth: 32, codecs }),
        dig_product_id: String::new(),
        client_dir: String::new(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: ironrdp_pdu::rdp::capability_sets::RailSupportLevel::empty(),
        support_dyn_vc_gfx_protocol: false,
        platform: ironrdp_pdu::rdp::capability_sets::MajorPlatformType::UNSPECIFIED,
        hardware_id: None,
        request_data: None,
        autologon: true,
        enable_audio_playback: false,
        enable_audio_capture: false,
        performance_flags: Default::default(),
        license_cache: None,
        timezone_info: Default::default(),
        compression_type: Some(ironrdp_pdu::rdp::client_info::CompressionType::K64),
        // The server's pointer comes as a picture for the local cursor
        // (DesktopEvent::Pointer), not drawn into the screen: drawn there it
        // follows the mouse a round trip and a frame late.
        enable_server_pointer: true,
        pointer_software_rendering: false,
        multitransport_flags: None,
    })
}

/// Kerberos would need a KDC on the network; NTLM needs nothing.
struct NoKdc;

impl ironrdp_tokio::NetworkClient for NoKdc {
    async fn send(&mut self, _: &ironrdp_connector::sspi::generator::NetworkRequest) -> ironrdp_connector::ConnectorResult<Vec<u8>> {
        Err(ironrdp_connector::general_err!("Kerberos tidak didukung; server harus menerima NTLM"))
    }
}

// --- clipboard ---------------------------------------------------------------------------

/// What the clipboard backend asks of the session loop.
#[derive(Debug)]
enum Clip {
    Message(ClipboardMessage),
    RemoteText(String),
    /// The remote copied files (empty: it copied something else).
    RemoteFiles(Vec<FileDescriptor>, Option<u32>),
    /// A piece of a remote file we asked for (None: the remote refused).
    FileData { stream: u32, data: Option<Vec<u8>> },
    /// The remote read a range of a file we offered.
    Served { name: String, done: u64, total: u64 },
}

/// A local file offered on the remote clipboard.
#[derive(Debug)]
struct LocalFile {
    path: std::path::PathBuf,
    name: String,
    size: u64,
}

/// The CLIPRDR backend: text both ways, and files (MyRemote's "Kirim file"
/// and "Unduh file").
#[derive(Debug)]
struct ClipBackend {
    tx: mpsc::UnboundedSender<Clip>,
    local: Arc<Mutex<Option<String>>>,
    files: Arc<Mutex<Vec<LocalFile>>>,
}

/// A chunk of a file asked for at a time.
const FILE_CHUNK: u32 = 256 * 1024;

ironrdp_core::impl_as_any!(ClipBackend);

impl ClipBackend {
    fn send(&self, m: ClipboardMessage) {
        let _ = self.tx.send(Clip::Message(m));
    }

    fn formats(&self) -> Vec<ClipboardFormat> {
        if self.local.lock().unwrap().is_some() { vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)] } else { Vec::new() }
    }
}

impl CliprdrBackend for ClipBackend {
    fn temporary_directory(&self) -> &str {
        ".cliprdr"
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
            | ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
            | ClipboardGeneralCapabilityFlags::FILECLIP_NO_FILE_PATHS
            | ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA
            | ClipboardGeneralCapabilityFlags::HUGE_FILE_SUPPORT_ENABLED
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {
        let f = self.formats();
        self.send(ClipboardMessage::SendInitiateCopy(f));
    }

    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, available: &[ClipboardFormat]) {
        // Files: their list is fetched now, so the toolbar can offer them.
        if let Some(f) = available.iter().find(|f| f.name.as_ref().is_some_and(|n| n.value() == ClipboardFormatName::FILE_LIST.value())) {
            self.send(ClipboardMessage::SendInitiatePaste(f.id));
            return;
        }
        let _ = self.tx.send(Clip::RemoteFiles(Vec::new(), None));
        if available.iter().any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT) {
            self.send(ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT));
        }
    }

    fn on_remote_file_list(&mut self, files: &[FileDescriptor], clip_data_id: Option<u32>) {
        let _ = self.tx.send(Clip::RemoteFiles(files.to_vec(), clip_data_id));
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let text = self.local.lock().unwrap().clone();
        let resp: OwnedFormatDataResponse = match text {
            Some(t) if request.format == ClipboardFormatId::CF_UNICODETEXT => FormatDataResponse::new_unicode_string(&t),
            _ => FormatDataResponse::new_error(),
        };
        self.send(ClipboardMessage::SendFormatData(resp));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if response.is_error() {
            return;
        }
        let units: Vec<u16> = response.data().as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|u| *u != 0).collect();
        let text = String::from_utf16_lossy(&units);
        let _ = self.tx.send(Clip::RemoteText(text));
    }

    /// The remote pastes a file we offered: its size, or a range of it.
    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        use std::io::{Read, Seek, SeekFrom};
        let files = self.files.lock().unwrap();
        let resp = match usize::try_from(request.index).ok().and_then(|i| files.get(i)) {
            Some(f) if request.flags.contains(FileContentsFlags::SIZE) => FileContentsResponse::new_size_response(request.stream_id, f.size),
            Some(f) => {
                let read = (|| -> std::io::Result<Vec<u8>> {
                    let mut file = std::fs::File::open(&f.path)?;
                    file.seek(SeekFrom::Start(request.position))?;
                    let mut buf = Vec::with_capacity(request.requested_size as usize);
                    file.take(request.requested_size as u64).read_to_end(&mut buf)?;
                    Ok(buf)
                })();
                match read {
                    Ok(buf) => {
                        let done = (request.position + buf.len() as u64).min(f.size);
                        let _ = self.tx.send(Clip::Served { name: f.name.clone(), done, total: f.size });
                        FileContentsResponse::new_data_response(request.stream_id, buf)
                    }
                    Err(_) => FileContentsResponse::new_error(request.stream_id),
                }
            }
            None => FileContentsResponse::new_error(request.stream_id),
        };
        drop(files);
        self.send(ClipboardMessage::SendFileContentsResponse(resp));
    }

    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        let data = (!response.is_error()).then(|| response.data().to_vec());
        let _ = self.tx.send(Clip::FileData { stream: response.stream_id(), data });
    }
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

/// Remote files being saved, one chunk at a time.
struct Download {
    /// (index in the remote list, where it goes, size, name).
    queue: std::collections::VecDeque<(i32, std::path::PathBuf, u64, String)>,
    current: Option<Fetching>,
    lock: Option<u32>,
    done: usize,
}

struct Fetching {
    stream: u32,
    index: i32,
    file: std::fs::File,
    pos: u64,
    size: u64,
    name: String,
}

impl Download {
    fn finished(&self) -> bool {
        self.current.is_none() && self.queue.is_empty()
    }

    /// Writes a piece that arrived.
    fn on_data(&mut self, data: Option<Vec<u8>>, events: &fmpsc::UnboundedSender<DesktopEvent>) -> Result<(), String> {
        use std::io::Write;
        let c = self.current.as_mut().ok_or("tidak ada unduhan")?;
        let data = data.ok_or_else(|| format!("{}: server menolak membaca file", c.name))?;
        c.file.write_all(&data).map_err(|e| format!("{}: {e}", c.name))?;
        c.pos += data.len() as u64;
        if data.is_empty() || c.pos >= c.size {
            self.current = None;
            self.done += 1;
        } else {
            let _ = events.unbounded_send(DesktopEvent::Transfer(format!("{} {}%", c.name, c.pos * 100 / c.size.max(1))));
        }
        Ok(())
    }

    /// Asks for the next piece (opening the next file when one is done).
    fn advance(&mut self, stage: &mut ActiveStage, next_stream: &mut u32, events: &fmpsc::UnboundedSender<DesktopEvent>) -> Result<Vec<ActiveStageOutput>> {
        while self.current.is_none() {
            let Some((index, target, size, name)) = self.queue.pop_front() else { return Ok(Vec::new()) };
            if let Some(dir) = target.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let file = match std::fs::File::create(&target) {
                Ok(f) => f,
                Err(e) => {
                    let _ = events.unbounded_send(DesktopEvent::Downloaded(Err(format!("{}: {e}", target.display()))));
                    self.queue.clear();
                    return Ok(Vec::new());
                }
            };
            if size == 0 {
                self.done += 1;
                continue;
            }
            *next_stream = next_stream.wrapping_add(1);
            self.current = Some(Fetching { stream: *next_stream, index, file, pos: 0, size, name });
        }
        let c = self.current.as_ref().expect("a file");
        let request = FileContentsRequest {
            stream_id: c.stream,
            index: c.index,
            flags: FileContentsFlags::RANGE,
            position: c.pos,
            requested_size: FILE_CHUNK.min((c.size - c.pos).min(u32::MAX as u64) as u32),
            data_id: self.lock,
        };
        match stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>().map(|cl| cl.request_file_contents(request)) {
            Some(Ok(m)) => Ok(vec![ActiveStageOutput::ResponseFrame(stage.process_svc_processor_messages(m).map_err(|e| anyhow!("{e}"))?)]),
            Some(Err(e)) => {
                let _ = events.unbounded_send(DesktopEvent::Downloaded(Err(format!("{}: {e}", c.name))));
                self.current = None;
                self.queue.clear();
                Ok(Vec::new())
            }
            None => Ok(Vec::new()),
        }
    }
}

// --- session -----------------------------------------------------------------------------

type Upgraded = ironrdp_tokio::TokioFramed<Box<dyn RW>>;
trait RW: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + Sync {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + Sync> RW for T {}

async fn connect(grant: &Grant, ctx: &Context, log: &ConnLog, width: u16, height: u16, clip: ClipBackend) -> Result<(ConnectionResult, Upgraded, Option<Arc<russh::client::Handle<ssh::ClientHandler>>>)> {
    let (stream, jump) = ssh::open_stream(grant, ctx, log).await?;
    let mut framed = ironrdp_tokio::TokioFramed::new(syncable(stream));
    let drdynvc = ironrdp_dvc::DrdynvcClient::new().with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())));
    let mut connector = ironrdp_connector::ClientConnector::new(connector_config(grant, width, height)?, "127.0.0.1:0".parse().unwrap()).with_static_channel(drdynvc);
    connector.attach_static_channel(ironrdp_cliprdr::Cliprdr::new(Box::new(clip)));
    log.info("Negosiasi RDP");
    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector).await.map_err(|e| anyhow!("negosiasi RDP gagal: {e}"))?;
    let (initial, leftover) = framed.into_inner();
    let validation = if grant.endpoint.options.ignore_cert {
        ironrdp_tls::CertificateValidation::DangerouslyAcceptInvalidCertificate
    } else {
        ironrdp_tls::CertificateValidation::Strict
    };
    let name = grant.endpoint.address.clone();
    let (tls, cert) = ironrdp_tls::upgrade_with_certificate_validation(initial, &name, validation).await.context("TLS ke server RDP")?;
    log.ok("TLS siap");
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let boxed: Box<dyn RW> = Box::new(tls);
    let mut framed = ironrdp_tokio::TokioFramed::new_with_leftover(boxed, leftover);
    let key = ironrdp_tls::extract_tls_server_public_key(&cert).ok_or_else(|| anyhow!("public key TLS server tidak terbaca"))?.to_owned();
    log.info(format!("Login sebagai {}", grant.endpoint.username));
    let outcome = ironrdp_tokio::connect_finalize(upgraded, connector, &mut framed, &mut NoKdc, ironrdp_connector::ServerName::new(&name), key, None)
        .await
        .map_err(|e| anyhow!("login RDP gagal: {e}"))?;
    let result = outcome.into_connected().map_err(|e| anyhow!("server mengalihkan koneksi (redirection) yang belum didukung: {e}"))?;
    log.ok(format!("Login diterima, desktop {}x{}", result.desktop_size.width, result.desktop_size.height));
    Ok((result, framed, jump))
}

#[allow(clippy::too_many_arguments)]
async fn run(
    grant: &Grant,
    ctx: &Context,
    log: &ConnLog,
    width: u16,
    height: u16,
    mut input: mpsc::UnboundedReceiver<DesktopInput>,
    _keep: mpsc::UnboundedSender<DesktopInput>,
    events: &fmpsc::UnboundedSender<DesktopEvent>,
) -> Result<String> {
    let fixed = parse_resolution(&grant.endpoint.options.resolution);
    let (w, h) = fixed.unwrap_or((width.max(200), height.max(200)));
    let (clip_tx, mut clip_rx) = mpsc::unbounded_channel();
    let local = Arc::new(Mutex::new(None::<String>));
    let offered = Arc::new(Mutex::new(Vec::<LocalFile>::new()));
    let (result, framed, _jump) = connect(grant, ctx, log, w, h, ClipBackend { tx: clip_tx, local: local.clone(), files: offered.clone() }).await?;
    // Files the remote copied, and a download in progress.
    let mut remote_files: (Vec<FileDescriptor>, Option<u32>) = (Vec::new(), None);
    let mut download: Option<Download> = None;
    let mut next_stream: u32 = 1;

    let (mut reader, mut writer) = split_tokio_framed(framed);
    let size = result.desktop_size;
    let mut image = DecodedImage::new(PixelFormat::BgrA32, size.width, size.height);
    let _ = events.unbounded_send(DesktopEvent::Ready { width: size.width as u32, height: size.height as u32 });
    let activation = result.activation_factory;
    let mut stage: ActiveStage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: result.enable_server_pointer,
        pointer_software_rendering: result.pointer_software_rendering,
    }
    .build();
    let mut db = Database::new();
    let mut dirty = true;
    let mut tick = tokio::time::interval(FRAME_EVERY);
    let mut housekeeping = tokio::time::interval(Duration::from_secs(5));
    let view_only = false;
    // Asked to close: the server may just drop the connection then.
    let mut closing = false;

    let mut last_pointer = None;
    let reason = 'outer: loop {
        let outputs: Vec<ActiveStageOutput> = tokio::select! {
            frame = reader.read_pdu() => {
                let (action, payload) = match frame {
                    Ok(f) => f,
                    Err(_) if closing => break 'outer "ditutup".to_string(),
                    Err(e) => return Err(anyhow!("koneksi RDP terputus: {e}")),
                };
                stage.process(&mut image, action, &payload, None).map_err(|e| anyhow!("RDP: {e}"))?
            }
            inp = input.recv() => {
                let Some(inp) = inp else { break 'outer "tab ditutup".to_string() };
                match inp {
                    DesktopInput::Close => {
                        closing = true;
                        stage.graceful_shutdown().map_err(|e| anyhow!("{e}"))?
                    }
                    DesktopInput::Resize { width, height } => {
                        if fixed.is_some() {
                            Vec::new()
                        } else {
                            let (w, h) = ironrdp_displaycontrol::pdu::MonitorLayoutEntry::adjust_display_size(width as u32, height as u32);
                            match stage.encode_resize(w, h, None, None) {
                                Some(f) => vec![ActiveStageOutput::ResponseFrame(f.map_err(|e| anyhow!("{e}"))?)],
                                None => Vec::new(),
                            }
                        }
                    }
                    DesktopInput::ClipboardText(t) => {
                        *local.lock().unwrap() = Some(t);
                        match stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>() {
                            Some(c) => match c.initiate_copy(&[ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]) {
                                Ok(m) => vec![ActiveStageOutput::ResponseFrame(stage.process_svc_processor_messages(m).map_err(|e| anyhow!("{e}"))?)],
                                Err(e) => {
                                    log::debug!("clipboard copy: {e}");
                                    Vec::new()
                                }
                            },
                            None => Vec::new(),
                        }
                    }
                    DesktopInput::SendFiles(paths) => {
                        let list: Vec<LocalFile> = paths
                            .iter()
                            .filter_map(|p| {
                                let md = std::fs::metadata(p).ok().filter(|m| m.is_file())?;
                                Some(LocalFile { path: p.clone(), name: p.file_name()?.to_string_lossy().to_string(), size: md.len() })
                            })
                            .collect();
                        let descs: Vec<FileDescriptor> = list
                            .iter()
                            .map(|f| FileDescriptor::new(f.name.clone()).with_file_size(f.size).with_attributes(ClipboardFileAttributes::NORMAL))
                            .collect();
                        *offered.lock().unwrap() = list;
                        match stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>().map(|c| c.initiate_file_copy(descs)) {
                            Some(Ok(m)) => vec![ActiveStageOutput::ResponseFrame(stage.process_svc_processor_messages(m).map_err(|e| anyhow!("{e}"))?)],
                            Some(Err(e)) => {
                                let _ = events.unbounded_send(DesktopEvent::Downloaded(Err(format!("server tidak menerima file lewat clipboard: {e}"))));
                                Vec::new()
                            }
                            None => Vec::new(),
                        }
                    }
                    DesktopInput::DownloadFiles(dir) => {
                        let (files, lock) = remote_files.clone();
                        let mut queue = std::collections::VecDeque::new();
                        for (i, f) in files.iter().enumerate() {
                            let rel = f.relative_path.as_deref().map(|p| p.replace('\\', "/")).unwrap_or_default();
                            let target = dir.join(&rel).join(&f.name);
                            if f.attributes.is_some_and(|a| a.contains(ClipboardFileAttributes::DIRECTORY)) {
                                let _ = std::fs::create_dir_all(&target);
                            } else {
                                queue.push_back((i as i32, target, f.file_size.unwrap_or(0), f.name.clone()));
                            }
                        }
                        let mut dl = Download { queue, current: None, lock, done: 0 };
                        let out = dl.advance(&mut stage, &mut next_stream, events)?;
                        if dl.finished() {
                            let _ = events.unbounded_send(DesktopEvent::Downloaded(Ok(dl.done)));
                        } else {
                            download = Some(dl);
                        }
                        out
                    }
                    other if !view_only => {
                        let ops = operations(other);
                        let fp = db.apply(ops);
                        stage.process_fastpath_input(&mut image, &fp).map_err(|e| anyhow!("{e}"))?
                    }
                    _ => Vec::new(),
                }
            }
            clip = clip_rx.recv() => {
                match clip {
                    Some(Clip::RemoteText(t)) => {
                        let _ = events.unbounded_send(DesktopEvent::ClipboardText(t));
                        Vec::new()
                    }
                    Some(Clip::RemoteFiles(files, lock)) => {
                        let n = files.iter().filter(|f| !f.attributes.is_some_and(|a| a.contains(ClipboardFileAttributes::DIRECTORY))).count();
                        remote_files = (files, lock);
                        let _ = events.unbounded_send(DesktopEvent::RemoteFiles(n));
                        Vec::new()
                    }
                    Some(Clip::Served { name, done, total }) => {
                        let text = if total == 0 || done >= total { String::new() } else { format!("{name} {}%", done * 100 / total) };
                        let _ = events.unbounded_send(DesktopEvent::Transfer(text));
                        Vec::new()
                    }
                    Some(Clip::FileData { stream, data }) => match download.as_mut() {
                        Some(dl) if dl.current.as_ref().is_some_and(|c| c.stream == stream) => match dl.on_data(data, events) {
                            Ok(()) => {
                                let out = dl.advance(&mut stage, &mut next_stream, events)?;
                                if dl.finished() {
                                    let n = dl.done;
                                    download = None;
                                    let _ = events.unbounded_send(DesktopEvent::Transfer(String::new()));
                                    let _ = events.unbounded_send(DesktopEvent::Downloaded(Ok(n)));
                                }
                                out
                            }
                            Err(e) => {
                                download = None;
                                let _ = events.unbounded_send(DesktopEvent::Transfer(String::new()));
                                let _ = events.unbounded_send(DesktopEvent::Downloaded(Err(e)));
                                Vec::new()
                            }
                        },
                        _ => Vec::new(),
                    },
                    Some(Clip::Message(m)) => {
                        let Some(c) = stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>() else { continue };
                        let msgs = match m {
                            ClipboardMessage::SendInitiateCopy(f) => c.initiate_copy(&f),
                            ClipboardMessage::SendFormatData(r) => c.submit_format_data(r),
                            ClipboardMessage::SendInitiatePaste(f) => c.initiate_paste(f),
                            ClipboardMessage::SendFileContentsResponse(r) => c.submit_file_contents(r),
                            _ => continue,
                        };
                        match msgs {
                            Ok(m) => vec![ActiveStageOutput::ResponseFrame(stage.process_svc_processor_messages(m).map_err(|e| anyhow!("{e}"))?)],
                            Err(e) => {
                                log::debug!("clipboard: {e}");
                                Vec::new()
                            }
                        }
                    }
                    None => Vec::new(),
                }
            }
            _ = tick.tick() => {
                if dirty {
                    dirty = false;
                    let mut data = image.data().to_vec();
                    for px in data.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                    let frame = Frame { width: image.width() as u32, height: image.height() as u32, bgra: Arc::new(data) };
                    if events.unbounded_send(DesktopEvent::Frame(frame)).is_err() {
                        break 'outer "tab ditutup".to_string();
                    }
                }
                Vec::new()
            }
            _ = housekeeping.tick() => {
                match stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>().map(|c| c.drive_timeouts()) {
                    Some(Ok(m)) => {
                        let f = stage.process_svc_processor_messages(m).map_err(|e| anyhow!("{e}"))?;
                        if f.is_empty() { Vec::new() } else { vec![ActiveStageOutput::ResponseFrame(f)] }
                    }
                    _ => Vec::new(),
                }
            }
        };
        for out in outputs {
            match out {
                ActiveStageOutput::ResponseFrame(f) => {
                    if !f.is_empty() {
                        match writer.write_all(&f).await {
                            Ok(()) => {}
                            Err(_) if closing => break 'outer "ditutup".to_string(),
                            Err(e) => return Err(anyhow!("koneksi RDP terputus: {e}")),
                        }
                    }
                }
                ActiveStageOutput::GraphicsUpdate(_) => dirty = true,
                ActiveStageOutput::DeactivateAll => {
                    let mut seq = activation.create();
                    let mut buf = WriteBuf::new();
                    loop {
                        let written = ironrdp_tokio::single_sequence_step_read(&mut reader, &mut seq, &mut buf).await.map_err(|e| anyhow!("reaktivasi RDP: {e}"))?;
                        if written.size().is_some() {
                            writer.write_all(buf.filled()).await.map_err(|e| anyhow!("{e}"))?;
                        }
                        if let ConnectionActivationState::Finalized { desktop_size, share_id, static_channel_chunk_size, enable_server_pointer, pointer_software_rendering, .. } =
                            seq.connection_activation_state()
                        {
                            image = DecodedImage::new(PixelFormat::BgrA32, desktop_size.width, desktop_size.height);
                            stage.reactivate(seq.io_channel_id(), seq.user_channel_id(), share_id, enable_server_pointer, pointer_software_rendering, static_channel_chunk_size);
                            let _ = events.unbounded_send(DesktopEvent::Ready { width: desktop_size.width as u32, height: desktop_size.height as u32 });
                            dirty = true;
                            break;
                        }
                    }
                }
                ActiveStageOutput::Terminate(reason) => break 'outer format!("sesi diakhiri server: {reason}"),
                ActiveStageOutput::PointerDefault => send_pointer(events, &mut last_pointer, PointerShape::Arrow),
                ActiveStageOutput::PointerHidden => send_pointer(events, &mut last_pointer, PointerShape::Hidden),
                ActiveStageOutput::PointerBitmap(p) => {
                    // RGBA; the soft shadow under a pointer is not its shape.
                    let w = p.width as usize;
                    let shape = crate::pointer::classify(w, p.height as usize, |x, y| p.bitmap_data.get((y * w + x) * 4 + 3).is_some_and(|a| *a >= 128));
                    send_pointer(events, &mut last_pointer, shape)
                }
                _ => {}
            }
        }
    };
    Ok(reason)
}

/// The input database operations for a UI input.
fn operations(inp: DesktopInput) -> Vec<Operation> {
    let pos = |x, y| Operation::MouseMove(MousePosition { x, y });
    let btn = |b: Button| match b {
        Button::Left => MouseButton::Left,
        Button::Middle => MouseButton::Middle,
        Button::Right => MouseButton::Right,
    };
    let key = |code: u16, down: bool| if down { Operation::KeyPressed(Scancode::from_u16(code)) } else { Operation::KeyReleased(Scancode::from_u16(code)) };
    match inp {
        DesktopInput::MouseMove { x, y } => vec![pos(x, y)],
        DesktopInput::MouseButton { button, down, x, y } => {
            vec![pos(x, y), if down { Operation::MouseButtonPressed(btn(button)) } else { Operation::MouseButtonReleased(btn(button)) }]
        }
        DesktopInput::Wheel { dy, dx, x, y } => {
            let mut v = vec![pos(x, y)];
            if dy != 0 {
                v.push(Operation::WheelRotations(WheelRotations { is_vertical: true, rotation_units: dy.saturating_mul(120) }));
            }
            if dx != 0 {
                v.push(Operation::WheelRotations(WheelRotations { is_vertical: false, rotation_units: dx.saturating_mul(120) }));
            }
            v
        }
        DesktopInput::Key { key: k, down } => vec![key(k.scancode, down)],
        DesktopInput::Text(t) => t.chars().flat_map(|c| [Operation::UnicodeKeyPressed(c), Operation::UnicodeKeyReleased(c)]).collect(),
        DesktopInput::CtrlAltDel => vec![
            key(CONTROL.scancode, true),
            key(ALT.scancode, true),
            key(DELETE.scancode, true),
            key(DELETE.scancode, false),
            key(ALT.scancode, false),
            key(CONTROL.scancode, false),
        ],
        DesktopInput::ClipboardText(_) | DesktopInput::Resize { .. } | DesktopInput::Close | DesktopInput::SendFiles(_) | DesktopInput::DownloadFiles(_) => Vec::new(),
    }
}

/// Tells the UI the pointer's shape when it changes.
fn send_pointer(events: &fmpsc::UnboundedSender<DesktopEvent>, last: &mut Option<PointerShape>, shape: PointerShape) {
    if *last != Some(shape) {
        *last = Some(shape);
        let _ = events.unbounded_send(DesktopEvent::Pointer(shape));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Kirim file": the remote asks for an offered file's size, then reads
    /// it in ranges; the backend answers from the file on disk.
    #[test]
    fn serves_offered_files() {
        let dir = std::env::temp_dir().join(format!("or-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kirim.bin");
        let content: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &content).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let files = Arc::new(Mutex::new(vec![LocalFile { path: path.clone(), name: "kirim.bin".into(), size: content.len() as u64 }]));
        let mut b = ClipBackend { tx, local: Arc::new(Mutex::new(None)), files };
        let caps = b.client_capabilities();
        assert!(caps.contains(ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED), "file streams are offered");

        let response = |rx: &mut mpsc::UnboundedReceiver<Clip>| loop {
            match rx.try_recv().expect("a response") {
                Clip::Message(ClipboardMessage::SendFileContentsResponse(r)) => return r,
                _ => continue,
            }
        };
        b.on_file_contents_request(FileContentsRequest { stream_id: 7, index: 0, flags: FileContentsFlags::SIZE, position: 0, requested_size: 8, data_id: None });
        let r = response(&mut rx);
        assert_eq!(r.stream_id(), 7);
        assert_eq!(r.data_as_size().unwrap(), content.len() as u64);

        let mut got = Vec::new();
        let mut pos = 0u64;
        while (pos as usize) < content.len() {
            b.on_file_contents_request(FileContentsRequest { stream_id: 8, index: 0, flags: FileContentsFlags::RANGE, position: pos, requested_size: 65_536, data_id: None });
            let r = response(&mut rx);
            assert!(!r.is_error());
            assert!(!r.data().is_empty());
            pos += r.data().len() as u64;
            got.extend_from_slice(r.data());
        }
        assert_eq!(got, content, "the remote gets the file as it is");

        // A file that is not on offer is refused.
        b.on_file_contents_request(FileContentsRequest { stream_id: 9, index: 3, flags: FileContentsFlags::RANGE, position: 0, requested_size: 10, data_id: None });
        assert!(response(&mut rx).is_error());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolutions() {
        assert_eq!(parse_resolution("1920x1080"), Some((1920, 1080)));
        assert_eq!(parse_resolution(" 1080 X 1920 "), Some((1080, 1920)));
        assert_eq!(parse_resolution("auto"), None);
        assert_eq!(parse_resolution("10x10"), None);
    }
}

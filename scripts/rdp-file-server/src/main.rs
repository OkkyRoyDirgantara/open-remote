//! A small RDP server for testing OpenRemote's file transfer through the RDP
//! clipboard without Windows or an xrdp with FUSE. It takes the files a
//! client offers the way Windows and xrdp do (FileGroupDescriptorW, then
//! FileContents SIZE and RANGE requests against the locked clipboard) into
//! OUT_DIR, then offers OFFER_FILE back for the client to download.
//!
//! ```sh
//! cargo build --release --manifest-path scripts/rdp-file-server/Cargo.toml \
//!   --target-dir target/rdp-file-server
//! target/rdp-file-server/release/rdp-file-server 127.0.0.1:3390 OUT_DIR OFFER_FILE
//! ```
//!
//! Any username and password are accepted; the screen stays empty.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, bail};
use ironrdp_cliprdr::backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory};
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatName, ClipboardGeneralCapabilityFlags, FileContentsFlags, FileContentsRequest, FileContentsResponse, FileDescriptor, FormatDataRequest,
    FormatDataResponse, LockDataId,
};
use ironrdp_server::tokio::sync::mpsc::UnboundedSender;
use ironrdp_server::tokio_rustls::TlsAcceptor;
use ironrdp_server::{CliprdrServerFactory, RdpServer, ServerEvent, ServerEventSender};

/// How much of a file one RANGE request asks for.
const CHUNK: u32 = 64 * 1024;

type Events = Arc<Mutex<Option<UnboundedSender<ServerEvent>>>>;

struct Factory {
    events: Events,
    out: PathBuf,
    offer: PathBuf,
}

impl CliprdrBackendFactory for Factory {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(Backend { events: self.events.clone(), out: self.out.clone(), offer: self.offer.clone(), files: Vec::new(), clip: None, fetching: None, stream: 0 })
    }
}

impl ServerEventSender for Factory {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        *self.events.lock().unwrap() = Some(sender);
    }
}

impl CliprdrServerFactory for Factory {}

/// The file being taken: its place in the list, its size once known, and
/// the bytes so far.
#[derive(Debug)]
struct Fetching {
    index: usize,
    size: Option<u64>,
    data: Vec<u8>,
}

#[derive(Debug)]
struct Backend {
    events: Events,
    out: PathBuf,
    offer: PathBuf,
    /// What the client offered, and the lock it is read under.
    files: Vec<FileDescriptor>,
    clip: Option<u32>,
    fetching: Option<Fetching>,
    stream: u32,
}

ironrdp_core::impl_as_any!(Backend);

impl Backend {
    fn send(&self, message: ClipboardMessage) {
        if let Some(tx) = self.events.lock().unwrap().as_ref() {
            let _ = tx.send(ServerEvent::Clipboard(message));
        }
    }

    fn ask(&mut self, index: usize, flags: FileContentsFlags, position: u64, size: u32) {
        self.stream += 1;
        let request = FileContentsRequest { stream_id: self.stream, index: index as i32, flags, position, requested_size: size, data_id: self.clip };
        self.send(ClipboardMessage::SendFileContentsRequest(request));
    }

    /// Starts on the file at `index`; after the last one, offers ours.
    fn fetch(&mut self, index: usize) {
        if index >= self.files.len() {
            eprintln!("took {} file(s)", self.files.len());
            self.fetching = None;
            self.offer();
            return;
        }
        self.fetching = Some(Fetching { index, size: None, data: Vec::new() });
        self.ask(index, FileContentsFlags::SIZE, 0, 8);
    }

    fn save(&self, index: usize, data: &[u8]) {
        let name = self.files[index].name.rsplit(['/', '\\']).next().unwrap_or("file").to_string();
        // Written whole, then renamed: a file in OUT_DIR is complete.
        let part = self.out.join(format!(".{name}.part"));
        std::fs::write(&part, data).and_then(|_| std::fs::rename(&part, self.out.join(&name))).expect("write to OUT_DIR");
        eprintln!("saved {name} ({} bytes)", data.len());
    }

    fn offer(&self) {
        let size = std::fs::metadata(&self.offer).map(|m| m.len()).unwrap_or(0);
        let name = self.offer.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        eprintln!("offering {name} ({size} bytes)");
        self.send(ClipboardMessage::SendInitiateFileCopy(vec![FileDescriptor::new(name).with_file_size(size)]));
    }
}

impl CliprdrBackend for Backend {
    fn temporary_directory(&self) -> &str {
        "/tmp"
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
            | ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
            | ClipboardGeneralCapabilityFlags::FILECLIP_NO_FILE_PATHS
            | ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA
            | ClipboardGeneralCapabilityFlags::HUGE_FILE_SUPPORT_ENABLED
    }

    fn on_ready(&mut self) {
        eprintln!("clipboard ready");
    }

    fn on_request_format_list(&mut self) {}

    fn on_process_negotiated_capabilities(&mut self, capabilities: ClipboardGeneralCapabilityFlags) {
        eprintln!("clipboard capabilities: {capabilities:?}");
    }

    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        let list = formats.iter().find(|f| f.name().is_some_and(|n| n.value() == ClipboardFormatName::FILE_LIST.value()));
        if let Some(f) = list {
            self.send(ClipboardMessage::SendInitiatePaste(f.id()));
        }
    }

    fn on_format_data_request(&mut self, _: FormatDataRequest) {}

    fn on_format_data_response(&mut self, _: FormatDataResponse<'_>) {}

    fn on_file_contents_request(&mut self, r: FileContentsRequest) {
        let data = std::fs::read(&self.offer).unwrap_or_default();
        let response = if r.index != 0 {
            FileContentsResponse::new_error(r.stream_id)
        } else if r.flags.contains(FileContentsFlags::SIZE) {
            FileContentsResponse::new_size_response(r.stream_id, data.len() as u64)
        } else {
            let start = (r.position as usize).min(data.len());
            let end = (start + r.requested_size as usize).min(data.len());
            FileContentsResponse::new_data_response(r.stream_id, data[start..end].to_vec())
        };
        self.send(ClipboardMessage::SendFileContentsResponse(response));
    }

    fn on_file_contents_response(&mut self, r: FileContentsResponse<'_>) {
        let Some(mut f) = self.fetching.take() else { return };
        if r.is_error() {
            eprintln!("the client refused file {}", f.index);
            return;
        }
        let size = match f.size {
            None => {
                let size = r.data_as_size().unwrap_or(0);
                f.size = Some(size);
                size
            }
            Some(size) => {
                f.data.extend_from_slice(r.data());
                if r.data().is_empty() {
                    eprintln!("file {} ended early", f.index);
                }
                size
            }
        };
        let got = f.data.len() as u64;
        let index = f.index;
        if got >= size || (got > 0 && r.data().is_empty()) {
            self.save(index, &f.data);
            self.fetch(index + 1);
        } else {
            self.fetching = Some(f);
            self.ask(index, FileContentsFlags::RANGE, got, CHUNK.min((size - got).min(u32::MAX as u64) as u32));
        }
    }

    fn on_lock(&mut self, _: LockDataId) {}

    fn on_unlock(&mut self, _: LockDataId) {}

    fn on_remote_file_list(&mut self, files: &[FileDescriptor], clip_data_id: Option<u32>) {
        eprintln!("offered: {:?} (lock {clip_data_id:?})", files.iter().map(|f| (&f.name, f.file_size)).collect::<Vec<_>>());
        self.files = files.to_vec();
        self.clip = clip_data_id;
        self.fetch(0);
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [listen, out, offer] = args.as_slice() else { bail!("usage: rdp-file-server LISTEN_ADDR OUT_DIR OFFER_FILE") };
    let addr: SocketAddr = listen.parse().context("LISTEN_ADDR")?;
    std::fs::create_dir_all(out).context("OUT_DIR")?;
    anyhow::ensure!(std::path::Path::new(offer).is_file(), "OFFER_FILE is not a file");

    let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_string()])?;
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
    let tls = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key)?;
    let factory = Factory { events: Arc::default(), out: out.into(), offer: offer.into() };
    let mut server = RdpServer::builder()
        .with_addr(addr)
        .with_tls(TlsAcceptor::from(Arc::new(tls)))
        .with_no_input()
        .with_no_display()
        .with_cliprdr_factory(Some(Box::new(factory)))
        .build();
    println!("listening on {addr}");
    server.run().await
}

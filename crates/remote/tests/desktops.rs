//! RDP and VNC against real servers:
//!
//! ```sh
//! docker run -d --rm --name openremote-lab-vnc -p 127.0.0.1:5911:5901 \
//!   -e VNC_PW=labvnc consol/debian-xfce-vnc
//! docker run -d --rm --name openremote-lab-rdp -p 127.0.0.1:3399:3389 \
//!   --security-opt seccomp=unconfined --shm-size=1g linuxserver/rdesktop   # abc / abc
//! OPENREMOTE_TEST_VNC=127.0.0.1:5911 OPENREMOTE_TEST_RDP=127.0.0.1:3399 \
//!   cargo test -p or-remote --test desktops
//! ```
//! With OPENREMOTE_TEST_SSH (see lab.rs) and OPENREMOTE_TEST_RDP_INNER (the RDP
//! server's address as the SSH server sees it), RDP also goes through the
//! SSH host as a jump host. With OPENREMOTE_TEST_RDP_CONTAINER (the RDP
//! container's name, with xclip installed) files go both ways through the
//! RDP clipboard. With OPENREMOTE_TEST_RDP_FILE_SERVER (the built
//! scripts/rdp-file-server) files go both ways to a server that reads them
//! the way Windows does, with no container needed.

use std::time::Duration;

use futures::StreamExt;
use or_remote::desktop::{DesktopEvent, DesktopInput};
use or_remote::ssh::Context;
use or_vault::*;

/// The RDP tests log in as the same user: one at a time (xrdp would
/// replace the other's session).
static RDP_USER: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn addr(var: &str) -> Option<(String, u16)> {
    let a = std::env::var(var).ok()?;
    let (h, p) = a.rsplit_once(':')?;
    Some((h.to_string(), p.parse().ok()?))
}

fn host(d: &mut Data, name: &str, address: &str, protocol: Protocol, port: u16, user: &str, pass: &str, jump: Option<Id>) -> Id {
    let mut options = ProtocolOptions::default();
    options.jump_host_id = jump;
    options.ignore_cert = true;
    create_host(d, &HostInput {
        name: name.into(),
        address: address.into(),
        protocols: vec![ProtocolInput {
            protocol,
            port,
            options,
            auth: AuthInput::Inline(LoginInput { username: user.into(), secret: pass.into(), ..Default::default() }),
        }],
        ..Default::default()
    })
    .unwrap()
}

/// Waits for the first frame with something drawn; returns its size.
async fn first_frame(rx: &mut futures::channel::mpsc::UnboundedReceiver<DesktopEvent>) -> (u32, u32) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let ev = tokio::time::timeout_at(deadline, rx.next()).await.expect("a frame in time").expect("events");
        match ev {
            DesktopEvent::Frame(f) => {
                let lit = f.bgra.chunks_exact(4).filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 30).count();
                if lit > (f.width * f.height / 20) as usize {
                    return (f.width, f.height);
                }
            }
            DesktopEvent::Closed { reason, .. } => panic!("closed: {reason}"),
            DesktopEvent::Log(l) => eprintln!("  {:?} {}", l.level, l.text),
            _ => {}
        }
    }
}

async fn closes(rx: &mut futures::channel::mpsc::UnboundedReceiver<DesktopEvent>) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, rx.next()).await {
        if let DesktopEvent::Closed { failed, .. } = ev {
            return !failed;
        }
    }
    false
}

fn grant_for(d: &Data, id: Id, kind: SessionKind) -> Grant {
    grant::grant(d, &SessionRequest { host_id: id, kind, credential_id: None, typed: None }).unwrap()
}

#[test]
fn vnc() {
    let Some((h, p)) = addr("OPENREMOTE_TEST_VNC") else { return eprintln!("OPENREMOTE_TEST_VNC not set") };
    let mut d = Data::default();
    let id = host(&mut d, "vnc", &h, Protocol::Vnc, p, "", "labvnc", None);
    or_remote::runtime().block_on(async {
        let (handle, mut rx) = or_remote::vnc::start(grant_for(&d, id, SessionKind::Vnc), Context::default());
        let (w, hgt) = first_frame(&mut rx).await;
        assert_eq!((w, hgt), (1280, 800));
        handle.send(DesktopInput::MouseMove { x: 100, y: 100 });
        handle.send(DesktopInput::ClipboardText("dari openremote".into()));
        handle.send(DesktopInput::Close);
        assert!(closes(&mut rx).await, "closed cleanly");
    });
}

#[test]
fn rdp() {
    let Some((h, p)) = addr("OPENREMOTE_TEST_RDP") else { return eprintln!("OPENREMOTE_TEST_RDP not set") };
    let _one = RDP_USER.lock().unwrap_or_else(|e| e.into_inner());
    let mut d = Data::default();
    let id = host(&mut d, "rdp", &h, Protocol::Rdp, p, "abc", "abc", None);
    or_remote::runtime().block_on(async {
        let (handle, mut rx) = or_remote::rdp::start(grant_for(&d, id, SessionKind::Rdp), Context::default(), 1024, 700);
        let (w, hgt) = first_frame(&mut rx).await;
        assert_eq!((w, hgt), (1024, 700));
        handle.send(DesktopInput::MouseMove { x: 50, y: 50 });
        handle.send(DesktopInput::Text("halo".into()));
        handle.send(DesktopInput::ClipboardText("dari openremote".into()));
        tokio::time::sleep(Duration::from_millis(500)).await;
        handle.send(DesktopInput::Close);
        assert!(closes(&mut rx).await, "closed cleanly");
    });
}

#[test]
fn rdp_through_jump_host() {
    let (Some((sh, sp)), Some((rh, rp))) = (addr("OPENREMOTE_TEST_SSH"), addr("OPENREMOTE_TEST_RDP_INNER")) else {
        return eprintln!("OPENREMOTE_TEST_SSH / OPENREMOTE_TEST_RDP_INNER not set");
    };
    let _one = RDP_USER.lock().unwrap_or_else(|e| e.into_inner());
    let mut d = Data::default();
    let jump = host(&mut d, "bastion", &sh, Protocol::Ssh, sp, "lab", "lab", None);
    let id = host(&mut d, "rdp-inner", &rh, Protocol::Rdp, rp, "abc", "abc", Some(jump));
    let ctx = Context { learn_key: std::sync::Arc::new(|_, _| Ok(())), ..Default::default() };
    or_remote::runtime().block_on(async {
        let (handle, mut rx) = or_remote::rdp::start(grant_for(&d, id, SessionKind::Rdp), ctx, 800, 600);
        assert_eq!(first_frame(&mut rx).await, (800, 600));
        handle.send(DesktopInput::Close);
        assert!(closes(&mut rx).await);
    });
}

/// Runs a shell command as the RDP user inside the lab container, on its X
/// display.
fn in_rdp(container: &str, script: &str) -> String {
    let display = std::process::Command::new("docker")
        .args(["exec", container, "sh", "-c", "ls /tmp/.X11-unix | sed -n 's/^X//p' | sort -n | tail -1"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let out = std::process::Command::new("docker")
        .args(["exec", "-u", "abc", "-e", &format!("DISPLAY=:{display}"), container, "sh", "-c", script])
        .output()
        .expect("docker exec");
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn rdp_files() {
    let (Some((h, p)), Ok(container)) = (addr("OPENREMOTE_TEST_RDP"), std::env::var("OPENREMOTE_TEST_RDP_CONTAINER")) else {
        return eprintln!("OPENREMOTE_TEST_RDP / OPENREMOTE_TEST_RDP_CONTAINER not set");
    };
    let _one = RDP_USER.lock().unwrap_or_else(|e| e.into_inner());
    let mut d = Data::default();
    let id = host(&mut d, "rdp", &h, Protocol::Rdp, p, "abc", "abc", None);
    let dir = std::env::temp_dir().join(format!("or-rdp-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let local = dir.join("kirim.txt");
    let content: String = (0..40_000).map(|i| format!("baris {i}\n")).collect();
    std::fs::write(&local, &content).unwrap();
    or_remote::runtime().block_on(async {
        let (handle, mut rx) = or_remote::rdp::start(grant_for(&d, id, SessionKind::Rdp), Context::default(), 1024, 700);
        first_frame(&mut rx).await;
        tokio::time::sleep(Duration::from_secs(2)).await;

        // This computer to the remote: offered, then pasted there.
        handle.send(DesktopInput::SendFiles(vec![local.clone()]));
        let (c, events) = (container.clone(), tokio::spawn(async move {
            let mut seen = Vec::new();
            while let Some(ev) = rx.next().await {
                if let DesktopEvent::Downloaded(_) | DesktopEvent::RemoteFiles(_) = &ev {
                    seen.push(format!("{ev:?}"));
                }
                if seen.iter().any(|s| s.starts_with("Downloaded")) {
                    break;
                }
            }
            (seen, rx)
        }));
        tokio::time::sleep(Duration::from_secs(1)).await;
        // The remote's clipboard now offers the file. (Reading it there needs
        // xrdp's FUSE drive, which the lab image is built without.)
        let uris = tokio::task::spawn_blocking(move || in_rdp(&c, "timeout 10 xclip -o -selection clipboard -t text/uri-list")).await.unwrap();
        assert!(uris.trim().ends_with("kirim.txt"), "the remote's clipboard has the file: {uris:?}");

        // The remote to this computer: copied there, saved here.
        let c = container.clone();
        tokio::task::spawn_blocking(move || {
            in_rdp(&c, "printf 'dari remote\\n' > /tmp/dari-remote.txt; (printf 'file:///tmp/dari-remote.txt' | timeout 60 xclip -i -selection clipboard -t text/uri-list &) ; sleep 1")
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        handle.send(DesktopInput::DownloadFiles(dir.clone()));
        let (seen, mut rx) = tokio::time::timeout(Duration::from_secs(30), events).await.expect("download in time").unwrap();
        assert!(seen.iter().any(|s| s == "RemoteFiles(1)"), "the remote's copy was seen: {seen:?}");
        assert!(seen.iter().any(|s| s == "Downloaded(Ok(1))"), "downloaded: {seen:?}");
        assert_eq!(std::fs::read_to_string(dir.join("dari-remote.txt")).unwrap(), "dari remote\n");
        handle.send(DesktopInput::Close);
        assert!(closes(&mut rx).await, "closed cleanly");
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// Files both ways through the RDP clipboard against scripts/rdp-file-server
/// (OPENREMOTE_TEST_RDP_FILE_SERVER: its built binary). The server takes
/// what is sent the way Windows and xrdp do (file list, then SIZE and RANGE
/// requests under a clipboard lock), then offers a file of its own back.
#[test]
fn rdp_files_with_a_server_that_reads_them() {
    let Ok(bin) = std::env::var("OPENREMOTE_TEST_RDP_FILE_SERVER") else {
        return eprintln!("OPENREMOTE_TEST_RDP_FILE_SERVER not set");
    };
    let dir = tempfile::tempdir().unwrap();
    let (taken, down) = (dir.path().join("server"), dir.path().join("unduhan"));
    std::fs::create_dir_all(&down).unwrap();
    // Bigger than one request on either side (64 KiB there, 256 KiB here).
    let bytes = |seed: u32, n: usize| -> Vec<u8> { (0..n as u32).map(|i| (i.wrapping_mul(2654435761).wrapping_add(seed) >> 13) as u8).collect() };
    let (sent, offered) = (bytes(1, 700_000), bytes(7, 600_001));
    let local = dir.path().join("kirim.bin");
    std::fs::write(&local, &sent).unwrap();
    let offer = dir.path().join("dari-server.bin");
    std::fs::write(&offer, &offered).unwrap();

    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    // Stopped however the test ends.
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _server = Server(
        std::process::Command::new(bin)
            .args([format!("127.0.0.1:{port}"), taken.display().to_string(), offer.display().to_string()])
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("start rdp-file-server"),
    );
    let up = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    assert!(up, "rdp-file-server listens");

    let mut d = Data::default();
    let id = host(&mut d, "rdp-files", "127.0.0.1", Protocol::Rdp, port, "tes", "tes", None);
    or_remote::runtime().block_on(async {
        let (handle, mut rx) = or_remote::rdp::start(grant_for(&d, id, SessionKind::Rdp), Context::default(), 1024, 700);
        // Waits for an event (logging what came before it).
        async fn until(rx: &mut futures::channel::mpsc::UnboundedReceiver<DesktopEvent>, what: &str, f: impl Fn(&DesktopEvent) -> bool) {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            loop {
                let ev = tokio::time::timeout_at(deadline, rx.next()).await.unwrap_or_else(|_| panic!("{what} in time")).expect("events");
                match &ev {
                    DesktopEvent::Frame(_) | DesktopEvent::Log(_) => {}
                    DesktopEvent::Closed { reason, .. } => panic!("closed before {what}: {reason}"),
                    _ if f(&ev) => return,
                    other => eprintln!("{other:?}"),
                }
            }
        }
        until(&mut rx, "connected", |e| matches!(e, DesktopEvent::Ready { .. })).await;
        tokio::time::sleep(Duration::from_secs(1)).await;

        // This computer to the server: offered, read there in pieces.
        handle.send(DesktopInput::SendFiles(vec![local.clone()]));
        // The server offers its file once it has taken ours.
        until(&mut rx, "the server's file offered", |e| matches!(e, DesktopEvent::RemoteFiles(1))).await;
        assert_eq!(std::fs::read(taken.join("kirim.bin")).expect("the server saved the file"), sent, "what the server read is what was sent");

        // The server to this computer.
        handle.send(DesktopInput::DownloadFiles(down.clone()));
        until(&mut rx, "download", |e| matches!(e, DesktopEvent::Downloaded(_))).await;
        assert_eq!(std::fs::read(down.join("dari-server.bin")).expect("downloaded"), offered, "what was downloaded is what the server offered");
        // This server just drops the connection when asked to close.
        handle.send(DesktopInput::Close);
        assert!(closes(&mut rx).await, "closed cleanly");
    });
}

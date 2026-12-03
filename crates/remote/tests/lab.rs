//! Tests against a real SSH server. Run with an OpenSSH server that allows
//! TCP forwarding and has user lab / password lab:
//!
//! ```sh
//! docker run -d --rm --name openremote-lab-ssh -p 127.0.0.1:2232:2222 \
//!   -e PASSWORD_ACCESS=true -e USER_NAME=lab -e USER_PASSWORD=lab \
//!   linuxserver/openssh-server   # with AllowTcpForwarding yes
//! OPENREMOTE_TEST_SSH=127.0.0.1:2232 cargo test -p or-remote --test lab
//! ```

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use or_remote::forward::{self, TunnelState};
use or_remote::shell::{self, ShellEvent};
use or_remote::ssh::Context;
use or_remote::{ConnLog, exec, sftp};
use or_vault::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn lab() -> Option<(String, u16)> {
    let addr = std::env::var("OPENREMOTE_TEST_SSH").ok()?;
    let (h, p) = addr.rsplit_once(':')?;
    Some((h.to_string(), p.parse().ok()?))
}

fn login(u: &str, p: &str) -> AuthInput {
    AuthInput::Inline(LoginInput { username: u.into(), secret: p.into(), ..Default::default() })
}

/// A vault with the lab host, and a context that learns keys into it.
fn setup(host: &str, port: u16) -> (Arc<Mutex<Data>>, Id, Context) {
    let mut d = Data::default();
    let id = create_host(&mut d, &HostInput {
        name: "lab".into(),
        address: host.into(),
        protocols: vec![ProtocolInput { protocol: Protocol::Ssh, port, options: Default::default(), auth: login("lab", "lab") }],
        ..Default::default()
    })
    .unwrap();
    let data = Arc::new(Mutex::new(d));
    let learn_into = data.clone();
    let ctx = Context {
        learn_key: Arc::new(move |host, blob| learn_key(&mut learn_into.lock().unwrap(), host, blob).map_err(|e| e.to_string())),
        ..Default::default()
    };
    (data, id, ctx)
}

fn grant_for(data: &Arc<Mutex<Data>>, id: Id, kind: SessionKind) -> Grant {
    grant::grant(&data.lock().unwrap(), &SessionRequest { host_id: id, kind, credential_id: None, typed: None }).unwrap()
}

#[test]
fn shell_exec_sftp_and_tofu() {
    let Some((h, p)) = lab() else { return eprintln!("OPENREMOTE_TEST_SSH not set") };
    let (data, id, ctx) = setup(&h, p);
    or_remote::runtime().block_on(async {
        // A shell: the startup command's output comes back.
        let (handle, mut events) = shell::start(grant_for(&data, id, SessionKind::Ssh), ctx.clone(), 80, 24, Some("echo OR-$((40+2))".into()));
        let mut out = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !out.contains("OR-42") {
            let ev = tokio::time::timeout_at(deadline, events.next()).await.expect("shell output").expect("events");
            match ev {
                ShellEvent::Output(b) => out.push_str(&String::from_utf8_lossy(&b)),
                ShellEvent::Exit { reason, .. } => panic!("shell ended: {reason}"),
                _ => {}
            }
        }
        handle.resize(120, 40);
        handle.write(b"exit\r".to_vec());
        loop {
            if let ShellEvent::Exit { failed, .. } = events.next().await.unwrap() {
                assert!(!failed);
                break;
            }
        }
        assert_eq!(data.lock().unwrap().known_hosts.len(), 1, "key learned on first use");

        let log = ConnLog::default();
        let r = exec::run(&grant_for(&data, id, SessionKind::Ssh), &ctx, "echo hai; exit 3", &log).await.unwrap();
        assert_eq!((r.output.as_str(), r.exit_code), ("hai", Some(3)));

        let s = sftp::Sftp::open(&grant_for(&data, id, SessionKind::Sftp), &ctx, &log).await.unwrap();
        let dir = sftp::join_remote(&s.home, "or-test");
        let _ = s.remove(&dir).await;
        s.mkdir(&dir).await.unwrap();
        s.write_text(&sftp::join_remote(&dir, "a.txt"), "isi").await.unwrap();
        let local = tempfile::tempdir().unwrap();
        std::fs::write(local.path().join("b.txt"), "dari lokal").unwrap();
        let none: sftp::OnProgress = Arc::new(|_| {});
        s.upload(&local.path().join("b.txt"), &dir, none.clone(), Default::default()).await.unwrap();
        let names: Vec<_> = s.list(&dir).await.unwrap().entries.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a.txt", "b.txt"]);
        let got = s.download(&dir, local.path(), none, Default::default()).await.unwrap();
        assert_eq!(std::fs::read_to_string(got.join("b.txt")).unwrap(), "dari lokal");
        s.rename(&sftp::join_remote(&dir, "a.txt"), &sftp::join_remote(&dir, "c.txt")).await.unwrap();
        assert_eq!(s.read_text(&sftp::join_remote(&dir, "c.txt")).await.unwrap(), "isi");
        s.remove(&dir).await.unwrap();
        s.close().await;
    });

    // A changed key is refused.
    let mut wrong = data.lock().unwrap().known_hosts[0].public_key.clone();
    *wrong.last_mut().unwrap() ^= 1;
    {
        let mut d = data.lock().unwrap();
        trust_key(&mut d, id, &wrong).unwrap();
    }
    let err = or_remote::runtime()
        .block_on(exec::run(&grant_for(&data, id, SessionKind::Ssh), &ctx, "true", &ConnLog::default()))
        .unwrap_err();
    assert!(format!("{err:#}").contains("berbeda"), "{err:#}");
}

#[test]
fn jump_host_and_tunnels() {
    let Some((h, p)) = lab() else { return eprintln!("OPENREMOTE_TEST_SSH not set") };
    let (data, jump, ctx) = setup(&h, p);
    // The inner host is the same server, reached from itself on its own
    // port 2222 (inside the container).
    let inner = {
        let mut d = data.lock().unwrap();
        let mut options = ProtocolOptions::default();
        options.jump_host_id = Some(jump);
        create_host(&mut d, &HostInput {
            name: "inner".into(),
            address: "127.0.0.1".into(),
            protocols: vec![ProtocolInput { protocol: Protocol::Ssh, port: 2222, options, auth: login("lab", "lab") }],
            ..Default::default()
        })
        .unwrap()
    };
    or_remote::runtime().block_on(async {
        let log = ConnLog::default();
        let r = exec::run(&grant_for(&data, inner, SessionKind::Ssh), &ctx, "echo lewat-jump", &log).await.unwrap();
        assert_eq!(r.output, "lewat-jump");
        assert!(log.lines().iter().any(|l| l.text.contains("jump host")));

        // Local forward to the server's own sshd, and a SOCKS tunnel.
        let states = Arc::new(Mutex::new(Vec::new()));
        let st = states.clone();
        let on: forward::OnStatus = Arc::new(move |s| st.lock().unwrap().push(s.state));
        let free = |_: ()| std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (lport, dport) = (free(()), free(()));
        let rule = |kind, port| Forward {
            id: uuid::Uuid::new_v4(),
            host_id: jump,
            name: "t".into(),
            kind,
            bind_address: "127.0.0.1".into(),
            bind_port: port,
            dest_host: "127.0.0.1".into(),
            dest_port: 2222,
            updated_at: chrono::Utc::now(),
        };
        let mut t1 = forward::start(rule(ForwardKind::Local, lport), grant_for(&data, jump, SessionKind::Ssh), ctx.clone(), on.clone());
        let mut t2 = forward::start(rule(ForwardKind::Dynamic, dport), grant_for(&data, jump, SessionKind::Ssh), ctx.clone(), on.clone());
        for _ in 0..100 {
            if states.lock().unwrap().iter().filter(|s| **s == TunnelState::Running).count() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", lport)).await.unwrap();
        let mut b = [0u8; 7];
        c.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"SSH-2.0");

        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", dport)).await.unwrap();
        s.write_all(&[5, 1, 0]).await.unwrap();
        let mut r = [0u8; 2];
        s.read_exact(&mut r).await.unwrap();
        s.write_all(&[5, 1, 0, 3, 9]).await.unwrap();
        s.write_all(b"localhost").await.unwrap();
        s.write_all(&2222u16.to_be_bytes()).await.unwrap();
        let mut rep = [0u8; 10];
        s.read_exact(&mut rep).await.unwrap();
        assert_eq!(rep[1], 0, "SOCKS5 connect succeeded");
        s.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"SSH-2.0");

        t1.stop();
        t2.stop();
        for _ in 0..50 {
            if states.lock().unwrap().iter().filter(|s| **s == TunnelState::Stopped).count() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(states.lock().unwrap().iter().filter(|s| **s == TunnelState::Stopped).count(), 2);
    });
}

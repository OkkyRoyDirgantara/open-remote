//! What a user types to connect without making a host first, as in
//! Microsoft Remote Desktop or ssh(1) (MyRemote's lib/quickConnect.ts):
//!
//!   192.168.1.10            protocol from the fallback
//!   server.lan:3390         another port
//!   user@host:2222          SSH (a user implies SSH unless a scheme says otherwise)
//!   rdp://DOMAIN\user@host  any protocol by scheme
//!   vnc://host:1            VNC display 1 (port 5901); host::5901 is a port
//!   [fe80::1]:22            IPv6

use or_vault::Protocol;

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub protocol: Protocol,
    pub address: String,
    pub port: u16,
    pub username: Option<String>,
}

fn hostname_ok(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|label| {
            let b = label.as_bytes();
            !b.is_empty() && b[0].is_ascii_alphanumeric() && b[b.len() - 1].is_ascii_alphanumeric() && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
        })
}

pub fn parse(input: &str, fallback: Option<Protocol>) -> Option<Target> {
    let mut s = input.trim().to_string();
    let mut protocol = None;
    if let Some(i) = s.find("://") {
        protocol = Some(match s[..i].to_ascii_lowercase().as_str() {
            "ssh" => Protocol::Ssh,
            "rdp" => Protocol::Rdp,
            "vnc" => Protocol::Vnc,
            _ => return None,
        });
        s = s[i + 3..].trim_end_matches('/').to_string();
    }
    let mut username = None;
    if let Some(at) = s.rfind('@') {
        let u = s[..at].to_string();
        if u.is_empty() {
            return None;
        }
        username = Some(u);
        s = s[at + 1..].to_string();
        protocol = protocol.or(Some(Protocol::Ssh));
    }
    let protocol = protocol.or(fallback)?;
    let (address, port_text, vnc_port) = if let Some(rest) = s.strip_prefix('[') {
        let (addr, after) = rest.split_once(']')?;
        if addr.is_empty() || !addr.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.') {
            return None;
        }
        let port = match after {
            "" => None,
            p => Some(p.strip_prefix(':')?.to_string()),
        };
        (addr.to_string(), port, false)
    } else {
        let (addr, port, vnc) = match s.find(':') {
            None => (s.clone(), None, false),
            Some(i) => {
                let rest = &s[i..];
                let (vnc, p) = match rest.strip_prefix("::") {
                    Some(p) => (true, p),
                    None => (false, &rest[1..]),
                };
                (s[..i].to_string(), Some(p.to_string()), vnc)
            }
        };
        if !hostname_ok(&addr) {
            return None;
        }
        (addr, port, vnc)
    };
    let mut port = protocol.default_port();
    if let Some(p) = port_text {
        if p.is_empty() || p.len() > 5 || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let n: u32 = p.parse().ok()?;
        // VNC viewers read host:N (N < 100) as display N.
        let n = if protocol == Protocol::Vnc && !vnc_port && n < 100 { 5900 + n } else { n };
        if !(1..=65535).contains(&n) {
            return None;
        }
        port = n as u16;
    }
    Some(Target { protocol, address, port, username })
}

/// True when the text names a host to connect to.
pub fn looks_like_address(input: &str) -> bool {
    let t = input.trim();
    let bare = match t.find("://") {
        Some(i) => &t[i + 3..],
        None => t,
    };
    parse(input, Some(Protocol::Ssh)).is_some() && (bare.contains(['.', ':', '@', ']']) || bare.eq_ignore_ascii_case("localhost"))
}

/// A user@scheme target: Enter connects without asking for the protocol.
pub fn explicit(input: &str) -> Option<Target> {
    let t = input.trim();
    if !looks_like_address(t) {
        return None;
    }
    let has_scheme = t.find("://").is_some_and(|i| i > 0 && t[..i].chars().all(|c| c.is_ascii_alphabetic()));
    if t.contains('@') || has_scheme { parse(t, None) } else { None }
}

/// "user@host:port" (the port only when not the default).
pub fn describe(t: &Target) -> String {
    let host = if t.address.contains(':') { format!("[{}]", t.address) } else { t.address.clone() };
    let port = if t.port == t.protocol.default_port() { String::new() } else { format!(":{}", t.port) };
    format!("{}{host}{port}", t.username.as_ref().map(|u| format!("{u}@")).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_like_myremote() {
        assert_eq!(parse("192.168.1.10", Some(Protocol::Rdp)).unwrap().port, 3389);
        let t = parse("user@host:2222", None).unwrap();
        assert_eq!((t.protocol, t.port, t.username.as_deref()), (Protocol::Ssh, 2222, Some("user")));
        let t = parse(r"rdp://KANTOR\budi@pc-01", None).unwrap();
        assert_eq!((t.protocol, t.address.as_str(), t.username.as_deref()), (Protocol::Rdp, "pc-01", Some(r"KANTOR\budi")));
        assert_eq!(parse("vnc://host:1", None).unwrap().port, 5901);
        assert_eq!(parse("vnc://host::5901", None).unwrap().port, 5901);
        assert_eq!(parse("[fe80::1]:22", Some(Protocol::Ssh)).unwrap().address, "fe80::1");
        assert!(parse("not an address", Some(Protocol::Ssh)).is_none());
        assert!(parse("host", None).is_none());
        assert!(looks_like_address("192.168.1.10"));
        assert!(looks_like_address("localhost"));
        assert!(!looks_like_address("lab"));
        assert!(explicit("lab@127.0.0.1").is_some());
        assert!(explicit("192.168.1.10").is_none());
        assert_eq!(describe(&parse("user@h:22", None).unwrap()), "user@h");
    }
}

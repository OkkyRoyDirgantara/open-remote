//! Importing hosts from ~/.ssh/config.

use std::path::{Path, PathBuf};

/// A host found in an SSH config file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidate {
    pub alias: String,
    pub hostname: String,
    pub port: u16,
    pub user: String,
    /// IdentityFile, expanded.
    pub identity_file: Option<PathBuf>,
    /// The ProxyJump host's alias, if any (first hop only).
    pub proxy_jump: Option<String>,
}

pub fn default_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".ssh").join("config"))
}

fn expand(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(p)
}

/// Parses an SSH config. Patterns ("*", "?", "!") are skipped; settings
/// from `Host *` blocks fill what the specific hosts leave out.
pub fn parse(text: &str) -> Vec<Candidate> {
    let mut hosts: Vec<Candidate> = Vec::new();
    let mut defaults = Candidate::default();
    let mut current: Vec<usize> = Vec::new();
    let mut in_defaults = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (k.to_ascii_lowercase(), v.trim().trim_start_matches('=').trim().trim_matches('"').to_string()),
            None => continue,
        };
        if key == "host" {
            current.clear();
            in_defaults = false;
            for pat in value.split_whitespace() {
                if pat == "*" {
                    in_defaults = true;
                } else if !pat.contains(['*', '?', '!']) {
                    hosts.push(Candidate { alias: pat.to_string(), ..Default::default() });
                    current.push(hosts.len() - 1);
                }
            }
            continue;
        }
        if key == "match" {
            current.clear();
            in_defaults = false;
            continue;
        }
        let mut targets: Vec<&mut Candidate> = Vec::new();
        if in_defaults {
            targets.push(&mut defaults);
        }
        for (i, h) in hosts.iter_mut().enumerate() {
            if current.contains(&i) {
                targets.push(h);
            }
        }
        for t in targets {
            match key.as_str() {
                "hostname" if t.hostname.is_empty() => t.hostname = value.clone(),
                "port" if t.port == 0 => t.port = value.parse().unwrap_or(0),
                "user" if t.user.is_empty() => t.user = value.clone(),
                "identityfile" if t.identity_file.is_none() => t.identity_file = Some(expand(&value)),
                "proxyjump" if t.proxy_jump.is_none() && value != "none" => {
                    let first = value.split(',').next().unwrap_or_default();
                    let host = first.rsplit_once('@').map_or(first, |(_, h)| h);
                    t.proxy_jump = Some(host.split(':').next().unwrap_or_default().to_string());
                }
                _ => {}
            }
        }
    }
    for h in &mut hosts {
        if h.hostname.is_empty() {
            h.hostname = h.alias.clone();
        }
        if h.port == 0 {
            h.port = if defaults.port != 0 { defaults.port } else { 22 };
        }
        if h.user.is_empty() {
            h.user = defaults.user.clone();
        }
        if h.identity_file.is_none() {
            h.identity_file = defaults.identity_file.clone();
        }
    }
    hosts
}

pub fn scan(path: &Path) -> std::io::Result<Vec<Candidate>> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(parse(&t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hosts() {
        let c = parse(
            "Host web db\n  HostName 10.0.0.5\n  User deploy\n\nHost bastion\n  HostName=b.example.com\n  Port 2222\n\nHost inner\n  ProxyJump ops@bastion:2222\n\nHost *.corp !x\n  User nobody\n\nHost *\n  User me\n  IdentityFile ~/.ssh/id_ed25519\n",
        );
        assert_eq!(c.iter().map(|h| h.alias.as_str()).collect::<Vec<_>>(), ["web", "db", "bastion", "inner"]);
        assert_eq!((c[0].hostname.as_str(), c[0].user.as_str(), c[0].port), ("10.0.0.5", "deploy", 22));
        assert_eq!((c[2].hostname.as_str(), c[2].port, c[2].user.as_str()), ("b.example.com", 2222, "me"));
        assert_eq!(c[3].proxy_jump.as_deref(), Some("bastion"));
        assert!(c[3].identity_file.as_ref().unwrap().ends_with(".ssh/id_ed25519"));
    }
}

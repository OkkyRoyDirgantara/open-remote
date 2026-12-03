//! Which shell commands only read: those run without asking (when the user
//! allows it); anything else waits for approval.

/// Commands that read and change nothing (with their usual options).
pub const DEFAULT: &[&str] = &[
    "ls", "ll", "cat", "head", "tail", "less", "more", "wc", "grep", "egrep", "fgrep", "rg", "find", "stat", "file", "du", "df", "free", "uptime", "w", "who", "whoami", "id", "groups",
    "hostname", "hostnamectl", "uname", "date", "pwd", "echo", "printf", "env", "printenv", "ps", "pgrep", "top -b", "vmstat", "iostat", "mpstat", "lscpu", "lsblk", "lsof", "lsmod", "lspci",
    "lsusb", "ip a", "ip addr", "ip r", "ip route", "ip link", "ifconfig", "ss", "netstat", "ping -c", "dig", "nslookup", "host", "getent", "systemctl status", "systemctl list-units",
    "systemctl is-active", "systemctl is-enabled", "journalctl", "dmesg", "docker ps", "docker images", "docker logs", "docker inspect", "docker stats --no-stream", "kubectl get",
    "kubectl describe", "kubectl logs", "git status", "git log", "git diff", "git show", "git branch", "which", "type", "whereis", "sort", "uniq", "cut", "awk", "sed -n", "tr", "column",
    "md5sum", "sha256sum", "sha1sum", "basename", "dirname", "realpath", "readlink", "tree", "nproc", "sensors", "last", "lastlog", "crontab -l", "apt list", "apt-cache", "dpkg -l",
    "rpm -q", "yum list", "dnf list", "pip list", "pip show", "npm ls", "node -v", "python3 --version", "java -version", "nginx -t", "apachectl -t", "sshd -t", "test", "[",
];

/// Whether `command` only runs read-only commands: every part of a pipeline
/// or command list starts with an allowed command, and nothing redirects
/// into a file or substitutes commands.
pub fn is_read_only(command: &str, extra: &[String]) -> bool {
    let c = command.trim();
    if c.is_empty() || c.contains('`') || c.contains("$(") || c.contains("<(") || c.contains(">(") {
        return false;
    }
    // Writing with a redirect (2>&1 and >/dev/null are fine).
    let cleaned = c.replace("2>&1", "").replace(">/dev/null", "").replace("> /dev/null", "").replace("2>/dev/null", "").replace("2> /dev/null", "");
    if cleaned.contains('>') {
        return false;
    }
    let parts = cleaned.split(['|', ';', '&', '\n']).map(str::trim).filter(|p| !p.is_empty());
    let mut any = false;
    for part in parts {
        any = true;
        let part = part.trim_start_matches("sudo -n ").trim_start_matches("sudo ");
        let ok = DEFAULT.iter().map(|s| s.to_string()).chain(extra.iter().cloned()).any(|allowed| {
            let allowed = allowed.trim().to_string();
            !allowed.is_empty() && (part == allowed || part.starts_with(&format!("{allowed} ")) || part.starts_with(&format!("{allowed}\t")))
        });
        // `find -delete` / `-exec` and in-place `sed -i` change things.
        let dangerous = part.contains(" -delete") || part.contains(" -exec") || part.contains(" -i ") || part.starts_with("sed -i");
        if !ok || dangerous {
            return false;
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies() {
        assert!(is_read_only("uptime", &[]));
        assert!(is_read_only("ps aux | grep nginx | head -5", &[]));
        assert!(is_read_only("df -h && free -m", &[]));
        assert!(is_read_only("journalctl -u nginx --no-pager 2>&1 | tail -50", &[]));
        assert!(!is_read_only("rm -rf /tmp/x", &[]));
        assert!(!is_read_only("echo hi > /etc/motd", &[]));
        assert!(!is_read_only("cat $(which rm)", &[]));
        assert!(!is_read_only("find / -name x -delete", &[]));
        assert!(!is_read_only("systemctl restart nginx", &[]));
        assert!(is_read_only("my-check --all", &["my-check".to_string()]));
    }
}

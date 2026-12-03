//! A client for other MCP servers, so the assistant can use their tools
//! too: local servers started as a command (stdio) or reached by URL
//! (Streamable HTTP).

use std::process::Stdio;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::{Part, ToolSpec};

/// An MCP server the user added.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ServerConfig {
    pub id: String,
    pub name: String,
    /// The program (stdio), or empty. Without `args` it may hold a whole
    /// command line.
    #[serde(default)]
    pub command: String,
    /// The program's arguments, one each.
    #[serde(default)]
    pub args: Vec<String>,
    /// A URL (Streamable HTTP), or empty.
    #[serde(default)]
    pub url: String,
    pub enabled: bool,
    /// Its tools run without asking first.
    #[serde(default)]
    pub trusted: bool,
}

// One per server, so the size of its variants does not matter.
#[allow(clippy::large_enum_variant)]
enum Transport {
    Stdio { stdin: tokio::process::ChildStdin, stdout: BufReader<tokio::process::ChildStdout>, _child: tokio::process::Child },
    Http { url: String, session: Option<String>, token: String },
}

/// A connected server.
pub struct Client {
    pub name: String,
    t: Mutex<Transport>,
    next: std::sync::atomic::AtomicU64,
    pub tools: Vec<ToolSpec>,
}

fn split_command(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            (_, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

impl Client {
    /// Connects, initializes and lists the server's tools. `token` is a
    /// bearer token for HTTP servers ("" for none).
    pub async fn connect(cfg: &ServerConfig, token: &str) -> Result<Arc<Client>> {
        let t = if !cfg.command.trim().is_empty() {
            let argv = if cfg.args.is_empty() { split_command(&cfg.command) } else { std::iter::once(cfg.command.trim().to_string()).chain(cfg.args.iter().cloned()).collect() };
            let (prog, args) = argv.split_first().ok_or_else(|| anyhow!("perintah kosong"))?;
            let mut child = tokio::process::Command::new(prog)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| anyhow!("tidak dapat menjalankan {prog}: {e}"))?;
            let stdin = child.stdin.take().unwrap();
            let stdout = BufReader::new(child.stdout.take().unwrap());
            Transport::Stdio { stdin, stdout, _child: child }
        } else if !cfg.url.trim().is_empty() {
            Transport::Http { url: cfg.url.trim().to_string(), session: None, token: token.to_string() }
        } else {
            bail!("isi perintah atau URL server MCP");
        };
        let mut c = Client { name: cfg.name.clone(), t: Mutex::new(t), next: 1.into(), tools: Vec::new() };
        c.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "openremote", "version": env!("CARGO_PKG_VERSION")}})).await?;
        c.notify("notifications/initialized").await?;
        let list = c.request("tools/list", json!({})).await?;
        c.tools = list["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| ToolSpec {
                name: t["name"].as_str().unwrap_or_default().to_string(),
                description: t["description"].as_str().unwrap_or_default().to_string(),
                input_schema: t.get("inputSchema").cloned().unwrap_or(json!({"type": "object"})),
            })
            .collect();
        Ok(Arc::new(c))
    }

    async fn notify(&self, method: &str) -> Result<()> {
        self.send(json!({"jsonrpc": "2.0", "method": method}), false).await.map(|_| ())
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let reply = self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}), true).await?;
        if let Some(e) = reply.get("error") {
            bail!("{}", e["message"].as_str().unwrap_or("error MCP"));
        }
        Ok(reply["result"].clone())
    }

    async fn send(&self, msg: Value, want_reply: bool) -> Result<Value> {
        let mut t = self.t.lock().await;
        match &mut *t {
            Transport::Stdio { stdin, stdout, .. } => {
                let mut line = msg.to_string();
                line.push('\n');
                stdin.write_all(line.as_bytes()).await?;
                stdin.flush().await?;
                if !want_reply {
                    return Ok(Value::Null);
                }
                let id = msg["id"].clone();
                loop {
                    let mut buf = String::new();
                    let n = tokio::time::timeout(std::time::Duration::from_secs(120), stdout.read_line(&mut buf)).await.map_err(|_| anyhow!("server MCP tidak menjawab"))??;
                    if n == 0 {
                        bail!("server MCP berhenti");
                    }
                    if let Ok(v) = serde_json::from_str::<Value>(buf.trim())
                        && v.get("id") == Some(&id)
                    {
                        return Ok(v);
                    }
                }
            }
            Transport::Http { url, session, token } => {
                let mut req = crate::http().post(url.as_str()).header("Accept", "application/json, text/event-stream").json(&msg);
                if let Some(s) = session.as_ref() {
                    req = req.header("Mcp-Session-Id", s.as_str());
                }
                if !token.is_empty() {
                    req = req.bearer_auth(token.as_str());
                }
                let resp = req.send().await?;
                if let Some(s) = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
                    *session = Some(s.to_string());
                }
                let status = resp.status();
                let sse = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|c| c.contains("event-stream"));
                let body = resp.text().await?;
                if !status.is_success() {
                    return Err(crate::api_error(status, &body));
                }
                if !want_reply {
                    return Ok(Value::Null);
                }
                if sse {
                    // The reply is the data line answering our id.
                    for line in body.lines() {
                        if let Some(d) = line.strip_prefix("data:")
                            && let Ok(v) = serde_json::from_str::<Value>(d.trim())
                            && v.get("id") == msg.get("id")
                        {
                            return Ok(v);
                        }
                    }
                    bail!("jawaban MCP tidak ditemukan");
                }
                Ok(serde_json::from_str(&body)?)
            }
        }
    }

    /// Calls a tool; returns its content as parts and whether it failed.
    pub async fn call(&self, tool: &str, args: Value) -> Result<(Vec<Part>, bool)> {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args})).await?;
        let parts = r["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| match c["type"].as_str() {
                Some("text") => Some(Part::text(c["text"].as_str().unwrap_or_default())),
                Some("image") => Some(Part::Image { media_type: c["mimeType"].as_str().unwrap_or("image/png").into(), data: c["data"].as_str().unwrap_or_default().into() }),
                _ => None,
            })
            .collect();
        Ok((parts, r["isError"].as_bool().unwrap_or(false)))
    }
}

/// The name the assistant sees for a server's tool.
pub fn qualified(server: &str, tool: &str) -> String {
    let s: String = server.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    format!("mcp__{s}__{tool}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn talks_to_an_http_server() {
        use crate::mcp_server::{CallTool, PATH, start};
        let call: CallTool = Arc::new(|c, agent| Box::pin(async move { crate::ToolResult::text(&c, format!("{} {} {agent}", c.name, c.args["host"])) }));
        let mut s = start(0, "tok".into(), crate::tools::specs(false), call, "t".into()).await.unwrap();
        let cfg = ServerConfig { id: "x".into(), name: "Self".into(), command: String::new(), args: Vec::new(), url: format!("http://{}{PATH}", s.addr), enabled: true, trusted: false };
        assert!(Client::connect(&cfg, "salah").await.is_err(), "wrong token");
        let c = Client::connect(&cfg, "tok").await.unwrap();
        assert_eq!(c.tools.len(), 5);
        let (parts, err) = c.call("run_command", json!({"host": "web", "command": "uptime"})).await.unwrap();
        assert!(!err);
        assert_eq!(parts, vec![Part::text("run_command \"web\" openremote")]);
        s.stop();
    }

    #[test]
    fn commands_split() {
        assert_eq!(split_command(r#"npx -y "@scope/server" --dir '/a b'"#), ["npx", "-y", "@scope/server", "--dir", "/a b"]);
        assert_eq!(qualified("My Server", "search"), "mcp__my_server__search");
    }
}

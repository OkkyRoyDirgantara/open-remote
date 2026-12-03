//! A local MCP server (Streamable HTTP, JSON responses) so AI apps on this
//! machine (Claude Desktop, Claude Code, Cursor, VS Code) can use the
//! user's hosts with the same tools and approvals as the built-in
//! assistant. It listens on 127.0.0.1 and requires a bearer token.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use futures::future::BoxFuture;
use serde_json::{Value, json};

use crate::{Part, ToolCall, ToolResult, ToolSpec};

pub const PATH: &str = "/mcp";
const PROTOCOL: &str = "2025-06-18";

/// Runs a tool call for an MCP client (`agent` names the client).
pub type CallTool = Arc<dyn Fn(ToolCall, String) -> BoxFuture<'static, ToolResult> + Send + Sync>;

#[derive(Clone)]
struct Ctx {
    token: String,
    tools: Arc<Vec<ToolSpec>>,
    call: CallTool,
    version: String,
    /// Session id → the client's name (from initialize).
    sessions: Arc<Mutex<HashMap<String, String>>>,
}

fn new_session_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{t:x}-{:x}-{:x}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// Handles one JSON-RPC message; None for notifications.
pub async fn handle(msg: &Value, tools: &[ToolSpec], call: &CallTool, version: &str, agent: &str) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => {
            let v = msg.pointer("/params/protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL);
            Ok(json!({
                "protocolVersion": v,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "openremote", "title": "OpenRemote", "version": version},
                "instructions": "Tools to use the hosts in the user's OpenRemote vault (SSH commands, SFTP files, RDP/VNC desktops). Changes wait for the user's approval in OpenRemote."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools.iter().map(|t| json!({"name": t.name, "description": t.description, "inputSchema": t.input_schema})).collect::<Vec<_>>()})),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(|n| n.as_str()).unwrap_or_default().to_string();
            if !tools.iter().any(|t| t.name == name) {
                Err((-32602, format!("unknown tool {name}")))
            } else {
                let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
                let call_id = format!("mcp-{}", id);
                let r = call(ToolCall { id: call_id, name, args }, agent.to_string()).await;
                Ok(json!({
                    "content": r.parts.iter().map(|p| match p {
                        Part::Text { text } => json!({"type": "text", "text": text}),
                        Part::Image { media_type, data } => json!({"type": "image", "data": data, "mimeType": media_type}),
                    }).collect::<Vec<_>>(),
                    "isError": r.is_error,
                }))
            }
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    })
}

async fn endpoint(State(ctx): State<Ctx>, headers: HeaderMap, body: String) -> Response {
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default();
    if auth.strip_prefix("Bearer ").map(str::trim) != Some(ctx.token.as_str()) {
        return (StatusCode::UNAUTHORIZED, "token MCP salah").into_response();
    }
    let Ok(msg) = serde_json::from_str::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, axum::Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}}))).into_response();
    };
    // The client names itself in initialize; later requests carry the
    // session id the answer gave it.
    let mut new_session = None;
    let init = if msg.is_array() { None } else { msg.get("method").and_then(|m| m.as_str()).filter(|m| *m == "initialize").map(|_| &msg) };
    let agent = if let Some(init) = init {
        let info = init.pointer("/params/clientInfo");
        let name = info.and_then(|i| i.get("title").or(i.get("name"))).and_then(|n| n.as_str()).unwrap_or("klien MCP").chars().take(60).collect::<String>();
        let id = new_session_id();
        ctx.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), name.clone());
        new_session = Some(id);
        name
    } else {
        let known = headers.get("mcp-session-id").and_then(|v| v.to_str().ok()).and_then(|id| ctx.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned());
        known.unwrap_or_else(|| headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("klien MCP").chars().take(60).collect())
    };
    let replies: Vec<Value> = match &msg {
        Value::Array(batch) => {
            let mut out = Vec::new();
            for m in batch {
                if let Some(r) = handle(m, &ctx.tools, &ctx.call, &ctx.version, &agent).await {
                    out.push(r);
                }
            }
            out
        }
        m => handle(m, &ctx.tools, &ctx.call, &ctx.version, &agent).await.into_iter().collect(),
    };
    let mut resp = match (msg.is_array(), replies.len()) {
        (_, 0) => StatusCode::ACCEPTED.into_response(),
        (false, _) => axum::Json(replies.into_iter().next().unwrap()).into_response(),
        (true, _) => axum::Json(Value::Array(replies)).into_response(),
    };
    if let Some(id) = new_session
        && let Ok(v) = axum::http::HeaderValue::from_str(&id)
    {
        resp.headers_mut().insert("mcp-session-id", v);
    }
    resp
}

/// The stdio bridge AI apps start (`openremote mcp`): passes JSON-RPC lines
/// from stdin to the app's server at `url` and the answers back to stdout.
/// When the app (or its server) is not running, every request gets an
/// error saying so.
pub async fn bridge(url: &str, token: &str) -> anyhow::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let client = reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(900)).build()?;
    let health = format!("{}/healthz", url.trim_end_matches(PATH));
    let up = client.get(&health).timeout(std::time::Duration::from_secs(3)).send().await.is_ok_and(|r| r.status().is_success());
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    let mut session: Option<String> = None;
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let reply: Option<Value> = if !up {
            let msg: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            msg.get("id").map(|id| json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "Buka aplikasi OpenRemote dulu dan aktifkan server MCP di Pengaturan, AI"}}))
        } else {
            let mut req = client.post(url).bearer_auth(token).header("content-type", "application/json").body(line.clone());
            if let Some(s) = &session {
                req = req.header("mcp-session-id", s.as_str());
            }
            let r = req.send().await;
            if let Ok(r) = &r
                && let Some(s) = r.headers().get("mcp-session-id").and_then(|v| v.to_str().ok())
            {
                session = Some(s.to_string());
            }
            match r {
                Ok(r) if r.status() == StatusCode::ACCEPTED.as_u16() => None,
                Ok(r) => {
                    let status = r.status();
                    let body = r.text().await.unwrap_or_default();
                    match serde_json::from_str::<Value>(&body) {
                        Ok(v) => Some(v),
                        Err(_) => {
                            let msg: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                            msg.get("id").map(|id| json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": format!("OpenRemote: {} {}", status.as_u16(), body.trim())}}))
                        }
                    }
                }
                Err(e) => {
                    let msg: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                    msg.get("id").map(|id| json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": format!("OpenRemote tidak dapat dihubungi: {e}")}}))
                }
            }
        };
        if let Some(v) = reply {
            let mut s = v.to_string();
            s.push('\n');
            out.write_all(s.as_bytes()).await?;
            out.flush().await?;
        }
    }
    Ok(())
}

/// A running server; dropping the handle does not stop it, `stop` does.
pub struct ServerHandle {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    pub addr: SocketAddr,
}

impl ServerHandle {
    pub fn stop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

/// Starts the server on 127.0.0.1:`port` (must be called on a Tokio runtime).
pub async fn start(port: u16, token: String, tools: Vec<ToolSpec>, call: CallTool, version: String) -> anyhow::Result<ServerHandle> {
    let ctx = Ctx { token, tools: Arc::new(tools), call, version, sessions: Arc::new(Mutex::new(HashMap::new())) };
    let app = Router::new()
        .route(PATH, post(endpoint).get(|| async { StatusCode::METHOD_NOT_ALLOWED }))
        .route("/healthz", axum::routing::get(|| async { "ok" }))
        .with_state(ctx);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| anyhow::anyhow!("port {port}: {e}"))?;
    let addr = listener.local_addr()?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = rx.await;
        })
        .await;
    });
    Ok(ServerHandle { stop: Some(tx), addr })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn serves_tools_with_token() {
        let call: CallTool = Arc::new(|c, agent| Box::pin(async move { ToolResult::text(&c, format!("ran {} for {agent}", c.name)) }));
        let mut s = start(0, "rahasia".into(), crate::tools::specs(false), call, "test".into()).await.unwrap();
        let url = format!("http://{}{PATH}", s.addr);
        let client = reqwest::Client::new();
        let r = client.post(&url).body(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#).send().await.unwrap();
        assert_eq!(r.status(), 401);
        let r: Value = client
            .post(&url)
            .bearer_auth("rahasia")
            .body(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_hosts","arguments":{}}}"#)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(r["result"]["content"][0]["text"], "ran list_hosts for klien MCP");
        let r = client
            .post(&url)
            .bearer_auth("rahasia")
            .body(r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{"clientInfo":{"name":"claude-code","title":"Claude Code"}}}"#)
            .send()
            .await
            .unwrap();
        let sid = r.headers().get("mcp-session-id").unwrap().to_str().unwrap().to_string();
        let r: Value = client
            .post(&url)
            .bearer_auth("rahasia")
            .header("mcp-session-id", sid)
            .body(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_hosts","arguments":{}}}"#)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(r["result"]["content"][0]["text"], "ran list_hosts for Claude Code");
        let r = client.post(&url).bearer_auth("rahasia").body(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).send().await.unwrap();
        assert_eq!(r.status(), 202);
        let r = client.get(format!("http://{}/healthz", s.addr)).send().await.unwrap();
        assert_eq!(r.status(), 200);
        s.stop();
    }
}

//! The AI assistant inside OpenRemote and the MCP server for AI apps on
//! this computer. Both use the same tools (list hosts, run commands, read
//! and write files, see and control desktops) with the user's access, and
//! the same approvals: a command that changes something, a file write or
//! using a desktop waits for the user ("sekali", "untuk sesi ini" or
//! "tolak"). Chats are kept encrypted beside the vault.

pub mod chats;
pub mod panel;
pub mod settings;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::future::{AbortHandle, Abortable, Either};
use gpui_kit::*;
use or_ai::mcp_client::{self, Client as McpClient, ServerConfig};
use or_ai::tools::{self as aitools, DesktopAction, DesktopOp, MouseButton};
use or_ai::{Message, Part, ProviderKind, ToolCall, ToolResult, ToolSpec};
use or_remote::desktop::{self as rd, DesktopInput};
use or_remote::log::ConnLog;
use or_vault::grant::{SessionKind, SessionRequest};
use or_vault::{Data, Grant, Host, Id, Protocol, SessionRecord, SessionStatus, Vault, VaultError};
use serde_json::{Value, json};

use crate::desktop::DesktopView;
use crate::terminal::Status;
use crate::views::workspace::Workspace;
use crate::{secrets, state};

pub const MCP_TOKEN: &str = "mcp.token";

pub fn provider_secret(id: &str) -> String {
    format!("ai.key.{id}")
}

pub fn server_secret(id: &str) -> String {
    format!("ai.mcp.{id}")
}

/// Who asks: the assistant of a chat, or an MCP client. Approvals "untuk
/// sesi ini" hold for the session.
#[derive(Clone, Debug)]
pub struct Caller {
    pub agent: String,
    pub session: String,
}

/// A request waiting for the user.
#[derive(Clone, Debug, Default)]
pub struct Approval {
    pub id: u64,
    pub agent: String,
    pub session: String,
    pub tool: String,
    /// The host (or MCP server) the permission is for.
    pub target: String,
    pub host_name: String,
    pub command: String,
    pub path: String,
    pub preview: String,
    pub desktop: bool,
    pub action: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Deny,
    Once,
    Session,
}

#[derive(Clone, Debug, PartialEq)]
pub enum McpStatus {
    Off,
    Starting,
    Running(String),
    Failed(String),
}

/// What a running chat is doing.
#[derive(Clone, Debug, Default)]
pub struct Live {
    /// The tool call running now.
    pub tool: Option<String>,
    /// Results of this round's calls so far.
    pub results: Vec<ToolResult>,
    pub notices: Vec<String>,
}

type McpRequest = (ToolCall, String, oneshot::Sender<ToolResult>);

pub struct Hub {
    pub pending: Vec<Approval>,
    waiters: HashMap<u64, oneshot::Sender<Decision>>,
    allowed: HashMap<String, HashSet<String>>,
    seq: u64,
    window: Option<(AnyWindowHandle, WeakEntity<Workspace>)>,
    mcp: Option<or_ai::mcp_server::ServerHandle>,
    mcp_gen: u64,
    pub mcp_status: McpStatus,
    mcp_tx: mpsc::UnboundedSender<McpRequest>,
    clients: HashMap<String, (ServerConfig, Arc<McpClient>)>,
    /// The assistant's panel is shown.
    pub open: bool,
    pub summaries: Vec<chats::Summary>,
    pub chats: HashMap<String, chats::Chat>,
    /// The chat shown in the panel (None: a new one).
    pub current: Option<String>,
    running: HashMap<String, AbortHandle>,
    pub live: HashMap<String, Live>,
}

struct HubGlobal(Entity<Hub>);

impl Global for HubGlobal {}

pub fn hub(cx: &App) -> Entity<Hub> {
    cx.global::<HubGlobal>().0.clone()
}

/// Creates the hub, answers MCP requests, and starts the MCP server when
/// it is on.
pub fn init(cx: &mut App) {
    or_ai::set_proxy(state::settings(cx).ai_proxy());
    let (tx, mut rx) = mpsc::unbounded::<McpRequest>();
    let hub = cx.new(|_| Hub {
        pending: Vec::new(),
        waiters: HashMap::new(),
        allowed: HashMap::new(),
        seq: 0,
        window: None,
        mcp: None,
        mcp_gen: 0,
        mcp_status: McpStatus::Off,
        mcp_tx: tx,
        clients: HashMap::new(),
        open: false,
        summaries: Vec::new(),
        chats: HashMap::new(),
        current: None,
        running: HashMap::new(),
        live: HashMap::new(),
    });
    cx.set_global(HubGlobal(hub.clone()));
    let weak = hub.downgrade();
    cx.spawn(async move |cx| {
        while let Some((call, agent, reply)) = rx.next().await {
            let hub = weak.clone();
            cx.spawn(async move |cx| {
                let caller = Caller { session: format!("mcp:{agent}"), agent };
                let r = call_tool(hub, caller, call, true, cx).await;
                let _ = reply.send(r);
            })
            .detach();
        }
    })
    .detach();
    hub.update(cx, |h, cx| h.apply_mcp(cx));
}

/// The MCP token (made on first use).
pub fn mcp_token() -> Option<String> {
    secrets::load(MCP_TOKEN).or_else(|| reset_mcp_token().ok())
}

pub fn reset_mcp_token() -> Result<String, String> {
    let t = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    secrets::store(MCP_TOKEN, &t)?;
    Ok(t)
}

impl Hub {
    /// The window whose workspace opens the AI's desktops.
    pub fn attach(&mut self, window: AnyWindowHandle, ws: WeakEntity<Workspace>) {
        self.window = Some((window, ws));
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        if self.open {
            self.refresh(cx);
        }
        cx.notify();
    }

    /// Reloads the list of chats.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let v = state::vault(cx);
        self.summaries = if v.is_unlocked() { chats::list(&v) } else { Vec::new() };
        cx.notify();
    }

    pub fn decide(&mut self, id: u64, d: Decision, cx: &mut Context<Self>) {
        if let Some(tx) = self.waiters.remove(&id) {
            let _ = tx.send(d);
        }
        self.pending.retain(|p| p.id != id);
        cx.notify();
    }

    /// The vault was locked: stop everything and forget what was allowed.
    pub fn on_lock(&mut self, cx: &mut Context<Self>) {
        for a in self.running.values() {
            a.abort();
        }
        self.waiters.clear();
        self.pending.clear();
        self.allowed.clear();
        self.chats.clear();
        self.summaries.clear();
        self.current = None;
        self.window = None;
        cx.notify();
    }

    /// The user took a desktop back from the AI (or closed it).
    pub fn revoke_desktop(&mut self, session: &str, host: Id) {
        if let Some(s) = self.allowed.get_mut(session) {
            s.remove(&format!("{host}/desktop"));
        }
    }

    pub fn running(&self, id: &str) -> bool {
        self.running.contains_key(id)
    }

    pub fn select(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if let Some(id) = &id
            && !self.chats.contains_key(id)
            && let Some(c) = chats::load(&state::vault(cx), id)
        {
            self.chats.insert(id.clone(), c);
        }
        self.current = id;
        cx.notify();
    }

    pub fn delete_chat(&mut self, id: &str, cx: &mut Context<Self>) {
        self.cancel(id);
        let session = format!("chat:{id}");
        self.allowed.remove(&session);
        if let Some((window, ws)) = self.window.clone() {
            let s = session.clone();
            cx.defer(move |cx| {
                let _ = cx.update_window(window, |_, window, cx| {
                    let _ = ws.update(cx, |ws, cx| ws.close_ai_desktops(&s, None, window, cx));
                });
            });
        }
        chats::delete(&state::vault(cx), id);
        self.chats.remove(id);
        self.summaries.retain(|s| s.id != id);
        if self.current.as_deref() == Some(id) {
            self.current = None;
        }
        cx.notify();
    }

    pub fn cancel(&mut self, id: &str) {
        if let Some(a) = self.running.get(id) {
            a.abort();
        }
    }

    /// Sends a message in the current chat (or a new one) and answers it.
    pub fn send(&mut self, text: String, context: Option<String>, provider: String, model: String, cx: &mut Context<Self>) -> Result<(), String> {
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err("pesan kosong".into());
        }
        let vault = state::vault(cx);
        if !vault.is_unlocked() {
            return Err("buka kunci vault dulu".into());
        }
        let ai = state::settings(cx).ai.clone();
        let p = ai.providers.iter().find(|p| p.id == provider).ok_or("provider tidak ditemukan; atur di Pengaturan, AI")?;
        let model = if model.trim().is_empty() { p.model.trim().to_string() } else { model.trim().to_string() };
        if model.is_empty() {
            return Err("pilih model dulu".into());
        }
        let id = self.current.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        if self.running(&id) {
            return Err("asisten masih menjawab".into());
        }
        let now = chrono::Utc::now();
        let chat = self.chats.entry(id.clone()).or_insert_with(|| chats::Chat {
            id: id.clone(),
            title: chats::title_of(&text),
            provider: provider.clone(),
            model: model.clone(),
            created: now,
            updated: now,
            messages: Vec::new(),
            error: None,
        });
        chat.provider = provider;
        chat.model = model;
        chat.error = None;
        chat.updated = now;
        let mut parts = vec![Part::text(text)];
        if let Some(c) = context.filter(|c| !c.trim().is_empty()) {
            parts.push(Part::text(format!("<context>\n{c}\n</context>")));
        }
        chat.messages.push(Message::User { parts });
        self.current = Some(id.clone());
        self.persist(&id, cx);
        self.start(id, cx);
        Ok(())
    }

    fn persist(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(c) = self.chats.get(id) else { return };
        if let Err(e) = chats::save(&state::vault(cx), c) {
            log::warn!("chat tidak tersimpan: {e}");
        }
        let sum = chats::Summary { id: c.id.clone(), title: c.title.clone(), updated: c.updated };
        self.summaries.retain(|s| s.id != id);
        self.summaries.insert(0, sum);
    }

    fn start(&mut self, id: String, cx: &mut Context<Self>) {
        let (abort, reg) = AbortHandle::new_pair();
        self.running.insert(id.clone(), abort);
        self.live.insert(id.clone(), Live::default());
        cx.notify();
        cx.spawn(async move |hub, cx| {
            let res = Abortable::new(run_chat(hub.clone(), id.clone(), cx), reg).await;
            let err = match res {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e),
                Err(_) => Some("dihentikan".to_string()),
            };
            let _ = hub.update(cx, |h, cx| h.finish(&id, err, cx));
        })
        .detach();
    }

    /// After an answer: keeps the conversation valid (every tool call
    /// answered), notes an error, and saves.
    fn finish(&mut self, id: &str, err: Option<String>, cx: &mut Context<Self>) {
        self.running.remove(id);
        let live = self.live.remove(id).unwrap_or_default();
        let session = format!("chat:{id}");
        let stale: Vec<u64> = self.pending.iter().filter(|p| p.session == session).map(|p| p.id).collect();
        for p in stale {
            self.waiters.remove(&p);
        }
        self.pending.retain(|p| p.session != session);
        if let Some(c) = self.chats.get_mut(id) {
            if let Some(Message::Assistant { calls, .. }) = c.messages.last()
                && !calls.is_empty()
            {
                let mut results = live.results.clone();
                for call in &calls[results.len().min(calls.len())..] {
                    results.push(ToolResult::error(call, "dibatalkan"));
                }
                c.messages.push(Message::Tool { results });
            }
            c.error = err;
            c.updated = chrono::Utc::now();
        }
        self.persist(id, cx);
        cx.notify();
    }

    // --- MCP ---------------------------------------------------------------------------

    /// Starts, restarts or stops the MCP server to match the settings.
    pub fn apply_mcp(&mut self, cx: &mut Context<Self>) {
        if let Some(mut s) = self.mcp.take() {
            s.stop();
        }
        self.mcp_gen += 1;
        self.mcp_status = McpStatus::Off;
        let ai = state::settings(cx).ai.clone();
        if !ai.mcp {
            cx.notify();
            return;
        }
        let Some(token) = mcp_token() else {
            self.mcp_status = McpStatus::Failed("token MCP tidak dapat disimpan".into());
            return cx.notify();
        };
        let tx = self.mcp_tx.clone();
        let call: or_ai::mcp_server::CallTool = Arc::new(move |call: ToolCall, agent: String| {
            let tx = tx.clone();
            Box::pin(async move {
                let (otx, orx) = oneshot::channel();
                if tx.unbounded_send((call.clone(), agent, otx)).is_err() {
                    return ToolResult::error(&call, "OpenRemote ditutup");
                }
                orx.await.unwrap_or_else(|_| ToolResult::error(&call, "OpenRemote ditutup"))
            })
        });
        let rx = or_remote::spawn(or_ai::mcp_server::start(ai.mcp_port, token, aitools::specs(!ai.no_desktop), call, env!("CARGO_PKG_VERSION").to_string()));
        self.mcp_status = McpStatus::Starting;
        let generation = self.mcp_gen;
        cx.spawn(async move |hub, cx| {
            let res = rx.await;
            let _ = hub.update(cx, |h, cx| {
                if h.mcp_gen != generation {
                    if let Ok(Ok(mut s)) = res {
                        s.stop();
                    }
                    return;
                }
                h.mcp_status = match res {
                    Ok(Ok(s)) => {
                        let url = format!("http://127.0.0.1:{}{}", s.addr.port(), or_ai::mcp_server::PATH);
                        h.mcp = Some(s);
                        McpStatus::Running(url)
                    }
                    Ok(Err(e)) => McpStatus::Failed(format!("server MCP tidak dapat dimulai: {e:#}")),
                    Err(_) => McpStatus::Failed("server MCP tidak dapat dimulai".into()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Forgets a connected MCP server (after its settings changed).
    pub fn forget_client(&mut self, id: &str) {
        self.clients.remove(id);
    }
}

// --- approvals -----------------------------------------------------------------------------

async fn approve(hub: &WeakEntity<Hub>, caller: &Caller, mut a: Approval, kind: &str, cx: &mut AsyncApp) -> Result<(), String> {
    let key = format!("{}/{kind}", a.target);
    a.agent = caller.agent.clone();
    a.session = caller.session.clone();
    let asked = hub
        .update(cx, |h, cx| {
            if h.allowed.get(&caller.session).is_some_and(|s| s.contains(&key)) {
                return None;
            }
            h.seq += 1;
            a.id = h.seq;
            let (tx, rx) = oneshot::channel();
            h.waiters.insert(a.id, tx);
            h.pending.push(a.clone());
            cx.notify();
            Some((rx, h.window.as_ref().map(|w| w.0)))
        })
        .map_err(|_| "OpenRemote ditutup".to_string())?;
    let Some((rx, window)) = asked else { return Ok(()) };
    // A request from another app: bring OpenRemote up so the user sees it.
    if caller.session.starts_with("mcp:")
        && let Some(w) = window
    {
        let _ = cx.update_window(w, |_, window, _| window.activate_window());
    }
    let timer = cx.background_executor().timer(Duration::from_secs(300));
    let decision = match futures::future::select(rx, timer).await {
        Either::Left((Ok(d), _)) => d,
        _ => Decision::Deny,
    };
    let id = a.id;
    let _ = hub.update(cx, |h, cx| {
        h.pending.retain(|p| p.id != id);
        h.waiters.remove(&id);
        if decision == Decision::Session {
            h.allowed.entry(caller.session.clone()).or_default().insert(key);
        }
        cx.notify();
    });
    match decision {
        Decision::Deny => Err("pengguna menolak permintaan ini".into()),
        _ => Ok(()),
    }
}

// --- the agent loop ----------------------------------------------------------------------

async fn run_chat(hub: WeakEntity<Hub>, id: String, cx: &mut AsyncApp) -> Result<(), String> {
    let closed = |_| "OpenRemote ditutup".to_string();
    let (chat_provider, chat_model) = hub.update(cx, |h, _| h.chats.get(&id).map(|c| (c.provider.clone(), c.model.clone()))).map_err(closed)?.ok_or("chat tidak ditemukan")?;
    let ai = cx.update(|cx| state::settings(cx).ai.clone());
    let mut provider = ai.providers.iter().find(|p| p.id == chat_provider).cloned().ok_or("provider tidak ditemukan; atur di Pengaturan, AI")?;
    let key = secrets::load(&provider_secret(&provider.id)).unwrap_or_default();
    if key.is_empty() && provider.kind.needs_key() {
        return Err(format!("API key {} belum diisi; atur di Pengaturan, AI", provider.name));
    }
    if !chat_model.is_empty() {
        provider.model = chat_model;
    }
    let vision = provider.vision;
    let caller = Caller { agent: format!("Asisten OpenRemote ({})", provider.model), session: format!("chat:{id}") };
    let mut tools = aitools::specs(vision && !ai.no_desktop);
    let (extra, notices) = mcp_tools(&hub, cx).await;
    tools.extend(extra);
    let _ = hub.update(cx, |h, cx| {
        if let Some(l) = h.live.get_mut(&id) {
            l.notices = notices;
        }
        cx.notify();
    });
    let system = aitools::system_prompt(&chrono::Local::now().format("%Y-%m-%d").to_string());
    let tag = if provider.kind == ProviderKind::Anthropic { "anthropic" } else { "openai" };
    for _ in 0..aitools::MAX_STEPS {
        let msgs = hub.update(cx, |h, _| h.chats.get(&id).map(|c| or_ai::recent_images(&c.messages))).map_err(closed)?.ok_or("chat tidak ditemukan")?;
        let (p, k, s, t) = (provider.clone(), key.clone(), system.clone(), tools.clone());
        let reply = or_remote::spawn(async move { or_ai::complete(&p, &k, &s, &msgs, &t).await.map_err(|e| format!("{e:#}")) }).await.map_err(|_| "dibatalkan".to_string())??;
        let calls = reply.calls.clone();
        hub.update(cx, |h, cx| {
            if let Some(c) = h.chats.get_mut(&id) {
                c.messages.push(Message::Assistant { text: reply.text, calls: calls.clone(), raw: Some(reply.raw), provider: Some(tag.into()) });
                c.updated = chrono::Utc::now();
            }
            h.persist(&id, cx);
            cx.notify();
        })
        .map_err(closed)?;
        if calls.is_empty() {
            if reply.stop == "max_tokens" || reply.stop == "length" {
                return Err("jawaban terpotong karena terlalu panjang; minta lanjutkan".into());
            }
            return Ok(());
        }
        let mut results = Vec::new();
        for call in calls {
            let cid = call.id.clone();
            let _ = hub.update(cx, |h, cx| {
                if let Some(l) = h.live.get_mut(&id) {
                    l.tool = Some(cid);
                }
                cx.notify();
            });
            let r = call_tool(hub.clone(), caller.clone(), call, vision, cx).await;
            let _ = hub.update(cx, |h, cx| {
                if let Some(l) = h.live.get_mut(&id) {
                    l.tool = None;
                    l.results.push(r.clone());
                }
                cx.notify();
            });
            results.push(r);
        }
        hub.update(cx, |h, cx| {
            if let Some(c) = h.chats.get_mut(&id) {
                c.messages.push(Message::Tool { results });
            }
            if let Some(l) = h.live.get_mut(&id) {
                l.results.clear();
            }
            h.persist(&id, cx);
            cx.notify();
        })
        .map_err(closed)?;
    }
    Err("asisten berhenti setelah terlalu banyak langkah; kirim pesan untuk melanjutkan".into())
}

/// The tools of the enabled MCP servers (connecting those not connected
/// yet), and why some could not be used.
async fn mcp_tools(hub: &WeakEntity<Hub>, cx: &mut AsyncApp) -> (Vec<ToolSpec>, Vec<String>) {
    let servers: Vec<ServerConfig> = cx.update(|cx| state::settings(cx).ai.servers.iter().filter(|s| s.enabled).cloned().collect());
    let mut tools = Vec::new();
    let mut notices = Vec::new();
    for cfg in servers {
        let cached = hub.update(cx, |h, _| h.clients.get(&cfg.id).filter(|(c, _)| *c == cfg).map(|(_, cl)| cl.clone())).ok().flatten();
        let client = match cached {
            Some(c) => c,
            None => {
                let token = secrets::load(&server_secret(&cfg.id)).unwrap_or_default();
                let c2 = cfg.clone();
                match or_remote::spawn(async move { McpClient::connect(&c2, &token).await.map_err(|e| format!("{e:#}")) }).await {
                    Ok(Ok(c)) => {
                        let _ = hub.update(cx, |h, _| h.clients.insert(cfg.id.clone(), (cfg.clone(), c.clone())));
                        c
                    }
                    Ok(Err(e)) => {
                        notices.push(format!("server MCP {}: {e}", cfg.name));
                        continue;
                    }
                    Err(_) => continue,
                }
            }
        };
        for t in &client.tools {
            tools.push(ToolSpec { name: mcp_client::qualified(&cfg.name, &t.name), description: format!("[{}] {}", cfg.name, t.description), input_schema: t.input_schema.clone() });
        }
    }
    (tools, notices)
}

/// Tests an MCP server: connects and counts its tools.
pub async fn test_server(cfg: ServerConfig, token: String) -> Result<usize, String> {
    or_remote::spawn(async move { McpClient::connect(&cfg, &token).await.map(|c| c.tools.len()).map_err(|e| format!("{e:#}")) }).await.map_err(|_| "dibatalkan".to_string())?
}

// --- the tools -----------------------------------------------------------------------------

/// Runs a tool call for `caller`. `vision`: the model reads images
/// (without it, screenshots are left out).
pub async fn call_tool(hub: WeakEntity<Hub>, caller: Caller, call: ToolCall, vision: bool, cx: &mut AsyncApp) -> ToolResult {
    let mut r = match run_tool(&hub, &caller, &call, cx).await {
        Ok(parts) => ToolResult { call_id: call.id.clone(), name: call.name.clone(), parts, is_error: false },
        Err(e) => ToolResult::error(&call, e),
    };
    if !vision && r.parts.iter().any(|p| matches!(p, Part::Image { .. })) {
        r.parts.retain(|p| !matches!(p, Part::Image { .. }));
        r.parts.push(Part::text("(gambar tidak dikirim: model ini diatur tidak membaca gambar)"));
    }
    for p in r.parts.iter_mut() {
        if let Part::Text { text } = p
            && text.len() > or_ai::MAX_TOOL_RESULT
        {
            *text = aitools::clip(text, or_ai::MAX_TOOL_RESULT);
        }
    }
    r
}

fn arg(args: &Value, k: &str) -> String {
    args.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

async fn run_tool(hub: &WeakEntity<Hub>, caller: &Caller, call: &ToolCall, cx: &mut AsyncApp) -> Result<Vec<Part>, String> {
    if call.name.starts_with("mcp__") {
        return call_mcp(hub, caller, call, cx).await;
    }
    let vault = cx.update(|cx| state::vault(cx));
    if !vault.is_unlocked() {
        return Err("OpenRemote terkunci; buka aplikasinya dan buka kunci vault dulu".into());
    }
    let ai = cx.update(|cx| state::settings(cx).ai.clone());
    let args = &call.args;
    let text = |s: String| Ok(vec![Part::text(s)]);
    match call.name.as_str() {
        "list_hosts" => text(vault.read(|d| list_hosts(d, &arg(args, "query"))).map_err(|e| e.to_string())?),
        "run_command" => {
            let h = find_host(&vault, &arg(args, "host"), Some(Protocol::Ssh))?;
            let command = arg(args, "command");
            if command.trim().is_empty() {
                return Err("command kosong".into());
            }
            if !(ai.read_only_auto && or_ai::readonly::is_read_only(&command, &ai.read_only_extra)) {
                let a = Approval { tool: call.name.clone(), target: h.id.to_string(), host_name: h.name.clone(), command: command.clone(), ..Default::default() };
                approve(hub, caller, a, "shell", cx).await?;
            }
            let secs = args.get("timeout_seconds").and_then(|v| v.as_u64()).filter(|s| *s > 0).unwrap_or(aitools::DEFAULT_TIMEOUT_SECS).min(aitools::MAX_TIMEOUT_SECS);
            let grant = grant_for(&vault, h.id, SessionKind::Ssh)?;
            let ctx = cx.update(|cx| state::remote_context(cx));
            let rec = record(&vault, &h, &grant, cx);
            let res = or_remote::spawn(async move {
                match tokio::time::timeout(Duration::from_secs(secs), or_remote::exec::run(&grant, &ctx, &command, &ConnLog::new(|_| {}))).await {
                    Err(_) => Err("perintah melewati batas waktu".to_string()),
                    Ok(r) => r.map_err(|e| explain(&format!("{e:#}"))),
                }
            })
            .await
            .map_err(|_| "dibatalkan".to_string())?;
            end_record(&vault, rec, res.as_ref().err(), cx);
            let r = res?;
            let mut output = r.output;
            let mut truncated = r.truncated;
            if output.len() > aitools::MAX_OUTPUT {
                output = aitools::clip(&output, aitools::MAX_OUTPUT);
                truncated = true;
            }
            text(json!({"exit_code": r.exit_code, "output": output, "truncated": truncated}).to_string())
        }
        "list_directory" | "read_file" | "write_file" => {
            let h = find_host(&vault, &arg(args, "host"), Some(Protocol::Ssh))?;
            let path = arg(args, "path");
            if call.name != "list_directory" && path.trim().is_empty() {
                return Err("path wajib diisi".into());
            }
            let content = arg(args, "content");
            if call.name == "write_file" {
                let a = Approval {
                    tool: call.name.clone(),
                    target: h.id.to_string(),
                    host_name: h.name.clone(),
                    path: path.clone(),
                    preview: aitools::clip(&content, aitools::PREVIEW_SIZE),
                    ..Default::default()
                };
                approve(hub, caller, a, "shell", cx).await?;
            }
            let grant = grant_for(&vault, h.id, SessionKind::Sftp)?;
            let ctx = cx.update(|cx| state::remote_context(cx));
            let rec = record(&vault, &h, &grant, cx);
            let op = call.name.clone();
            let host_name = h.name.clone();
            let res = or_remote::spawn(async move {
                let log = ConnLog::new(|_| {});
                let s = or_remote::sftp::Sftp::open(&grant, &ctx, &log).await.map_err(|e| explain(&format!("{e:#}")))?;
                let out = match op.as_str() {
                    "list_directory" => {
                        let dir = if path.trim().is_empty() { ".".to_string() } else { path.clone() };
                        s.list(&dir).await.map(|l| {
                            let entries: Vec<Value> = l
                                .entries
                                .iter()
                                .map(|e| {
                                    json!({
                                        "name": e.name,
                                        "dir": e.is_dir,
                                        "size": e.size,
                                        "mode": e.permissions.map(|p| format!("{:o}", p & 0o7777)).unwrap_or_default(),
                                        "modified": e.mtime.and_then(|t| chrono::DateTime::from_timestamp(t as i64, 0)).map(|t| t.to_rfc3339()).unwrap_or_default(),
                                    })
                                })
                                .collect();
                            json!({"path": l.path, "entries": entries}).to_string()
                        })
                    }
                    "read_file" => s.read_text(&path).await,
                    _ => s.write_text(&path, &content).await.map(|_| format!("{} byte ditulis ke {path} di {host_name}", content.len())),
                };
                s.close().await;
                out.map_err(|e| format!("{e:#}"))
            })
            .await
            .map_err(|_| "dibatalkan".to_string())?;
            end_record(&vault, rec, res.as_ref().err(), cx);
            text(res?)
        }
        n if n.starts_with("desktop_") => {
            if ai.no_desktop {
                return Err("pengguna tidak mengizinkan AI memakai desktop RDP/VNC".into());
            }
            desktop(hub, caller, call, &vault, cx).await
        }
        other => Err(format!("tool tidak dikenal: {other}")),
    }
}

fn explain(err: &str) -> String {
    match or_remote::log::explain(err) {
        Some(hint) => format!("{err} ({hint})"),
        None => err.to_string(),
    }
}

fn protocols_of(h: &Host) -> Vec<&'static str> {
    let mut v = Vec::new();
    for p in &h.protocols {
        match p.protocol {
            Protocol::Ssh => v.extend(["ssh", "sftp"]),
            Protocol::Rdp => v.push("rdp"),
            Protocol::Vnc => v.push("vnc"),
        }
    }
    v
}

fn list_hosts(d: &Data, query: &str) -> String {
    let q = query.trim().to_lowercase();
    let hosts: Vec<Value> = d
        .hosts
        .iter()
        .filter_map(|h| {
            let group = d.group_path(h.group_id).iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(" / ");
            let hay = format!("{} {} {} {} {}", h.name, h.address, group, h.tags.join(" "), h.description).to_lowercase();
            if !q.is_empty() && !hay.contains(&q) {
                return None;
            }
            let saved: Vec<&str> = [(Protocol::Ssh, SessionKind::Ssh, "ssh"), (Protocol::Rdp, SessionKind::Rdp, "rdp"), (Protocol::Vnc, SessionKind::Vnc, "vnc")]
                .into_iter()
                .filter(|(p, k, _)| h.has(*p) && or_vault::grant::grant(d, &SessionRequest { host_id: h.id, kind: *k, credential_id: None, typed: None }).is_ok())
                .map(|(_, _, n)| n)
                .collect();
            Some(json!({
                "id": h.id.to_string(),
                "name": h.name,
                "address": h.address,
                "group": group,
                "tags": h.tags,
                "description": h.description,
                "protocols": protocols_of(h),
                "saved_login": saved,
            }))
        })
        .collect();
    json!({"hosts": hosts}).to_string()
}

/// Finds a host by id, name or address (and checks it has `protocol`).
fn find_host(vault: &Vault, r: &str, protocol: Option<Protocol>) -> Result<Host, String> {
    let r = r.trim();
    if r.is_empty() {
        return Err("host wajib diisi (id atau nama dari list_hosts)".into());
    }
    let lower = r.to_lowercase();
    let found = vault
        .read(|d| {
            let tests: [&dyn Fn(&Host) -> bool; 4] = [
                &|h| h.id.to_string() == r,
                &|h| h.name.to_lowercase() == lower,
                &|h| h.address.to_lowercase() == lower,
                &|h| h.name.to_lowercase().contains(&lower),
            ];
            for t in tests {
                let m: Vec<Host> = d.hosts.iter().filter(|h| t(h)).cloned().collect();
                if !m.is_empty() {
                    return m;
                }
            }
            Vec::new()
        })
        .map_err(|e| e.to_string())?;
    let h = match found.len() {
        0 => return Err(format!("host {r:?} tidak ditemukan; lihat list_hosts")),
        1 => found.into_iter().next().unwrap(),
        _ => return Err(format!("beberapa host cocok dengan {r:?}: {}; pakai id-nya", found.iter().map(|h| h.name.as_str()).collect::<Vec<_>>().join(", "))),
    };
    if let Some(p) = protocol
        && !h.has(p)
    {
        return Err(format!("{} tidak punya {}", h.name, p.label()));
    }
    Ok(h)
}

fn grant_for(vault: &Vault, host: Id, kind: SessionKind) -> Result<Grant, String> {
    vault.read(|d| or_vault::grant::grant(d, &SessionRequest { host_id: host, kind, credential_id: None, typed: None })).map_err(|e| e.to_string())?.map_err(|e| match e {
        VaultError::CredentialsRequired => "host ini belum punya login tersimpan; buka sekali di OpenRemote dan simpan login-nya".to_string(),
        e => e.to_string(),
    })
}

/// Notes the AI's connection in the history.
fn record(vault: &Vault, h: &Host, g: &Grant, cx: &mut AsyncApp) -> Id {
    let rec = SessionRecord {
        id: Id::new_v4(),
        host_id: Some(h.id),
        host_name: h.name.clone(),
        host_address: g.endpoint.address.clone(),
        protocol: g.kind.key().into(),
        purpose: "ai".into(),
        status: SessionStatus::Active,
        close_reason: String::new(),
        bytes_in: 0,
        bytes_out: 0,
        started_at: chrono::Utc::now(),
        ended_at: None,
    };
    let id = rec.id;
    vault.note(|d| or_vault::session_started(d, rec));
    cx.update(state::changed);
    id
}

fn end_record(vault: &Vault, id: Id, err: Option<&String>, cx: &mut AsyncApp) {
    vault.note(|d| or_vault::session_ended(d, id, err.is_some(), err.map_or("selesai", |e| e.as_str()), 0, 0));
    cx.update(state::changed);
}

async fn call_mcp(hub: &WeakEntity<Hub>, caller: &Caller, call: &ToolCall, cx: &mut AsyncApp) -> Result<Vec<Part>, String> {
    let route = hub
        .update(cx, |h, _| {
            h.clients.values().find_map(|(cfg, client)| client.tools.iter().find(|t| mcp_client::qualified(&cfg.name, &t.name) == call.name).map(|t| (cfg.clone(), client.clone(), t.name.clone())))
        })
        .ok()
        .flatten();
    let Some((cfg, client, tool)) = route else { return Err(format!("tool tidak dikenal: {}", call.name)) };
    if !cfg.trusted {
        let a = Approval {
            tool: call.name.clone(),
            target: format!("mcp:{}", cfg.id),
            host_name: format!("MCP {}", cfg.name),
            command: format!("{tool} {}", aitools::clip(&call.args.to_string(), aitools::PREVIEW_SIZE)),
            ..Default::default()
        };
        approve(hub, caller, a, "mcp", cx).await?;
    }
    let args = call.args.clone();
    let (parts, is_error) = or_remote::spawn(async move { client.call(&tool, args).await.map_err(|e| format!("{e:#}")) }).await.map_err(|_| "dibatalkan".to_string())??;
    if is_error {
        let text: Vec<String> = parts.iter().filter_map(|p| if let Part::Text { text } = p { Some(text.clone()) } else { None }).collect();
        return Err(text.join("\n"));
    }
    Ok(parts)
}

// --- desktops ------------------------------------------------------------------------------

fn with_workspace<R>(hub: &WeakEntity<Hub>, cx: &mut AsyncApp, f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R) -> Result<R, String> {
    let (window, ws) = hub.update(cx, |h, _| h.window.clone()).ok().flatten().ok_or("jendela OpenRemote belum siap; buka kunci vault dulu")?;
    cx.update_window(window, |_, window, cx| ws.update(cx, |ws, cx| f(ws, window, cx)))
        .map_err(|_| "jendela OpenRemote ditutup".to_string())?
        .map_err(|_| "jendela OpenRemote ditutup".to_string())
}

async fn desktop(hub: &WeakEntity<Hub>, caller: &Caller, call: &ToolCall, vault: &Vault, cx: &mut AsyncApp) -> Result<Vec<Part>, String> {
    let a = DesktopAction::parse(&call.name, &call.args).map_err(|e| e.to_string())?;
    let h = find_host(vault, &a.host, None)?;
    let kind = match a.protocol.as_str() {
        "rdp" if h.has(Protocol::Rdp) => SessionKind::Rdp,
        "vnc" if h.has(Protocol::Vnc) => SessionKind::Vnc,
        "rdp" | "vnc" => return Err(format!("{} tidak punya {}", h.name, a.protocol.to_uppercase())),
        _ if h.has(Protocol::Rdp) => SessionKind::Rdp,
        _ if h.has(Protocol::Vnc) => SessionKind::Vnc,
        _ => return Err(format!("{} tidak punya desktop RDP atau VNC", h.name)),
    };
    if a.op == DesktopOp::Close {
        let session = caller.session.clone();
        let closed = with_workspace(hub, cx, |ws, window, cx| ws.close_ai_desktops(&session, Some(h.id), window, cx))?;
        return Ok(vec![Part::text(if closed { format!("desktop {} ditutup", h.name) } else { format!("tidak ada desktop {} yang terbuka", h.name) })]);
    }
    let mut ask = Approval { tool: call.name.clone(), target: h.id.to_string(), host_name: h.name.clone(), desktop: true, action: a.describe.clone(), ..Default::default() };
    if let DesktopOp::Type { text } = &a.op {
        ask.preview = text.clone();
    }
    approve(hub, caller, ask, "desktop", cx).await?;
    let c2 = caller.clone();
    let host_id = h.id;
    let view = with_workspace(hub, cx, move |ws, window, cx| ws.ai_desktop(&c2, host_id, kind, window, cx))??;
    view.update(cx, |v, cx| v.ai_note(&a.describe, cx));
    if wait_ready(&view, &h.name, cx).await? {
        settle(&view, cx).await;
    }
    perform(&view, &a.op, cx).await?;
    if a.wait_ms > 0 {
        cx.background_executor().timer(Duration::from_millis(a.wait_ms)).await;
    }
    settle(&view, cx).await;
    screenshot(&view, &h.name, kind, cx).await
}

/// Waits until the screen stops changing (no new frame for 250 ms, at
/// most 3 s), so a screenshot shows the result of what was done.
async fn settle(view: &Entity<DesktopView>, cx: &mut AsyncApp) {
    let mut last = view.read_with(cx, |v, _| v.frames);
    for _ in 0..12 {
        cx.background_executor().timer(Duration::from_millis(250)).await;
        let now = view.read_with(cx, |v, _| v.frames);
        if now == last {
            return;
        }
        last = now;
    }
}

/// Waits until the desktop is connected and shows something; true when
/// it had to wait (it just connected).
async fn wait_ready(view: &Entity<DesktopView>, name: &str, cx: &mut AsyncApp) -> Result<bool, String> {
    for i in 0..600 {
        let (status, has_frame, controlled) = view.read_with(cx, |v, _| (v.status.clone(), v.ai_frame().is_some(), v.ai.is_some()));
        if !controlled {
            return Err("pengguna mengambil alih desktop ini; berhenti dan tanya pengguna".into());
        }
        match status {
            Status::Ready if has_frame => return Ok(i > 0),
            Status::Closed { reason, .. } => return Err(format!("desktop {name} tidak tersambung: {reason}")),
            _ => {}
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    Err(format!("desktop {name} belum siap setelah 60 detik"))
}

fn key_of(name: &str) -> Option<rd::Key> {
    match name {
        "ctrl" => Some(rd::CONTROL),
        "alt" => Some(rd::ALT),
        "shift" => Some(rd::SHIFT),
        "win" => Some(rd::SUPER),
        "esc" => Some(rd::ESCAPE),
        n => rd::key(n),
    }
}

/// Sends the inputs of an action, with the pauses a person would make.
async fn perform(view: &Entity<DesktopView>, op: &DesktopOp, cx: &mut AsyncApp) -> Result<(), String> {
    let (rw, rh) = view.read_with(cx, |v, _| v.remote_size());
    let (sw, sh) = aitools::screenshot_size(rw, rh);
    if sw == 0 {
        return Err("ukuran desktop belum diketahui".into());
    }
    let map = |x: u32, y: u32| -> (u16, u16) {
        let fx = (x as f64 * rw as f64 / sw as f64).min(rw as f64 - 1.).max(0.);
        let fy = (y as f64 * rh as f64 / sh as f64).min(rh as f64 - 1.).max(0.);
        (fx as u16, fy as u16)
    };
    let mut steps: Vec<(DesktopInput, u64)> = Vec::new();
    let mut cursor = None;
    let button = |b: MouseButton| match b {
        MouseButton::Left => rd::Button::Left,
        MouseButton::Right => rd::Button::Right,
        MouseButton::Middle => rd::Button::Middle,
    };
    let press = |steps: &mut Vec<(DesktopInput, u64)>, k: rd::Key| {
        steps.push((DesktopInput::Key { key: k, down: true }, 20));
        steps.push((DesktopInput::Key { key: k, down: false }, 20));
    };
    match op {
        DesktopOp::Screenshot | DesktopOp::Close => {}
        DesktopOp::Move { x, y } => {
            let (rx, ry) = map(*x, *y);
            steps.push((DesktopInput::MouseMove { x: rx, y: ry }, 30));
            cursor = Some((*x, *y));
        }
        DesktopOp::Click { x, y, button: b, clicks } => {
            let (rx, ry) = map(*x, *y);
            steps.push((DesktopInput::MouseMove { x: rx, y: ry }, 60));
            for _ in 0..*clicks {
                steps.push((DesktopInput::MouseButton { button: button(*b), down: true, x: rx, y: ry }, 40));
                steps.push((DesktopInput::MouseButton { button: button(*b), down: false, x: rx, y: ry }, 60));
            }
            cursor = Some((*x, *y));
        }
        DesktopOp::Drag { x, y, to_x, to_y } => {
            let (ax, ay) = map(*x, *y);
            let (bx, by) = map(*to_x, *to_y);
            steps.push((DesktopInput::MouseMove { x: ax, y: ay }, 60));
            steps.push((DesktopInput::MouseButton { button: rd::Button::Left, down: true, x: ax, y: ay }, 80));
            for i in 1..=10 {
                let t = i as f64 / 10.;
                let mx = (ax as f64 + (bx as f64 - ax as f64) * t) as u16;
                let my = (ay as f64 + (by as f64 - ay as f64) * t) as u16;
                steps.push((DesktopInput::MouseMove { x: mx, y: my }, 25));
            }
            steps.push((DesktopInput::MouseButton { button: rd::Button::Left, down: false, x: bx, y: by }, 60));
            cursor = Some((*to_x, *to_y));
        }
        DesktopOp::Scroll { x, y, dx, dy } => {
            let (rx, ry) = map(*x, *y);
            steps.push((DesktopInput::MouseMove { x: rx, y: ry }, 50));
            for _ in 0..dy.unsigned_abs().max(dx.unsigned_abs()) {
                steps.push((DesktopInput::Wheel { dy: dy.signum() as i16, dx: dx.signum() as i16, x: rx, y: ry }, 40));
            }
            cursor = Some((*x, *y));
        }
        DesktopOp::Type { text } => {
            let mut chunk = String::new();
            for c in text.chars() {
                match c {
                    '\n' | '\t' => {
                        if !chunk.is_empty() {
                            steps.push((DesktopInput::Text(std::mem::take(&mut chunk)), 40));
                        }
                        press(&mut steps, if c == '\n' { rd::key("enter").unwrap() } else { rd::TAB });
                    }
                    '\r' => {}
                    c => {
                        chunk.push(c);
                        if chunk.chars().count() >= 32 {
                            steps.push((DesktopInput::Text(std::mem::take(&mut chunk)), 40));
                        }
                    }
                }
            }
            if !chunk.is_empty() {
                steps.push((DesktopInput::Text(chunk), 40));
            }
        }
        DesktopOp::Key { keys, repeat } => {
            let is_cad = keys.len() == 3 && keys.iter().any(|k| k == "ctrl") && keys.iter().any(|k| k == "alt") && keys.iter().any(|k| k == "delete");
            for _ in 0..*repeat {
                if is_cad {
                    steps.push((DesktopInput::CtrlAltDel, 80));
                    continue;
                }
                let ks: Vec<rd::Key> = keys.iter().map(|k| key_of(k).ok_or(format!("tombol {k} tidak didukung"))).collect::<Result<_, _>>()?;
                for k in &ks {
                    steps.push((DesktopInput::Key { key: *k, down: true }, 25));
                }
                for k in ks.iter().rev() {
                    steps.push((DesktopInput::Key { key: *k, down: false }, 25));
                }
                steps.push((DesktopInput::Text(String::new()), 40));
            }
            steps.retain(|(i, _)| !matches!(i, DesktopInput::Text(t) if t.is_empty()));
        }
    }
    for (input, pause) in steps {
        let alive = view.update(cx, |v, _| {
            if v.ai.is_none() {
                return false;
            }
            v.send_input(input);
            true
        });
        if !alive {
            return Err("pengguna mengambil alih desktop ini; berhenti dan tanya pengguna".into());
        }
        cx.background_executor().timer(Duration::from_millis(pause)).await;
    }
    if let Some(c) = cursor {
        view.update(cx, |v, cx| {
            if let Some(ai) = v.ai.as_mut() {
                ai.cursor = Some(c);
            }
            cx.notify();
        });
    }
    Ok(())
}

async fn screenshot(view: &Entity<DesktopView>, name: &str, kind: SessionKind, cx: &mut AsyncApp) -> Result<Vec<Part>, String> {
    let (frame, cursor) = view.read_with(cx, |v, _| (v.ai_frame(), v.ai.as_ref().and_then(|a| a.cursor)));
    let frame = frame.ok_or("belum ada gambar desktop")?;
    let (rw, rh) = (frame.width, frame.height);
    let (png, w, h) = cx.background_executor().spawn(async move { encode_png(&frame) }).await?;
    let mut text = format!("Desktop {name} ({}). Screenshot {w}x{h}; x dan y tool desktop_* memakai ukuran ini.", kind.label());
    if (rw, rh) != (w, h) {
        text += &format!(" Layar aslinya {rw}x{rh}.");
    }
    if let Some((x, y)) = cursor {
        text += &format!(" Kursor AI di {x},{y}.");
    }
    Ok(vec![Part::text(text), Part::Image { media_type: "image/png".into(), data: base64::engine::general_purpose::STANDARD.encode(png) }])
}

/// A frame (BGRA) as PNG, scaled down to fit 1280×800.
pub fn encode_png(f: &rd::Frame) -> Result<(Vec<u8>, u32, u32), String> {
    use image::ImageEncoder;
    let (w, h) = aitools::screenshot_size(f.width, f.height);
    let mut rgb = Vec::with_capacity((f.width * f.height * 3) as usize);
    for px in f.bgra.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[px[2], px[1], px[0]]);
    }
    let img = image::RgbImage::from_raw(f.width, f.height, rgb).ok_or("gambar desktop tidak valid")?;
    let img = if (w, h) != (f.width, f.height) { image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle) } else { img };
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out).write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
    Ok((out, w, h))
}

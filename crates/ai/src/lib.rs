//! OpenRemote's AI assistant: the conversation types, the model providers
//! (Claude through the Anthropic Messages API, and every OpenAI-compatible
//! service: OpenAI, Gemini, OpenRouter, Ollama, LM Studio…), the tools it
//! offers, a local MCP server for AI apps, and a client for other MCP servers.

pub mod anthropic;
pub mod mcp_client;
pub mod mcp_server;
pub mod openai;
pub mod readonly;
pub mod tools;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Part of a message: text or an image (base64).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text { text: String },
    Image { media_type: String, data: String },
}

impl Part {
    pub fn text(t: impl Into<String>) -> Part {
        Part::Text { text: t.into() }
    }
}

/// A tool the model may call.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolResult {
    pub call_id: String,
    pub name: String,
    pub parts: Vec<Part>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(call: &ToolCall, text: impl Into<String>) -> Self {
        ToolResult { call_id: call.id.clone(), name: call.name.clone(), parts: vec![Part::text(text)], is_error: false }
    }

    pub fn error(call: &ToolCall, text: impl Into<String>) -> Self {
        ToolResult { call_id: call.id.clone(), name: call.name.clone(), parts: vec![Part::text(text)], is_error: true }
    }
}

/// One message of a conversation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    User {
        parts: Vec<Part>,
    },
    Assistant {
        text: String,
        calls: Vec<ToolCall>,
        /// The provider's own content blocks, sent back unchanged to the
        /// same provider (Claude needs its thinking blocks replayed as is).
        #[serde(default)]
        raw: Option<Value>,
        #[serde(default)]
        provider: Option<String>,
    },
    Tool {
        results: Vec<ToolResult>,
    },
}

/// A model's answer.
#[derive(Clone, Debug)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<ToolCall>,
    pub raw: Value,
    /// Why it stopped (end_turn, tool_use, refusal, max_tokens…).
    pub stop: String,
    /// The model that answered (may differ after a server-side fallback).
    pub model: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Anthropic,
    OpenAi,
    Gemini,
    OpenRouter,
    Ollama,
    LmStudio,
    /// Any server speaking the OpenAI chat completions API.
    Custom,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 7] =
        [ProviderKind::Anthropic, ProviderKind::OpenAi, ProviderKind::Gemini, ProviderKind::OpenRouter, ProviderKind::Ollama, ProviderKind::LmStudio, ProviderKind::Custom];

    pub fn label(self) -> &'static str {
        match self {
            ProviderKind::Anthropic => "Claude (Anthropic)",
            ProviderKind::OpenAi => "OpenAI",
            ProviderKind::Gemini => "Google Gemini",
            ProviderKind::OpenRouter => "OpenRouter",
            ProviderKind::Ollama => "Ollama (lokal)",
            ProviderKind::LmStudio => "LM Studio (lokal)",
            ProviderKind::Custom => "Kompatibel OpenAI",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            ProviderKind::Anthropic => "https://api.anthropic.com",
            ProviderKind::OpenAi => "https://api.openai.com/v1",
            ProviderKind::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            ProviderKind::OpenRouter => "https://openrouter.ai/api/v1",
            ProviderKind::Ollama => "http://127.0.0.1:11434/v1",
            ProviderKind::LmStudio => "http://127.0.0.1:1234/v1",
            ProviderKind::Custom => "http://127.0.0.1:8000/v1",
        }
    }

    /// A sensible model to start with ("" when the user should pick one
    /// from the server's list).
    pub fn default_model(self) -> &'static str {
        match self {
            ProviderKind::Anthropic => anthropic::DEFAULT_MODEL,
            _ => "",
        }
    }

    pub fn needs_key(self) -> bool {
        !matches!(self, ProviderKind::Ollama | ProviderKind::LmStudio | ProviderKind::Custom)
    }

    /// Whether the models usually read images (screenshots of desktops).
    pub fn vision_by_default(self) -> bool {
        matches!(self, ProviderKind::Anthropic | ProviderKind::OpenAi | ProviderKind::Gemini | ProviderKind::OpenRouter)
    }
}

/// A configured model service.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub kind: ProviderKind,
    pub name: String,
    pub base_url: String,
    pub model: String,
    /// The model reads images (screenshots); desktop tools need it.
    pub vision: bool,
}

/// Asks the provider for the next message.
pub async fn complete(p: &Provider, key: &str, system: &str, messages: &[Message], tools: &[ToolSpec]) -> anyhow::Result<Reply> {
    match p.kind {
        ProviderKind::Anthropic => anthropic::complete(p, key, system, messages, tools).await,
        _ => openai::complete(p, key, system, messages, tools).await,
    }
}

/// The models the provider offers.
pub async fn list_models(p: &Provider, key: &str) -> anyhow::Result<Vec<String>> {
    match p.kind {
        ProviderKind::Anthropic => anthropic::list_models(p, key).await,
        _ => openai::list_models(p, key).await,
    }
}

/// How AI requests reach the internet (the app's proxy setting).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Proxy {
    /// Direct.
    #[default]
    None,
    /// The system's (HTTP_PROXY, HTTPS_PROXY, ALL_PROXY).
    System,
    /// A proxy URL: http://, socks5h://, with user:password@ if any.
    Url(String),
}

static PROXY: std::sync::RwLock<Proxy> = std::sync::RwLock::new(Proxy::None);

/// Sets the proxy for model services and MCP servers (local addresses
/// never go through it).
pub fn set_proxy(p: Proxy) {
    *PROXY.write().unwrap_or_else(|e| e.into_inner()) = p;
}

pub(crate) fn http() -> reqwest::Client {
    let mut b = reqwest::Client::builder();
    match PROXY.read().unwrap_or_else(|e| e.into_inner()).clone() {
        Proxy::None => b = b.no_proxy(),
        Proxy::System => {}
        Proxy::Url(u) => match reqwest::Proxy::all(&u) {
            Ok(p) => b = b.proxy(p.no_proxy(reqwest::NoProxy::from_string("localhost,127.0.0.1,::1"))),
            Err(e) => log::warn!("proxy AI tidak valid: {e}"),
        },
    }
    b.timeout(std::time::Duration::from_secs(600))
        .connect_timeout(std::time::Duration::from_secs(20))
        .user_agent(concat!("OpenRemote/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("http client")
}

/// A readable error from an API's JSON error body.
pub(crate) fn api_error(status: reqwest::StatusCode, body: &str) -> anyhow::Error {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message").or_else(|| v.get("message")).and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| body.chars().take(300).collect());
    anyhow::anyhow!("{} ({})", msg, status.as_u16())
}

/// Most text of one tool result sent to the model.
pub const MAX_TOOL_RESULT: usize = 100 << 10;

const KEEP_IMAGES: usize = 3;
const DROP_IMAGES: usize = 5;

/// The conversation as sent to the model: only the latest screenshots go
/// along (older ones are dropped five at a time, so the start of the
/// conversation stays the same between calls and stays cached).
pub fn recent_images(msgs: &[Message]) -> Vec<Message> {
    let count = msgs
        .iter()
        .map(|m| match m {
            Message::Tool { results } => results.iter().filter(|r| r.parts.iter().any(|p| matches!(p, Part::Image { .. }))).count(),
            _ => 0,
        })
        .sum::<usize>();
    let mut drop = if count > KEEP_IMAGES { (count - KEEP_IMAGES) / DROP_IMAGES * DROP_IMAGES } else { 0 };
    let mut out = msgs.to_vec();
    for m in out.iter_mut() {
        if drop == 0 {
            break;
        }
        if let Message::Tool { results } = m {
            for r in results.iter_mut() {
                if drop > 0 && r.parts.iter().any(|p| matches!(p, Part::Image { .. })) {
                    r.parts.retain(|p| !matches!(p, Part::Image { .. }));
                    r.parts.push(Part::text("(screenshot lama tidak dikirim lagi)"));
                    drop -= 1;
                }
            }
        }
    }
    out
}

/// The conversation without images (as chats are kept on disk).
pub fn strip_images(msgs: &[Message]) -> Vec<Message> {
    let mut out = msgs.to_vec();
    for m in out.iter_mut() {
        let parts: Vec<&mut Vec<Part>> = match m {
            Message::User { parts } => vec![parts],
            Message::Tool { results } => results.iter_mut().map(|r| &mut r.parts).collect(),
            Message::Assistant { .. } => vec![],
        };
        for p in parts {
            if p.iter().any(|x| matches!(x, Part::Image { .. })) {
                p.retain(|x| !matches!(x, Part::Image { .. }));
                p.push(Part::text("(screenshot tidak disimpan)"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(i: usize) -> Message {
        Message::Tool { results: vec![ToolResult { call_id: format!("c{i}"), name: "desktop_screenshot".into(), parts: vec![Part::text("s"), Part::Image { media_type: "image/png".into(), data: "x".into() }], is_error: false }] }
    }

    fn images(m: &[Message]) -> usize {
        m.iter()
            .map(|m| match m {
                Message::Tool { results } => results.iter().flat_map(|r| &r.parts).filter(|p| matches!(p, Part::Image { .. })).count(),
                _ => 0,
            })
            .sum()
    }

    #[test]
    fn keeps_recent_images() {
        let msgs: Vec<Message> = (0..7).map(shot).collect();
        assert_eq!(images(&recent_images(&msgs)), 7, "fewer than keep+drop: all stay");
        let msgs: Vec<Message> = (0..8).map(shot).collect();
        let r = recent_images(&msgs);
        assert_eq!(images(&r), 3);
        assert!(matches!(&r[7], Message::Tool { results } if results[0].parts.len() == 2));
        assert_eq!(images(&strip_images(&msgs)), 0);
    }
}

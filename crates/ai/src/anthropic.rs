//! Claude through the Anthropic Messages API (raw HTTP: Rust has no official
//! SDK). Non-streaming; the assistant's content blocks (thinking included)
//! are replayed unchanged on later turns.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::{Message, Part, Provider, Reply, ToolCall, ToolSpec, api_error, http};

pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
const API_VERSION: &str = "2026-10-21";
/// Room for an answer without streaming (keeps requests under timeouts).
const MAX_TOKENS: u32 = 16_000;
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

/// Models with server-side refusal fallbacks (`fallbacks: "default"`).
fn supports_fallbacks(model: &str) -> bool {
    ["claude-fable-5-2", "claude-fable-5-1", "claude-opus-5-5", "claude-opus-5", "claude-sonnet-5-5"].contains(&model)
}

/// Models that take `output_config.effort`.
fn supports_effort(model: &str) -> bool {
    ["claude-opus-5", "claude-sonnet-5", "claude-fable-5", "claude-mythos-5", "claude-haiku-5", "claude-opus-4-8", "claude-opus-4-7", "claude-opus-4-6", "claude-sonnet-4-6"]
        .iter()
        .any(|p| model.starts_with(p))
}

fn first_party(p: &Provider) -> bool {
    p.base_url.trim_end_matches('/') == "https://api.anthropic.com"
}

fn part_json(part: &Part) -> Value {
    match part {
        Part::Text { text } => json!({"type": "text", "text": text}),
        Part::Image { media_type, data } => json!({"type": "image", "source": {"type": "base64", "media_type": media_type, "data": data}}),
    }
}

pub(crate) fn messages_json(messages: &[Message]) -> Vec<Value> {
    let mut out = Vec::new();
    for m in messages {
        match m {
            Message::User { parts } => out.push(json!({"role": "user", "content": parts.iter().map(part_json).collect::<Vec<_>>()})),
            Message::Assistant { text, calls, raw, provider } => {
                let content = match (raw, provider.as_deref()) {
                    (Some(raw), Some("anthropic")) => raw.clone(),
                    _ => {
                        let mut blocks = Vec::new();
                        if !text.is_empty() {
                            blocks.push(json!({"type": "text", "text": text}));
                        }
                        for c in calls {
                            blocks.push(json!({"type": "tool_use", "id": c.id, "name": c.name, "input": c.args}));
                        }
                        Value::Array(blocks)
                    }
                };
                out.push(json!({"role": "assistant", "content": content}));
            }
            // All results of one turn go back in a single user message.
            Message::Tool { results } => out.push(json!({
                "role": "user",
                "content": results.iter().map(|r| json!({
                    "type": "tool_result",
                    "tool_use_id": r.call_id,
                    "content": r.parts.iter().map(part_json).collect::<Vec<_>>(),
                    "is_error": r.is_error,
                })).collect::<Vec<_>>(),
            })),
        }
    }
    out
}

pub async fn complete(p: &Provider, key: &str, system: &str, messages: &[Message], tools: &[ToolSpec]) -> Result<Reply> {
    let model = if p.model.trim().is_empty() { DEFAULT_MODEL } else { p.model.trim() };
    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "system": system,
        "messages": messages_json(messages),
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.iter().map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.input_schema})).collect());
    }
    if supports_effort(model) {
        // Claude Opus 5.5 defaults to medium; an operations assistant does
        // well there and stays quick.
        body["output_config"] = json!({"effort": "medium"});
    }
    let fallbacks = first_party(p) && supports_fallbacks(model);
    if fallbacks {
        body["fallbacks"] = json!("default");
    }
    let url = format!("{}/v1/messages", p.base_url.trim_end_matches('/'));
    let mut req = http().post(url).header("x-api-key", key).header("anthropic-version", API_VERSION).json(&body);
    if fallbacks {
        req = req.header("anthropic-beta", FALLBACK_BETA);
    }
    let resp = req.send().await.map_err(|e| anyhow!("tidak dapat menghubungi Anthropic: {e}"))?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    let v: Value = serde_json::from_str(&text)?;
    parse_reply(&v)
}

pub(crate) fn parse_reply(v: &Value) -> Result<Reply> {
    let stop = v["stop_reason"].as_str().unwrap_or_default().to_string();
    let content = v["content"].clone();
    let mut text = String::new();
    let mut calls = Vec::new();
    for b in content.as_array().into_iter().flatten() {
        match b["type"].as_str() {
            Some("text") => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(b["text"].as_str().unwrap_or_default());
            }
            Some("tool_use") => calls.push(ToolCall {
                id: b["id"].as_str().unwrap_or_default().to_string(),
                name: b["name"].as_str().unwrap_or_default().to_string(),
                args: b["input"].clone(),
            }),
            _ => {}
        }
    }
    if stop == "refusal" {
        let why = v.pointer("/stop_details/explanation").and_then(|e| e.as_str()).unwrap_or("permintaan ini ditolak oleh pengaman model");
        if text.is_empty() {
            text = format!("(Model menolak permintaan ini: {why})");
        }
        calls.clear();
    }
    Ok(Reply { text, calls, raw: content, stop, model: v["model"].as_str().unwrap_or_default().to_string() })
}

pub async fn list_models(p: &Provider, key: &str) -> Result<Vec<String>> {
    let url = format!("{}/v1/models?limit=100", p.base_url.trim_end_matches('/'));
    let resp = http().get(url).header("x-api-key", key).header("anthropic-version", API_VERSION).send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    let v: Value = serde_json::from_str(&text)?;
    Ok(v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(str::to_string)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ToolResult, Part};

    #[test]
    fn replays_raw_blocks_and_groups_results() {
        let raw = json!([{"type": "thinking", "thinking": "", "signature": "sig"}, {"type": "tool_use", "id": "t1", "name": "list_hosts", "input": {}}]);
        let msgs = vec![
            Message::User { parts: vec![Part::text("halo")] },
            Message::Assistant { text: String::new(), calls: vec![], raw: Some(raw.clone()), provider: Some("anthropic".into()) },
            Message::Tool {
                results: vec![ToolResult { call_id: "t1".into(), name: "list_hosts".into(), parts: vec![Part::text("[]"), Part::Image { media_type: "image/png".into(), data: "AAA".into() }], is_error: false }],
            },
        ];
        let j = messages_json(&msgs);
        assert_eq!(j[1]["content"], raw, "assistant blocks unchanged");
        assert_eq!(j[2]["content"][0]["type"], "tool_result");
        assert_eq!(j[2]["content"][0]["content"][1]["source"]["type"], "base64");
    }

    #[test]
    fn parses_tool_use_and_refusal() {
        let v = json!({"model": "claude-opus-5-5", "stop_reason": "tool_use", "content": [{"type": "text", "text": "Saya cek."}, {"type": "tool_use", "id": "a", "name": "run_command", "input": {"host": "web", "command": "uptime"}}]});
        let r = parse_reply(&v).unwrap();
        assert_eq!(r.calls.len(), 1);
        assert_eq!(r.calls[0].args["command"], "uptime");
        let v = json!({"model": "x", "stop_reason": "refusal", "stop_details": {"type": "refusal", "explanation": "tidak"}, "content": []});
        assert!(parse_reply(&v).unwrap().text.contains("menolak"));
    }
}

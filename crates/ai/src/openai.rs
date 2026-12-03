//! OpenAI-compatible chat completions: OpenAI, Gemini (its OpenAI endpoint),
//! OpenRouter, Ollama, LM Studio and other servers speaking the same API.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::{Message, Part, Provider, Reply, ToolCall, ToolSpec, api_error, http};

fn content_json(parts: &[Part]) -> Value {
    if let [Part::Text { text }] = parts {
        return Value::String(text.clone());
    }
    Value::Array(
        parts
            .iter()
            .map(|p| match p {
                Part::Text { text } => json!({"type": "text", "text": text}),
                Part::Image { media_type, data } => json!({"type": "image_url", "image_url": {"url": format!("data:{media_type};base64,{data}")}}),
            })
            .collect(),
    )
}

pub(crate) fn messages_json(system: &str, messages: &[Message]) -> Vec<Value> {
    let mut out = vec![json!({"role": "system", "content": system})];
    for m in messages {
        match m {
            Message::User { parts } => out.push(json!({"role": "user", "content": content_json(parts)})),
            Message::Assistant { text, calls, .. } => {
                let mut msg = json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { Value::String(text.clone()) }});
                if !calls.is_empty() {
                    msg["tool_calls"] = Value::Array(
                        calls.iter().map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.args.to_string()}})).collect(),
                    );
                }
                out.push(msg);
            }
            Message::Tool { results } => {
                // Tool messages carry text; images follow as a user message.
                let mut images = Vec::new();
                for r in results {
                    let text: Vec<String> = r.parts.iter().filter_map(|p| if let Part::Text { text } = p { Some(text.clone()) } else { None }).collect();
                    let mut t = text.join("\n");
                    if r.is_error {
                        t = format!("ERROR: {t}");
                    }
                    if t.is_empty() {
                        t = "(gambar terlampir)".into();
                    }
                    out.push(json!({"role": "tool", "tool_call_id": r.call_id, "content": t}));
                    images.extend(r.parts.iter().filter(|p| matches!(p, Part::Image { .. })).cloned());
                }
                if !images.is_empty() {
                    let mut parts = vec![Part::text("Gambar dari hasil tool di atas:")];
                    parts.extend(images);
                    out.push(json!({"role": "user", "content": content_json(&parts)}));
                }
            }
        }
    }
    out
}

fn request(p: &Provider, key: &str, url: String, get: bool) -> reqwest::RequestBuilder {
    let mut r = if get { http().get(url) } else { http().post(url) };
    if !key.is_empty() {
        r = r.bearer_auth(key);
    }
    if p.kind == crate::ProviderKind::OpenRouter {
        r = r.header("X-Title", "OpenRemote");
    }
    r
}

pub async fn complete(p: &Provider, key: &str, system: &str, messages: &[Message], tools: &[ToolSpec]) -> Result<Reply> {
    if p.model.trim().is_empty() {
        return Err(anyhow!("pilih model untuk provider {} di Pengaturan, AI", p.name));
    }
    let mut body = json!({"model": p.model.trim(), "messages": messages_json(system, messages)});
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.iter().map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.input_schema}})).collect());
        body["tool_choice"] = json!("auto");
    }
    let url = format!("{}/chat/completions", p.base_url.trim_end_matches('/'));
    let resp = request(p, key, url, false).json(&body).send().await.map_err(|e| anyhow!("tidak dapat menghubungi {}: {e}", p.name))?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    let v: Value = serde_json::from_str(&text)?;
    parse_reply(&v)
}

pub(crate) fn parse_reply(v: &Value) -> Result<Reply> {
    let choice = &v["choices"][0];
    let msg = &choice["message"];
    let text = msg["content"].as_str().unwrap_or_default().to_string();
    let calls = msg["tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, c)| {
            let args = c["function"]["arguments"].as_str().map(|s| serde_json::from_str(s).unwrap_or(json!({}))).unwrap_or_else(|| c["function"]["arguments"].clone());
            ToolCall { id: c["id"].as_str().map(str::to_string).unwrap_or_else(|| format!("call_{i}")), name: c["function"]["name"].as_str().unwrap_or_default().to_string(), args }
        })
        .collect();
    Ok(Reply { text, calls, raw: msg.clone(), stop: choice["finish_reason"].as_str().unwrap_or_default().to_string(), model: v["model"].as_str().unwrap_or_default().to_string() })
}

pub async fn list_models(p: &Provider, key: &str) -> Result<Vec<String>> {
    let url = format!("{}/models", p.base_url.trim_end_matches('/'));
    let resp = request(p, key, url, true).send().await.map_err(|e| anyhow!("tidak dapat menghubungi {}: {e}", p.name))?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    let v: Value = serde_json::from_str(&text)?;
    let mut ids: Vec<String> = v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(|s| s.trim_start_matches("models/").to_string())).collect();
    ids.sort();
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ToolCall, ToolResult};

    #[test]
    fn tool_round_trip() {
        let v = json!({"model": "m", "choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "run_command", "arguments": "{\"host\":\"web\",\"command\":\"uptime\"}"}}]}}]});
        let r = parse_reply(&v).unwrap();
        assert_eq!(r.calls[0].args["host"], "web");
        let msgs = vec![
            Message::Assistant { text: String::new(), calls: r.calls.clone(), raw: None, provider: None },
            Message::Tool {
                results: vec![ToolResult {
                    call_id: "c1".into(),
                    name: "desktop_screenshot".into(),
                    parts: vec![Part::Image { media_type: "image/png".into(), data: "AAA".into() }],
                    is_error: false,
                }],
            },
        ];
        let j = messages_json("sys", &msgs);
        assert_eq!(j[1]["tool_calls"][0]["function"]["name"], "run_command");
        assert_eq!(j[2]["role"], "tool");
        assert_eq!(j[3]["role"], "user", "image follows as a user message");
        let _ = ToolCall { id: String::new(), name: String::new(), args: json!({}) };
    }
}

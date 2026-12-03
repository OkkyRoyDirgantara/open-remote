//! Running one command on a host without a terminal (snippets, installing
//! a key).

use anyhow::Result;
use or_vault::Grant;
use russh::ChannelMsg;

use crate::log::ConnLog;
use crate::ssh::{self, Context};

/// Keeps at most this much of a command's output.
const MAX_OUTPUT: usize = 1 << 20;

#[derive(Debug, Clone, Default)]
pub struct ExecResult {
    pub output: String,
    pub exit_code: Option<u32>,
    pub truncated: bool,
}

pub async fn run(grant: &Grant, ctx: &Context, command: &str, log: &ConnLog) -> Result<ExecResult> {
    let conn = ssh::connect(grant, ctx, log).await?;
    let mut ch = conn.handle.channel_open_session().await?;
    ch.exec(true, command.as_bytes()).await?;
    let mut out = Vec::new();
    let mut res = ExecResult::default();
    while let Some(msg) = ch.wait().await {
        match msg {
            ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                if out.len() < MAX_OUTPUT {
                    out.extend_from_slice(&data[..data.len().min(MAX_OUTPUT - out.len())]);
                } else {
                    res.truncated = true;
                }
            }
            ChannelMsg::ExitStatus { exit_status } => res.exit_code = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    conn.close().await;
    res.output = String::from_utf8_lossy(&out).trim_end().to_string();
    Ok(res)
}

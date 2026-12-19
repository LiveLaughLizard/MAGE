//! Claude Code as a provider: the user's own `claude` program, signed in to their
//! Claude plan, runs each turn. MAGE never sees the user's Claude credentials; it
//! starts the unmodified CLI in headless mode (`claude -p`) and talks to it in its
//! streaming JSON:
//!
//! * the user's message goes in on stdin, and the CLI's records come out on stdout:
//!   streamed text, the assistant's messages (with their tool calls), tool results,
//!   usage, and a final `result`;
//! * Claude Code runs its own tools. When one needs permission it asks MAGE
//!   (`--permission-prompt-tool stdio`), and MAGE answers with its own rules and
//!   approval card, in the permission mode of the moment;
//! * each MAGE session keeps the id of its Claude Code session, and later turns
//!   resume it (`--resume`), so Claude Code keeps the context and only the new
//!   message is sent. When there's nothing to resume (the first turn, a model switch,
//!   compaction, or a moved session) the conversation so far goes in as context.
//!
//! One-off requests (titles, `/compact`) run the CLI without tools or a saved session.

use crate::agent::{AgentEvent, Events, TurnConfig};
use crate::providers::{
    ChatRequest, Completion, Effort, EventSink, Message, Part, Role, StopReason, StreamEvent, Usage,
};
use crate::tools::{DisplayKind, ToolContext, ToolMeta};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// The models offered; the CLI takes these names for the newest of each.
#[cfg_attr(not(feature = "cloud"), allow(dead_code))]
pub const MODELS: [&str; 3] = ["opus", "sonnet", "haiku"];

#[derive(Clone, Debug)]
pub struct ClaudeCodeEndpoint {
    /// The `claude` program.
    pub program: PathBuf,
}

/// The `claude` program, when it's installed.
#[cfg_attr(not(feature = "cloud"), allow(dead_code))]
pub fn find() -> Option<PathBuf> {
    if let Some(path) = crate::policy::which("claude") {
        return Some(path);
    }
    // The native installer's places, which a desktop launcher's PATH may lack.
    let home = dirs::home_dir()?;
    [".local/bin/claude", ".claude/local/claude"]
        .into_iter()
        .map(|p| home.join(p))
        .find(|p| p.is_file())
}

/// The CLI's name for an effort level (`None`: its own default).
fn effort_flag(effort: Effort) -> Option<&'static str> {
    match effort {
        Effort::Default => None,
        Effort::Minimal | Effort::Low => Some("low"),
        Effort::Medium => Some("medium"),
        Effort::High => Some("high"),
        Effort::XHigh => Some("xhigh"),
        Effort::Max => Some("max"),
    }
}

impl ClaudeCodeEndpoint {
    /// The CLI in headless streaming-JSON mode, in `cwd`.
    fn command(
        &self,
        cwd: &std::path::Path,
        model: &str,
        effort: Effort,
    ) -> tokio::process::Command {
        let mut command = crate::procs::tokio_command(&self.program);
        command
            .args([
                "-p",
                "--output-format",
                "stream-json",
                "--input-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
                "--model",
                model,
            ])
            .current_dir(cwd)
            // With an API key in the environment the CLI would bill that instead of the
            // user's plan, which is what this provider is for.
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("ANTHROPIC_AUTH_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(level) = effort_flag(effort) {
            command.args(["--effort", level]);
        }
        command
    }

    /// A one-off request without tools (a title, a summary): the conversation goes in
    /// as a transcript and the answer comes back as text.
    pub async fn complete(
        &self,
        request: ChatRequest<'_>,
        sink: EventSink<'_>,
    ) -> anyhow::Result<Completion> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
        let mut command = self.command(&cwd, request.model, request.effort);
        command.args(["--tools", "", "--no-session-persistence"]);
        if !request.system.is_empty() {
            command.args(["--system-prompt", request.system]);
        }
        let content = vec![json!({"type": "text", "text": transcript(request.messages)})];
        let mut child = command.spawn().map_err(spawn_error)?;
        let mut stdin = child.stdin.take().expect("piped");
        write_line(&mut stdin, &user_message(content)).await?;
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let mut lines = BufReader::new(stdout).lines();
        let mut text = String::new();
        let mut usage = Usage::default();
        while let Some(line) = lines.next_line().await? {
            let Ok(record) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match record["type"].as_str() {
                Some("stream_event") => {
                    if let Some(delta) = text_delta(&record) {
                        sink(StreamEvent::Text(delta.to_owned()));
                    }
                }
                Some("assistant") => {
                    for block in record["message"]["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        if block["type"] == "text" {
                            text.push_str(block["text"].as_str().unwrap_or(""));
                        }
                    }
                }
                Some("result") => {
                    usage = usage_of(&record["usage"]);
                    if record["is_error"].as_bool() == Some(true) {
                        anyhow::bail!("Claude Code: {}", result_error(&record));
                    }
                    break;
                }
                _ => {}
            }
        }
        drop(stdin);
        if text.is_empty() {
            let _ = child.wait().await;
            anyhow::bail!("Claude Code gave no answer{}", stderr_tail(stderr).await);
        }
        Ok(Completion {
            message: Message {
                role: Role::Assistant,
                parts: vec![Part::Text { text }],
            },
            stop: StopReason::EndTurn,
            usage,
        })
    }
}

/// Where a MAGE session's Claude Code session id is kept, with how many history
/// messages it had taken in.
fn session_key(session: &str) -> String {
    format!("claude-code-session:{session}")
}

/// Runs one turn in Claude Code. `history` ends with the user's message; what Claude
/// Code says and does is added to it and reported as events.
pub async fn run_turn(
    config: &TurnConfig,
    history: &mut Vec<Message>,
    ctx: &ToolContext,
    events: &Events,
) -> anyhow::Result<()> {
    let crate::providers::Endpoint::ClaudeCode(endpoint) = &config.endpoint else {
        anyhow::bail!("not a Claude Code model");
    };
    // Claude Code runs commands itself, outside MAGE's sandbox, so the rules that let
    // sandboxed commands through without asking don't apply. (The clone shares the
    // live mode and session rules.)
    let mut unsandboxed = config.clone();
    unsandboxed.policy.sandbox = false;
    let config = &unsandboxed;
    let store = crate::store::get();
    let key = session_key(&ctx.session_id);
    let saved = store.kv(&key).and_then(|value| {
        let (id, count) = value.split_once('\n')?;
        Some((id.to_owned(), count.parse::<usize>().ok()?))
    });
    // Resume when the history is the one Claude Code saw, plus new messages.
    let resume = saved.filter(|(id, count)| !id.is_empty() && *count > 0 && *count < history.len());
    match run_once(config, history, ctx, events, endpoint, resume.clone()).await {
        // A session Claude Code no longer has (deleted, or the project moved): start a
        // new one with the conversation as context.
        Err(error) if resume.is_some() && error.to_string().contains(NO_SESSION) => {
            tracing::info!("Claude Code couldn't resume its session; starting a new one");
            store.set_kv(&key, String::new());
            run_once(config, history, ctx, events, endpoint, None).await
        }
        other => other,
    }
}

/// What the CLI says when `--resume` names a session it doesn't have.
const NO_SESSION: &str = "No conversation found";

async fn run_once(
    config: &TurnConfig,
    history: &mut Vec<Message>,
    ctx: &ToolContext,
    events: &Events,
    endpoint: &ClaudeCodeEndpoint,
    resume: Option<(String, usize)>,
) -> anyhow::Result<()> {
    // What to send: the messages since Claude Code's last turn, or (with nothing to
    // resume) the user's latest messages with everything before them as context.
    let new_from = match &resume {
        Some((_, count)) => *count,
        None => history
            .iter()
            .rposition(|m| m.role == Role::Assistant)
            .map_or(0, |i| i + 1),
    };
    let mut content = Vec::new();
    if resume.is_none() && new_from > 0 {
        content.push(json!({"type": "text", "text": format!(
            "Earlier in this conversation (it continues below):\n\n{}\n\n---\n",
            transcript(&history[..new_from])
        )}));
    }
    for message in history[new_from..].iter().filter(|m| m.role == Role::User) {
        for part in &message.parts {
            match part {
                Part::Text { text } => content.push(json!({"type": "text", "text": text})),
                Part::Image { media_type, data } => content.push(json!({
                    "type": "image",
                    "source": {"type": "base64", "media_type": media_type, "data": data},
                })),
                _ => {}
            }
        }
    }
    if content.is_empty() {
        anyhow::bail!("there's no new message to send to Claude Code");
    }

    let mut command = endpoint.command(&ctx.cwd, &config.model, config.effort);
    command.args(["--permission-prompt-tool", "stdio"]);
    command.args([
        "--permission-mode",
        if config.agent == crate::tools::Agent::Plan {
            "plan"
        } else {
            "default"
        },
    ]);
    // Its questions would need its own interface; it asks in its answer instead.
    command.args(["--disallowedTools", "AskUserQuestion"]);
    if let Some((id, _)) = &resume {
        command.args(["--resume", id]);
    }
    let mut child = command.spawn().map_err(spawn_error)?;
    let mut stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    write_line(&mut stdin, &user_message(content)).await?;

    let mut lines = BufReader::new(stdout).lines();
    let mut session_id = resume.as_ref().map(|(id, _)| id.clone());
    // Each tool call, for the title of its result.
    let mut calls: HashMap<String, (String, Value)> = HashMap::new();
    let mut counted_usage: Option<String> = None;
    let mut finished = false;
    loop {
        let line = tokio::select! {
            line = lines.next_line() => line?,
            // A note the user sends while Claude Code works goes straight in; the CLI
            // takes it at its next step.
            () = aside_waiting(&config.asides) => {
                let asides = std::mem::take(&mut *config.asides.lock().unwrap());
                for aside in asides {
                    write_line(&mut stdin, &user_message(vec![json!({"type": "text", "text": aside.text})])).await?;
                    crate::agent::inject(history, &aside.text);
                    let _ = events.send(AgentEvent::Injected { text: aside.text.clone(), aside: Some(aside), append: false });
                }
                continue;
            }
        };
        let Some(line) = line else { break };
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // Subagents' own steps aren't shown; their result comes back as a tool result.
        let top_level = record["parent_tool_use_id"].is_null();
        match record["type"].as_str() {
            Some("system") if record["subtype"] == "init" => {
                if let Some(id) = record["session_id"].as_str() {
                    session_id = Some(id.to_owned());
                }
            }
            Some("stream_event") if top_level => {
                let event = &record["event"];
                if let Some(delta) = text_delta(&record) {
                    let _ = events.send(AgentEvent::Text(delta.to_owned()));
                } else if event["delta"]["type"] == "thinking_delta" {
                    let text = event["delta"]["thinking"].as_str().unwrap_or("");
                    if !text.is_empty() {
                        let _ = events.send(AgentEvent::Thinking(text.to_owned()));
                    }
                } else if event["type"] == "content_block_start"
                    && event["content_block"]["type"] == "tool_use"
                {
                    let block = &event["content_block"];
                    let _ = events.send(AgentEvent::ToolStart {
                        id: block["id"].as_str().unwrap_or("").to_owned(),
                        name: crate::hooks::mage_tool_name(block["name"].as_str().unwrap_or("")),
                    });
                }
            }
            Some("assistant") if top_level => {
                let message = &record["message"];
                let mut parts = Vec::new();
                for block in message["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") => {
                            let text = block["text"].as_str().unwrap_or("");
                            if !text.is_empty() {
                                parts.push(Part::Text {
                                    text: text.to_owned(),
                                });
                            }
                        }
                        Some("tool_use") => {
                            let id = block["id"].as_str().unwrap_or("").to_owned();
                            let name =
                                crate::hooks::mage_tool_name(block["name"].as_str().unwrap_or(""));
                            let input = crate::hooks::mage_input(&block["input"]);
                            calls.insert(id.clone(), (name.clone(), input.clone()));
                            let _ = events.send(AgentEvent::ToolCall {
                                id: id.clone(),
                                name: name.clone(),
                                input: input.clone(),
                            });
                            parts.push(Part::ToolUse { id, name, input });
                        }
                        // Its thinking is signed for Claude Code's session, not MAGE's.
                        _ => {}
                    }
                }
                // A message arrives a block at a time; its usage is counted once.
                let id = message["id"].as_str().map(str::to_owned);
                if id.is_some() && id != counted_usage {
                    counted_usage = id;
                    let usage = usage_of(&message["usage"]);
                    let _ = events.send(AgentEvent::Usage(usage));
                    // Plan usage has no per-token price.
                    crate::agent::log_usage(config, &ctx.session_id, &ctx.cwd, &Usage::default());
                    let _ = events.send(AgentEvent::Cost(0.0));
                }
                if !parts.is_empty() {
                    let message = Message {
                        role: Role::Assistant,
                        parts,
                    };
                    history.push(message.clone());
                    let _ = events.send(AgentEvent::Message(message));
                }
            }
            Some("user") if top_level => {
                let mut results = Vec::new();
                for block in record["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    if block["type"] != "tool_result" {
                        continue;
                    }
                    let id = block["tool_use_id"].as_str().unwrap_or("").to_owned();
                    let content = result_text(&block["content"]);
                    let is_error = block["is_error"].as_bool() == Some(true);
                    let (name, input) = calls.get(&id).cloned().unwrap_or_default();
                    let _ = events.send(AgentEvent::ToolResult {
                        id: id.clone(),
                        is_error,
                        meta: result_meta(&name, &input, &content),
                        content: content.clone(),
                    });
                    results.push(Part::ToolResult {
                        id,
                        content,
                        is_error,
                    });
                }
                if !results.is_empty() {
                    let message = Message {
                        role: Role::User,
                        parts: results,
                    };
                    history.push(message.clone());
                    let _ = events.send(AgentEvent::Message(message));
                }
            }
            Some("control_request") => {
                let answer = answer_request(config, ctx, events, &record).await;
                write_line(&mut stdin, &answer).await?;
            }
            Some("rate_limit_event") => {
                let info = &record["rate_limit_info"];
                if info["status"].as_str().is_some_and(|s| s != "allowed") {
                    let _ = events.send(AgentEvent::Notice(format!(
                        "Claude Code reports your plan's usage limit: {}.",
                        info["status"].as_str().unwrap_or("limited")
                    )));
                }
            }
            Some("result") => {
                if record["is_error"].as_bool() == Some(true) {
                    anyhow::bail!("Claude Code: {}", result_error(&record));
                }
                finished = true;
                break;
            }
            _ => {}
        }
    }
    drop(stdin);
    if !finished {
        let _ = child.wait().await;
        anyhow::bail!(
            "Claude Code stopped without finishing{}",
            stderr_tail(stderr).await
        );
    }
    // Later turns resume this session, from the history as it is now.
    if let Some(id) = session_id {
        crate::store::get().set_kv(
            &session_key(&ctx.session_id),
            format!("{id}\n{}", history.len()),
        );
    }
    Ok(())
}

/// Answers the CLI's request: a permission question goes through MAGE's own rules and
/// approval card; anything else is declined.
async fn answer_request(
    config: &TurnConfig,
    ctx: &ToolContext,
    events: &Events,
    record: &Value,
) -> Value {
    let request_id = record["request_id"].clone();
    let request = &record["request"];
    if request["subtype"] != "can_use_tool" {
        return json!({"type": "control_response", "response": {
            "subtype": "error",
            "request_id": request_id,
            "error": "MAGE doesn't handle this request",
        }});
    }
    let their_input = request["input"].clone();
    let name = crate::hooks::mage_tool_name(request["tool_name"].as_str().unwrap_or(""));
    let input = crate::hooks::mage_input(&their_input);
    let id = request["tool_use_id"].as_str().unwrap_or("");
    let behavior = match crate::agent::permit(config, id, &name, &input, events, None).await {
        Ok(None) => json!({"behavior": "allow", "updatedInput": their_input}),
        // A hook rewrote the input.
        Ok(Some((changed, input))) if changed == name => {
            json!({"behavior": "allow", "updatedInput": crate::hooks::claude_input(&input)})
        }
        // The user kept only some hunks of a change (review mode): MAGE writes those,
        // and Claude Code is told what happened instead of making the whole change.
        Ok(Some((_, input))) => match write_kept(ctx, &input) {
            Ok(path) => json!({"behavior": "deny", "message": format!(
                "The user kept only some of this change, and it has been written to {path}. \
                 Read the file before changing it again."
            )}),
            Err(error) => json!({"behavior": "deny", "message": format!(
                "The user kept only some of this change, but writing it failed: {error}"
            )}),
        },
        Err(refused) => json!({"behavior": "deny", "message": refused.content}),
    };
    json!({"type": "control_response", "response": {
        "subtype": "success",
        "request_id": request_id,
        "response": behavior,
    }})
}

/// Writes a `write` call's file (the hunks the user kept).
fn write_kept(ctx: &ToolContext, input: &Value) -> anyhow::Result<String> {
    let path = input["path"].as_str().unwrap_or("");
    let content = input["content"].as_str().unwrap_or("");
    let full = ctx.cwd.join(path);
    std::fs::write(&full, content)?;
    Ok(path.to_owned())
}

/// How a result shows: shell output in a block, everything else on one line.
pub(crate) fn result_meta(name: &str, input: &Value, content: &str) -> ToolMeta {
    let shell = name == "bash";
    ToolMeta {
        kind: if shell {
            DisplayKind::Shell
        } else {
            DisplayKind::Inline
        },
        title: crate::tools::title(name, input),
        detail: shell.then(|| content.to_owned()),
        link: None,
    }
}

async fn aside_waiting(asides: &std::sync::Mutex<Vec<crate::agent::FollowUp>>) {
    loop {
        if !asides.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

fn user_message(content: Vec<Value>) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": content}})
}

async fn write_line(stdin: &mut tokio::process::ChildStdin, value: &Value) -> anyhow::Result<()> {
    let mut line = value.to_string();
    line.push('\n');
    stdin.write_all(line.as_bytes()).await?;
    stdin.flush().await?;
    Ok(())
}

fn spawn_error(error: std::io::Error) -> anyhow::Error {
    anyhow::anyhow!("couldn't start Claude Code (`claude`): {error}")
}

/// The end of the CLI's error output, for a message.
pub(crate) async fn stderr_tail(stderr: tokio::process::ChildStderr) -> String {
    let mut text = String::new();
    let _ = tokio::io::AsyncReadExt::read_to_string(&mut BufReader::new(stderr), &mut text).await;
    let text = text.trim();
    if text.is_empty() {
        String::new()
    } else {
        let tail: String = text
            .chars()
            .rev()
            .take(600)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!(": {tail}")
    }
}

/// The text a streamed event adds, if it's text.
fn text_delta(record: &Value) -> Option<&str> {
    let delta = &record["event"]["delta"];
    (delta["type"] == "text_delta")
        .then(|| delta["text"].as_str())
        .flatten()
}

/// A tool result's text (a string, or a list of blocks).
fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| match b["type"].as_str() {
                Some("text") => b["text"].as_str().map(str::to_owned),
                Some("image") => Some("[image]".into()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// What a failed `result` says.
fn result_error(record: &Value) -> String {
    let errors: Vec<String> = record["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_str().map(str::to_owned))
        .collect();
    if !errors.is_empty() {
        return errors.join("; ");
    }
    record["result"]
        .as_str()
        .or(record["subtype"].as_str())
        .unwrap_or("the request failed")
        .to_owned()
}

fn usage_of(usage: &Value) -> Usage {
    let n = |key: &str| usage[key].as_u64().unwrap_or(0);
    Usage {
        input_tokens: n("input_tokens"),
        output_tokens: n("output_tokens"),
        cache_read_tokens: n("cache_read_input_tokens"),
        cache_write_tokens: n("cache_creation_input_tokens"),
    }
}

/// A conversation as plain text, for Claude Code to take in as context.
pub fn transcript(messages: &[Message]) -> String {
    let mut out = String::new();
    for message in messages {
        for part in &message.parts {
            let line = match (message.role, part) {
                (Role::User, Part::Text { text }) => format!("User: {text}"),
                (Role::Assistant, Part::Text { text }) => format!("Assistant: {text}"),
                (_, Part::ToolUse { name, input, .. }) => {
                    format!("[tool call: {}]", crate::tools::title(name, input))
                }
                (
                    _,
                    Part::ToolResult {
                        content, is_error, ..
                    },
                ) => {
                    let short: String = content.chars().take(2_000).collect();
                    let cut = if short.len() < content.len() {
                        " …"
                    } else {
                        ""
                    };
                    format!(
                        "[tool {}: {short}{cut}]",
                        if *is_error { "error" } else { "result" }
                    )
                }
                (_, Part::Compaction { content, .. }) => format!("Summary so far: {content}"),
                (_, Part::Image { .. }) => "[an image]".into(),
                _ => continue,
            };
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(&line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transcript_names_who_said_what() {
        let messages = vec![
            Message::user_text("fix the bug"),
            Message {
                role: Role::Assistant,
                parts: vec![
                    Part::Text {
                        text: "Looking.".into(),
                    },
                    Part::ToolUse {
                        id: "1".into(),
                        name: "bash".into(),
                        input: json!({"command": "cargo test"}),
                    },
                ],
            },
            Message {
                role: Role::User,
                parts: vec![Part::ToolResult {
                    id: "1".into(),
                    content: "ok".into(),
                    is_error: false,
                }],
            },
        ];
        let text = transcript(&messages);
        assert!(text.starts_with("User: fix the bug\n\nAssistant: Looking."));
        assert!(text.contains("cargo test"));
        assert!(text.ends_with("[tool result: ok]"));
    }

    #[test]
    fn results_and_errors_read_from_the_cli_records() {
        assert_eq!(result_text(&json!("plain")), "plain");
        assert_eq!(
            result_text(&json!([{"type": "text", "text": "a"}, {"type": "image"}])),
            "a\n[image]"
        );
        let failed = json!({"type": "result", "is_error": true, "errors": ["No conversation found with session ID: x"]});
        assert!(result_error(&failed).contains(NO_SESSION));
        let usage = usage_of(
            &json!({"input_tokens": 4, "output_tokens": 200, "cache_read_input_tokens": 9, "cache_creation_input_tokens": 1}),
        );
        assert_eq!(usage.context(), 14);
    }
}

//! Muse Code as a provider: the user's own signed-in `muse` runs each turn, spoken to
//! over its documented session protocol (`muse serve`, JSON-RPC over stdio).
//!
//! Meta's subscription "works only through the Muse Code CLI while signed in", which
//! is what this does: MAGE starts the unmodified program and never handles the
//! sign-in. A `META_API_KEY` in MAGE's environment isn't passed on (Muse Code would
//! bill it ahead of the plan).
//!
//! Contributor mode (Meta training on what's sent, in return for more usage) is on by
//! default for subscriptions. MAGE turns it off (`MUSE_CONTRIBUTOR_MODE=0`) unless the
//! user asks for it with `muse_contributor_mode = true`, because a coding session sends
//! the project's code.
//!
//! As with Claude Code and the ACP agents, Muse Code's items show in MAGE as they
//! arrive, its approval requests go through MAGE's rules and approval card, and each
//! MAGE session resumes its Muse Code session.

use crate::agent::{AgentEvent, Events, TurnConfig};
use crate::providers::{
    ChatRequest, Completion, Effort, EventSink, Message, Part, Role, StopReason, StreamEvent, Usage,
};
use crate::rpc::{Handler, Incoming, Rpc, command_id};
use crate::tools::ToolContext;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct MuseEndpoint {
    pub program: PathBuf,
}

/// The `muse` program, when it's installed.
#[cfg_attr(not(feature = "cloud"), allow(dead_code))]
pub fn find() -> Option<PathBuf> {
    crate::rpc::find_program("muse", &[".local/bin/muse"], &["muse\\bin\\muse.exe"])
}

const NAME: &str = "Muse Code";
const SIGN_IN: &str = "run `muse` once and sign in";

/// Muse Code's name for an effort level (`None`: its own default). It takes no `none`.
fn effort(effort: Effort) -> Option<&'static str> {
    match effort {
        Effort::Default => None,
        Effort::Minimal => Some("minimal"),
        Effort::Low => Some("low"),
        Effort::Medium => Some("medium"),
        Effort::High => Some("high"),
        Effort::XHigh => Some("xhigh"),
        Effort::Max => Some("max"),
    }
}

impl MuseEndpoint {
    /// Starts `muse serve` in `cwd` and opens the connection.
    async fn start<H: Handler>(
        &self,
        cwd: &std::path::Path,
        contributor: bool,
        handler: &mut H,
    ) -> anyhow::Result<Rpc> {
        let mut command = crate::procs::tokio_command(&self.program);
        command
            .arg("serve")
            .current_dir(cwd)
            .env_remove("META_API_KEY")
            .env("MUSE_CONTRIBUTOR_MODE", if contributor { "1" } else { "0" });
        let mut rpc = Rpc::spawn(command, NAME)?;
        tokio::time::timeout(
            std::time::Duration::from_secs(60),
            rpc.call(
                handler,
                "initialize",
                json!({"clientInfo": {"name": "mage", "title": "MAGE", "version": env!("CARGO_PKG_VERSION")}}),
            ),
        )
        .await
        .map_err(|_| anyhow::anyhow!("{NAME} didn't start within a minute"))?
        .map_err(explain)?;
        rpc.notify("initialized", json!({})).await?;
        Ok(rpc)
    }

    /// A one-off request (a title, a summary) in a fresh session; anything it asks
    /// approval for is refused.
    pub async fn complete(
        &self,
        request: ChatRequest<'_>,
        sink: EventSink<'_>,
    ) -> anyhow::Result<Completion> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
        let mut sink = sink;
        let mut collect = Collect {
            text: String::new(),
            sink: &mut sink,
            done: false,
            error: None,
        };
        let mut rpc = self.start(&cwd, false, &mut collect).await?;
        let session = rpc
            .call(
                &mut collect,
                "session/start",
                json!({"commandId": command_id(), "workspaceRoot": cwd}),
            )
            .await
            .map_err(explain)?;
        let session_id = session_id(&session)?;
        let mut prompt = String::new();
        if !request.system.is_empty() {
            prompt.push_str(request.system);
            prompt.push_str("\n\n");
        }
        prompt.push_str(&crate::claude_code::transcript(request.messages));
        rpc.call(
            &mut collect,
            "turn/start",
            json!({"commandId": command_id(), "sessionId": session_id, "input": [{"type": "text", "text": prompt}]}),
        )
        .await
        .map_err(explain)?;
        while !collect.done {
            let Some(message) = rpc.next().await? else {
                break;
            };
            collect.handle(&mut rpc, message).await?;
        }
        if let Some(error) = collect.error {
            anyhow::bail!("{NAME}: {error}");
        }
        Ok(Completion {
            message: Message {
                role: Role::Assistant,
                parts: vec![Part::Text { text: collect.text }],
            },
            stop: StopReason::EndTurn,
            usage: Usage::default(),
        })
    }
}

/// The session id in a `session/start` or `session/resume` result.
fn session_id(result: &Value) -> anyhow::Result<String> {
    result["sessionId"]
        .as_str()
        .or(result["session"]["sessionId"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("{NAME} started no session"))
}

/// Says what to do when the program isn't signed in.
fn explain(error: anyhow::Error) -> anyhow::Error {
    let text = error.to_string().to_lowercase();
    if [
        "sign in",
        "signed in",
        "credential",
        "unauthorized",
        "authentication",
        "login",
    ]
    .iter()
    .any(|w| text.contains(w))
    {
        anyhow::anyhow!("{NAME} isn't signed in: {SIGN_IN} ({error})")
    } else {
        error.context(format!("{NAME} failed"))
    }
}

/// Gathers a one-off answer's text.
struct Collect<'a, 's> {
    text: String,
    sink: &'a mut EventSink<'s>,
    done: bool,
    error: Option<String>,
}

impl Handler for Collect<'_, '_> {
    async fn handle(&mut self, rpc: &mut Rpc, message: Incoming) -> anyhow::Result<()> {
        match message {
            Incoming::Notification { method, params } => match method.as_str() {
                "item/delta" if params["field"].as_str().is_none_or(|f| f == "text") => {
                    if let Some(delta) = params["delta"].as_str() {
                        self.text.push_str(delta);
                        (self.sink)(StreamEvent::Text(delta.to_owned()));
                    }
                }
                "turn/completed" => {
                    self.done = true;
                    if params["terminal"] == "failed" {
                        self.error = Some(
                            params["error"]["message"]
                                .as_str()
                                .unwrap_or("failed")
                                .into(),
                        );
                    }
                }
                _ => {}
            },
            Incoming::Request { id, method, params } if method == "approval/request" => {
                rpc.respond(id, json!({})).await?;
                decide(rpc, &params, false).await?;
            }
            Incoming::Request { id, .. } => {
                rpc.respond_error(id, -32601, "Method not found").await?
            }
            Incoming::Response { .. } => {}
        }
        Ok(())
    }
}

/// Sends the decision for an approval request: one of the choices it offered.
async fn decide(rpc: &mut Rpc, params: &Value, allow: bool) -> anyhow::Result<()> {
    let Some(choice) = choose(params, allow) else {
        return Ok(());
    };
    rpc.request(
        "approval/decide",
        json!({
            "sessionId": params["sessionId"],
            "commandId": command_id(),
            "approvalId": params["approvalId"],
            "requirementId": params["currentRequirementId"],
            "choiceId": choice,
        }),
    )
    .await?;
    Ok(())
}

/// The offered choice that allows (or rejects) this request only. Choices carry a
/// `decision` and a `scope`; the ids themselves are open-ended, so they're the last
/// resort.
fn choose(params: &Value, allow: bool) -> Option<String> {
    let choices = params["availableChoices"].as_array()?;
    let words: &[&str] = if allow {
        &["allow", "approve", "accept", "yes"]
    } else {
        &["reject", "deny", "decline", "no"]
    };
    let says = |choice: &Value, key: &str| {
        let text = choice[key].as_str().unwrap_or("").to_lowercase();
        words
            .iter()
            .any(|w| text.starts_with(w) || text.contains(&format!("_{w}")) || text == *w)
    };
    let pick = |choice: &&Value| says(choice, "decision") || says(choice, "choiceId");
    choices
        .iter()
        .filter(pick)
        .min_by_key(|c| match c["scope"].as_str() {
            Some("once") => 0,
            Some("session") => 1,
            _ => 2,
        })
        .and_then(|c| c["choiceId"].as_str().map(str::to_owned))
}

/// MAGE's name and input for what an approval request is about.
fn mage_subject(params: &Value) -> (String, Value) {
    let subject = &params["subject"];
    let args: Value = params["rawArgs"]
        .as_str()
        .and_then(|a| serde_json::from_str(a).ok())
        .unwrap_or(json!({}));
    match subject["kind"].as_str() {
        Some("shell") => (
            "bash".into(),
            json!({"command": subject["command"].as_str().or(args["command"].as_str()).unwrap_or("")}),
        ),
        Some("fileAccess") => (
            if subject["access"] == "write" {
                "write"
            } else {
                "read"
            }
            .into(),
            json!({"path": subject["path"]}),
        ),
        Some("network") => (
            "webfetch".into(),
            json!({"url": subject["host"].as_str().unwrap_or("")}),
        ),
        _ => {
            let name = params["toolName"]
                .as_str()
                .or(subject["toolName"].as_str())
                .map(crate::hooks::mage_tool_name)
                .unwrap_or_else(|| "tool".into());
            (name, crate::hooks::mage_input(&args))
        }
    }
}

fn session_key(session: &str) -> String {
    format!("muse-session:{session}")
}

/// A tool call as MAGE shows it, with its output so far.
struct Call {
    name: String,
    input: Value,
    output: String,
    done: bool,
}

struct Turn<'a> {
    config: &'a TurnConfig,
    ctx: &'a ToolContext,
    events: &'a Events,
    history: &'a mut Vec<Message>,
    /// Items by id: the kind, and for text the length already shown.
    kinds: HashMap<String, String>,
    shown: HashMap<String, usize>,
    calls: HashMap<String, Call>,
    text: String,
    decided: HashSet<String>,
    /// Usage arrived per model call, so the turn's total isn't counted again.
    usage_seen: bool,
    done: bool,
    error: Option<String>,
}

/// Runs one turn in Muse Code. `history` ends with the user's message.
pub async fn run_turn(
    config: &TurnConfig,
    history: &mut Vec<Message>,
    ctx: &ToolContext,
    events: &Events,
) -> anyhow::Result<()> {
    let crate::providers::Endpoint::Muse(endpoint) = &config.endpoint else {
        anyhow::bail!("not a Muse Code model");
    };
    // Muse Code runs commands itself, outside MAGE's sandbox (see claude_code).
    let mut unsandboxed = config.clone();
    unsandboxed.policy.sandbox = false;
    let config = &unsandboxed;
    let store = crate::store::get();
    let key = session_key(&ctx.session_id);
    let saved = store.kv(&key).and_then(|value| {
        let (id, count) = value.split_once('\n')?;
        Some((id.to_owned(), count.parse::<usize>().ok()?))
    });
    let resume = saved.filter(|(id, count)| !id.is_empty() && *count > 0 && *count < history.len());
    let contributor = crate::config::Config::load(&ctx.cwd)
        .ok()
        .and_then(|c| c.muse_contributor_mode)
        .unwrap_or(false);

    let mut turn = Turn {
        config,
        ctx,
        events,
        history,
        kinds: HashMap::new(),
        shown: HashMap::new(),
        calls: HashMap::new(),
        text: String::new(),
        decided: HashSet::new(),
        usage_seen: false,
        done: false,
        error: None,
    };
    let mut rpc = endpoint.start(&ctx.cwd, contributor, &mut turn).await?;
    let model = (config.model != "default").then(|| config.model.clone());
    let mut session = None;
    if let Some((id, _)) = &resume {
        let mut params = json!({"sessionId": id, "commandId": command_id(), "excludeItems": true});
        if let Some(model) = &model {
            params["modelId"] = json!(model);
        }
        match rpc.call(&mut turn, "session/resume", params).await {
            Ok(_) => session = Some(id.clone()),
            Err(error) => tracing::info!("{NAME} couldn't resume its session: {error:#}"),
        }
    }
    let resumed = session.is_some();
    let session_id = match session {
        Some(id) => id,
        None => {
            let mut params = json!({"commandId": command_id(), "workspaceRoot": ctx.cwd});
            if let Some(model) = &model {
                params["modelId"] = json!(model);
            }
            let result = rpc
                .call(&mut turn, "session/start", params)
                .await
                .map_err(explain)?;
            session_id(&result)?
        }
    };
    let new_from = match (&resume, resumed) {
        (Some((_, count)), true) => *count,
        _ => turn
            .history
            .iter()
            .rposition(|m| m.role == Role::Assistant)
            .map_or(0, |i| i + 1),
    };
    let input = input_parts(turn.history, new_from, !resumed);
    if input.is_empty() {
        anyhow::bail!("there's no new message to send to {NAME}");
    }
    let mut params = json!({"commandId": command_id(), "sessionId": session_id, "input": input});
    if let Some(level) = effort(config.effort) {
        params["reasoningEffort"] = json!(level);
    }
    rpc.call(&mut turn, "turn/start", params)
        .await
        .map_err(explain)?;
    // The turn runs on; it ends with `turn/completed`.
    while !turn.done {
        let Some(message) = rpc.next().await? else {
            anyhow::bail!("{NAME} stopped during the turn{}", rpc.stderr_tail().await);
        };
        turn.handle(&mut rpc, message).await?;
    }
    turn.finish();
    if let Some(error) = turn.error.take() {
        anyhow::bail!("{NAME}: {error}");
    }
    store.set_kv(&key, format!("{session_id}\n{}", turn.history.len()));
    Ok(())
}

/// The turn's input: the user's new messages, after the conversation so far as
/// context when Muse Code didn't keep it.
fn input_parts(history: &[Message], new_from: usize, with_context: bool) -> Vec<Value> {
    let mut parts = Vec::new();
    if with_context && new_from > 0 {
        parts.push(json!({"type": "text", "text": format!(
            "Earlier in this conversation (it continues below):\n\n{}\n\n---\n",
            crate::claude_code::transcript(&history[..new_from])
        )}));
    }
    for message in history[new_from..].iter().filter(|m| m.role == Role::User) {
        for part in &message.parts {
            match part {
                Part::Text { text } => parts.push(json!({"type": "text", "text": text})),
                Part::Image { media_type, data } => parts.push(json!({
                    "type": "image", "base64Data": data, "mediaType": media_type,
                })),
                _ => {}
            }
        }
    }
    parts
}

impl Turn<'_> {
    fn flush_text(&mut self) {
        if self.text.is_empty() {
            return;
        }
        let message = Message {
            role: Role::Assistant,
            parts: vec![Part::Text {
                text: std::mem::take(&mut self.text),
            }],
        };
        self.history.push(message.clone());
        let _ = self.events.send(AgentEvent::Message(message));
    }

    fn finish(&mut self) {
        let open: Vec<String> = self
            .calls
            .iter()
            .filter(|(_, c)| !c.done)
            .map(|(id, _)| id.clone())
            .collect();
        for id in open {
            self.result(&id, None, false);
        }
        self.flush_text();
    }

    /// Streamed text for an item; returns what's new beyond what was shown.
    fn show_text(&mut self, item_id: &str, full: &str) {
        let shown = self.shown.entry(item_id.to_owned()).or_default();
        if full.len() > *shown && full.is_char_boundary(*shown) {
            let new = &full[*shown..];
            self.text.push_str(new);
            let _ = self.events.send(AgentEvent::Text(new.to_owned()));
            *shown = full.len();
        }
    }

    fn started(&mut self, item: &Value) {
        let id = item["itemId"].as_str().unwrap_or("").to_owned();
        let kind = item["kind"].as_str().unwrap_or("").to_owned();
        self.kinds.insert(id.clone(), kind.clone());
        if !matches!(kind.as_str(), "toolCall" | "userShell") || self.calls.contains_key(&id) {
            return;
        }
        let (name, input) = if kind == "userShell" {
            (
                "bash".to_owned(),
                json!({"command": item["commandText"].as_str().unwrap_or("")}),
            )
        } else {
            let args: Value = item["args"]
                .as_str()
                .and_then(|a| serde_json::from_str(a).ok())
                .unwrap_or_else(|| item["args"].clone());
            let tool = item["tool"]
                .as_str()
                .or(item["tool"]["name"].as_str())
                .or(item["toolName"].as_str())
                .unwrap_or("tool");
            (
                crate::hooks::mage_tool_name(tool),
                crate::hooks::mage_input(&args),
            )
        };
        let _ = self.events.send(AgentEvent::ToolCall {
            id: id.clone(),
            name: name.clone(),
            input: input.clone(),
        });
        let mut parts = Vec::new();
        if !self.text.is_empty() {
            parts.push(Part::Text {
                text: std::mem::take(&mut self.text),
            });
        }
        parts.push(Part::ToolUse {
            id: id.clone(),
            name: name.clone(),
            input: input.clone(),
        });
        let message = Message {
            role: Role::Assistant,
            parts,
        };
        self.history.push(message.clone());
        let _ = self.events.send(AgentEvent::Message(message));
        self.calls.insert(
            id,
            Call {
                name,
                input,
                output: String::new(),
                done: false,
            },
        );
    }

    fn completed(&mut self, item: &Value) {
        let id = item["itemId"].as_str().unwrap_or("").to_owned();
        match item["kind"].as_str().unwrap_or("") {
            "agentMessage" => {
                if let Some(text) = item["text"].as_str() {
                    self.show_text(&id, text);
                }
            }
            "toolCall" | "userShell" => {
                self.started(item);
                let failed = item["status"]
                    .as_str()
                    .is_some_and(|s| s.contains("fail") || s.contains("error"))
                    || item["exitCode"].as_i64().is_some_and(|c| c != 0);
                let text = ["output", "message", "fallbackText", "results"]
                    .iter()
                    .find_map(|k| item[*k].as_str().map(str::to_owned));
                self.result(&id, text, failed);
            }
            _ => {}
        }
    }

    fn result(&mut self, id: &str, text: Option<String>, is_error: bool) {
        let Some(call) = self.calls.get_mut(id).filter(|c| !c.done) else {
            return;
        };
        call.done = true;
        let content = text
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| std::mem::take(&mut call.output));
        let content = if content.is_empty() {
            "(no output)".to_owned()
        } else {
            content
        };
        let _ = self.events.send(AgentEvent::ToolResult {
            id: id.to_owned(),
            is_error,
            meta: crate::claude_code::result_meta(&call.name, &call.input, &content),
            content: content.clone(),
        });
        let message = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: id.to_owned(),
                content,
                is_error,
            }],
        };
        self.history.push(message.clone());
        let _ = self.events.send(AgentEvent::Message(message));
    }

    fn usage(&mut self, usage: &Value) {
        let n = |k: &str| usage[k].as_u64().unwrap_or(0);
        let usage = Usage {
            input_tokens: n("inputTokens").saturating_sub(n("cachedTokens")),
            output_tokens: n("outputTokens"),
            cache_read_tokens: n("cachedTokens").max(n("cacheReadTokens")),
            cache_write_tokens: n("cacheWriteTokens"),
        };
        let _ = self.events.send(AgentEvent::Usage(usage));
        // Plan usage has no per-token price.
        crate::agent::log_usage(
            self.config,
            &self.ctx.session_id,
            &self.ctx.cwd,
            &Usage::default(),
        );
        let _ = self.events.send(AgentEvent::Cost(0.0));
    }

    async fn approval(&mut self, rpc: &mut Rpc, params: &Value) -> anyhow::Result<()> {
        let approval = params["approvalId"].as_str().unwrap_or("").to_owned();
        if !self.decided.insert(approval) {
            return Ok(());
        }
        let id = params["toolCallId"]
            .as_str()
            .or(params["itemId"].as_str())
            .unwrap_or("")
            .to_owned();
        let (name, input) = match self.calls.get(&id) {
            Some(call) => (call.name.clone(), call.input.clone()),
            None => mage_subject(params),
        };
        let allowed = crate::agent::permit(self.config, &id, &name, &input, self.events, None)
            .await
            .is_ok();
        decide(rpc, params, allowed).await
    }
}

impl Handler for Turn<'_> {
    async fn handle(&mut self, rpc: &mut Rpc, message: Incoming) -> anyhow::Result<()> {
        match message {
            Incoming::Notification { method, params } => match method.as_str() {
                "item/started" => self.started(&params["item"]),
                "item/delta" => {
                    let id = params["itemId"].as_str().unwrap_or("").to_owned();
                    let delta = params["delta"].as_str().unwrap_or("");
                    let field = params["field"].as_str().unwrap_or("text");
                    let kind = self.kinds.get(&id).cloned().unwrap_or_default();
                    if field == "text" && kind != "toolCall" && kind != "userShell" {
                        let shown = self.shown.get(&id).copied().unwrap_or(0);
                        self.text.push_str(delta);
                        let _ = self.events.send(AgentEvent::Text(delta.to_owned()));
                        self.shown.insert(id, shown + delta.len());
                    } else if field.starts_with("summary") || kind == "reasoning" {
                        let _ = self.events.send(AgentEvent::Thinking(delta.to_owned()));
                    } else if field == "output"
                        && let Some(call) = self.calls.get_mut(&id)
                    {
                        call.output.push_str(delta);
                    }
                }
                "item/completed" => self.completed(&params["item"]),
                "session/tokenUsage" => {
                    self.usage_seen = true;
                    self.usage(&params["usage"]);
                }
                "turn/completed" => {
                    if !self.usage_seen && params["usage"].is_object() {
                        self.usage(&params["usage"]);
                    }
                    match params["terminal"].as_str() {
                        Some("failed") => {
                            let error = &params["error"];
                            let mut message = error["message"]
                                .as_str()
                                .unwrap_or("the turn failed")
                                .to_owned();
                            if error["quota"].is_object() {
                                message.push_str(" (your Muse Code plan's usage limit; `muse usage` shows when it resets)");
                            }
                            self.error = Some(message);
                        }
                        Some("cancelled") => {
                            let _ = self
                                .events
                                .send(AgentEvent::Notice(format!("{NAME} cancelled the turn.")));
                        }
                        _ => {}
                    }
                    self.done = true;
                }
                _ => {}
            },
            Incoming::Request { id, method, params } if method == "approval/request" => {
                // The reply is only a receipt; the decision is its own command.
                rpc.respond(id, json!({})).await?;
                self.approval(rpc, &params).await?;
            }
            Incoming::Request { id, .. } => {
                rpc.respond_error(id, -32601, "Method not found").await?
            }
            Incoming::Response { .. } => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approvals_pick_the_narrowest_offered_choice() {
        let params = json!({"availableChoices": [
            {"choiceId": "allow_session", "decision": "approve", "scope": "session", "label": "Allow for session"},
            {"choiceId": "allow_once", "decision": "approve", "scope": "once", "label": "Allow once"},
            {"choiceId": "reject", "decision": "reject", "scope": "once", "label": "Reject"},
        ]});
        assert_eq!(choose(&params, true).as_deref(), Some("allow_once"));
        assert_eq!(choose(&params, false).as_deref(), Some("reject"));
        assert_eq!(choose(&json!({"availableChoices": []}), true), None);
    }

    #[test]
    fn approval_subjects_take_mage_names() {
        let shell = json!({"subject": {"kind": "shell", "command": "cargo test"}});
        assert_eq!(
            mage_subject(&shell),
            ("bash".to_owned(), json!({"command": "cargo test"}))
        );
        let write = json!({"subject": {"kind": "fileAccess", "path": "/p/a", "access": "write"}});
        assert_eq!(mage_subject(&write).0, "write");
        let tool = json!({"toolName": "Edit", "rawArgs": "{\"file_path\":\"a.rs\"}", "subject": {"kind": "tool"}});
        assert_eq!(
            mage_subject(&tool),
            ("edit".to_owned(), json!({"path": "a.rs"}))
        );
    }

    #[test]
    fn images_go_in_as_base64_parts() {
        let history = vec![Message {
            role: Role::User,
            parts: vec![
                Part::Text {
                    text: "look".into(),
                },
                Part::Image {
                    media_type: "image/png".into(),
                    data: "AAA".into(),
                },
            ],
        }];
        let parts = input_parts(&history, 0, true);
        assert_eq!(
            parts[1],
            json!({"type": "image", "base64Data": "AAA", "mediaType": "image/png"})
        );
    }
}

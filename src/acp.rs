//! Coding CLIs that speak ACP (the Agent Client Protocol) as providers: the user's own
//! signed-in Antigravity CLI (`agy acp`) or Grok Build (`grok agent stdio`) runs each
//! turn with its own tools, and MAGE is the ACP client around it.
//!
//! * MAGE starts the unmodified program and never handles its sign-in: the program
//!   uses the credentials it saved when the user signed in to it.
//! * Its messages, reasoning and tool calls show in MAGE as they arrive.
//! * When it asks permission (`session/request_permission`), MAGE answers with its own
//!   rules and approval card, in the permission mode of the moment.
//! * Each MAGE session keeps the program's session id and resumes it, so a turn sends
//!   only the new message; with nothing to resume, the conversation so far goes in
//!   once as context.
//!
//! Both vendors' terms allow this: Antigravity's list "wrapping it with a third-party
//! user interface (e.g., via agent client protocol)" and "using the Antigravity CLI in
//! headless mode" as supported, and Grok Build documents its ACP server for "IDE or
//! tool integration".

use crate::agent::{AgentEvent, Events, TurnConfig};
use crate::providers::{
    ChatRequest, Completion, Effort, EventSink, Message, Part, Role, StopReason, StreamEvent, Usage,
};
use crate::rpc::{Handler, Incoming, Rpc};
use crate::tools::ToolContext;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;

/// Which program, and how it's started.
#[derive(Clone, Debug)]
pub struct AcpEndpoint {
    /// The provider id (`antigravity`, `grok-build`), for the session record.
    pub id: &'static str,
    /// The product's name, for messages.
    pub name: &'static str,
    pub program: PathBuf,
    pub args: &'static [&'static str],
    /// The `authenticate` method to use when the program offers it (Grok Build's
    /// `cached_token`: the sign-in it saved).
    pub auth_method: Option<&'static str>,
    /// API keys not passed on, so the program uses the user's plan.
    pub drop_env: &'static [&'static str],
    /// How the user signs in to the program, for the "not signed in" message.
    pub sign_in_hint: &'static str,
}

/// The ACP agents MAGE knows, by provider id.
#[cfg_attr(not(feature = "cloud"), allow(dead_code))]
pub fn known(id: &str) -> Option<AcpEndpoint> {
    let (name, program, args, auth_method, drop_env, sign_in_hint) = match id {
        "antigravity" => (
            "Antigravity",
            crate::rpc::find_program("agy", &[".local/bin/agy"], &["agy\\bin\\agy.exe"])?,
            &["acp"][..],
            None,
            &["GEMINI_API_KEY", "GOOGLE_API_KEY"][..],
            "run `agy` once and sign in with Google",
        ),
        "grok-build" => (
            "Grok Build",
            crate::rpc::find_program("grok", &[".grok/bin/grok", ".local/bin/grok"], &[])?,
            &["--no-auto-update", "agent", "stdio"][..],
            Some("cached_token"),
            &["XAI_API_KEY"][..],
            "run `grok login`",
        ),
        _ => return None,
    };
    Some(AcpEndpoint {
        id: if id == "antigravity" {
            "antigravity"
        } else {
            "grok-build"
        },
        name,
        program,
        args,
        auth_method,
        drop_env,
        sign_in_hint,
    })
}

/// The install pages, for when the program isn't there.
#[cfg_attr(not(feature = "cloud"), allow(dead_code))]
pub fn install_hint(id: &str) -> &'static str {
    match id {
        "antigravity" => {
            "install the Antigravity CLI (https://antigravity.google/docs/getting-started) and sign in with `agy`"
        }
        _ => {
            "install Grok Build (https://docs.grok.com/build/overview) and sign in with `grok login`"
        }
    }
}

/// An open connection, initialized (and authenticated where needed).
struct Agent {
    rpc: Rpc,
    capabilities: Value,
}

impl AcpEndpoint {
    async fn start<H: Handler>(
        &self,
        cwd: &std::path::Path,
        handler: &mut H,
    ) -> anyhow::Result<Agent> {
        let mut command = crate::procs::tokio_command(&self.program);
        command.args(self.args).current_dir(cwd);
        for name in self.drop_env {
            command.env_remove(name);
        }
        let mut rpc = Rpc::spawn(command, self.name)?;
        let init = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            rpc.call(
                handler,
                "initialize",
                json!({
                    "protocolVersion": 1,
                    // No file system or terminal: the program uses its own.
                    "clientCapabilities": {},
                    "clientInfo": {"name": "mage", "title": "MAGE", "version": env!("CARGO_PKG_VERSION")},
                }),
            ),
        )
        .await
        .map_err(|_| anyhow::anyhow!("{} didn't start within a minute", self.name))??;
        if let Some(method) = self.auth_method {
            let offered = init["authMethods"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|m| m["id"] == method);
            if !offered {
                anyhow::bail!("{} isn't signed in: {}", self.name, self.sign_in_hint);
            }
            rpc.call(
                handler,
                "authenticate",
                json!({"methodId": method, "_meta": {"headless": true}}),
            )
            .await
            .map_err(|e| self.explain(e))?;
        }
        Ok(Agent {
            rpc,
            capabilities: init["agentCapabilities"].clone(),
        })
    }

    /// Turns "Authentication required" into what to do about it.
    fn explain(&self, error: anyhow::Error) -> anyhow::Error {
        let auth = error
            .downcast_ref::<crate::rpc::RpcError>()
            .is_some_and(|e| e.code == -32000)
            || error
                .to_string()
                .to_lowercase()
                .contains("authentication required");
        if auth {
            anyhow::anyhow!("{} isn't signed in: {}", self.name, self.sign_in_hint)
        } else {
            error.context(format!("{} failed", self.name))
        }
    }

    /// A one-off request (a title, a summary): a fresh session given the
    /// conversation as text; anything it asks permission for is refused.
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
        };
        let mut agent = self.start(&cwd, &mut collect).await?;
        let session = agent
            .rpc
            .call(
                &mut collect,
                "session/new",
                json!({"cwd": cwd, "mcpServers": []}),
            )
            .await
            .map_err(|e| self.explain(e))?;
        let session_id = session["sessionId"].clone();
        let mut prompt = String::new();
        if !request.system.is_empty() {
            prompt.push_str(request.system);
            prompt.push_str("\n\n");
        }
        prompt.push_str(&crate::claude_code::transcript(request.messages));
        agent
            .rpc
            .call(
                &mut collect,
                "session/prompt",
                json!({"sessionId": session_id, "prompt": [{"type": "text", "text": prompt}]}),
            )
            .await
            .map_err(|e| self.explain(e))?;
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

/// Gathers a one-off answer's text.
struct Collect<'a, 's> {
    text: String,
    sink: &'a mut EventSink<'s>,
}

impl Handler for Collect<'_, '_> {
    async fn handle(&mut self, rpc: &mut Rpc, message: Incoming) -> anyhow::Result<()> {
        match message {
            Incoming::Notification { method, params } if method == "session/update" => {
                let update = &params["update"];
                if update["sessionUpdate"] == "agent_message_chunk"
                    && let Some(text) = update["content"]["text"].as_str()
                {
                    self.text.push_str(text);
                    (self.sink)(StreamEvent::Text(text.to_owned()));
                }
            }
            Incoming::Request { id, method, params } => {
                if method == "session/request_permission" {
                    rpc.respond(id, reject(&params)).await?;
                } else {
                    rpc.respond_error(id, -32601, "Method not found").await?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Where a MAGE session's ACP session id is kept, with how many history messages it
/// had taken in.
fn session_key(provider: &str, session: &str) -> String {
    format!("{provider}-session:{session}")
}

/// A tool call as MAGE shows it.
struct Call {
    name: String,
    input: Value,
    done: bool,
}

/// One turn's state: what arrives becomes events and history.
struct Turn<'a> {
    config: &'a TurnConfig,
    ctx: &'a ToolContext,
    events: &'a Events,
    history: &'a mut Vec<Message>,
    calls: HashMap<String, Call>,
    text: String,
    /// While `session/load` replays the old conversation: nothing to show.
    replaying: bool,
}

/// Runs one turn in the ACP agent. `history` ends with the user's message.
pub async fn run_turn(
    config: &TurnConfig,
    history: &mut Vec<Message>,
    ctx: &ToolContext,
    events: &Events,
) -> anyhow::Result<()> {
    let crate::providers::Endpoint::Acp(endpoint) = &config.endpoint else {
        anyhow::bail!("not an ACP model");
    };
    // The program runs commands itself, outside MAGE's sandbox (see claude_code).
    let mut unsandboxed = config.clone();
    unsandboxed.policy.sandbox = false;
    let config = &unsandboxed;
    let store = crate::store::get();
    let key = session_key(endpoint.id, &ctx.session_id);
    let saved = store.kv(&key).and_then(|value| {
        let (id, count) = value.split_once('\n')?;
        Some((id.to_owned(), count.parse::<usize>().ok()?))
    });
    let resume = saved.filter(|(id, count)| !id.is_empty() && *count > 0 && *count < history.len());

    let mut turn = Turn {
        config,
        ctx,
        events,
        history,
        calls: HashMap::new(),
        text: String::new(),
        replaying: false,
    };
    let mut agent = endpoint.start(&ctx.cwd, &mut turn).await?;
    let params = json!({"cwd": ctx.cwd, "mcpServers": []});
    // Resume the session when the program can; otherwise start one.
    let mut session = None;
    if let Some((id, _)) = &resume {
        let caps = &agent.capabilities;
        let method = if caps["sessionCapabilities"]["resume"].is_object()
            || caps["sessionCapabilities"]["resume"] == true
        {
            Some("session/resume")
        } else if caps["loadSession"] == true {
            Some("session/load")
        } else {
            None
        };
        if let Some(method) = method {
            let mut load = params.clone();
            load["sessionId"] = json!(id);
            turn.replaying = true;
            let result = agent.rpc.call(&mut turn, method, load).await;
            turn.replaying = false;
            match result {
                Ok(result) => session = Some((id.clone(), result)),
                Err(error) => {
                    tracing::info!("{} couldn't resume its session: {error:#}", endpoint.name)
                }
            }
        }
    }
    let resumed = session.is_some();
    let (session_id, setup) = match session {
        Some(found) => found,
        None => {
            let result = agent
                .rpc
                .call(&mut turn, "session/new", params)
                .await
                .map_err(|e| endpoint.explain(e))?;
            let id = result["sessionId"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("{} started no session", endpoint.name))?
                .to_owned();
            (id, result)
        }
    };
    choose_settings(&mut agent.rpc, &mut turn, &session_id, &setup, config).await;

    let new_from = match (&resume, resumed) {
        (Some((_, count)), true) => *count,
        _ => turn
            .history
            .iter()
            .rposition(|m| m.role == Role::Assistant)
            .map_or(0, |i| i + 1),
    };
    let images = agent.capabilities["promptCapabilities"]["image"] == true;
    let prompt = prompt_blocks(turn.history, new_from, !resumed, images);
    if prompt.is_empty() {
        anyhow::bail!("there's no new message to send to {}", endpoint.name);
    }
    let result = agent
        .rpc
        .call(
            &mut turn,
            "session/prompt",
            json!({"sessionId": session_id, "prompt": prompt}),
        )
        .await
        .map_err(|e| endpoint.explain(e))?;
    turn.finish();
    match result["stopReason"].as_str() {
        Some("refusal") => {
            let _ = events.send(AgentEvent::Notice(format!(
                "{} declined to go on.",
                endpoint.name
            )));
        }
        Some("max_tokens") | Some("max_turn_requests") => {
            let _ = events.send(AgentEvent::Notice(format!(
                "{} stopped at its own limit for one turn.",
                endpoint.name
            )));
        }
        _ => {}
    }
    store.set_kv(&key, format!("{session_id}\n{}", turn.history.len()));
    Ok(())
}

/// The model, reasoning level and (for the Plan agent) mode, where the session
/// offers them. A choice the program doesn't take is reported, not fatal.
async fn choose_settings(
    rpc: &mut Rpc,
    turn: &mut Turn<'_>,
    session_id: &str,
    setup: &Value,
    config: &TurnConfig,
) {
    let options: Vec<Value> = setup["configOptions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let find = |words: &[&str]| {
        options.iter().find(|o| {
            let label = format!(
                "{} {} {}",
                o["id"].as_str().unwrap_or(""),
                o["name"].as_str().unwrap_or(""),
                o["category"].as_str().unwrap_or("")
            )
            .to_lowercase();
            words.iter().any(|w| label.contains(w))
        })
    };
    let mut wanted: Vec<(&Value, String)> = Vec::new();
    if config.model != "default"
        && let Some(option) = find(&["model"])
    {
        wanted.push((option, config.model.clone()));
    }
    if config.effort != Effort::Default
        && let Some(option) = find(&["thought", "thinking", "effort", "reasoning"])
    {
        let level = match config.effort {
            Effort::Minimal | Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "extra",
            _ => "max",
        };
        wanted.push((option, level.to_owned()));
    }
    for (option, value) in wanted {
        // The option's own value whose id or name matches, else the value as given.
        let choice = option["options"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| {
                [&c["value"], &c["id"], &c["name"]]
                    .iter()
                    .filter_map(|v| v.as_str())
                    .any(|v| v.eq_ignore_ascii_case(&value) || v.to_lowercase().starts_with(&value))
            })
            .and_then(|c| c["value"].as_str().or(c["id"].as_str()))
            .unwrap_or(&value)
            .to_owned();
        let result = rpc
            .call(
                turn,
                "session/set_config_option",
                json!({"sessionId": session_id, "configId": option["id"], "value": choice}),
            )
            .await;
        if let Err(error) = result {
            let _ = turn.events.send(AgentEvent::Notice(format!(
                "{} didn't take {value} ({error}); it uses its own setting.",
                rpc.name
            )));
        }
    }
    if config.model != "default" && find(&["model"]).is_none() {
        let _ = turn.events.send(AgentEvent::Notice(format!(
            "{} doesn't let MAGE pick its model; it uses the one set in it.",
            rpc.name
        )));
    }
    if config.agent == crate::tools::Agent::Plan
        && let Some(mode) = setup["modes"]["availableModes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["id"].as_str().is_some_and(|id| id.contains("plan")))
    {
        let _ = rpc
            .call(
                turn,
                "session/set_mode",
                json!({"sessionId": session_id, "modeId": mode["id"]}),
            )
            .await;
    }
}

/// The prompt: the user's new messages, after the conversation so far as context when
/// the program didn't keep it.
fn prompt_blocks(
    history: &[Message],
    new_from: usize,
    with_context: bool,
    images: bool,
) -> Vec<Value> {
    let mut blocks = Vec::new();
    if with_context && new_from > 0 {
        blocks.push(json!({"type": "text", "text": format!(
            "Earlier in this conversation (it continues below):\n\n{}\n\n---\n",
            crate::claude_code::transcript(&history[..new_from])
        )}));
    }
    for message in history[new_from..].iter().filter(|m| m.role == Role::User) {
        for part in &message.parts {
            match part {
                Part::Text { text } => blocks.push(json!({"type": "text", "text": text})),
                Part::Image { media_type, data } if images => blocks.push(json!({
                    "type": "image", "mimeType": media_type, "data": data,
                })),
                Part::Image { .. } => blocks.push(json!({
                    "type": "text",
                    "text": "[An image was attached, but this program can't take images.]",
                })),
                _ => {}
            }
        }
    }
    blocks
}

/// MAGE's name and input for an ACP tool call, so its rules and display apply.
fn mage_tool(update: &Value) -> (String, Value) {
    let raw = crate::hooks::mage_input(&update["rawInput"]);
    let text = |keys: &[&str]| {
        keys.iter().find_map(|k| match &raw[*k] {
            Value::String(s) => Some(s.clone()),
            Value::Array(parts) => Some(
                parts
                    .iter()
                    .filter_map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        })
    };
    let title = update["title"].as_str().unwrap_or("").to_owned();
    let path = text(&["path", "filePath", "file", "target"])
        .or_else(|| update["locations"][0]["path"].as_str().map(str::to_owned));
    match update["kind"].as_str().unwrap_or("other") {
        "execute" => (
            "bash".into(),
            json!({"command": text(&["command", "cmd", "commandLine"]).unwrap_or(title)}),
        ),
        "read" => ("read".into(), json!({"path": path.unwrap_or(title)})),
        "edit" | "delete" | "move" => ("edit".into(), json!({"path": path.unwrap_or(title)})),
        "search" => (
            "grep".into(),
            json!({"pattern": text(&["pattern", "query", "regex"]).unwrap_or(title)}),
        ),
        "fetch" => (
            "webfetch".into(),
            json!({"url": text(&["url", "uri"]).unwrap_or(title)}),
        ),
        _ => {
            let name = update["name"]
                .as_str()
                .map(crate::hooks::mage_tool_name)
                .unwrap_or_else(|| "tool".into());
            let mut input = if raw.is_object() { raw } else { json!({}) };
            if input.as_object().is_some_and(|o| o.is_empty()) {
                input["description"] = json!(title);
            }
            (name, input)
        }
    }
}

/// A tool call's result text.
fn result_text(update: &Value) -> String {
    let mut out = Vec::new();
    for block in update["content"].as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("content") => {
                if let Some(text) = block["content"]["text"].as_str() {
                    out.push(text.to_owned());
                }
            }
            Some("diff") => out.push(format!(
                "Changed {}",
                block["path"].as_str().unwrap_or("a file")
            )),
            Some("terminal") => out.push("(ran in a terminal)".into()),
            _ => {}
        }
    }
    if out.is_empty() {
        match &update["rawOutput"] {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        }
    } else {
        out.join("\n")
    }
}

/// The answer that refuses a permission request.
fn reject(params: &Value) -> Value {
    match pick_option(params, &["reject_once", "reject_always"]) {
        Some(option) => json!({"outcome": {"outcome": "selected", "optionId": option}}),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}

fn pick_option(params: &Value, kinds: &[&str]) -> Option<Value> {
    let options = params["options"].as_array()?;
    kinds.iter().find_map(|kind| {
        options
            .iter()
            .find(|o| o["kind"] == *kind)
            .map(|o| o["optionId"].clone())
    })
}

impl Turn<'_> {
    /// Text so far becomes an assistant message.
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

    fn result(&mut self, id: &str, content: String, is_error: bool) {
        let Some(call) = self.calls.get_mut(id).filter(|c| !c.done) else {
            return;
        };
        call.done = true;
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

    /// The end of the turn: calls without a result get one (the history must pair
    /// them), and the last text is kept.
    fn finish(&mut self) {
        let open: Vec<String> = self
            .calls
            .iter()
            .filter(|(_, c)| !c.done)
            .map(|(id, _)| id.clone())
            .collect();
        for id in open {
            self.result(&id, "(no result reported)".into(), false);
        }
        self.flush_text();
    }

    fn update(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(text) = update["content"]["text"].as_str() {
                    self.text.push_str(text);
                    let _ = self.events.send(AgentEvent::Text(text.to_owned()));
                }
            }
            Some("agent_thought_chunk") => {
                if let Some(text) = update["content"]["text"].as_str() {
                    let _ = self.events.send(AgentEvent::Thinking(text.to_owned()));
                }
            }
            Some("tool_call") => {
                let id = update["toolCallId"].as_str().unwrap_or("").to_owned();
                if id.is_empty() || self.calls.contains_key(&id) {
                    return self.tool_update(update);
                }
                let (name, input) = mage_tool(update);
                let _ = self.events.send(AgentEvent::ToolCall {
                    id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                });
                // The text before a call and the call make one assistant message.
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
                        done: false,
                    },
                );
                self.tool_update(update);
            }
            Some("tool_call_update") => self.tool_update(update),
            Some("usage_update") => {
                let usage = Usage {
                    input_tokens: update["used"].as_u64().unwrap_or(0),
                    ..Default::default()
                };
                let _ = self.events.send(AgentEvent::Usage(usage));
                crate::agent::log_usage(
                    self.config,
                    &self.ctx.session_id,
                    &self.ctx.cwd,
                    &Usage::default(),
                );
                let _ = self.events.send(AgentEvent::Cost(0.0));
            }
            _ => {}
        }
    }

    fn tool_update(&mut self, update: &Value) {
        let id = update["toolCallId"].as_str().unwrap_or("").to_owned();
        match update["status"].as_str() {
            Some("completed") => self.result(&id, result_text(update), false),
            Some("failed") => self.result(&id, result_text(update), true),
            _ => {}
        }
    }

    /// Answers a permission request with MAGE's rules and approval card.
    async fn permission(&mut self, params: &Value) -> Value {
        let id = params["toolCall"]["toolCallId"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let (name, input) = match self.calls.get(&id) {
            Some(call) => (call.name.clone(), call.input.clone()),
            None => mage_tool(&params["toolCall"]),
        };
        match crate::agent::permit(self.config, &id, &name, &input, self.events, None).await {
            Ok(_) => match pick_option(params, &["allow_once", "allow_always"]) {
                Some(option) => json!({"outcome": {"outcome": "selected", "optionId": option}}),
                None => json!({"outcome": {"outcome": "cancelled"}}),
            },
            Err(_) => reject(params),
        }
    }
}

impl Handler for Turn<'_> {
    async fn handle(&mut self, rpc: &mut Rpc, message: Incoming) -> anyhow::Result<()> {
        match message {
            Incoming::Notification { method, params } if method == "session/update" => {
                if !self.replaying {
                    self.update(&params["update"]);
                }
            }
            Incoming::Request { id, method, params } if method == "session/request_permission" => {
                let answer = self.permission(&params).await;
                rpc.respond(id, answer).await?;
            }
            // No file system, terminal or other client methods were offered.
            Incoming::Request { id, .. } => {
                rpc.respond_error(id, -32601, "Method not found").await?
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acp_tool_calls_take_mage_names() {
        let (name, input) = mage_tool(
            &json!({"kind": "execute", "title": "Run tests", "rawInput": {"command": ["cargo", "test"]}}),
        );
        assert_eq!(
            (name.as_str(), input["command"].as_str()),
            ("bash", Some("cargo test"))
        );
        let (name, input) = mage_tool(
            &json!({"kind": "edit", "title": "Edit", "locations": [{"path": "/p/a.rs"}]}),
        );
        assert_eq!(
            (name.as_str(), input["path"].as_str()),
            ("edit", Some("/p/a.rs"))
        );
        let (name, input) = mage_tool(&json!({"kind": "read", "rawInput": {"file_path": "b.rs"}}));
        assert_eq!(
            (name.as_str(), input["path"].as_str()),
            ("read", Some("b.rs"))
        );
    }

    #[test]
    fn permission_answers_pick_the_offered_option() {
        let params = json!({"options": [
            {"optionId": "yes", "kind": "allow_once"},
            {"optionId": "no", "kind": "reject_once"},
        ]});
        assert_eq!(reject(&params)["outcome"]["optionId"], "no");
        assert_eq!(pick_option(&params, &["allow_once"]), Some(json!("yes")));
        assert_eq!(
            reject(&json!({"options": []}))["outcome"]["outcome"],
            "cancelled"
        );
    }

    #[test]
    fn results_read_text_and_diffs() {
        let update = json!({"content": [
            {"type": "content", "content": {"type": "text", "text": "ok"}},
            {"type": "diff", "path": "a.rs", "newText": "x"},
        ]});
        assert_eq!(result_text(&update), "ok\nChanged a.rs");
        assert_eq!(
            result_text(&json!({"rawOutput": {"exit": 0}})),
            "{\"exit\":0}"
        );
    }
}

//! In-process API for hosts that supply their own event loop and interface.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use serde_json::Value;
use tokio::sync::{mpsc, watch};

#[cfg(feature = "assist")]
pub use crate::assist::{
    action::{Action, ValidatedBatch, schema as assist_schema},
    commands::parse as parse_assist_command,
};
pub use crate::host::HostTool;
pub use crate::providers::Usage;
use crate::providers::{Endpoint, Message, anthropic, openai};
#[cfg(feature = "voice")]
pub use crate::voice::{Settings as VoiceSettings, Speaking, record, spoken, wait_for_wake_word};
use crate::{agent, host::HostTools, policy, tools};

tokio::task_local! {
    static EMBEDDED: ();
}

/// Keep desktop debug dumps and the process-wide provider cache out of host requests.
pub(crate) fn embedded() -> bool {
    EMBEDDED.try_with(|_| ()).is_ok()
}

/// Local audio adapters never fall back to the desktop OpenAI account.
#[cfg(feature = "voice")]
pub async fn transcribe(settings: &VoiceSettings, wav: &std::path::Path) -> Result<String> {
    ensure!(
        matches!(settings.listener(), "whisper" | "moonshine"),
        "Select a local listener."
    );
    crate::voice::transcribe(settings, &Default::default(), wav).await
}

#[cfg(feature = "voice")]
pub async fn speak(settings: &VoiceSettings, text: &str) -> Result<Option<Speaking>> {
    ensure!(
        matches!(
            settings.speaker(),
            "kokoro" | "piper" | "espeak" | "say" | "off"
        ),
        "Select a local speaker."
    );
    crate::voice::speak(settings, &Default::default(), text).await
}

/// Choose a wire protocol explicitly. The host supplies the URL and credentials.
pub enum Provider {
    OpenAiCompatible,
    Anthropic,
}

/// Read-only workspace tools. No built-in tools are enabled by default.
#[derive(Clone, Copy)]
pub enum WorkspaceTool {
    Read,
    List,
    Glob,
    Grep,
}

/// A reusable, immutable engine. Clones share the connection pool and host callbacks.
#[derive(Clone)]
pub struct Mage(Arc<Engine>);

struct Engine {
    cwd: PathBuf,
    endpoint: Endpoint,
    model: String,
    system: String,
    http: reqwest::Client,
    tools: Arc<HostTools>,
    allow: Vec<String>,
    max_steps: u32,
}

pub struct MageBuilder {
    cwd: Option<PathBuf>,
    provider: Provider,
    url: String,
    key: Option<String>,
    model: String,
    system: String,
    tools: Vec<HostTool>,
    allow: Vec<String>,
    max_steps: u32,
}

impl Mage {
    pub fn builder() -> MageBuilder {
        MageBuilder {
            cwd: None,
            provider: Provider::OpenAiCompatible,
            url: String::new(),
            key: None,
            model: String::new(),
            system: "You are a helpful assistant.".into(),
            tools: vec![],
            allow: vec![],
            max_steps: 32,
        }
    }

    /// Sessions are independent and in memory. The host owns persistence.
    pub fn new_session(&self) -> Session {
        Session {
            engine: self.0.clone(),
            history: Vec::new(),
        }
    }

    /// Restore a snapshot from trusted host storage, not from a model or user.
    pub fn restore_session(&self, snapshot: &[u8]) -> Result<Session> {
        let mut session = self.new_session();
        session.history = serde_json::from_slice(snapshot)?;
        Ok(session)
    }
}

impl MageBuilder {
    pub fn workspace(mut self, path: impl Into<PathBuf>) -> Self {
        self.cwd = Some(path.into());
        self
    }

    pub fn provider(mut self, provider: Provider) -> Self {
        self.provider = provider;
        self
    }

    /// Include the API version, e.g. `http://127.0.0.1:8080/v1`.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.url = url.into();
        self
    }

    pub fn api_key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    pub fn system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system = prompt.into();
        self
    }

    pub fn max_steps(mut self, steps: u32) -> Self {
        self.max_steps = steps;
        self
    }

    pub fn register_tool(mut self, tool: HostTool) -> Self {
        self.tools.push(tool);
        self
    }

    pub fn workspace_tool(mut self, tool: WorkspaceTool) -> Self {
        let name = match tool {
            WorkspaceTool::Read => "read",
            WorkspaceTool::List => "list",
            WorkspaceTool::Glob => "glob",
            WorkspaceTool::Grep => "grep",
        };
        self.allow.push(name.into());
        self
    }

    pub fn build(self) -> Result<Mage> {
        let cwd = self
            .cwd
            .ok_or_else(|| anyhow::anyhow!("Set a workspace."))?
            .canonicalize()?;
        ensure!(cwd.is_dir(), "The workspace must be a directory.");
        ensure!(!self.model.trim().is_empty(), "Set a model.");
        ensure!(self.max_steps > 0, "The step limit must be positive.");
        let url = reqwest::Url::parse(&self.url)?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Use an HTTP(S) base URL without credentials, query or fragment."
        );
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        ensure!(
            local || cfg!(feature = "cloud"),
            "Enable cloud for remote providers."
        );
        ensure!(
            local || url.scheme() == "https",
            "Remote providers require HTTPS."
        );
        let base_url = url.to_string();
        let endpoint = match self.provider {
            Provider::OpenAiCompatible => Endpoint::OpenAi(openai::OpenAiEndpoint {
                base_url,
                auth: self.key.map_or(openai::Auth::None, openai::Auth::Bearer),
                reasoning: openai::ReasoningParam::None,
                policy: Default::default(),
                headers: vec![],
                query: vec![],
                responses: Some(false),
                replay_reasoning: None,
                extra_body: vec![],
                max_output_tokens: None,
            }),
            Provider::Anthropic => Endpoint::Anthropic(anthropic::AnthropicEndpoint {
                platform: anthropic::Platform::Direct { base_url },
                auth: self
                    .key
                    .map_or(anthropic::Auth::None, anthropic::Auth::ApiKey),
                headers: vec![],
                policy: Default::default(),
            }),
        };
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .build()?;
        Ok(Mage(Arc::new(Engine {
            cwd,
            endpoint,
            model: self.model,
            system: self.system,
            http,
            tools: Arc::new(HostTools::new(self.tools)?),
            allow: self.allow,
            max_steps: self.max_steps,
        })))
    }
}

impl Engine {
    fn config(
        &self,
        approvals: mpsc::UnboundedSender<agent::ApprovalRequest>,
    ) -> agent::TurnConfig {
        let mode = policy::Mode::Normal;
        agent::TurnConfig {
            helper: None,
            model_ref: self.model.clone(),
            endpoint: self.endpoint.clone(),
            model: self.model.clone(),
            system: self.system.clone(),
            hooks: crate::hooks::Hooks::new(&Default::default(), &self.cwd, ""),
            caps: Default::default(),
            budget: crate::providers::budget::InputBudget::new(),
            effort: Default::default(),
            agent: tools::Agent::Build,
            max_tokens: 8192,
            max_steps: Some(self.max_steps),
            policy: policy::Policy::new(&Default::default(), &self.cwd, mode, false),
            session_rules: Default::default(),
            asides: Default::default(),
            next_step: Default::default(),
            live_mode: Arc::new(std::sync::Mutex::new(mode)),
            approvals: Some(approvals),
            approval_timeout: Some(Duration::from_secs(120)),
            subagents: None,
            team_link: None,
            context_window: None,
            compact_at: 0.9,
            trim_at: 0.8,
            trim_keep: 4,
            server_compaction: false,
            clear_tool_results: false,
            server_web_search: false,
            context_tokens: 0,
            learning: None,
            titles: false,
            fallbacks: vec![],
            mixture: None,
        }
    }

    fn context(&self) -> tools::ToolContext {
        tools::ToolContext {
            host_tools: Some(self.tools.clone()),
            cwd: self.cwd.clone(),
            skills: Default::default(),
            skill_previews: false,
            todos: Default::default(),
            http: self.http.clone(),
            allow: Some(self.allow.clone()),
            mcp: crate::mcp::McpHub::new(Default::default(), self.http.clone()),
            mcp_on_demand: Some(false),
            sandbox: None,
            live_mode: None,
            loaded: Default::default(),
            checkpoint: Default::default(),
            lsp: false,
            lsp_wait: Duration::ZERO,
            session_id: String::new(),
            memory: false,
            review: false,
            format: Default::default(),
            browser: Default::default(),
            web: Default::default(),
            config: Default::default(),
            trim_output: false,
        }
    }
}

/// One conversation. A turn borrows it exclusively until the stream is dropped.
pub struct Session {
    engine: Arc<Engine>,
    history: Vec<Message>,
}

impl Session {
    /// The snapshot contains prompts, responses and tool results. Protect it like user data.
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&self.history)?)
    }

    /// Start a turn on the caller's Tokio runtime. Consume events through `Done`.
    pub fn send(&mut self, prompt: impl Into<String>) -> Result<Turn<'_>> {
        let runtime = tokio::runtime::Handle::try_current()?;
        let prompt = prompt.into();
        ensure!(!prompt.trim().is_empty(), "Send a non-empty prompt.");
        let (tx, events) = mpsc::unbounded_channel();
        let (approval_tx, approvals) = mpsc::unbounded_channel();
        let (cancel, stop) = watch::channel(false);
        let mut history = self.history.clone();
        history.push(Message::user_text(prompt));
        let task = runtime.spawn(EMBEDDED.scope(
            (),
            agent::run_turn(
                self.engine.config(approval_tx),
                history,
                self.engine.context(),
                tx,
                stop,
            ),
        ));
        Ok(Turn {
            session: self,
            events,
            approvals,
            cancel,
            task,
            done: false,
            failed: false,
        })
    }
}

/// A one-use decision. Dropping the request never grants permission.
pub struct Approval(agent::ApprovalRequest);

impl Approval {
    pub fn tool(&self) -> &str {
        &self.0.tool
    }

    pub fn input(&self) -> &Value {
        &self.0.input
    }

    pub fn respond(self, allow: bool) -> bool {
        let answer = if allow {
            policy::Answer::Once
        } else {
            policy::Answer::Deny(None)
        };
        self.0.respond.send(answer).is_ok()
    }
}

#[non_exhaustive]
pub enum Event {
    Text(String),
    Thinking(String),
    ToolStarted {
        id: String,
        name: String,
    },
    Approval(Approval),
    ToolResult {
        id: String,
        content: String,
        is_error: bool,
    },
    Usage(Usage),
    Notice(String),
    Error(String),
    Done {
        interrupted: bool,
    },
}

/// Dropping an unfinished turn stops its task and discards partial history.
/// External actions that already ran cannot be rolled back.
pub struct Turn<'a> {
    session: &'a mut Session,
    events: mpsc::UnboundedReceiver<agent::AgentEvent>,
    approvals: mpsc::UnboundedReceiver<agent::ApprovalRequest>,
    cancel: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Vec<Message>>,
    done: bool,
    failed: bool,
}

impl Turn<'_> {
    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }

    pub async fn recv(&mut self) -> Option<Event> {
        use agent::AgentEvent as A;
        while !self.done {
            let event = tokio::select! {
                biased;
                event = self.events.recv() => event,
                Some(request) = self.approvals.recv() => return Some(Event::Approval(Approval(request))),
            };
            return Some(match event {
                Some(A::Text(text)) => Event::Text(text),
                Some(A::Thinking(text)) => Event::Thinking(text),
                Some(A::ToolQueued { id, name, .. }) => Event::ToolStarted { id, name },
                Some(A::ToolResult {
                    id,
                    content,
                    is_error,
                    ..
                }) => Event::ToolResult {
                    id,
                    content,
                    is_error,
                },
                Some(A::Usage(usage)) => Event::Usage(usage),
                Some(A::Notice(text)) => Event::Notice(text),
                Some(A::Error(text)) => {
                    self.failed = true;
                    Event::Error(text)
                }
                Some(A::Done { interrupted, .. }) => {
                    self.done = true;
                    if !interrupted && !self.failed {
                        match (&mut self.task).await {
                            Ok(history) => self.session.history = history,
                            Err(error) => return Some(Event::Error(error.to_string())),
                        }
                    }
                    Event::Done { interrupted }
                }
                Some(_) => continue,
                None => {
                    self.done = true;
                    Event::Error("Agent stopped unexpectedly.".into())
                }
            });
        }
        None
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.cancel();
            self.task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn builder() -> MageBuilder {
        Mage::builder()
            .model("mock")
            .workspace(".")
            .base_url("http://127.0.0.1:8888/v1")
    }

    fn callback(name: &str) -> HostTool {
        HostTool::new(name, "For testing", json!({"type":"object"}), |_| async {
            Ok("ok".into())
        })
    }

    #[test]
    fn no_implicit_desktop_tools_or_duplicate_handlers() {
        let mage = builder().build().unwrap();
        assert!(tools::specs(tools::Agent::Build, &mage.0.context()).is_empty());
        let mage = builder()
            .workspace_tool(WorkspaceTool::Read)
            .register_tool(callback("zoom"))
            .build()
            .unwrap();
        let specs = tools::specs(tools::Agent::Build, &mage.0.context());
        assert_eq!(
            specs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["read", "zoom"]
        );
        for name in ["", "read", "bad name", "zoom"] {
            assert!(
                builder()
                    .register_tool(callback("zoom"))
                    .register_tool(callback(name))
                    .build()
                    .is_err()
            );
        }
    }

    #[test]
    fn reject_ambiguous_endpoints_and_plaintext_remote_credentials() {
        for url in [
            "http://localhost.evil.test",
            "file:///tmp",
            "https://token@host",
            "http://127.0.0.1/?key=secret",
        ] {
            assert!(builder().base_url(url).build().is_err());
        }
    }
}

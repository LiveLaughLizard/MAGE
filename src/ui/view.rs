//! The window's state: the session, the prompt, the running turn and dialogs.

use super::input::{InputEvent, TextInput};
use super::markdown::{self, Block};
use super::picker::{Picker, PickerEvent, PickerItem, PickerKind};
use super::providers::{ProvidersDialog, ProvidersEvent};
use super::*;
use crate::agent::{self, AgentEvent, FollowUp};
use crate::providers::{Effort, Registry, Role};
use crate::session::{Entry, ModelChoice, Session};
use crate::tools::{Agent, Todo};
use crate::workspace::{Selection, Workspace};
use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, Focusable, ScrollHandle, Subscription, Window,
};
use gpui::{ListAlignment, ListState};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

pub(super) struct Running {
    budget: crate::providers::budget::InputBudget,
    pub cancel: watch::Sender<bool>,
    pub started: Instant,
    /// When the model last sent anything; a long gap shows a "working" row.
    pub last_event: Instant,
    /// Keep the start time of each active tool when several run together.
    active_tools: Vec<(String, Instant)>,
    /// When the turn began compacting the conversation, while it does.
    pub compacting: Option<Instant>,
    /// Notes for the running turn (`/btw`, ctrl-enter), read before its next request.
    pub asides: Arc<Mutex<Vec<FollowUp>>>,
    pub next_step: agent::StepQueue,
    /// Only ordinary prompts with the same model and agent can join this turn.
    step_settings: Option<(ModelChoice, Agent)>,
    /// The running turn's permission mode: switching mode changes it at once.
    pub mode: Arc<Mutex<crate::policy::Mode>>,
}

impl Running {
    fn observe(&mut self, event: &AgentEvent) {
        self.last_event = Instant::now();
        self.compacting = matches!(event, AgentEvent::Compacting).then_some(self.last_event);
        match event {
            AgentEvent::ToolRunning { id } | AgentEvent::ToolCall { id, .. } => {
                self.active_tools.push((id.clone(), self.last_event));
            }
            AgentEvent::ToolFinished { id, .. }
            | AgentEvent::ToolResult { id, .. }
            | AgentEvent::Approval { id, .. } => {
                self.active_tools.retain(|(tool, _)| tool != id);
            }
            _ => {}
        }
    }

    pub(super) fn active_tool<'a>(&self, session: &'a Session) -> Option<(&str, &'a str, Instant)> {
        let (id, started) = self.active_tools.last()?;
        Some((id, &session.tool_meta(id)?.title, *started))
    }

    fn unread(&self) -> Vec<FollowUp> {
        let mut left = std::mem::take(&mut *self.asides.lock().unwrap());
        left.extend(self.next_step.take());
        left
    }
}

#[derive(Clone)]
pub(super) struct SlashItem {
    pub name: String,
    pub description: String,
    pub skill: bool,
    /// Shown in the popup: `/name` or `@server:uri`.
    pub label: String,
    /// The prompt's text after choosing it.
    pub insert: String,
}

/// The most tabs open at once; they shrink to fit the title bar up to this many.
pub(super) const MAX_TABS: usize = 15;

pub(super) const COMMANDS: &[(&str, &str, &[&str])] = &[
    ("new", "Start a new session", &["clear"]),
    (
        "connect",
        "Connect a provider: API keys, cloud sign-in, local servers",
        &["login", "auth", "providers"],
    ),
    (
        "sessions",
        "Switch to another session",
        &["resume", "continue"],
    ),
    ("models", "Switch model", &[]),
    (
        "effort",
        "Change reasoning effort",
        &["thinking", "variants"],
    ),
    ("agents", "Switch agent (build / plan)", &[]),
    ("skills", "Browse and run skills", &[]),
    ("init", "Create or update AGENTS.md for this project", &[]),
    ("reload", "Reload AGENTS.md, skills and config", &[]),
    ("copy", "Copy the last response", &[]),
    #[cfg(feature = "web-ui")]
    (
        "web",
        "The web UI: copy its link (it starts if it's off; Settings turns it off)",
        &["browser-ui", "serve"],
    ),
    (
        "kanban",
        "Open the kanban (autokan): boards, cards, Send To Agent",
        &["board", "tasks", "cards", "autokan"],
    ),
    #[cfg(feature = "voice")]
    (
        "voice",
        "The voice assistant: /voice on (say the wake word, then ask), /voice off",
        &["talk", "speak", "wake word", "microphone"],
    ),
    (
        "stats",
        "Usage over time: spending and tokens by day, model and project (/stats 7, /stats all)",
        &["analytics", "spending", "costs"],
    ),
    #[cfg(feature = "visualizer")]
    (
        "visualizer",
        "Scenery that moves with CPU, memory, GPU, drives and network (ctrl-x g): /visualizer, /visualizer new (make a scene), /visualizer scene <name>, /visualizer orb=gpu comets=off, /visualizer settings",
        &["scenery", "vitals", "viz"],
    ),
    ("rename", "Rename the session: /rename <title>", &[]),
    (
        "editor",
        "Write the prompt in your editor ($VISUAL / $EDITOR), ctrl-x o",
        &["edit-prompt"],
    ),
    (
        "stash",
        "Stash the prompt for later (ctrl-x s); /stash pop brings it back, /stash list",
        &[],
    ),
    (
        "goal",
        "Goal: keep working until an objective is met: /goal <objective>, /goal pause|resume|clear",
        &[],
    ),
    (
        "loop",
        "Loop: send a prompt every so often while mage is open: /loop 10m <prompt>, /loop stop",
        &[],
    ),
    (
        "btw",
        "Tell the running turn something without stopping it: /btw <note> (or ctrl-enter)",
        &[],
    ),
    (
        "pin",
        "Pin or unpin this session (pinned ones list first)",
        &["unpin"],
    ),
    (
        "branch",
        "Continue this conversation in a new tab, leaving this one as it is",
        &["fork"],
    ),
    ("cd", "Change the working directory: /cd <dir>", &[]),
    ("sidebar", "Toggle the sidebar", &[]),
    ("mcp", "MCP servers: status and reconnect", &["mcps"]),
    ("tab", "Open a new tab", &["newtab"]),
    (
        "yolo",
        "YOLO mode: run every tool without asking (toggle)",
        &[],
    ),
    (
        "accept-edits",
        "Accept edits: file edits in the project never ask",
        &["acceptedits"],
    ),
    (
        "review-edits",
        "Review edits: approve each file change, hunk by hunk",
        &[],
    ),
    (
        "review",
        "Code review: uncommitted changes, or /review branch [base], commit <ref>, pr <number>",
        &["code-review"],
    ),
    ("normal", "Normal mode: ask before risky actions", &[]),
    ("sandbox", "Sandbox shell commands: on / off", &[]),
    (
        "sandbox-network",
        "Sandbox: allow / block network access",
        &[],
    ),
    (
        "compact",
        "Compact the conversation: summarize it to free context",
        &["summarize"],
    ),
    (
        "memory",
        "Memory: what mage remembers about this project",
        &["memories"],
    ),
    (
        "extensions",
        "Extensions: skill packs, plugins and MCP servers",
        &["plugins", "marketplace", "install"],
    ),
    (
        "export",
        "Export this session to share: /export (Markdown, copied), /export html, or /export json (a full copy)",
        &["share"],
    ),
    (
        "import",
        "Import a session: /import <file> (mage JSON, a Claude Code or Codex log), /import claude-code or /import codex",
        &[],
    ),
    (
        "move",
        "Move this session to another project: /move <dir>",
        &[],
    ),
    (
        "plugin",
        "Plugins: /plugin marketplace add <repo>, /plugin install <name>",
        &[],
    ),
    (
        "settings",
        "Settings: theme, font, effort, mode and permissions",
        &["preferences", "config"],
    ),
    (
        "usage",
        "Usage: tokens and cost by model and day",
        &["cost"],
    ),
    (
        "remember",
        "Remember something for future sessions: /remember <text>",
        &[],
    ),
    (
        "local",
        "Ask the configured local helper once with /local <question>",
        &[],
    ),
    ("export-memory", "Export memories to .mage/MEMORY.md", &[]),
    (
        "commit",
        "Commit: the model drafts a message from the diff, you approve",
        &[],
    ),
    (
        "learn",
        "Learn: turn what this session worked out into a skill: /learn [what to keep]",
        &["skillify"],
    ),
    ("undo", "Undo the last turn: conversation and files", &[]),
    ("redo", "Redo what undo took back", &[]),
    (
        "diff",
        "Show every file change in this session",
        &["changes"],
    ),
    (
        "trust-hooks",
        "Trust project hooks: let this project's hooks run",
        &[],
    ),
    ("close", "Close this tab", &["closetab"]),
    ("help", "Keybindings", &[]),
    ("exit", "Quit", &["quit", "q"]),
];

const INIT_PROMPT: &str = "Analyze this codebase and create an AGENTS.md file in the project root \
(or improve the existing one) for future coding agents working here. Include: the build, lint and \
test commands (including how to run a single test), and code style guidelines (imports, formatting, \
types, naming, error handling). Keep it around 20-30 lines. If there are Cursor rules \
(.cursor/rules/ or .cursorrules) or Copilot rules (.github/copilot-instructions.md), include them.";

const PLACEHOLDERS: [&str; 3] = [
    "Fix a TODO in the codebase",
    "What is the tech stack of this project?",
    "Fix broken tests",
];

pub struct MageView {
    pub(super) ws: Workspace,
    // The launch project owns the layout even after a tab changes directory.
    tabs_key: String,
    pub(super) selection: Selection,
    pub(super) session: Session,
    pub(super) input: Entity<TextInput>,
    #[cfg(feature = "assist")]
    pub(super) assist: Option<super::assist::Bar>,
    #[cfg(feature = "assist")]
    pub(super) assist_recording: bool,
    #[cfg(feature = "assist")]
    _assist_monitor: Option<gpui::Task<()>>,
    /// The transcript, virtualized: only entries on screen are laid out.
    pub(super) scroll: ListState,
    /// The session the transcript list was built for, and how many entries it had.
    pub(super) transcript_for: (String, usize),
    pub(super) transcript: super::tool_calls::Transcript,
    pub(super) tool_page: Option<super::tool_calls::ToolPage>,
    /// A repaint is scheduled while subagents work in the background.
    pub(super) team_tick: bool,
    /// The start screen's recent sessions, cached per (project, current session).
    pub(super) recent: Option<(String, Vec<crate::session::SessionSummary>)>,
    /// Where the sidebar is scrolled to.
    pub(super) sidebar_scroll: ScrollHandle,
    pub(super) tab_scroll: ScrollHandle,
    pub(super) follow: bool,
    pub(super) running: Option<Running>,
    /// Bumped whenever a turn starts, which stops cache warming for the last one.
    pub(super) warm_generation: u64,
    /// Each terminal tab owns its shell, even while the pane is hidden.
    pub(super) terminals: Vec<Entity<super::terminal::TerminalPane>>,
    pub(super) active_terminal: usize,
    pub(super) terminal_open: bool,
    /// The analytics view, while it's open.
    pub(super) stats: Option<super::stats::Stats>,
    /// The visualizer's scene, while it shows.
    #[cfg(feature = "visualizer")]
    pub(super) visualizer: Option<Entity<super::visualizer::Visualizer>>,
    /// The voice visualizer, which shows itself while the voice is in use.
    #[cfg(feature = "local-voice")]
    pub(super) voice_orb: Entity<super::voice_orb::VoiceOrb>,
    /// Listening and speaking.
    #[cfg(feature = "voice")]
    pub(super) voice: super::voice::Voice,
    /// The kanban view (made the first time it's shown), and whether it's showing.
    #[cfg(feature = "kanban")]
    pub(super) kanban: Option<Entity<super::kanban::KanbanView>>,
    pub(super) showing_kanban: bool,
    /// Settings: the kanban server address field (made when Settings opens).
    #[cfg_attr(not(feature = "kanban"), allow(dead_code))]
    pub(super) kanban_server_input: Option<Entity<TextInput>>,
    /// Settings: "A server" is picked for the kanban, but no address saved yet.
    #[cfg_attr(not(feature = "kanban"), allow(dead_code))]
    pub(super) kanban_remote: bool,
    /// A newer release the launch check found, and how far installing it has got.
    pub(super) update: Option<UpdateState>,
    /// Players for the videos in the transcript, by file.
    pub(super) players:
        std::cell::RefCell<HashMap<std::path::PathBuf, Entity<super::video::VideoPlayer>>>,
    /// The web UI server, while it runs.
    #[cfg(feature = "web-ui")]
    pub(super) web: Option<crate::web::Server>,
    pub(super) esc_armed: Option<Instant>,
    /// A /compact in progress: when it began, and how to stop it.
    pub(super) compacting: Option<(Instant, tokio::task::AbortHandle)>,
    /// ctrl-d was pressed once; a second press within 2s closes the tab.
    pub(super) close_armed: Option<Instant>,
    /// Showing the first-run welcome on the start screen.
    pub(super) welcome: bool,
    pub(super) todos: Arc<Mutex<Vec<Todo>>>,
    /// "Allow for this session" rules of the active tab.
    pub(super) session_rules: Arc<Mutex<Vec<String>>>,
    /// Messages that need their own turn, or that the previous turn didn't read.
    pub(super) queued: Vec<FollowUp>,
    /// Text selected in the transcript.
    pub(super) text_selection: super::select::TextSelection,
    /// Tool calls waiting for approval, by tab.
    pub(super) approvals: HashMap<u64, agent::ApprovalRequest>,
    /// For a file change waiting on approval: its hunks and which are ticked.
    pub(super) review_hunks: HashMap<u64, ReviewHunks>,
    /// Tabs whose approval card shows the whole command (clicked open), not its first lines.
    pub(super) approval_expanded: std::collections::HashSet<u64>,
    /// The location shown (directory and branch), and when and for which directory it
    /// was read: rendering asks on every frame, and the branch only changes now and then.
    pub(super) location_cache: std::cell::RefCell<Option<(Instant, std::path::PathBuf, String)>>,
    /// The model's questions waiting in a tab: the options picked for each.
    pub(super) question_picks: HashMap<u64, Vec<Vec<usize>>>,
    /// Goals being worked toward, by tab.
    pub(super) goals: HashMap<u64, crate::goal::Goal>,
    /// Prompts put aside for later, newest last.
    pub(super) stash: Vec<String>,
    /// Output of `!command`s, attached to the next message.
    pub(super) shell_context: Vec<String>,
    /// Prompts sent on a schedule, by tab: every, the prompt, when it was last sent.
    pub(super) loops: HashMap<u64, (Duration, String, Instant)>,
    pub(super) approval_focus: gpui::FocusHandle,
    /// Move focus to the approval card on the next frame.
    pub(super) focus_approval: bool,
    /// Whether the window is in front (for approval notifications).
    pub(super) window_active: bool,
    pub(super) picker: Option<(Entity<Picker>, Subscription)>,
    pub(super) providers: Option<(Entity<ProvidersDialog>, Subscription)>,
    sidebar: SidebarPreference,
    history: Vec<String>,
    history_pos: Option<usize>,
    /// What was in the prompt when up first went into the history: it comes back when
    /// down goes past the newest entry.
    history_draft: Option<String>,
    pub(super) autocomplete: Vec<SlashItem>,
    pub(super) ac_selected: usize,
    pub(super) expanded: HashSet<String>,
    md_cache: RefCell<HashMap<u64, Rc<Vec<Block>>>>,
    pub(super) toast: Option<(String, Instant, bool)>,
    /// The turn (by transcript entry) the undo / rewind picker is about.
    pub(super) rewind_target: Option<usize>,
    pub(super) redo: Option<super::undo::Redo>,
    pub(super) diff_view: Option<super::undo::DiffView>,
    /// Told the user about untrusted project hooks this run.
    pub(super) hooks_warned: bool,
    /// The repository's branch and changes, for the sidebar.
    pub(super) git: Option<crate::git::Status>,
    /// A language server the user may install: (name, command).
    pub(super) pending_install: Option<(String, String)>,
    /// The memory the action picker is about.
    pub(super) memory_target: Option<i64>,
    /// The profile fact (by its text) the Memory panel's actions apply to.
    pub(super) profile_target: Option<String>,
    /// The learned skill (its SKILL.md) whose actions are open in the Memory panel.
    pub(super) skill_target: Option<std::path::PathBuf>,
    pub(super) extension_target: Option<String>,
    pub(super) plugin_approval: Option<super::extensions::PluginApproval>,
    /// Sessions whose last turn mage didn't finish: (id, title).
    pub(super) interrupted: Vec<(String, String)>,
    /// Project files for `@` suggestions, and when they were listed.
    file_cache: Option<(Instant, std::sync::Arc<Vec<String>>)>,
    /// The setting whose choices are open.
    pub(super) settings_target: Option<String>,
    /// The Settings page, while it's open.
    pub(super) settings_page: Option<super::settings_page::Page>,
    /// Images to send with the next message.
    pub(super) attachments: Vec<agent::Attachment>,
    recent_models: Vec<String>,
    pub(super) discovering: bool,
    /// The window title last set; updated when the session or directory changes.
    pub(super) window_title: String,
    // ---- Tabs: the active tab lives in the fields above; the others wait here. ----
    pub(super) tab_id: u64,
    pub(super) tab_order: Vec<u64>,
    pub(super) background: HashMap<u64, TabState>,
    next_tab_id: u64,
    /// Saves the window size shortly after resizing stops (dropping it cancels).
    resize_save: Option<gpui::Task<()>>,
    _bounds_subscription: Subscription,
    _subscription: Subscription,
}

impl MageView {
    pub fn new(
        ws: Workspace,
        mut selection: Selection,
        prompt: Option<String>,
        session_id: Option<String>,
        overrides: ModelChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::store::get().remember_directory(&ws.cwd);
        let pick = PLACEHOLDERS[(std::process::id() as usize) % PLACEHOLDERS.len()];
        let input = cx.new(|cx| TextInput::new(true, format!("Ask anything… \"{pick}\""), cx));
        let subscription = cx.subscribe_in(&input, window, Self::on_input_event);

        // An explicit session or prompt takes precedence over the saved tabs.
        let plain_launch = session_id.is_none() && prompt.is_none();
        let mut session = Session::new(&ws.cwd);
        let mut toast = None;
        if let Some(id) = session_id {
            let id = if id == "last" {
                Session::list(&ws.root)
                    .first()
                    .map(|s| s.id.clone())
                    .unwrap_or_default()
            } else {
                id
            };
            match Session::load(&id) {
                Ok(loaded) => {
                    session = loaded;
                    let mut choice = ModelChoice::resume(&session, &selection, &ws.registry);
                    choice.apply_overrides(&overrides);
                    choice.activate(&mut selection, &ws.registry);
                }
                Err(error) => {
                    toast = Some((
                        format!("Could not open session {id}: {error}"),
                        Instant::now(),
                        true,
                    ))
                }
            }
        }
        let todos = Arc::new(Mutex::new(session.todos.clone()));
        let history = load_history();
        let recent_models = selection.model.iter().cloned().collect();

        let bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            this.on_window_resized(window, cx)
        });
        let mut view = Self {
            tabs_key: format!("tabs:{}", ws.root.display()),
            ws,
            selection,
            session,
            input,
            #[cfg(feature = "assist")]
            assist: None,
            #[cfg(feature = "assist")]
            assist_recording: false,
            #[cfg(feature = "assist")]
            _assist_monitor: Self::monitor_assist(cx),
            transcript_for: (String::new(), 0),
            transcript: Default::default(),
            tool_page: None,
            team_tick: false,
            recent: None,
            sidebar_scroll: ScrollHandle::new(),
            tab_scroll: ScrollHandle::new(),
            scroll: new_transcript(),
            follow: true,
            running: None,
            esc_armed: None,
            compacting: None,
            close_armed: None,
            text_selection: Default::default(),
            queued: Vec::new(),
            welcome: !crate::state::State::load().welcomed,
            todos,
            session_rules: Arc::default(),
            approvals: HashMap::new(),
            review_hunks: HashMap::new(),
            approval_expanded: Default::default(),
            location_cache: Default::default(),
            question_picks: HashMap::new(),
            goals: HashMap::new(),
            stash: Vec::new(),
            warm_generation: 0,
            terminals: Vec::new(),
            active_terminal: 0,
            terminal_open: false,
            stats: None,
            #[cfg(feature = "local-voice")]
            voice_orb: cx.new(|_| super::voice_orb::VoiceOrb::new()),
            #[cfg(feature = "visualizer")]
            visualizer: (crate::vitals::SUPPORTED
                && crate::state::State::load().visualizer.unwrap_or(false))
            .then(|| cx.new(|_| super::visualizer::Visualizer::new())),
            #[cfg(feature = "voice")]
            voice: Default::default(),
            #[cfg(feature = "kanban")]
            kanban: None,
            showing_kanban: false,
            kanban_server_input: None,
            kanban_remote: false,
            update: None,
            players: Default::default(),
            #[cfg(feature = "web-ui")]
            web: None,
            shell_context: Vec::new(),
            loops: HashMap::new(),
            approval_focus: cx.focus_handle(),
            focus_approval: false,
            window_active: true,
            picker: None,
            providers: None,
            sidebar: SidebarPreference::default(),
            history,
            history_pos: None,
            history_draft: None,
            autocomplete: Vec::new(),
            ac_selected: 0,
            expanded: HashSet::new(),
            md_cache: RefCell::new(HashMap::new()),
            toast,
            rewind_target: None,
            redo: None,
            diff_view: None,
            hooks_warned: false,
            git: None,
            pending_install: None,
            memory_target: None,
            profile_target: None,
            skill_target: None,
            extension_target: None,
            plugin_approval: None,
            interrupted: Vec::new(),
            file_cache: None,
            attachments: Vec::new(),
            settings_target: None,
            settings_page: None,
            recent_models,
            discovering: false,
            window_title: String::new(),
            tab_id: 1,
            tab_order: vec![1],
            background: HashMap::new(),
            next_tab_id: 2,
            resize_save: None,
            _bounds_subscription: bounds_subscription,
            _subscription: subscription,
        };
        view.discover_models(cx);
        view.check_for_update(cx);
        view.refresh_git(cx);
        view.run_scheduled_jobs(cx);
        #[cfg(feature = "web-ui")]
        if crate::state::State::load().web_ui.or(view.ws.config.web_ui) == Some(true) {
            view.set_web_ui(true, false, cx);
        }
        // Build the symbol index in the background so the first lookup is quick.
        let cwd = view.ws.cwd.clone();
        crate::runtime::spawn(async move {
            let _ = tokio::task::spawn_blocking(move || {
                crate::code_index::for_project(&cwd).and_then(|index| index.refresh())
            })
            .await;
        });
        view.connect_mcp(None, cx);
        // Turns that were running when mage last stopped: repair them before any tab
        // loads them, then offer to continue. A repair snapshots the project, which can
        // take seconds, so it runs in the background and the window opens at once.
        let interrupted = crate::recovery::interrupted(&crate::memory::project_key(&view.ws.cwd));
        let reopen = plain_launch && view.ws.config.reopen_tabs.unwrap_or(true);
        if interrupted.is_empty() {
            if reopen {
                view.restore_tabs(&overrides, cx);
            }
        } else {
            let cwd = view.ws.cwd.clone();
            let repairing = cx.background_executor().spawn(async move {
                let mut repaired = Vec::new();
                for id in interrupted {
                    match crate::recovery::repair(&id, &cwd) {
                        Ok(session) => repaired.push((id, session.title)),
                        Err(error) => {
                            tracing::warn!(session = %id, error = %format!("{error:#}"), "couldn't repair an interrupted turn")
                        }
                    }
                }
                repaired
            });
            cx.spawn_in(window, async move |this, cx| {
                let repaired = repairing.await;
                let _ = this.update_in(cx, |view, window, cx| {
                    if reopen {
                        view.restore_tabs(&overrides, cx);
                    }
                    if !repaired.is_empty() {
                        view.interrupted = repaired;
                        view.open_picker(PickerKind::Recover, window, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        if let Some(prompt) = prompt {
            view.submit_text(prompt, window, cx);
        }
        view
    }

    pub fn focus_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An open dialog keeps the keyboard (e.g. the recovery picker at startup).
        if let Some((picker, _)) = &self.picker {
            window.focus(&picker.focus_handle(cx));
            return;
        }
        window.focus(&self.input.focus_handle(cx));
    }

    /// Asks before installing a language server (from the sidebar).
    pub(super) fn offer_install(
        &mut self,
        name: String,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_install = Some((name, command));
        self.open_picker(PickerKind::Install, window, cx);
    }

    fn install_items(&self) -> Vec<PickerItem> {
        let Some((name, command)) = &self.pending_install else {
            return Vec::new();
        };
        let item = |id: &str, title: String, description: Option<String>| PickerItem {
            id: id.into(),
            title,
            description,
            category: None,
            footer: None,
            current: false,
            disabled: false,
        };
        vec![
            item(
                "install",
                format!("Install {name}"),
                Some(format!("runs: {command}")),
            ),
            item("cancel", "Cancel".into(), None),
        ]
    }

    fn run_install(&mut self, cx: &mut Context<Self>) {
        let Some((name, command)) = self.pending_install.take() else {
            return;
        };
        self.show_toast(format!("Installing {name}\u{2026}"), false, cx);
        let cwd = self.ws.cwd.clone();
        let task = crate::runtime::spawn(async move {
            crate::procs::tokio_command("bash")
                .args(["-c", &command])
                .current_dir(&cwd)
                .stdin(std::process::Stdio::null())
                .output()
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(Ok(output)) if output.status.success() => {
                        crate::lsp::Hub::for_project(&view.ws.cwd, None).recheck_installed();
                        view.show_toast(format!("Installed {name}."), false, cx);
                    }
                    Ok(Ok(output)) => {
                        let err = String::from_utf8_lossy(&output.stderr);
                        let last = err
                            .lines()
                            .rev()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("it failed");
                        view.show_toast(format!("Couldn't install {name}: {last}"), true, cx);
                    }
                    _ => view.show_toast(format!("Couldn't run the install for {name}."), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the branch and changed files for the sidebar, in the background.
    pub(super) fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let cwd = self.ws.cwd.clone();
        let hg = crate::hg::is_hg_repo(&cwd);
        if !hg && !cwd.ancestors().any(|d| d.join(".git").exists()) {
            return;
        }
        let sandbox = crate::policy::Sandbox::resolve(&self.ws.config.permissions);
        let project = cwd.clone();
        let task = crate::runtime::spawn(async move {
            let sandbox = sandbox.active().then_some(sandbox);
            if hg {
                return crate::hg::status_in(&cwd, sandbox.as_ref()).await;
            }
            crate::git::run_in(
                &cwd,
                sandbox.as_ref(),
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "--untracked-files=all",
                ],
            )
            .await
            .map(|text| crate::git::Status::parse(&text))
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(status)) = task.await else { return };
            let _ = this.update(cx, |view, cx| {
                if view.ws.cwd != project {
                    return;
                }
                view.git = Some(status);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks OpenAI-compatible and local servers for their models in the background.
    fn discover_models(&mut self, cx: &mut Context<Self>) {
        self.discovering = true;
        let cwd = self.ws.cwd.clone();
        let mut registry = self.ws.registry.clone();
        let client = self.ws.http.clone();
        let task = crate::runtime::spawn(async move {
            registry.discover(&client).await;
            registry
        });
        cx.spawn(async move |this, cx| {
            let Ok(registry) = task.await else { return };
            let _ = this.update(cx, |view, cx| {
                if view.ws.cwd != cwd {
                    return;
                }
                view.ws.registry = registry;
                view.discovering = false;
                if view.selection.model.is_none() {
                    view.selection.model = view.ws.registry.default_model();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn show_toast(
        &mut self,
        text: impl Into<String>,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        self.toast = Some((text.into(), Instant::now(), error));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |view, cx| {
                if view
                    .toast
                    .as_ref()
                    .is_some_and(|t| t.1.elapsed() >= Duration::from_secs(4))
                {
                    view.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn markdown(&self, text: &str) -> Rc<Vec<Block>> {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let key = hasher.finish();
        let mut cache = self.md_cache.borrow_mut();
        if cache.len() > 400 {
            cache.clear();
        }
        cache
            .entry(key)
            .or_insert_with(|| Rc::new(markdown::parse(text)))
            .clone()
    }

    // ---- Prompt ----

    fn on_input_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Changed => self.update_autocomplete(cx),
            InputEvent::SubmitAside => {
                let text = self.input.read(cx).text().to_owned();
                if !text.trim().is_empty() {
                    self.input.update(cx, |input, cx| input.set_text("", cx));
                    self.send_aside(text, cx);
                } else if let Some(running) = &self.running {
                    let queued = running.next_step.take();
                    if !queued.is_empty() {
                        running.asides.lock().unwrap().extend(queued);
                        cx.notify();
                    }
                }
            }
            InputEvent::PressedInside => {
                self.text_selection.clear();
                cx.notify();
            }
            InputEvent::CopyOutside => {
                self.copy_selection(cx);
            }
            InputEvent::Submit => {
                if !self.autocomplete.is_empty() {
                    self.accept_autocomplete(true, window, cx);
                } else if self
                    .approvals
                    .get(&self.tab_id)
                    .is_some_and(|r| r.tool == "question")
                {
                    // Typed while the model's questions wait: that's the answer.
                    self.answer_approval(ApprovalChoice::Once, window, cx);
                } else {
                    let text = self.input.read(cx).text().to_owned();
                    self.input.update(cx, |input, cx| input.set_text("", cx));
                    self.submit_text(text, window, cx);
                }
            }
            InputEvent::Up => {
                if !self.autocomplete.is_empty() {
                    let len = self.autocomplete.len();
                    self.ac_selected = (self.ac_selected + len - 1) % len;
                    cx.notify();
                } else {
                    self.history_step(-1, cx);
                }
            }
            InputEvent::Down => {
                if !self.autocomplete.is_empty() {
                    self.ac_selected = (self.ac_selected + 1) % self.autocomplete.len();
                    cx.notify();
                } else {
                    self.history_step(1, cx);
                }
            }
            InputEvent::PasteImage(image) => self.attach_image(image.clone(), cx),
        }
    }

    fn history_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let current = self.input.read(cx).text().to_owned();
        if let Some(text) = history_step(
            &self.history,
            &mut self.history_pos,
            &mut self.history_draft,
            delta,
            current,
        ) {
            self.input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    fn update_autocomplete(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text();
        self.autocomplete.clear();
        if let Some(query) = text.strip_prefix('/')
            && !query.contains(char::is_whitespace)
        {
            let query = query.to_lowercase();
            for (name, description, aliases) in COMMANDS {
                if !command_available(name) {
                    continue;
                }
                if name.starts_with(&query) || aliases.iter().any(|a| a.starts_with(&query)) {
                    self.autocomplete.push(SlashItem {
                        name: name.to_string(),
                        description: description.to_string(),
                        skill: false,
                        label: format!("/{name}"),
                        insert: format!("/{name} "),
                    });
                }
            }
            for skill in self.ws.skills.iter() {
                if skill.name.to_lowercase().contains(&query) {
                    self.autocomplete.push(SlashItem {
                        name: skill.name.clone(),
                        description: format!("skill \u{b7} {}", skill.description),
                        skill: true,
                        label: format!("/{}", skill.name),
                        insert: format!("/{} ", skill.name),
                    });
                }
            }
            for command in self.ws.commands.iter() {
                if command.name.to_lowercase().contains(&query) {
                    let hint = command.argument_hint.clone().unwrap_or_default();
                    self.autocomplete.push(SlashItem {
                        name: command.name.clone(),
                        description: format!("command \u{b7} {hint} {}", command.description)
                            .replace("  ", " "),
                        skill: true,
                        label: format!("/{}", command.name),
                        insert: format!("/{} ", command.name),
                    });
                }
            }
            for prompt in self.ws.mcp.prompts() {
                let command = prompt.command();
                if command.to_lowercase().contains(&query) {
                    let args: Vec<String> = prompt
                        .arguments
                        .iter()
                        .map(|(name, required)| {
                            if *required {
                                name.clone()
                            } else {
                                format!("[{name}]")
                            }
                        })
                        .collect();
                    self.autocomplete.push(SlashItem {
                        name: command.clone(),
                        description: format!(
                            "MCP prompt \u{b7} {} {}",
                            args.join(" "),
                            prompt.description
                        )
                        .trim_end()
                        .to_owned(),
                        skill: true,
                        label: format!("/{command}"),
                        insert: format!("/{command} "),
                    });
                }
            }
            // An exact command with nothing more to complete needs no popup.
            if self.autocomplete.len() == 1
                && self.autocomplete[0].name == query
                && !self.autocomplete[0].skill
            {
                self.autocomplete.clear();
            }
        } else if let Some(word) = text.rsplit(char::is_whitespace).next()
            && let Some(query) = word.strip_prefix('@')
        {
            // `@server:uri` attaches an MCP resource.
            let query = query.to_lowercase();
            let before = &text[..text.len() - word.len()];
            for resource in self.ws.mcp.resources() {
                let reference = format!("{}:{}", resource.server, resource.uri);
                if reference.to_lowercase().contains(&query)
                    || resource.name.to_lowercase().contains(&query)
                {
                    self.autocomplete.push(SlashItem {
                        name: reference.clone(),
                        description: format!("resource \u{b7} {}", resource.name),
                        skill: false,
                        label: format!("@{reference}"),
                        insert: format!("{before}@{reference} "),
                    });
                }
            }
            // `@path` attaches a file: fuzzy-match the project's files.
            if !query.contains(':') {
                let files = self.project_files();
                let mut scored: Vec<(i32, &String)> = files
                    .iter()
                    .filter_map(|path| file_score(&query, path).map(|s| (s, path)))
                    .collect();
                scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len())));
                for (_, path) in scored.into_iter().take(8) {
                    self.autocomplete.push(SlashItem {
                        name: path.clone(),
                        description: "file".into(),
                        skill: false,
                        label: format!("@{path}"),
                        insert: format!("{before}@{path} "),
                    });
                }
            }
            // A complete reference needs no popup.
            if self.autocomplete.len() == 1 && self.autocomplete[0].name.to_lowercase() == query {
                self.autocomplete.clear();
            }
        }
        self.ac_selected = self
            .ac_selected
            .min(self.autocomplete.len().saturating_sub(1));
        cx.notify();
    }

    fn accept_autocomplete(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.autocomplete.get(self.ac_selected).cloned() else {
            return;
        };
        self.autocomplete.clear();
        let takes_args = item.skill
            || matches!(
                item.name.as_str(),
                "rename" | "cd" | "btw" | "goal" | "loop"
            );
        let mention = item.label.starts_with('@');
        if run && !takes_args && !mention {
            self.input.update(cx, |input, cx| input.set_text("", cx));
            self.submit_text(format!("/{}", item.name), window, cx);
        } else {
            self.input
                .update(cx, |input, cx| input.set_text(item.insert.clone(), cx));
            self.autocomplete.clear();
        }
        cx.notify();
    }

    pub(super) fn submit_text(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.trim().to_owned();
        if text.is_empty() {
            // Enter on an empty prompt sends what's queued (kept after an interrupt).
            self.send_queued(cx);
            return;
        }
        self.history_pos = None;
        self.history_draft = None;
        if self.history.last() != Some(&text) {
            self.history.push(text.clone());
            save_history(&self.history);
        }
        if let Some(rest) = text.strip_prefix('/') {
            let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if self.run_command(name, args.trim(), window, cx) {
                return;
            }
        }
        // `!command`: run it now; its output goes with the next message.
        if let Some(command) = text
            .strip_prefix('!')
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            self.run_user_shell(command.to_owned(), cx);
            return;
        }
        if let Some(running) = &self.running {
            // Don't overtake an earlier follow-up or skip the normal turn setup
            // for shell context, skills, agent mentions or hooks.
            let message = FollowUp {
                text,
                images: std::mem::take(&mut self.attachments),
            };
            if self.queued.is_empty()
                && self.shell_context.is_empty()
                && !message.text.starts_with('/')
                && !message
                    .text
                    .split_whitespace()
                    .any(|word| word.starts_with('@'))
                && running
                    .step_settings
                    .as_ref()
                    .is_some_and(|(choice, agent)| {
                        *agent == self.selection.agent
                            && *choice == ModelChoice::current(&self.selection)
                    })
            {
                running.next_step.push(message);
            } else {
                self.queued.push(message);
            }
            cx.notify();
            return;
        }
        self.start_turn(text, cx);
    }

    /// Runs a slash command. Returns false when `name` isn't one (it may be a skill).
    pub(super) fn run_command(
        &mut self,
        name: &str,
        args: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let resolved = COMMANDS
            .iter()
            .find(|(n, _, aliases)| *n == name || aliases.contains(&name))
            .map(|(n, _, _)| *n);
        match resolved {
            Some("local") => {
                if self.running.is_some() || args.trim().is_empty() {
                    self.show_toast(
                        "While idle, use /local followed by your question.",
                        false,
                        cx,
                    );
                } else {
                    match self.ws.local_helper() {
                        Ok(helper) => {
                            self.start_selected(args.to_owned(), None, Some(helper.model_ref), cx)
                        }
                        Err(e) => self.show_toast(e.to_string(), true, cx),
                    }
                }
            }
            Some("new") => self.new_session(cx),
            Some("sessions") => self.open_picker(PickerKind::Session, window, cx),
            Some("models") => self.open_picker(PickerKind::Model, window, cx),
            Some("connect") => self.open_providers(None, window, cx),
            Some("effort") => {
                if let Some(effort) = Effort::parse(args) {
                    self.set_effort(effort, cx);
                } else {
                    self.open_picker(PickerKind::Effort, window, cx);
                }
            }
            Some("agents") => self.open_picker(PickerKind::Agent, window, cx),
            Some("skills") => self.open_picker(PickerKind::Skill, window, cx),
            Some("help") => self.open_picker(PickerKind::Help, window, cx),
            Some("init") => {
                if self.running.is_none() {
                    self.start_turn(INIT_PROMPT.to_owned(), cx);
                }
            }
            Some("reload") => {
                match crate::config::Config::load(&self.ws.cwd) {
                    Ok(config) => {
                        self.ws.config = config;
                        self.ws.registry = crate::providers::Registry::load(&self.ws.config);
                        self.discover_models(cx);
                    }
                    Err(error) => self.show_toast(format!("Config: {error}"), true, cx),
                }
                self.ws.reload_context();
                #[cfg(feature = "visualizer")]
                self.reload_visualizer_scene(cx);
                crate::hooks::fire(
                    &self.ws.config,
                    &self.ws.cwd,
                    &self.session.id,
                    "InstructionsLoaded",
                    None,
                    serde_json::json!({"files": self.ws.instructions.len(), "skills": self.ws.skills.len()}),
                    false,
                );
                self.connect_mcp(None, cx);
                let text = format!(
                    "Reloaded: {} instruction file(s), {} skill(s).",
                    self.ws.instructions.len(),
                    self.ws.skills.len()
                );
                self.show_toast(text, false, cx);
            }
            Some("copy") => self.copy_last(cx),
            Some("pin") => {
                let id = self.session.id.clone();
                self.toggle_pin(&id, cx);
            }
            Some("branch") => self.branch_session(None, window, cx),
            Some("welcome") => {
                self.show_welcome(cx);
                if !self.session.is_empty() {
                    self.new_tab(window, cx);
                }
            }
            Some("btw") => self.send_aside(args.to_owned(), cx),
            Some("goal") => self.goal_command(args, cx),
            Some("kanban") | Some("board") => {
                #[cfg(feature = "kanban")]
                self.show_kanban(true, window, cx);
                #[cfg(not(feature = "kanban"))]
                self.show_toast("This build of mage has no kanban.", true, cx);
            }
            #[cfg(feature = "voice")]
            Some("voice") => self.voice_command(args, window, cx),
            Some("stats") => {
                let days = args
                    .split_whitespace()
                    .find_map(|a| a.trim_end_matches('d').parse().ok())
                    .unwrap_or(30);
                self.open_stats(days, args.contains("all"), cx)
            }
            #[cfg(feature = "web-ui")]
            Some("web") => self.web_command(cx),
            Some("editor") => self.open_editor(cx),
            Some("stash") => self.stash_prompt(args, cx),
            Some("loop") => self.loop_command(args, cx),
            Some("rename") => {
                if !args.is_empty() {
                    self.session.title = args.to_owned();
                    // Yours stays, whatever a model would have called it.
                    self.session.auto_title = false;
                    let _ = self.session.save();
                    cx.notify();
                }
            }
            Some("cd") => self.change_dir(args, cx),
            Some("sidebar") => self.toggle_sidebar(window, cx),
            #[cfg(feature = "visualizer")]
            Some("visualizer") => self.visualizer_command(args, window, cx),
            Some("mcp") => self.open_picker(PickerKind::Mcp, window, cx),
            Some("tab") => {
                self.new_tab(window, cx);
            }
            Some("yolo") => self.toggle_yolo(cx),
            Some("accept-edits") => self.set_mode(crate::policy::Mode::AcceptEdits, cx),
            Some("review-edits") => self.set_mode(crate::policy::Mode::Review, cx),
            Some("review") => {
                if self.running.is_some() {
                    self.show_toast("Wait for the reply to finish first.", true, cx);
                } else {
                    self.start_turn(format!("/review {args}").trim_end().to_owned(), cx);
                }
            }
            Some("normal") => self.set_mode(crate::policy::Mode::Normal, cx),
            Some("sandbox") => self.toggle_sandbox(false, cx),
            Some("sandbox-network") => self.toggle_sandbox(true, cx),
            Some("compact") => self.compact_now(cx),
            Some("commit") => {
                if self.running.is_some() {
                    self.show_toast("Wait for the reply to finish first.", true, cx);
                } else {
                    self.start_turn("/commit".into(), cx);
                }
            }
            Some("learn") => {
                if self.running.is_some() {
                    self.show_toast("Wait for the reply to finish first.", true, cx);
                } else {
                    self.start_turn(format!("/learn {args}").trim_end().to_owned(), cx);
                }
            }
            Some("undo") => self.undo(window, cx),
            Some("redo") => self.redo(cx),
            Some("diff") => self.show_session_diff(cx),
            Some("memory") => self.open_picker(PickerKind::Memory, window, cx),
            Some("extensions") => self.open_picker(PickerKind::Extensions, window, cx),
            Some("plugin") => self.plugin_slash(args, window, cx),
            Some("export") => self.export_session(args, cx),
            Some("import") => self.import_session(args, window, cx),
            Some("move") => self.move_session(args, cx),
            Some("settings") => self.open_settings_page(window, cx),
            Some("usage") => self.show_usage(cx),
            Some("remember") => self.remember(args, cx),
            Some("export-memory") => self.export_memory(cx),
            Some("trust-hooks") => {
                let hooks = crate::hooks::Hooks::new(&self.ws.config.hooks, &self.ws.cwd, "");
                let untrusted = hooks.untrusted();
                if untrusted.is_empty() {
                    self.show_toast("No untrusted project hooks.", false, cx);
                } else {
                    crate::hooks::trust(&self.ws.config.hooks, &self.ws.cwd);
                    self.show_toast(
                        format!(
                            "Trusted {} project hook(s): {}",
                            untrusted.len(),
                            untrusted.join("; ")
                        ),
                        false,
                        cx,
                    );
                }
            }
            Some("close") => {
                let id = self.tab_id;
                self.close_tab(id, window, cx)
            }
            Some("exit") => cx.quit(),
            _ => {
                if self.ws.skill(name).is_some() {
                    if self.running.is_some() {
                        self.show_toast("A turn is running.", true, cx);
                    } else {
                        let text = if args.is_empty() {
                            format!("/{name}")
                        } else {
                            format!("/{name} {args}")
                        };
                        self.start_turn(text, cx);
                    }
                    return true;
                }
                return false;
            }
        }
        true
    }

    /// Picks a folder to work in (the location's "change" button), then moves there as
    /// `/cd` does.
    pub(super) fn pick_working_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() {
            self.show_toast("Wait for the turn to finish first.", true, cx);
            return;
        }
        self.open_picker(PickerKind::Directory, window, cx);
    }

    fn directory_items(&self) -> Vec<PickerItem> {
        let mut items = Vec::new();
        for path in crate::store::get().recent_directories() {
            if path == self.ws.cwd || !path.is_dir() {
                continue;
            }
            let id = path.display().to_string();
            items.push(PickerItem {
                title: id.clone(),
                id,
                ..Default::default()
            });
        }
        if !items.is_empty() {
            items.push(PickerItem {
                title: "Add directory…".into(),
                ..Default::default()
            });
        }
        items
    }

    fn browse_directory(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Work here".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.change_dir(&dir.to_string_lossy(), cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn change_dir(&mut self, dir: &str, cx: &mut Context<Self>) {
        if self.running.is_some() {
            self.show_toast("Wait for the turn to finish first.", true, cx);
            return;
        }
        let target = crate::config::expand_home(if dir.is_empty() { "~/" } else { dir });
        let target = if target.is_absolute() {
            target
        } else {
            self.ws.cwd.join(target)
        };
        let old_cwd = self.ws.cwd.clone();
        match Workspace::load(&target) {
            Ok(ws) => {
                crate::store::get().remember_directory(&ws.cwd);
                self.ws = ws;
                crate::hooks::fire(
                    &self.ws.config,
                    &self.ws.cwd,
                    &self.session.id,
                    "CwdChanged",
                    None,
                    serde_json::json!({"old_cwd": old_cwd, "new_cwd": self.ws.cwd}),
                    false,
                );
                self.new_session(cx);
                self.discover_models(cx);
                self.connect_mcp(None, cx);
                let shown = self.ws.short_cwd();
                self.show_toast(format!("Now in {shown}"), false, cx);
            }
            Err(error) => self.show_toast(format!("{}: {error}", target.display()), true, cx),
        }
    }

    pub(super) fn new_session(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() {
            self.show_toast("Wait for the turn to finish first.", true, cx);
            return;
        }
        self.tool_page = None;
        self.session = Session::new(&self.ws.cwd);
        *self.todos.lock().unwrap() = Vec::new();
        self.expanded.clear();
        self.follow = true;
        cx.notify();
    }

    // ---- Turns ----

    pub(super) fn start_turn(&mut self, text: String, cx: &mut Context<Self>) {
        self.start_with_budget(text, None, cx);
    }

    fn start_with_budget(
        &mut self,
        text: String,
        budget: Option<crate::providers::budget::InputBudget>,
        cx: &mut Context<Self>,
    ) {
        self.start_selected(text, budget, None, cx);
    }

    fn start_selected(
        &mut self,
        text: String,
        budget: Option<crate::providers::budget::InputBudget>,
        local: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // The first prompt means the welcome has done its job.
        self.dismiss_welcome(cx);
        if self.session.id.starts_with("sub-") {
            self.show_toast("This is a subagent's transcript, so it's read-only. Open a new tab (ctrl-x t) to keep working.", true, cx);
            return;
        }
        // Skills mage learned since the last turn are on offer from this one.
        self.ws.refresh_skills();
        // A code review only reads: it runs as the Plan agent whatever is selected.
        let mut selection = self.selection.clone();
        if let Some(name) = &local {
            selection.model = Some(name.clone());
        }
        if self.ws.reads_only(&text) {
            selection.agent = Agent::Plan;
        }
        // The model may have been picked before discovery finished.
        let config = match self.ws.turn_with_budget(&selection, budget) {
            Ok(mut config) => {
                if local.is_some() {
                    config.system.push_str("\nAnswer this question directly from the conversation. No tools are available.");
                    config.fallbacks.clear();
                    config.subagents = None;
                    config.mixture = None;
                    config.learning = None;
                    config.titles = false;
                }
                config.context_tokens = self.session.context_tokens;
                config.hooks.set_session(&self.session.id);
                if !config.hooks.untrusted().is_empty() && !self.hooks_warned {
                    self.hooks_warned = true;
                    self.show_toast(
                        "This project has hooks that won't run until you trust them: Settings (ctrl-,) \u{2192} Project \u{2192} Project hooks",
                        true,
                        cx,
                    );
                }
                config
            }
            Err(error) => {
                self.session.entries.push(Entry::User {
                    text: text.clone(),
                    agent: self.selection.agent,
                    skill: None,
                    images: Vec::new(),
                });
                self.session.entries.push(Entry::Error {
                    text: format!("{error:#}"),
                });
                cx.notify();
                return;
            }
        };
        let (model_text, skill) = match self.ws.expand_skill(&text) {
            Some((expanded, name)) => (expanded, Some(name)),
            None => (text.clone(), None),
        };
        // `@agent task`: hand the task to that subagent.
        let model_text = match self.ws.agent_mention(&model_text) {
            Some(text) => text,
            None => model_text,
        };
        // Output of `!command`s run since the last message.
        let model_text = if self.shell_context.is_empty() {
            model_text
        } else {
            let shells = std::mem::take(&mut self.shell_context).join("\n\n");
            format!("{shells}\n\n{model_text}")
        };
        self.session.model_choice = ModelChoice::current(&self.selection);
        self.session
            .push_user(&text, model_text, self.selection.agent, skill);
        let images = std::mem::take(&mut self.attachments);
        self.session.attach_images(
            images
                .into_iter()
                .map(|a| (a.name, a.media_type, a.data))
                .collect(),
        );
        crate::recovery::mark_running(&self.session.id, &crate::memory::project_key(&self.ws.cwd));
        self.follow = true;
        self.warm_generation += 1;

        let (events_tx, mut events) = mpsc::unbounded_channel();
        let (cancel_tx, cancel) = watch::channel(false);
        // Approvals come back to this tab; "allow for this session" rules stay with it.
        let (approvals_tx, mut approval_requests) = mpsc::unbounded_channel();
        let mut config = config;
        config.approvals = Some(approvals_tx);
        config.session_rules = self.session_rules.clone();
        let asides = config.asides.clone();
        let next_step = config.next_step.clone();
        let step_settings = (!config.endpoint.runs_its_own_turns()
            && !config.hooks.checks_prompts())
        .then(|| (ModelChoice::current(&selection), config.agent));
        let mode = config.live_mode.clone();
        let tools = self.ws.tool_context(
            &self.session.id,
            self.todos.clone(),
            local.map(|_| Vec::new()),
        );
        let history = self.session.messages.clone();
        let budget = config.budget.clone();
        crate::runtime::spawn(agent::run_turn(config, history, tools, events_tx, cancel));
        self.running = Some(Running {
            budget,
            cancel: cancel_tx,
            asides,
            next_step,
            step_settings,
            mode,
            started: Instant::now(),
            last_event: Instant::now(),
            active_tools: Vec::new(),
            compacting: None,
        });

        // Events belong to the tab that started the turn, even after switching away.
        let tab = self.tab_id;
        cx.spawn(async move |this, cx| {
            while let Some(request) = approval_requests.recv().await {
                if this
                    .update(cx, |view, cx| view.on_approval_request(tab, request, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let agent = self.selection.agent;
        let model = self.selection.model.clone().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                // Coalesce bursts of streamed text into one redraw.
                let mut batch = vec![event];
                while let Ok(more) = events.try_recv() {
                    batch.push(more);
                }
                let alive = this.update(cx, |view, cx| {
                    for event in batch {
                        view.on_agent_event(tab, event, agent, &model, cx);
                    }
                    // Saved as it streams, so a crash loses at most this batch.
                    view.save_tab(tab);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn on_agent_event(
        &mut self,
        tab: u64,
        event: AgentEvent,
        agent: Agent,
        model: &str,
        cx: &mut Context<Self>,
    ) {
        if tab != self.tab_id {
            self.on_background_event(tab, event, agent, model, cx);
            return;
        }
        self.session.apply(&event, agent, model);
        if let Some(running) = self.running.as_mut() {
            running.observe(&event);
        }
        if let AgentEvent::Done { interrupted, .. } = event {
            let budget = self.running.as_ref().map(|r| r.budget.clone());
            // Notes the turn ended before reading go first in the queue.
            if let Some(running) = self.running.take() {
                self.queued.splice(0..0, running.unread());
            }
            crate::recovery::clear(&self.session.id);
            #[cfg(feature = "voice")]
            if !interrupted {
                self.speak_answer(cx);
            }
            self.keep_cache_warm(cx);
            self.refresh_git(cx);
            self.esc_armed = None;
            self.session.todos = self.todos.lock().unwrap().clone();
            if let Err(error) = self.session.save() {
                self.show_toast(format!("Could not save the session: {error}"), true, cx);
            }
            // A goal goes on after the turn (unless it was interrupted).
            if let Some(goal) = self.goals.get_mut(&self.tab_id)
                && !goal.paused
            {
                if interrupted {
                    goal.paused = true;
                    self.session.entries.push(Entry::Notice {
                        text: "Goal paused by the interrupt: /goal resume to go on.".into(),
                    });
                } else if self.queued.is_empty() {
                    self.judge_goal(budget, cx);
                }
            }
            // After an interrupt the queue waits: the user may want to change course.
            if interrupted {
                if !self.queued.is_empty() {
                    self.show_toast(
                        "Interrupted: queued messages are kept. Press enter to send the next one.",
                        false,
                        cx,
                    );
                }
            } else {
                self.send_queued(cx);
            }
        }
    }

    /// Runs scheduled jobs as they come due, while this window is open: each as a
    /// headless turn in its own session, with a notification when it's done.
    fn run_scheduled_jobs(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let due = crate::runtime::spawn(async {
                    tokio::task::spawn_blocking(|| crate::schedule::take_due(chrono::Local::now()))
                        .await
                        .unwrap_or_default()
                })
                .await
                .unwrap_or_default();
                for (job, late) in due {
                    let finished = crate::runtime::spawn(async move {
                        tokio::task::spawn_blocking(move || {
                            let output = crate::schedule::command(&job, late).output();
                            (job, output)
                        })
                        .await
                    });
                    let this = this.clone();
                    cx.spawn(async move |cx| {
                        let Ok(Ok((job, output))) = finished.await else {
                            return;
                        };
                        let (ok, summary) = match output {
                            Ok(out) => {
                                let text = String::from_utf8_lossy(&out.stdout);
                                let first: String = text
                                    .lines()
                                    .map(str::trim)
                                    .find(|l| !l.is_empty())
                                    .unwrap_or("")
                                    .chars()
                                    .take(140)
                                    .collect();
                                (out.status.success(), first)
                            }
                            Err(error) => (false, error.to_string()),
                        };
                        let heading = format!(
                            "Scheduled job {} {}",
                            job.id,
                            if ok { "finished" } else { "failed" }
                        );
                        let _ = crate::procs::command("notify-send")
                            .args(["--app-name=mage", &heading, &summary])
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .spawn();
                        let _ = this.update(cx, |view, cx| {
                            view.recent = None;
                            view.show_toast(format!("{heading}: {summary}"), !ok, cx);
                        });
                    })
                    .detach();
                }
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                if this.update(cx, |_, _| ()).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// `!command`: runs it now (as the user's own command: no approval, but in the
    /// sandbox), shows it, and keeps its output for the next message.
    fn run_user_shell(&mut self, command: String, cx: &mut Context<Self>) {
        let mut ctx = self
            .ws
            .tool_context(&self.session.id, self.todos.clone(), None);
        // `!command` is the user's own command, as in their terminal: not sandboxed (the
        // fix for something the sandbox stopped the model doing is to run it here).
        ctx.sandbox = None;
        let id = format!("user-shell-{}", uuid::Uuid::new_v4().simple());
        let input = serde_json::json!({"command": command, "description": "run from the prompt"});
        self.session.entries.push(Entry::Tool {
            id: id.clone(),
            name: "bash".into(),
            input: input.clone(),
            state: crate::session::ToolState::Running,
            meta: Default::default(),
        });
        cx.notify();
        let run_input = input.clone();
        let task = crate::runtime::spawn(async move {
            crate::tools::run("bash", &run_input, &ctx, Agent::Build).await
        });
        cx.spawn(async move |this, cx| {
            let Ok(output) = task.await else { return };
            let _ = this.update(cx, |view, cx| {
                for entry in view.session.entries.iter_mut().rev() {
                    if let Entry::Tool { id: entry_id, state, meta, .. } = entry
                        && *entry_id == id
                    {
                        *state = if output.is_error {
                            crate::session::ToolState::Error
                        } else {
                            crate::session::ToolState::Done
                        };
                        *meta = output.meta.clone();
                        break;
                    }
                }
                let body = crate::tools::truncate_middle(&output.content, 20_000);
                view.shell_context.push(format!(
                    "<user_shell command={:?}>\nThe user ran this themselves; its output:\n{body}\n</user_shell>",
                    command
                ));
                view.show_toast("The output goes with your next message.", false, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// With `cache_warm_minutes` set: while this session sits idle after a turn, a
    /// small request every 4½ minutes keeps the provider's prompt cache (a 5-minute
    /// lifetime) from expiring, for that many minutes.
    fn keep_cache_warm(&mut self, cx: &mut Context<Self>) {
        let Some(minutes) = self.ws.config.cache_warm_minutes.filter(|m| *m > 0) else {
            return;
        };
        let generation = self.warm_generation;
        let session_id = self.session.id.clone();
        let until = Instant::now() + Duration::from_secs(minutes * 60);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(270)).await;
                if Instant::now() > until {
                    break;
                }
                // Stop once another turn starts or the tab shows another session.
                let request = this.update(cx, |view, _| {
                    if view.warm_generation != generation || view.running.is_some() || view.session.id != session_id {
                        return None;
                    }
                    let config = view.ws.turn_config(&view.selection).ok()?;
                    let ctx = view.ws.tool_context(&view.session.id, view.todos.clone(), None);
                    Some((config, view.session.messages.clone(), ctx))
                });
                let Ok(Some((config, history, ctx))) = request else { break };
                let warmed = crate::runtime::spawn(crate::agent::warm_cache(config, history, ctx)).await;
                match warmed {
                    Ok(Ok(usage)) => tracing::debug!(cached = usage.cache_read_tokens, "kept the prompt cache warm"),
                    Ok(Err(error)) => {
                        tracing::warn!(error = %format!("{error:#}"), "couldn't keep the prompt cache warm");
                        break;
                    }
                    Err(_) => break,
                }
            }
        })
        .detach();
    }

    /// ctrl-`: opens the terminal pane (a new shell if there's none or it exited),
    /// focuses it when it's open but not focused, and hides it when it is.
    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self
            .terminals
            .get(self.active_terminal)
            .is_some_and(|t| t.focus_handle(cx).is_focused(window));
        if self.terminal_open && focused {
            self.terminal_open = false;
            self.focus_prompt(window, cx);
            cx.notify();
            return;
        }
        if self
            .terminals
            .get(self.active_terminal)
            .is_some_and(|t| t.read(cx).exited)
        {
            self.remove_terminal(cx);
        }
        if self.terminals.is_empty() {
            self.new_terminal_tab(window, cx);
        } else {
            self.select_terminal(self.active_terminal, window, cx);
        }
    }

    pub(super) fn new_terminal_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use super::terminal::{TerminalEvent, TerminalPane};
        let pane = cx.new(|cx| TerminalPane::new(&self.ws.cwd, cx));
        cx.subscribe_in(
            &pane,
            window,
            |this, pane, event, window, cx| match *event {
                TerminalEvent::Docked => cx.notify(),
                TerminalEvent::Select(index) => this.select_terminal(index, window, cx),
                TerminalEvent::Close => {
                    if this.terminals.get(this.active_terminal) != Some(pane) {
                        return;
                    }
                    this.remove_terminal(cx);
                    if this.terminals.is_empty() {
                        this.terminal_open = false;
                        this.focus_prompt(window, cx);
                        cx.notify();
                    } else {
                        this.select_terminal(this.active_terminal, window, cx);
                    }
                }
            },
        )
        .detach();
        self.terminals.push(pane);
        self.select_terminal(self.terminals.len() - 1, window, cx);
    }

    fn remove_terminal(&mut self, cx: &mut Context<Self>) {
        let closed = self.terminals.remove(self.active_terminal);
        self.active_terminal = self
            .active_terminal
            .min(self.terminals.len().saturating_sub(1));
        if let Some(next) = self.terminals.get(self.active_terminal) {
            next.update(cx, |pane, cx| pane.copy_layout(closed.read(cx)));
        }
    }

    fn select_terminal(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.terminals.get(index) else {
            return;
        };
        let previous = self
            .terminals
            .get(self.active_terminal)
            .filter(|t| *t != pane);
        pane.update(cx, |pane, cx| {
            if let Some(previous) = previous {
                pane.copy_layout(previous.read(cx));
            }
            pane.activate(index, self.terminals.len());
        });
        self.active_terminal = index;
        self.terminal_open = true;
        window.focus(&pane.focus_handle(cx));
        cx.notify();
    }

    /// Starts or stops the web UI; when it starts, `announce` copies its link.
    #[cfg(feature = "web-ui")]
    pub(super) fn set_web_ui(&mut self, on: bool, announce: bool, cx: &mut Context<Self>) {
        if on && crate::org::get().disables("web_ui") {
            self.show_toast(crate::org::get().refusal("The web UI"), true, cx);
            return;
        }
        if !on {
            if let Some(server) = self.web.take() {
                server.stop();
            }
            self.show_toast("The web UI is off.", false, cx);
            return;
        }
        if self.web.is_some() {
            return;
        }
        let port = self.ws.config.web_ui_port.unwrap_or(7420);
        let options = crate::web::Options {
            project: self.ws.root.clone(),
            addr: std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            model: None,
            tls: None,
        };
        let task = crate::runtime::spawn(crate::web::start(options));
        cx.spawn(async move |this, cx| {
            let started = task.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = this.update(cx, |view, cx| match started {
                Ok(server) => {
                    if announce {
                        cx.write_to_clipboard(ClipboardItem::new_string(server.url.clone()));
                        view.show_toast(
                            format!("The web UI is on; its link is copied: {}", server.url),
                            false,
                            cx,
                        );
                    }
                    view.web = Some(server);
                }
                Err(error) => {
                    view.show_toast(format!("Couldn't start the web UI: {error:#}"), true, cx)
                }
            });
        })
        .detach();
    }

    /// `/web`: copies the web UI's link, starting it first when it's off.
    #[cfg(feature = "web-ui")]
    fn web_command(&mut self, cx: &mut Context<Self>) {
        match &self.web {
            Some(server) => {
                cx.write_to_clipboard(ClipboardItem::new_string(server.url.clone()));
                self.show_toast(
                    format!("Copied the web UI's link: {}", server.url),
                    false,
                    cx,
                );
            }
            None => self.set_web_ui(true, true, cx),
        }
    }

    /// Whether the left bar (mage / kanban) shows.
    pub(super) fn kanban_bar(&self) -> bool {
        cfg!(feature = "kanban") && crate::state::State::load().kanban == Some(true)
    }

    /// Switches between mage and the kanban (from the left bar).
    #[cfg(feature = "kanban")]
    pub(super) fn show_kanban(&mut self, show: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.showing_kanban = show;
        if show {
            let server = self.ws.config.kanban_server.clone();
            let workspace = cx.entity().downgrade();
            let view = self
                .kanban
                .get_or_insert_with(|| {
                    cx.new(|cx| super::kanban::KanbanView::new(workspace, server, cx))
                })
                .clone();
            window.focus(&view.focus_handle(cx));
        } else {
            self.focus_prompt(window, cx);
        }
        cx.notify();
    }

    /// Switches the kanban to another server (`None`: this computer's own boards), at
    /// once: the open kanban reconnects, and the agent's `kanban` tool uses it from the
    /// next turn.
    #[cfg(feature = "kanban")]
    pub(super) fn use_kanban_server(&mut self, server: Option<String>, cx: &mut Context<Self>) {
        self.ws.config.kanban_server = server.clone();
        self.kanban = None;
        if self.showing_kanban {
            let workspace = cx.entity().downgrade();
            self.kanban = Some(cx.new(|cx| super::kanban::KanbanView::new(workspace, server, cx)));
        }
        cx.notify();
    }

    /// The kanban server address field in Settings, made on first use (enter connects).
    #[cfg(feature = "kanban")]
    pub(super) fn kanban_server_input(&mut self, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(input) = &self.kanban_server_input {
            return input.clone();
        }
        let current = self.ws.config.kanban_server.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            let mut input = TextInput::new(false, "https://kanban.example.com", cx);
            input.set_text(current, cx);
            input
        });
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Submit) {
                this.connect_kanban_server(cx);
            }
        })
        .detach();
        self.kanban_server_input = Some(input.clone());
        input
    }

    /// Settings' Connect: saves the typed server as `kanban_server` and switches to it.
    #[cfg(feature = "kanban")]
    pub(super) fn connect_kanban_server(&mut self, cx: &mut Context<Self>) {
        let typed = self
            .kanban_server_input
            .as_ref()
            .map(|input| input.read(cx).text().to_owned())
            .unwrap_or_default();
        let address = match crate::kanban::server_address(&typed) {
            Ok(address) => address,
            Err(why) => {
                self.show_toast(why, true, cx);
                return;
            }
        };
        if let Some(input) = &self.kanban_server_input {
            input.update(cx, |input, cx| input.set_text(address.clone(), cx));
        }
        if let Err(error) =
            crate::config::set_user_top_value("kanban_server", address.as_str().into())
        {
            self.show_toast(format!("Couldn't save the server: {error:#}"), true, cx);
            return;
        }
        self.kanban_remote = false;
        self.use_kanban_server(Some(address.clone()), cx);
        self.show_toast(
            format!("Kanban: using {address}. Sign in on the kanban page."),
            false,
            cx,
        );
    }

    /// Send To Agent from the kanban: mage takes the column's cards in a new tab.
    #[cfg(feature = "kanban")]
    pub(crate) fn start_from_kanban(
        &mut self,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_kanban(false, window, cx);
        if !self.session.is_empty() && !self.new_tab(window, cx) {
            return;
        }
        self.submit_text(prompt, window, cx);
    }

    /// ctrl-x o: opens the prompt in the user's editor and takes back what they save.
    pub(super) fn open_editor(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_owned();
        let path = std::env::temp_dir().join(format!("mage-prompt-{}.md", self.session.id));
        if let Err(error) = std::fs::write(&path, &text) {
            self.show_toast(
                format!("Couldn't write {}: {error}", path.display()),
                true,
                cx,
            );
            return;
        }
        let Some(argv) = editor_command(&path) else {
            self.show_toast(
                "Set $VISUAL or $EDITOR to write prompts in your editor.",
                true,
                cx,
            );
            return;
        };
        self.show_toast(
            "Editing the prompt; save and close the editor to bring it back.",
            false,
            cx,
        );
        let task = crate::runtime::spawn(async move {
            tokio::task::spawn_blocking(move || {
                let status = crate::procs::command(&argv[0]).args(&argv[1..]).status();
                let text = std::fs::read_to_string(&path);
                let _ = std::fs::remove_file(&path);
                (status.map(|s| s.success()), text, argv[0].clone())
            })
            .await
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok((status, text, program))) = task.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| match (status, text) {
                (Ok(_), Ok(text)) => {
                    let text = text.trim_end().to_owned();
                    view.input.update(cx, |input, cx| input.set_text(text, cx));
                    cx.notify();
                }
                (Err(error), _) => {
                    view.show_toast(format!("Couldn't start {program}: {error}"), true, cx)
                }
                (_, Err(error)) => {
                    view.show_toast(format!("Couldn't read the prompt back: {error}"), true, cx)
                }
            });
        })
        .detach();
    }

    /// ctrl-x s and `/stash`: puts the prompt aside, or (on an empty prompt, or
    /// `/stash pop`) brings the last one back; `/stash list` shows them.
    pub(super) fn stash_prompt(&mut self, args: &str, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_owned();
        match args.trim() {
            "list" => {
                let listed = if self.stash.is_empty() {
                    "Nothing stashed.".to_owned()
                } else {
                    self.stash
                        .iter()
                        .rev()
                        .map(|t| {
                            t.lines()
                                .next()
                                .unwrap_or("")
                                .chars()
                                .take(60)
                                .collect::<String>()
                        })
                        .collect::<Vec<_>>()
                        .join(" \u{b7} ")
                };
                self.show_toast(listed, false, cx);
            }
            "pop" => self.unstash(cx),
            _ if text.is_empty() => self.unstash(cx),
            _ => {
                self.stash.push(text);
                self.input.update(cx, |input, cx| input.set_text("", cx));
                self.show_toast(
                    format!(
                        "Stashed ({}); ctrl-x s on an empty prompt brings it back.",
                        self.stash.len()
                    ),
                    false,
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn unstash(&mut self, cx: &mut Context<Self>) {
        match self.stash.pop() {
            Some(text) => self.input.update(cx, |input, cx| input.set_text(text, cx)),
            None => self.show_toast("Nothing stashed.", false, cx),
        }
    }

    /// `/goal <objective> | pause | resume | clear`.
    fn goal_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let tab = self.tab_id;
        match args.trim() {
            "" => {
                let text = match self.goals.get(&tab) {
                    Some(goal) => format!(
                        "Goal: {} (turn {} of {}{})",
                        goal.objective,
                        goal.turns,
                        goal.max_turns,
                        if goal.paused { ", paused" } else { "" }
                    ),
                    None => "No goal. Set one: /goal <objective>".into(),
                };
                self.show_toast(text, false, cx);
            }
            "pause" => {
                if let Some(goal) = self.goals.get_mut(&tab) {
                    goal.paused = true;
                    self.show_toast("Goal paused: /goal resume to go on.", false, cx);
                }
            }
            "resume" => {
                if let Some(goal) = self.goals.get_mut(&tab) {
                    goal.paused = false;
                    if self.running.is_none() {
                        self.judge_goal(None, cx);
                    }
                }
            }
            "clear" | "stop" => {
                if self.goals.remove(&tab).is_some() {
                    self.show_toast("Goal cleared.", false, cx);
                }
            }
            objective => {
                if self.running.is_some() {
                    self.show_toast("Wait for the reply to finish first.", true, cx);
                    return;
                }
                let mut goal = crate::goal::Goal::new(objective, self.ws.config.goal_max_turns);
                goal.turns = 1;
                let prompt = goal.first_prompt();
                self.goals.insert(tab, goal);
                self.start_turn(prompt, cx);
            }
        }
        cx.notify();
    }

    /// After a turn toward a goal: asks the judge, then goes on, stops or says so.
    fn judge_goal(
        &mut self,
        budget: Option<crate::providers::budget::InputBudget>,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tab_id;
        let Some(goal) = self.goals.get(&tab).cloned() else {
            return;
        };
        let config = match self.ws.turn_with_budget(&self.selection, budget) {
            Ok(config) => config,
            Err(error) => {
                self.show_toast(format!("{error:#}"), true, cx);
                return;
            }
        };
        let budget = config.budget.clone();
        let history = self.session.messages.clone();
        let session = self.session.id.clone();
        let task = crate::runtime::spawn(async move {
            crate::goal::judge(&config, &goal.objective, &history, &session).await
        });
        cx.spawn(async move |this, cx| {
            let Ok(verdict) = task.await else { return };
            let _ = this.update(cx, |view, cx| {
                view.on_goal_verdict(tab, verdict, budget, cx)
            });
        })
        .detach();
    }

    fn on_goal_verdict(
        &mut self,
        tab: u64,
        verdict: anyhow::Result<crate::goal::Verdict>,
        budget: crate::providers::budget::InputBudget,
        cx: &mut Context<Self>,
    ) {
        use crate::goal::Verdict;
        // Only for the tab in front, still idle, with the goal still set.
        if tab != self.tab_id || self.running.is_some() {
            return;
        }
        let Some(goal) = self.goals.get_mut(&tab) else {
            return;
        };
        if goal.paused {
            return;
        }
        let notice = match verdict {
            Ok(Verdict::Done(reason)) => {
                self.goals.remove(&tab);
                format!("Goal met: {reason}")
            }
            Ok(Verdict::Blocked(reason)) => {
                goal.paused = true;
                format!("Goal paused: it needs you: {reason}")
            }
            Err(error) => {
                goal.paused = true;
                format!("Goal paused: the judge failed: {error:#}")
            }
            Ok(Verdict::Continue(next)) => {
                if goal.turns >= goal.max_turns {
                    let turns = goal.turns;
                    self.goals.remove(&tab);
                    format!("Goal stopped after {turns} turns without being met.")
                } else {
                    goal.turns += 1;
                    let text = format!("Goal: turn {} of {}", goal.turns, goal.max_turns);
                    self.session.entries.push(Entry::Notice { text });
                    self.start_with_budget(next, Some(budget), cx);
                    return;
                }
            }
        };
        self.session.entries.push(Entry::Notice { text: notice });
        cx.notify();
    }

    /// `/loop <interval> <prompt>` and `/loop stop`.
    fn loop_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let tab = self.tab_id;
        let args = args.trim();
        if args.is_empty() || args == "stop" {
            let text = if self.loops.remove(&tab).is_some() {
                "Loop stopped."
            } else {
                "Send a prompt on a schedule: /loop 10m <prompt>; /loop stop ends it."
            };
            self.show_toast(text, false, cx);
            return;
        }
        let (every, prompt) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let Some(every) =
            crate::schedule::parse_interval(every).filter(|_| !prompt.trim().is_empty())
        else {
            self.show_toast(
                "Use /loop <interval> <prompt>, like /loop 10m check the build",
                true,
                cx,
            );
            return;
        };
        let prompt = prompt.trim().to_owned();
        self.loops
            .insert(tab, (every, prompt.clone(), Instant::now()));
        self.show_toast(
            format!("Every {}: {prompt} (/loop stop ends it)", humantime(every)),
            false,
            cx,
        );
        if self.running.is_none() {
            self.start_turn(prompt, cx);
        }
        // Checks every few seconds whether the next round is due, while the loop lasts.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let keep = this.update(cx, |view, cx| {
                    let Some((every, prompt, last)) = view.loops.get(&tab).cloned() else {
                        return false;
                    };
                    if view.tab_id == tab && view.running.is_none() && last.elapsed() >= every {
                        if let Some(entry) = view.loops.get_mut(&tab) {
                            entry.2 = Instant::now();
                        }
                        view.start_turn(prompt, cx);
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Starts the next queued message, if the tab is idle.
    pub(super) fn send_queued(&mut self, cx: &mut Context<Self>) {
        if self.running.is_none() && !self.queued.is_empty() {
            let next = self.queued.remove(0);
            let draft = std::mem::replace(&mut self.attachments, next.images);
            self.start_turn(next.text, cx);
            self.attachments.extend(draft);
        }
    }

    /// Tells the running turn something before its next step; idle, it's just sent.
    pub(super) fn send_aside(&mut self, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_owned();
        if text.is_empty() {
            self.show_toast(
                "Type a note first: /btw <note>, or ctrl-enter in the prompt",
                true,
                cx,
            );
            return;
        }
        if self
            .running
            .as_ref()
            .is_some_and(|r| r.step_settings.is_none())
            && !self.attachments.is_empty()
        {
            self.queued.push(FollowUp {
                text,
                images: std::mem::take(&mut self.attachments),
            });
            cx.notify();
            return;
        }
        match &self.running {
            Some(running) => {
                let mut urgent = running.asides.lock().unwrap();
                urgent.extend(running.next_step.take());
                urgent.push(FollowUp {
                    text,
                    images: std::mem::take(&mut self.attachments),
                });
                drop(urgent);
                self.show_toast("Sent: the model sees it before its next step", false, cx);
            }
            None => self.start_turn(text, cx),
        }
        cx.notify();
    }

    /// Copies the transcript's selected text. Returns false when none is selected.
    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.text_selection.text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast("Copied the selected text", false, cx);
        true
    }

    pub(super) fn show_usage(&mut self, cx: &mut Context<Self>) {
        let project = crate::memory::project_key(&self.ws.cwd);
        let session = crate::usage::get()
            .session_report(&self.session.id)
            .unwrap_or_else(|e| format!("Could not load session usage. {e}"));
        let report = format!("{session}\n{}", crate::usage::report(30, Some(&project)));
        self.diff_view = Some(super::undo::DiffView {
            title: "Usage".into(),
            lines: report.lines().map(|l| l.to_owned().into()).collect(),
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    /// Opens a background command from the sidebar: the whole command and the end of
    /// its output, in the scrolling overlay (esc or a click outside closes it).
    pub(super) fn show_background_shell(
        &mut self,
        shell: &crate::background::Shell,
        state: &str,
        cx: &mut Context<Self>,
    ) {
        self.diff_view = Some(super::undo::DiffView {
            title: format!("{} \u{b7} {state}", shell.id),
            lines: background_shell_lines(
                &shell.command,
                &std::fs::read(&shell.log).unwrap_or_default(),
            ),
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    /// Takes a queued message back out.
    pub(super) fn unqueue(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.queued.len() {
            self.queued.remove(index);
            cx.notify();
        }
    }

    pub(super) fn interrupt(&mut self, cx: &mut Context<Self>) {
        // Esc stops the speech first, when there is any.
        #[cfg(feature = "voice")]
        let stopped_speaking = self.stop_speaking();
        #[cfg(not(feature = "voice"))]
        let stopped_speaking = false;
        if stopped_speaking
            || self.settings_page.take().is_some()
            || self.stats.take().is_some()
            || self.diff_view.take().is_some()
        {
            cx.notify();
            return;
        }
        if !self.autocomplete.is_empty() {
            self.autocomplete.clear();
            cx.notify();
            return;
        }
        // A /compact in progress: the first press arms, the second cancels it.
        if self.running.is_none()
            && let Some((_, abort)) = &self.compacting
        {
            if self
                .esc_armed
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
            {
                abort.abort();
                self.esc_armed = None;
            } else {
                self.esc_armed = Some(Instant::now());
            }
            cx.notify();
            return;
        }
        let Some(running) = &self.running else {
            return;
        };
        // The first press arms, the second (within 2s) interrupts.
        if self
            .esc_armed
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
        {
            let _ = running.cancel.send(true);
            self.esc_armed = None;
        } else {
            self.esc_armed = Some(Instant::now());
        }
        cx.notify();
    }

    pub(super) fn copy_last(&mut self, cx: &mut Context<Self>) {
        let last = self
            .session
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::Assistant && !m.text().is_empty())
            .map(|m| m.text());
        match last {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.show_toast("Copied the last response.", false, cx);
            }
            None => self.show_toast("Nothing to copy yet.", true, cx),
        }
    }

    pub(super) fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast("Copied.", false, cx);
    }

    // ---- Selection ----

    pub(super) fn cycle_agent(&mut self, cx: &mut Context<Self>) {
        self.selection.agent = self.selection.agent.next();
        cx.notify();
    }

    pub(super) fn cycle_effort(&mut self, cx: &mut Context<Self>) {
        let next = self.selection.effort.next();
        self.set_effort(next, cx);
    }

    pub(super) fn cycle_recent_model(&mut self, cx: &mut Context<Self>) {
        if self.recent_models.len() < 2 {
            self.show_toast("No other recent model. Pick one with ctrl-x m.", false, cx);
            return;
        }
        let current = self.selection.model.clone();
        let index = self
            .recent_models
            .iter()
            .position(|m| Some(m) == current.as_ref())
            .map_or(0, |i| (i + 1) % self.recent_models.len());
        self.choose_model(self.recent_models[index].clone(), cx);
    }

    pub(super) fn set_model(&mut self, model: String, cx: &mut Context<Self>) {
        self.recent_models.retain(|m| m != &model);
        self.recent_models.insert(0, model.clone());
        self.recent_models.truncate(8);
        self.choose_model(model, cx);
    }

    fn choose_model(&mut self, model: String, cx: &mut Context<Self>) {
        crate::state::State::update(|s| s.model = Some(model.clone()));
        self.selection.model = Some(model);
        self.save_model_choice();
        cx.notify();
    }

    /// An explicit pick survives closing this tab without sending another message.
    fn save_model_choice(&mut self) {
        if !self.session.id.starts_with("sub-") {
            self.session.model_choice = ModelChoice::current(&self.selection);
            self.save_tab(self.tab_id);
        }
    }

    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.sidebar_visible(window, cx);
        self.sidebar.set(self.terminal_beside(cx), !shown);
        cx.notify();
    }

    fn terminal_beside(&self, cx: &gpui::App) -> bool {
        self.terminal_open
            && self
                .terminals
                .get(self.active_terminal)
                .is_some_and(|t| t.read(cx).dock.beside())
    }

    pub(super) fn sidebar_visible(&self, window: &Window, cx: &gpui::App) -> bool {
        !self.session.is_empty()
            && self.sidebar.visible(
                self.terminal_beside(cx),
                window.viewport_size().width > px(1100.),
            )
    }

    pub(super) fn scroll_by(&mut self, pages: f32, cx: &mut Context<Self>) {
        if let Some(page) = &self.tool_page {
            page.scroll
                .scroll_by(-page.scroll.viewport_bounds().size.height * pages * 0.9);
            cx.notify();
            return;
        }
        let height = self.scroll.viewport_bounds().size.height;
        // `pages` counts upward (page up is 1); the list scrolls down for positive distances.
        self.scroll.scroll_by(-height * pages * 0.9);
        self.follow = pages < 0. && self.transcript_at_end();
        cx.notify();
    }

    /// The last entry's bottom is on screen (as of the last frame).
    pub(super) fn transcript_at_end(&self) -> bool {
        let count = self.scroll.item_count();
        if count == 0 {
            return true;
        }
        let viewport = self.scroll.viewport_bounds();
        match self.scroll.bounds_for_item(count - 1) {
            Some(item) => item.bottom() <= viewport.bottom() + px(4.),
            None => false,
        }
    }

    // ---- Dialogs ----

    pub(super) fn open_picker(
        &mut self,
        kind: PickerKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, items, wide) = match kind {
            PickerKind::Model => ("Select model", self.model_items(), true),
            PickerKind::Effort => ("Reasoning effort", self.effort_items(), false),
            PickerKind::Agent => ("Select agent", self.agent_items(), false),
            PickerKind::Session => ("Sessions", self.session_items(), true),
            PickerKind::Directory => {
                let items = self.directory_items();
                if items.is_empty() {
                    return self.browse_directory(cx);
                }
                ("Change working directory", items, true)
            }
            PickerKind::Skill => ("Skills", self.skill_items(), true),
            PickerKind::Help => ("Keybindings", help_items(), false),
            PickerKind::Mcp => ("MCP servers", self.mcp_items(), true),
            PickerKind::Undo => ("Undo", self.undo_items(), true),
            PickerKind::Install => ("Install a language server", self.install_items(), true),
            PickerKind::Memory => ("Memory", self.memory_items(), true),
            PickerKind::MemoryAction => ("Memory", self.memory_action_items(), true),
            PickerKind::Extensions => ("Extensions", self.extension_items(), true),
            PickerKind::ExtensionAction => ("Extensions", self.extension_action_items(), false),
            PickerKind::PluginApproval => (
                "This plugin runs code on your machine",
                self.plugin_approval_items(),
                false,
            ),
            PickerKind::Recover => (
                "mage closed before these finished",
                self.recover_items(),
                true,
            ),
            PickerKind::Settings => ("Settings", self.settings_items(), true),
            PickerKind::SettingsValue => ("Settings", self.settings_value_items(cx), true),
        };
        let search = (kind == PickerKind::Session).then(|| {
            let root = self.ws.root.clone();
            let current = self.session.id.clone();
            move |query: &str| session_picker_items(Session::search(&root, query), &current, &root)
        });
        let picker = cx.new(|cx| {
            let picker = Picker::new(kind, title, items, wide, window, cx);
            match search {
                // Typing searches the conversations themselves, not just titles.
                Some(search) => picker.with_search(search),
                None => picker,
            }
        });
        let subscription = cx.subscribe_in(&picker, window, Self::on_picker_event);
        self.picker = Some((picker, subscription));
        cx.notify();
    }

    pub(super) fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.focus_prompt(window, cx);
        cx.notify();
    }

    fn on_picker_event(
        &mut self,
        _picker: &Entity<Picker>,
        event: &PickerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (kind, id) = match event {
            PickerEvent::Dismiss => {
                self.close_picker(window, cx);
                return;
            }
            PickerEvent::Delete(id) if id.starts_with("mem:") || id.starts_with("skill:") => {
                self.delete_memory(id, cx);
                return;
            }
            PickerEvent::Delete(id) => {
                self.delete_session(id, window, cx);
                return;
            }
            PickerEvent::TogglePin(id) => {
                self.toggle_pin(id, cx);
                // Re-list, keeping the picker open.
                self.close_picker(window, cx);
                self.open_picker(PickerKind::Session, window, cx);
                return;
            }
            PickerEvent::Rename(id) => {
                let id = id.clone();
                self.close_picker(window, cx);
                self.open_session(&id, window, cx);
                let title = self.session.title.clone();
                self.input.update(cx, |input, cx| {
                    input.set_text(format!("/rename {title}"), cx)
                });
                self.focus_prompt(window, cx);
                return;
            }
            PickerEvent::Confirm(kind, id) => (*kind, id.clone()),
        };
        self.close_picker(window, cx);
        match kind {
            PickerKind::Model => match id.strip_prefix("connect:") {
                Some("") => self.open_providers(None, window, cx),
                Some(provider) => self.open_providers(Some(provider.to_owned()), window, cx),
                None => self.set_model(id, cx),
            },
            PickerKind::Effort => {
                if let Some(effort) = Effort::parse(&id) {
                    self.set_effort(effort, cx);
                }
            }
            PickerKind::Agent => {
                if let Some(agent) = Agent::parse(&id) {
                    self.selection.agent = agent;
                }
            }
            PickerKind::Session => self.open_session(&id, window, cx),
            PickerKind::Directory if id.is_empty() => self.browse_directory(cx),
            PickerKind::Directory => self.change_dir(&id, cx),
            PickerKind::Skill => {
                self.input
                    .update(cx, |input, cx| input.set_text(format!("/{id} "), cx));
                self.autocomplete.clear();
            }
            PickerKind::Help => {}
            PickerKind::Undo => self.confirm_rewind(&id, cx),
            PickerKind::Memory => self.open_memory(&id, window, cx),
            PickerKind::MemoryAction => self.memory_action(&id, window, cx),
            PickerKind::Extensions => self.open_extension(&id, window, cx),
            PickerKind::ExtensionAction => self.extension_action(&id, window, cx),
            PickerKind::PluginApproval => self.plugin_approval_choice(&id, cx),
            PickerKind::Recover => self.recover(&id, window, cx),
            PickerKind::Settings => self.open_setting(&id, window, cx),
            PickerKind::SettingsValue => self.apply_setting(&id, window, cx),
            PickerKind::Install => {
                if id == "install" {
                    self.run_install(cx);
                } else {
                    self.pending_install = None;
                }
            }
            PickerKind::Mcp => {
                if let Some(name) = id.strip_prefix("signin:") {
                    self.sign_in_mcp(name.to_owned(), cx);
                } else if !id.is_empty() {
                    self.show_toast(format!("Reconnecting {id}…"), false, cx);
                    self.connect_mcp(Some(id), cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn model_items(&self) -> Vec<PickerItem> {
        let current = self.selection.model.clone().unwrap_or_default();
        let mut items = Vec::new();
        for recent in self.recent_models.iter().take(5) {
            items.push(PickerItem {
                id: recent.clone(),
                title: recent
                    .split_once('/')
                    .map_or(recent.as_str(), |(_, m)| m)
                    .to_owned(),
                description: recent.split_once('/').map(|(p, _)| p.to_owned()),
                category: Some("Recent".into()),
                current: *recent == current,
                ..Default::default()
            });
        }
        for provider in self.ws.registry.available() {
            if provider.models.is_empty() {
                items.push(PickerItem {
                    id: format!("connect:{}", provider.id),
                    title: "No models found: add them in Providers…".into(),
                    category: Some(provider.name.clone()),
                    ..Default::default()
                });
            }
            for model in &provider.models {
                let id = format!("{}/{}", provider.id, model.id);
                items.push(PickerItem {
                    current: id == current,
                    id,
                    title: model.id.clone(),
                    category: Some(provider.name.clone()),
                    ..Default::default()
                });
            }
        }
        for provider in self
            .ws
            .registry
            .providers
            .iter()
            .filter(|p| !p.available && !p.local)
        {
            items.push(PickerItem {
                id: format!("connect:{}", provider.id),
                title: format!("Connect {}…", provider.name),
                description: provider.note.clone(),
                category: Some("Connect a provider".into()),
                ..Default::default()
            });
        }
        items.push(PickerItem {
            id: "connect:".into(),
            title: "Manage providers…".into(),
            description: Some("API keys, cloud sign-in, local servers".into()),
            category: Some("Connect a provider".into()),
            footer: Some("ctrl-,".into()),
            ..Default::default()
        });
        items
    }

    pub(super) fn open_providers(
        &mut self,
        initial: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Providers is a section of the Settings page.
        self.open_settings_page(window, cx);
        let ws = &self.ws;
        let dialog = cx.new(|cx| {
            let mut dialog = ProvidersDialog::new(
                ws.cwd.clone(),
                ws.config.clone(),
                ws.registry.clone(),
                ws.http.clone(),
                initial,
                window,
                cx,
            );
            dialog.embedded = true;
            dialog
        });
        let subscription = cx.subscribe_in(&dialog, window, Self::on_providers_event);
        self.providers = Some((dialog, subscription));
        if let Some(page) = self.settings_page.as_mut() {
            page.section = "Providers";
        }
        cx.notify();
    }

    fn on_providers_event(
        &mut self,
        _dialog: &Entity<ProvidersDialog>,
        event: &ProvidersEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProvidersEvent::Dismiss => self.close_settings_page(window, cx),
            ProvidersEvent::Changed {
                config,
                registry,
                connected,
            } => {
                self.ws.config = (**config).clone();
                self.ws.registry = (**registry).clone();
                // Switch to the new provider when the current model can't be used.
                let current_ok =
                    self.selection.model.as_deref().is_some_and(|m| {
                        self.ws.registry.resolve(m).is_ok_and(|(p, _)| p.available)
                    });
                if !current_ok {
                    let pick = connected
                        .as_deref()
                        .and_then(|id| self.ws.registry.find(id))
                        .filter(|p| p.available)
                        .and_then(|p| p.models.first().map(|m| format!("{}/{}", p.id, m.id)))
                        .or_else(|| self.ws.registry.default_model());
                    if let Some(model) = pick {
                        self.set_model(model, cx);
                    }
                }
                cx.notify();
            }
        }
    }

    pub(super) fn effort_items(&self) -> Vec<PickerItem> {
        let descriptions = [
            "Medium if the model has it, otherwise the provider's default",
            "Least thinking (OpenAI-style models)",
            "Fast, light reasoning",
            "Balanced",
            "Thorough",
            "Very thorough (Claude)",
            "Maximum (Claude)",
        ];
        Effort::ALL
            .iter()
            .zip(descriptions)
            .map(|(effort, description)| PickerItem {
                id: effort.as_str().into(),
                title: effort.as_str().into(),
                description: Some(description.into()),
                current: *effort == self.selection.effort,
                ..Default::default()
            })
            .collect()
    }

    pub(super) fn agent_items(&self) -> Vec<PickerItem> {
        [
            (Agent::Build, "Full tools: edit files, run commands"),
            (Agent::Plan, "Read-only: investigate and plan"),
        ]
        .into_iter()
        .map(|(agent, description)| PickerItem {
            id: agent.name().to_lowercase(),
            title: agent.name().into(),
            description: Some(description.into()),
            current: agent == self.selection.agent,
            ..Default::default()
        })
        .collect()
    }

    fn session_items(&self) -> Vec<PickerItem> {
        session_picker_items(
            Session::list(&self.ws.root),
            &self.session.id,
            &self.ws.root,
        )
    }

    fn skill_items(&self) -> Vec<PickerItem> {
        self.ws
            .skills
            .iter()
            .map(|skill| PickerItem {
                id: skill.name.clone(),
                title: skill.name.clone(),
                description: Some(skill.description.clone()),
                footer: skill.user_only.then(|| "manual".into()),
                ..Default::default()
            })
            .collect()
    }
}

fn help_items() -> Vec<PickerItem> {
    KEYMAP
        .iter()
        .map(|(key, description)| PickerItem {
            id: String::new(),
            title: description.to_string(),
            footer: Some(key.to_string()),
            ..Default::default()
        })
        .collect()
}

/// Rows for the Sessions picker: grouped by day, with the subdirectory when a session
/// was started below the project root.
fn session_picker_items(
    sessions: Vec<crate::session::SessionSummary>,
    current: &str,
    root: &std::path::Path,
) -> Vec<PickerItem> {
    let today = chrono::Local::now().date_naive();
    sessions
        .into_iter()
        .map(|s| {
            let when = chrono::DateTime::from_timestamp(s.updated, 0)
                .map(|d| d.with_timezone(&chrono::Local))
                .unwrap_or_else(chrono::Local::now);
            let category = if s.pinned {
                "Pinned".to_owned()
            } else if when.date_naive() == today {
                "Today".to_owned()
            } else {
                when.format("%a %b %d %Y").to_string()
            };
            let subdir = s
                .cwd
                .strip_prefix(root)
                .ok()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.display().to_string());
            PickerItem {
                current: s.id == current,
                id: s.id,
                title: s.title,
                description: subdir,
                footer: Some(when.format("%H:%M").to_string()),
                category: Some(category),
                ..Default::default()
            }
        })
        .collect()
}

pub(super) fn humantime(every: Duration) -> String {
    let s = every.as_secs();
    if s.is_multiple_of(3600) {
        format!("{}h", s / 3600)
    } else if s.is_multiple_of(60) {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

/// The command that edits `path` and returns when the editor closes: $MAGE_EDITOR,
/// $VISUAL or $EDITOR, in a terminal window when it's a terminal editor.
fn editor_command(path: &std::path::Path) -> Option<Vec<String>> {
    let editor = ["MAGE_EDITOR", "VISUAL", "EDITOR"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|e| !e.trim().is_empty()))?;
    let on_path = |name: &str| {
        std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
    };
    editor_argv(&editor, path, std::env::var("TERMINAL").ok(), &on_path)
}

fn editor_argv(
    editor: &str,
    path: &std::path::Path,
    terminal_var: Option<String>,
    on_path: &dyn Fn(&str) -> bool,
) -> Option<Vec<String>> {
    let mut argv: Vec<String> = editor.split_whitespace().map(str::to_owned).collect();
    let program = std::path::Path::new(&argv[0])
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // GUI editors that return at once unless told to wait.
    match program.as_str() {
        "code" | "codium" | "cursor" | "zed" if !argv.iter().any(|a| a == "--wait") => {
            argv.push("--wait".into())
        }
        "subl" | "mate" if !argv.iter().any(|a| a == "-w") => argv.push("-w".into()),
        _ => {}
    }
    argv.push(path.display().to_string());
    let in_terminal = matches!(
        program.as_str(),
        "vi" | "vim"
            | "nvim"
            | "nano"
            | "micro"
            | "hx"
            | "helix"
            | "kak"
            | "joe"
            | "ne"
            | "mg"
            | "ed"
            | "emacs"
    ) && !(program == "emacs" && !argv.iter().any(|a| a == "-nw" || a == "-t"));
    if !in_terminal {
        return Some(argv);
    }
    let terminal = terminal_var.filter(|t| on_path(t)).or_else(|| {
        [
            "kitty",
            "alacritty",
            "wezterm",
            "foot",
            "ghostty",
            "konsole",
            "gnome-terminal",
            "xfce4-terminal",
            "xterm",
        ]
        .into_iter()
        .find(|t| on_path(t))
        .map(str::to_owned)
    })?;
    let mut wrapped: Vec<String> = match terminal.as_str() {
        "wezterm" => vec!["wezterm".into(), "start".into(), "--".into()],
        "gnome-terminal" => vec!["gnome-terminal".into(), "--wait".into(), "--".into()],
        "xfce4-terminal" => vec![
            "xfce4-terminal".into(),
            "--disable-server".into(),
            "-x".into(),
        ],
        "kitty" | "foot" => vec![terminal.clone()],
        "ghostty" => vec!["ghostty".into(), "-e".into()],
        other => vec![other.to_owned(), "-e".into()],
    };
    wrapped.extend(argv);
    Some(wrapped)
}

/// One step through the prompt history (`delta` -1 is up, to older prompts). Returns
/// the text to put in the prompt, if it changes. Going up from the prompt itself keeps
/// what was being typed in `draft`; coming back down past the newest prompt restores it.
fn history_step(
    history: &[String],
    pos: &mut Option<usize>,
    draft: &mut Option<String>,
    delta: isize,
    current: String,
) -> Option<String> {
    if history.is_empty() {
        return None;
    }
    let len = history.len() as isize;
    let next = match *pos {
        None if delta < 0 => {
            *draft = Some(current);
            len - 1
        }
        None => return None,
        Some(at) => at as isize + delta,
    };
    if next >= len {
        *pos = None;
        return Some(draft.take().unwrap_or_default());
    }
    let next = next.clamp(0, len - 1) as usize;
    *pos = Some(next);
    Some(history[next].clone())
}

/// Prompt history (up / down in the prompt), the last 200, in the database.
fn load_history() -> Vec<String> {
    crate::store::get()
        .kv("prompt_history")
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_history(history: &[String]) {
    let start = history.len().saturating_sub(200);
    if let Ok(text) = serde_json::to_string(&history[start..]) {
        crate::store::get().set_kv("prompt_history", text);
    }
}

impl MageView {
    /// Keeps the window title in step with the session and directory. GPUI's Wayland
    /// backend ignores the title given when the window opens, so it is set here.
    pub(super) fn sync_window_title(&mut self, window: &mut Window) {
        let mage = match crate::config::profile() {
            Some(profile) => format!("mage ({profile})"),
            None => "mage".to_owned(),
        };
        let title = if self.session.is_empty() {
            format!("{mage} — {}", self.ws.short_cwd())
        } else {
            format!("{} — {mage} — {}", self.session.title, self.ws.short_cwd())
        };
        if title != self.window_title {
            window.set_window_title(&title);
            self.window_title = title;
        }
    }
}

impl MageView {
    /// Remembers the window's size for the next launch, once resizing settles.
    fn on_window_resized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (bounds, maximized) = match window.window_bounds() {
            gpui::WindowBounds::Windowed(b) => (b, false),
            gpui::WindowBounds::Maximized(b) | gpui::WindowBounds::Fullscreen(b) => (b, true),
        };
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        self.resize_save = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            crate::state::State::update(|state| {
                state.window_maximized = maximized;
                // Keep the windowed size when maximized, to restore to it later.
                if !maximized {
                    state.window_width = Some(width);
                    state.window_height = Some(height);
                }
            });
        }));
    }

    /// Sets the effort and remembers it for the next launch.
    pub(super) fn set_effort(&mut self, effort: Effort, cx: &mut Context<Self>) {
        self.selection.effort = effort;
        crate::state::State::update(|state| state.effort = Some(effort));
        self.save_model_choice();
        cx.notify();
    }
}

impl MageView {
    /// Connects the MCP servers (or one of them) in the background.
    pub(super) fn connect_mcp(&mut self, server: Option<String>, cx: &mut Context<Self>) {
        let hub = self.ws.mcp.clone();
        if hub.is_empty() {
            return;
        }
        let task = crate::runtime::spawn(async move {
            match server {
                Some(name) => hub.connect(&name).await,
                None => hub.connect_all().await,
            }
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let _ = task.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// OAuth sign-in for an MCP server: opens the browser, waits for the callback,
    /// then reconnects.
    pub(super) fn sign_in_mcp(&mut self, name: String, cx: &mut Context<Self>) {
        let hub = self.ws.mcp.clone();
        let (url_tx, url_rx) = tokio::sync::oneshot::channel::<String>();
        let server = name.clone();
        let task = crate::runtime::spawn(async move {
            hub.sign_in(&server, move |url| {
                let _ = url_tx.send(url);
            })
            .await
        });
        self.show_toast(
            format!("Opening the browser to sign in to {name}…"),
            false,
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(url) = url_rx.await {
                let _ = this.update(cx, |_, cx| cx.open_url(&url));
            }
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(Ok(())) => view.show_toast(format!("Signed in to {name}."), false, cx),
                    Ok(Err(error)) => {
                        view.show_toast(format!("Sign-in to {name} failed: {error:#}"), true, cx)
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn mcp_items(&self) -> Vec<PickerItem> {
        let mut items: Vec<PickerItem> = self
            .ws
            .mcp
            .snapshot()
            .into_iter()
            .map(|server| {
                let description = match &server.status {
                    crate::mcp::Status::Connected => {
                        let mut text = format!("● connected · {} tools", server.tools);
                        if server.resources > 0 {
                            text.push_str(&format!(" · {} resources", server.resources));
                        }
                        if server.prompts > 0 {
                            text.push_str(&format!(" · {} prompts", server.prompts));
                        }
                        text
                    }
                    crate::mcp::Status::NeedsAuth => "! needs sign-in".into(),
                    crate::mcp::Status::Connecting => "⋯ connecting".into(),
                    crate::mcp::Status::Failed(why) => format!("✗ {why}"),
                    crate::mcp::Status::Disabled => "disabled".into(),
                };
                let needs_auth = server.status == crate::mcp::Status::NeedsAuth;
                PickerItem {
                    id: if needs_auth {
                        format!("signin:{}", server.name)
                    } else {
                        server.name.clone()
                    },
                    title: server.name,
                    description: Some(description),
                    footer: Some(format!(
                        "{} · enter {}",
                        server.transport,
                        if needs_auth { "signs in" } else { "reconnects" }
                    )),
                    ..Default::default()
                }
            })
            .collect();
        for &(id, label, _) in crate::mcp::studios() {
            if items.iter().any(|item| item.title == id) {
                continue;
            }
            items.push(PickerItem {
                id: format!("signin:{id}"),
                title: format!("Connect {label}"),
                description: Some("Create 3D assets using your account credits".into()),
                footer: Some("Enter opens sign-in in your browser".into()),
                ..Default::default()
            });
        }
        if items.is_empty() {
            items.push(PickerItem {
                title: "No MCP servers configured".into(),
                description: Some(
                    "Add [mcp.<name>] to ~/.config/mage/config.toml or a .mcp.json to the project"
                        .into(),
                ),
                disabled: true,
                ..Default::default()
            });
        }
        items
    }
}

impl ModelChoice {
    fn current(selection: &Selection) -> Self {
        Self {
            model: selection.model.clone(),
            effort: Some(selection.effort),
        }
    }

    /// Older sessions only recorded the last turn's model. Ignore a model whose
    /// provider is no longer configured, without losing the saved effort.
    fn resume(session: &Session, defaults: &Selection, registry: &Registry) -> Self {
        let saved = &session.model_choice;
        let model = saved.model.as_ref().unwrap_or(&session.model);
        Self {
            model: if registry.resolve(model).is_ok() {
                Some(model.clone())
            } else {
                defaults.model.clone()
            },
            effort: Some(saved.effort.unwrap_or(defaults.effort)),
        }
    }

    /// Explicit launch flags win for the initially active tab only.
    fn apply_overrides(&mut self, overrides: &Self) {
        if let Some(model) = &overrides.model {
            self.model = Some(model.clone());
        }
        if let Some(effort) = overrides.effort {
            self.effort = Some(effort);
        }
    }

    fn activate(self, selection: &mut Selection, registry: &Registry) {
        // Discovery may have finished while this tab was in the background.
        selection.model = self.model.or_else(|| registry.default_model());
        selection.effort = self.effort.unwrap_or_default();
    }
}

/// A tab that isn't showing: its session, any running turn, and view state.
pub(super) struct TabState {
    ws: Workspace,
    pub session: Session,
    model_choice: ModelChoice,
    pub running: Option<Running>,
    pub todos: Arc<Mutex<Vec<Todo>>>,
    pub expanded: HashSet<String>,
    pub session_rules: Arc<Mutex<Vec<String>>>,
    pub follow: bool,
    pub scroll: ListState,
    pub esc_armed: Option<Instant>,
    /// What was typed in the prompt but not sent.
    pub draft: String,
    /// Messages waiting for the running turn to end.
    pub queued: Vec<FollowUp>,
}

impl MageView {
    /// Takes the active tab's state out of the view, leaving a blank one in place.
    fn stash_active(&mut self, cx: &mut Context<Self>) -> TabState {
        let draft = self.input.read(cx).text().to_owned();
        // The list being stashed goes with its tab; the fresh one belongs to no session yet.
        self.transcript_for = (String::new(), 0);
        self.tool_page = None;
        TabState {
            ws: self.ws.clone(),
            session: std::mem::replace(&mut self.session, Session::new(&self.ws.cwd)),
            model_choice: ModelChoice::current(&self.selection),
            running: self.running.take(),
            todos: std::mem::take(&mut self.todos),
            session_rules: std::mem::take(&mut self.session_rules),
            expanded: std::mem::take(&mut self.expanded),
            follow: std::mem::replace(&mut self.follow, true),
            scroll: std::mem::replace(&mut self.scroll, new_transcript()),
            esc_armed: self.esc_armed.take(),
            draft,
            queued: std::mem::take(&mut self.queued),
        }
    }

    fn restore_active(&mut self, id: u64, tab: TabState, cx: &mut Context<Self>) {
        #[cfg(feature = "assist")]
        {
            self.assist = None;
        }
        self.tab_id = id;
        if let Some(index) = self.tab_order.iter().position(|t| *t == id) {
            self.tab_scroll.scroll_to_item(index);
        }
        if self.ws.cwd != tab.ws.cwd {
            self.ws = tab.ws;
            self.git = None;
            self.refresh_git(cx);
            self.discover_models(cx);
            self.connect_mcp(None, cx);
        }
        self.session = tab.session;
        tab.model_choice
            .activate(&mut self.selection, &self.ws.registry);
        self.running = tab.running;
        self.todos = tab.todos;
        self.session_rules = tab.session_rules;
        self.focus_approval = self.approvals.contains_key(&id);
        self.expanded = tab.expanded;
        self.follow = tab.follow;
        self.scroll = tab.scroll;
        // The restored list was built for this tab's session.
        self.transcript_for = (self.session.id.clone(), usize::MAX);
        self.esc_armed = tab.esc_armed;
        self.queued = tab.queued;
        self.autocomplete.clear();
        let draft = tab.draft;
        self.input.update(cx, |input, cx| input.set_text(draft, cx));
        // A turn that ended while the tab was in the background left these waiting.
        self.send_queued(cx);
        cx.notify();
    }

    fn fresh_tab(&self) -> TabState {
        TabState {
            ws: self.ws.clone(),
            session: Session::new(&self.ws.cwd),
            model_choice: ModelChoice::current(&self.selection),
            running: None,
            todos: Arc::default(),
            session_rules: Arc::default(),
            expanded: HashSet::new(),
            follow: true,
            scroll: new_transcript(),
            esc_armed: None,
            draft: String::new(),
            queued: Vec::new(),
        }
    }

    /// Replaces the active tab's conversation with one read from the store.
    pub(super) fn show_session(&mut self, session: Session) {
        self.tool_page = None;
        ModelChoice::resume(&session, &self.selection, &self.ws.registry)
            .activate(&mut self.selection, &self.ws.registry);
        *self.todos.lock().unwrap() = session.todos.clone();
        self.session = session;
        self.follow = true;
        self.expanded.clear();
    }

    /// Opens a subagent's stored transcript in a tab (read-only).
    pub(super) fn open_transcript(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tab_with_session(&id) {
            self.switch_tab(tab, window, cx);
            return;
        }
        match Session::load(&id) {
            Ok(session) => {
                if !self.new_tab(window, cx) {
                    return;
                }
                self.show_session(session);
                cx.notify();
            }
            Err(error) => {
                self.show_toast(format!("Couldn't open the transcript: {error}"), true, cx)
            }
        }
    }

    /// Opens an empty tab after the current one and switches to it. Returns false (with
    /// a toast) when `MAX_TABS` are already open.
    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tab_order.len() >= MAX_TABS {
            self.show_toast(
                format!("{MAX_TABS} tabs is the limit. Close one first (ctrl-d twice)."),
                true,
                cx,
            );
            return false;
        }
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let position = self
            .tab_order
            .iter()
            .position(|t| *t == self.tab_id)
            .map_or(self.tab_order.len(), |p| p + 1);
        self.tab_order.insert(position, id);
        let current = self.stash_active(cx);
        self.background.insert(self.tab_id, current);
        let fresh = self.fresh_tab();
        self.restore_active(id, fresh, cx);
        self.focus_prompt(window, cx);
        true
    }

    pub(super) fn switch_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if id == self.tab_id {
            return;
        }
        let Some(target) = self.background.remove(&id) else {
            return;
        };
        let current = self.stash_active(cx);
        self.background.insert(self.tab_id, current);
        self.restore_active(id, target, cx);
        self.focus_prompt(window, cx);
    }

    /// Moves to the next (`1`) or previous (`-1`) tab, wrapping around.
    pub(super) fn cycle_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.tab_order.len() as isize;
        if len < 2 {
            return;
        }
        let index = self
            .tab_order
            .iter()
            .position(|t| *t == self.tab_id)
            .unwrap_or(0) as isize;
        let next = self.tab_order[(index + delta).rem_euclid(len) as usize];
        self.switch_tab(next, window, cx);
    }

    /// Selects the tab at `index` (0-based), as ctrl-x 1..9 do.
    pub(super) fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.tab_order.get(index).copied() {
            self.switch_tab(id, window, cx);
        }
    }

    /// Closes a tab, stopping its turn if one is running. The last tab is replaced
    /// by an empty one rather than closed.
    pub(super) fn close_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if id != self.tab_id {
            if let Some(tab) = self.background.remove(&id) {
                crate::background::kill_session(&tab.session.id);
                crate::delegate::stop_session(&tab.session.id);
                if !tab.session.entries.is_empty() {
                    crate::hooks::fire(
                        &tab.ws.config,
                        &tab.ws.cwd,
                        &tab.session.id,
                        "SessionEnd",
                        Some("tab_closed"),
                        serde_json::json!({"reason": "tab_closed"}),
                        false,
                    );
                }
                if let Some(running) = &tab.running {
                    let _ = running.cancel.send(true);
                }
            }
            self.tab_order.retain(|t| *t != id);
            cx.notify();
            return;
        }
        crate::background::kill_session(&self.session.id);
        crate::delegate::stop_session(&self.session.id);
        if !self.session.entries.is_empty() {
            crate::hooks::fire(
                &self.ws.config,
                &self.ws.cwd,
                &self.session.id,
                "SessionEnd",
                Some("tab_closed"),
                serde_json::json!({"reason": "tab_closed"}),
                false,
            );
        }
        if let Some(running) = &self.running {
            let _ = running.cancel.send(true);
        }
        let index = self.tab_order.iter().position(|t| *t == id).unwrap_or(0);
        self.tab_order.retain(|t| *t != id);
        if self.tab_order.is_empty() {
            let new_id = self.next_tab_id;
            self.next_tab_id += 1;
            self.tab_order.push(new_id);
            let fresh = self.fresh_tab();
            self.restore_active(new_id, fresh, cx);
        } else {
            let next = self.tab_order[index.min(self.tab_order.len() - 1)];
            let target = self
                .background
                .remove(&next)
                .unwrap_or_else(|| self.fresh_tab());
            // The closed tab's state is dropped here.
            let _ = self.stash_active(cx);
            self.restore_active(next, target, cx);
        }
        self.focus_prompt(window, cx);
    }

    /// The tab already showing `session_id`, if any.
    pub(super) fn tab_with_session(&self, session_id: &str) -> Option<u64> {
        if self.session.id == session_id {
            return Some(self.tab_id);
        }
        self.background
            .iter()
            .find(|(_, t)| t.session.id == session_id)
            .map(|(id, _)| *id)
    }

    /// A turn's event for a tab that isn't showing.
    fn on_background_event(
        &mut self,
        tab: u64,
        event: AgentEvent,
        agent: Agent,
        model: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.background.get_mut(&tab) else {
            // The tab was closed; its turn has been told to stop.
            return;
        };
        state.session.apply(&event, agent, model);
        if let Some(running) = state.running.as_mut() {
            running.observe(&event);
        }
        if let AgentEvent::Done { .. } = event {
            if let Some(running) = state.running.take() {
                state.queued.splice(0..0, running.unread());
            }
            crate::recovery::clear(&state.session.id);
            state.esc_armed = None;
            state.session.todos = state.todos.lock().unwrap().clone();
            let title = state.session.title.clone();
            if let Err(error) = state.session.save() {
                self.show_toast(format!("Could not save the session: {error}"), true, cx);
            } else {
                let more = if state.queued.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({} queued, sent when you switch to it)",
                        state.queued.len()
                    )
                };
                self.show_toast(format!("Finished in another tab: {title}{more}"), false, cx);
            }
            self.refresh_git(cx);
        }
        cx.notify();
    }

    pub(super) fn tab_workspace(&self, id: u64) -> &Workspace {
        if id == self.tab_id {
            &self.ws
        } else {
            &self.background[&id].ws
        }
    }

    /// Title, running flag and active flag for each tab, in order.
    pub(super) fn tab_summaries(&self) -> Vec<(u64, String, bool, bool)> {
        self.tab_order
            .iter()
            .map(|id| {
                let (session, running) = if *id == self.tab_id {
                    (&self.session, self.running.is_some())
                } else {
                    match self.background.get(id) {
                        Some(t) => (&t.session, t.running.is_some()),
                        None => return (*id, "New session".to_owned(), false, false),
                    }
                };
                let title = if session.is_empty() {
                    "New session".to_owned()
                } else {
                    session.title.clone()
                };
                (*id, title, running, *id == self.tab_id)
            })
            .collect()
    }
}

impl MageView {
    /// Saves a tab's session (whatever changed since its last save).
    /// Summarizes the active tab's conversation now (`/compact`).
    fn compact_now(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = &self.running {
            let (doing, started) = match running.active_tool(&self.session) {
                Some((_, title, started)) => (
                    format!(
                        "`{}` has been running",
                        title.chars().take(80).collect::<String>()
                    ),
                    started,
                ),
                None => ("The reply has been running".to_owned(), running.started),
            };
            let note = format!(
                "Can't compact yet: {doing} for {}s. Press Esc to stop the turn, then /compact.",
                started.elapsed().as_secs()
            );
            let agent = self.selection.agent;
            let model = self.selection.model.clone().unwrap_or_default();
            self.session
                .apply(&crate::agent::AgentEvent::Notice(note), agent, &model);
            cx.notify();
            return;
        }
        if self.compacting.is_some() {
            self.show_toast(
                "Already compacting: see the line above the prompt.",
                false,
                cx,
            );
            return;
        }
        if self.session.messages.len() < 2 {
            self.show_toast("Nothing to compact yet.", false, cx);
            return;
        }
        let config = match self.ws.turn_config(&self.selection) {
            Ok(config) => config,
            Err(error) => {
                self.show_toast(format!("{error:#}"), true, cx);
                return;
            }
        };
        let tab = self.tab_id;
        let history = self.session.messages.clone();
        let before = self
            .session
            .context_tokens
            .max(crate::agent::estimate_tokens(&history));
        let client = self.ws.http.clone();
        let session_id = self.session.id.clone();
        let cwd = self.ws.cwd.clone();
        let task = crate::runtime::spawn(async move {
            config.budget.bind(&session_id);
            let (messages, usage) = crate::agent::compact(&config, &history, &[], &client).await?;
            let cost = crate::agent::log_usage(&config, &session_id, &cwd, &usage);
            anyhow::Ok((messages, cost))
        });
        self.compacting = Some((Instant::now(), task.abort_handle()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let Ok(result) = task.await else {
                // Cancelled with Esc (or the task failed to run).
                let _ = this.update(cx, |view, cx| {
                    view.compacting = None;
                    view.show_toast(
                        "Compaction cancelled; the conversation is unchanged.",
                        false,
                        cx,
                    );
                    cx.notify();
                });
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.compacting = None;
                let mut cost = None;
                let event = match result {
                    Ok((messages, spent)) => {
                        cost = spent;
                        crate::agent::AgentEvent::Compacted { messages, before }
                    }
                    Err(error) => {
                        crate::agent::AgentEvent::Error(format!("Couldn't compact: {error:#}"))
                    }
                };
                let agent = view.selection.agent;
                let model = view.selection.model.clone().unwrap_or_default();
                let session = if tab == view.tab_id {
                    Some(&mut view.session)
                } else {
                    view.background.get_mut(&tab).map(|t| &mut t.session)
                };
                if let Some(session) = session {
                    session.apply(&event, agent, &model);
                    if let Some(cost) = cost {
                        session.apply(&crate::agent::AgentEvent::Cost(cost), agent, &model);
                    }
                }
                view.save_tab(tab);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn save_tab(&mut self, tab: u64) {
        let session = if tab == self.tab_id {
            Some(&mut self.session)
        } else {
            self.background.get_mut(&tab).map(|t| &mut t.session)
        };
        if let Some(session) = session {
            let _ = session.save();
        }
    }
}

/// The sessions open in tabs for one project, saved when mage quits.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct OpenTabs {
    sessions: Vec<String>,
    active: Option<String>,
    // Empty sessions have no database row. Distinguish them from deleted sessions.
    #[serde(default)]
    empty: Vec<String>,
    #[serde(default)]
    folders: HashMap<String, std::path::PathBuf>,
}

impl OpenTabs {
    fn push(&mut self, session: &Session, cwd: &std::path::Path, active: bool) {
        self.folders.insert(session.id.clone(), cwd.to_owned());
        self.sessions.push(session.id.clone());
        if session.is_empty() && session.messages.is_empty() {
            self.empty.push(session.id.clone());
        }
        if active {
            self.active = Some(session.id.clone());
        }
    }

    fn restore(
        &self,
        cwd: &std::path::Path,
        load: impl Fn(&str) -> Option<Session>,
    ) -> Vec<(Session, std::path::PathBuf, bool)> {
        self.sessions
            .iter()
            .filter_map(|id| {
                let cwd = self.folders.get(id).map_or(cwd, |path| path.as_path());
                let session = if self.empty.contains(id) {
                    Session::new(cwd)
                } else {
                    load(id)?
                };
                Some((session, cwd.to_owned(), self.active.as_ref() == Some(id)))
            })
            .take(MAX_TABS)
            .collect()
    }
}

impl MageView {
    /// Saves every tab and remembers which sessions were open, for next time.
    pub(super) fn before_quit(&mut self, _cx: &mut Context<Self>) {
        let _ = self.session.save();
        for tab in self.background.values_mut() {
            let _ = tab.session.save();
        }
        let mut open = OpenTabs::default();
        for id in &self.tab_order {
            let session = if *id == self.tab_id {
                &self.session
            } else {
                match self.background.get(id) {
                    Some(tab) => &tab.session,
                    None => continue,
                }
            };
            open.push(session, &self.tab_workspace(*id).cwd, *id == self.tab_id);
        }
        if let Ok(text) = serde_json::to_string(&open) {
            crate::store::get().set_kv(&self.tabs_key, text);
        }
    }

    /// Reopens the tabs this project had open last time.
    fn restore_tabs(&mut self, overrides: &ModelChoice, cx: &mut Context<Self>) {
        let Some(open) = crate::store::get()
            .kv(&self.tabs_key)
            .and_then(|text| serde_json::from_str::<OpenTabs>(&text).ok())
        else {
            return;
        };
        let sessions = open.restore(&self.ws.cwd, |id| Session::load(id).ok());
        if sessions.is_empty() {
            return;
        }
        let mut workspaces = HashMap::from([(self.ws.cwd.clone(), self.ws.clone())]);
        self.tab_order.clear();
        let mut active_state = None;
        for (session, cwd, is_active) in sessions {
            if !workspaces.contains_key(&cwd) {
                let Ok(ws) = Workspace::load(&cwd) else {
                    continue;
                };
                workspaces.insert(cwd.clone(), ws);
            }
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            self.tab_order.push(id);
            let mut tab = self.fresh_tab();
            tab.ws = workspaces[&cwd].clone();
            *tab.todos.lock().unwrap() = session.todos.clone();
            tab.model_choice = ModelChoice::resume(&session, &self.selection, &tab.ws.registry);
            tab.session = session;
            if is_active && active_state.is_none() {
                active_state = Some((id, tab));
            } else {
                self.background.insert(id, tab);
            }
        }
        if self.tab_order.is_empty() {
            self.tab_order.push(self.tab_id);
            return;
        }
        let (id, mut tab) = active_state.unwrap_or_else(|| {
            let first = self.tab_order[0];
            (first, self.background.remove(&first).expect("first tab"))
        });
        tab.model_choice.apply_overrides(overrides);
        self.restore_active(id, tab, cx);
    }
}

impl MageView {
    /// Deletes a saved session from the Sessions picker. A session open in a tab is
    /// closed first; one with a running turn is left alone.
    fn delete_session(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_with_session(id) {
            let running = if tab == self.tab_id {
                self.running.is_some()
            } else {
                self.background
                    .get(&tab)
                    .is_some_and(|t| t.running.is_some())
            };
            if running {
                self.show_toast("That session is running. Stop it first.", true, cx);
                return;
            }
            self.close_tab(tab, window, cx);
        }
        crate::store::get().delete_session(id);
        if let Some((picker, _)) = &self.picker {
            picker.update(cx, |picker, cx| picker.remove_item(id, cx));
            window.focus(&picker.focus_handle(cx));
        }
        self.show_toast("Session deleted.", false, cx);
    }
}

/// How the user answered an approval card.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ApprovalChoice {
    Once,
    Session,
    Always,
    Deny,
    /// Apply only the ticked hunks.
    Partial,
}

/// Commands that only exist in some builds.
pub(super) fn command_available(name: &str) -> bool {
    match name {
        "yolo" => cfg!(feature = "yolo"),
        "sandbox" => !cfg!(feature = "force-sandbox"),
        _ => true,
    }
}

impl MageView {
    fn on_approval_request(
        &mut self,
        tab: u64,
        request: agent::ApprovalRequest,
        cx: &mut Context<Self>,
    ) {
        if tab == self.tab_id {
            self.tool_page = None;
            self.focus_approval = true;
        }
        if !self.window_active {
            // Best effort: a desktop notification when mage isn't in front.
            let summary = crate::tools::title(&request.tool, &request.input);
            let _ = crate::procs::command("notify-send")
                .args([
                    "--app-name=mage",
                    if request.tool == "question" {
                        "mage has a question"
                    } else {
                        "mage needs your approval"
                    },
                    &summary,
                ])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
        // The model's questions: nothing picked yet.
        if request.tool == "question" {
            let n = crate::tools::questions(&request.input).len();
            self.question_picks.insert(tab, vec![Vec::new(); n]);
        }
        // File changes are shown hunk by hunk, each one ticked to start with.
        self.review_hunks.remove(&tab);
        // Several files at once (review mode) are listed file by file.
        let changes: Vec<(String, serde_json::Value)> = match request.tool.as_str() {
            "edit" | "write" => vec![(request.tool.clone(), request.input.clone())],
            "review_batch" => request.input["changes"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|c| {
                            (
                                c["tool"].as_str().unwrap_or_default().to_owned(),
                                c["input"].clone(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut hunks: Vec<(String, crate::review::Hunk)> = Vec::new();
        for (tool, input) in &changes {
            if let Some(proposal) = crate::review::proposal(tool, input, &self.ws.cwd) {
                let path = input["path"].as_str().unwrap_or_default().to_owned();
                for hunk in crate::review::hunks(&proposal.old, &proposal.new) {
                    hunks.push((path.clone(), hunk));
                }
            }
        }
        if !hunks.is_empty() {
            let ticked = vec![true; hunks.len()];
            self.review_hunks.insert(tab, (hunks, ticked));
        }
        self.approvals.insert(tab, request);
        cx.notify();
    }

    pub(super) fn answer_approval(
        &mut self,
        choice: ApprovalChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.approval_expanded.remove(&self.tab_id);
        let Some(request) = self.approvals.remove(&self.tab_id) else {
            return;
        };
        // The model's questions: yes sends the picks and whatever is in the prompt.
        if request.tool == "question" {
            let picks = self.question_picks.remove(&self.tab_id).unwrap_or_default();
            let answer = match choice {
                ApprovalChoice::Deny => crate::policy::Answer::Deny(None),
                _ => {
                    let typed = self.input.read(cx).text().to_owned();
                    self.input.update(cx, |input, cx| input.set_text("", cx));
                    crate::policy::Answer::Answered(crate::tools::answers_text(
                        &request.input,
                        &picks,
                        &typed,
                    ))
                }
            };
            let _ = request.respond.send(answer);
            self.focus_prompt(window, cx);
            cx.notify();
            return;
        }
        let review = self.review_hunks.remove(&self.tab_id);
        // Without a rule to offer (commits), every yes is a yes for this time only.
        let choice = match choice {
            ApprovalChoice::Session | ApprovalChoice::Always if request.suggestion.is_empty() => {
                ApprovalChoice::Once
            }
            other => other,
        };
        let answer = match choice {
            ApprovalChoice::Once => crate::policy::Answer::Once,
            ApprovalChoice::Session => crate::policy::Answer::Session(request.suggestion.clone()),
            ApprovalChoice::Always => {
                match crate::config::add_permission_rule(&self.ws.cwd, "allow", &request.suggestion)
                {
                    Ok(path) => {
                        self.ws
                            .config
                            .permissions
                            .allow
                            .push(request.suggestion.clone());
                        let shown = crate::tools::display_path(&self.ws.cwd, &path);
                        self.show_toast(
                            format!("Saved `{}` to {shown}", request.suggestion),
                            false,
                            cx,
                        );
                    }
                    Err(error) => {
                        self.show_toast(format!("Couldn't save the rule: {error:#}"), true, cx)
                    }
                }
                crate::policy::Answer::Always(request.suggestion.clone())
            }
            ApprovalChoice::Deny => crate::policy::Answer::Deny(None),
            ApprovalChoice::Partial => match review {
                Some((_, ticked)) if ticked.iter().all(|t| *t) => crate::policy::Answer::Once,
                Some((_, ticked)) if ticked.iter().any(|t| *t) => {
                    crate::policy::Answer::Partial(ticked)
                }
                _ => crate::policy::Answer::Deny(Some(
                    "the user rejected every part of this change".into(),
                )),
            },
        };
        let _ = request.respond.send(answer);
        self.focus_prompt(window, cx);
        cx.notify();
    }

    pub(super) fn set_mode(&mut self, mode: crate::policy::Mode, cx: &mut Context<Self>) {
        #[cfg(feature = "yolo")]
        if mode == crate::policy::Mode::Yolo && crate::org::get().disables("yolo") {
            self.show_toast(crate::org::get().refusal("YOLO mode"), true, cx);
            return;
        }
        self.selection.mode = mode;
        // A turn already running switches too, from its next tool call.
        if let Some(running) = &self.running {
            *running.mode.lock().unwrap_or_else(|e| e.into_inner()) = mode;
        }
        // And what it's waiting on is asked again: allowed if the new mode would allow it.
        let allowed = self.approvals.get(&self.tab_id).is_some_and(|request| {
            !matches!(request.tool.as_str(), "question" | "review_batch")
                && matches!(
                    crate::policy::Policy::new(
                        &self.ws.config.permissions,
                        &self.ws.cwd,
                        mode,
                        crate::policy::Sandbox::resolve(&self.ws.config.permissions)
                            .for_mode(mode)
                            .active(),
                    )
                    .with_session_rules(&self.session_rules.lock().unwrap())
                    .check(&request.tool, &request.input),
                    crate::policy::Decision::Allow
                )
        });
        if allowed && let Some(request) = self.approvals.remove(&self.tab_id) {
            self.approval_expanded.remove(&self.tab_id);
            self.review_hunks.remove(&self.tab_id);
            let _ = request.respond.send(crate::policy::Answer::Once);
        }
        self.show_toast(format!("Permission mode: {}", mode.label()), false, cx);
        cx.notify();
    }

    pub(super) fn toggle_yolo(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "yolo")]
        {
            let next = if self.selection.mode == crate::policy::Mode::Yolo {
                crate::policy::Mode::Normal
            } else {
                crate::policy::Mode::Yolo
            };
            self.set_mode(next, cx);
        }
        #[cfg(not(feature = "yolo"))]
        self.show_toast("This build doesn't include YOLO mode.", true, cx);
    }

    pub(super) fn toggle_sandbox(&mut self, network: bool, cx: &mut Context<Self>) {
        let sandbox = crate::policy::Sandbox::resolve(&self.ws.config.permissions);
        if !network && sandbox.forced {
            self.show_toast("This build always sandboxes shell commands.", true, cx);
            return;
        }
        let text = if network {
            let on = !sandbox.network;
            crate::state::State::update(|s| s.sandbox_network = Some(on));
            if cfg!(windows) && !on {
                "Sandbox network: blocked. Windows can't block it in the sandbox, so commands \
                 will ask first"
                    .to_owned()
            } else {
                format!(
                    "Sandbox network: {}",
                    if on { "allowed" } else { "blocked" }
                )
            }
        } else {
            let on = !sandbox.wanted;
            crate::state::State::update(|s| s.sandbox = Some(on));
            if on && !sandbox.available {
                format!(
                    "Sandbox on, but {}: commands will ask instead",
                    sandbox.missing()
                )
            } else {
                format!("Sandbox: {}", if on { "on" } else { "off" })
            }
        };
        let note = if self.running.is_some() {
            " (from the next message)"
        } else {
            ""
        };
        self.show_toast(format!("{text}{note}"), false, cx);
    }
}

/// How well `query` fuzzy-matches a file path (None: not at all). Matches in the file
/// name count most, then runs of consecutive characters.
fn file_score(query: &str, path: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let lower = path.to_lowercase();
    let name_start = lower.rfind('/').map_or(0, |i| i + 1);
    if let Some(i) = lower[name_start..].find(query) {
        return Some(2000 - i as i32);
    }
    if let Some(i) = lower.find(query) {
        return Some(1000 - i as i32);
    }
    let mut score = 0;
    let mut last: Option<usize> = None;
    let mut chars = lower.char_indices();
    for q in query.chars() {
        let (i, _) = chars.find(|(_, c)| *c == q)?;
        score += match last {
            Some(l) if i == l + 1 => 8,
            _ => 1,
        } + if i >= name_start { 2 } else { 0 };
        last = Some(i);
    }
    Some(score)
}

impl MageView {
    /// The project's files (respecting .gitignore), cached for a few seconds.
    fn project_files(&mut self) -> std::sync::Arc<Vec<String>> {
        if let Some((at, files)) = &self.file_cache
            && at.elapsed() < Duration::from_secs(10)
        {
            return files.clone();
        }
        let root = self.ws.root.clone();
        let files: Vec<String> = ignore::WalkBuilder::new(&root)
            .build()
            .flatten()
            .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
            .filter_map(|e| {
                e.path()
                    .strip_prefix(&root)
                    .ok()
                    .map(|p| p.display().to_string())
            })
            .take(50_000)
            .collect();
        let files = std::sync::Arc::new(files);
        self.file_cache = Some((Instant::now(), files.clone()));
        files
    }
}

impl MageView {
    /// Ticks or unticks one hunk of the file change waiting on approval.
    /// Picks (or unpicks) option `option` of question `question`; a single-choice
    /// question keeps only the newest pick.
    pub(super) fn toggle_pick(&mut self, question: usize, option: usize, cx: &mut Context<Self>) {
        let multiple = self
            .approvals
            .get(&self.tab_id)
            .and_then(|r| crate::tools::questions(&r.input).get(question).map(|q| q.2))
            .unwrap_or(false);
        if let Some(picks) = self
            .question_picks
            .get_mut(&self.tab_id)
            .and_then(|p| p.get_mut(question))
        {
            if let Some(at) = picks.iter().position(|p| *p == option) {
                picks.remove(at);
            } else if multiple {
                picks.push(option);
            } else {
                *picks = vec![option];
            }
            cx.notify();
        }
    }

    pub(super) fn toggle_hunk(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((_, ticked)) = self.review_hunks.get_mut(&self.tab_id)
            && let Some(t) = ticked.get_mut(index)
        {
            *t = !*t;
            cx.notify();
        }
    }
}

impl MageView {
    /// `/export [html]`: saves the session to share. Markdown is also copied; HTML opens
    /// in the browser.
    /// `/import <file> | claude-code | codex`: brings a session in and opens it here.
    fn import_session(&mut self, args: &str, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.ws.root.clone();
        let source = if args.trim().is_empty() {
            "claude-code"
        } else {
            args.trim()
        };
        let imported = crate::transfer::resolve_source(source, &root).and_then(|path| {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
            let mut session = crate::transfer::import(&text, &root)?;
            session.save()?;
            // Saves are written in the background; opening it reads it back.
            crate::store::get().flush();
            Ok(session)
        });
        match imported {
            Ok(session) => {
                self.open_session(&session.id, window, cx);
                self.show_toast(
                    format!("Imported \u{201c}{}\u{201d}.", session.title),
                    false,
                    cx,
                );
            }
            Err(error) => self.show_toast(format!("Couldn't import: {error:#}"), true, cx),
        }
    }

    /// `/move <dir>`: moves this session to another project.
    fn move_session(&mut self, args: &str, cx: &mut Context<Self>) {
        let dir = args.trim();
        if dir.is_empty() {
            self.show_toast("Use /move <dir>.", true, cx);
            return;
        }
        let dir = crate::tools::resolve_path(&self.ws.cwd, dir);
        let _ = self.session.save();
        match std::fs::canonicalize(&dir)
            .map_err(anyhow::Error::from)
            .and_then(|dir| crate::transfer::move_session(&self.session.id, &dir).map(|s| (dir, s)))
        {
            Ok((dir, moved)) => {
                self.session.cwd = moved.cwd;
                self.show_toast(
                    format!("Moved to {}; it's listed there from now on.", dir.display()),
                    false,
                    cx,
                );
            }
            Err(error) => self.show_toast(format!("Couldn't move: {error:#}"), true, cx),
        }
    }

    fn export_session(&mut self, args: &str, cx: &mut Context<Self>) {
        if self.session.entries.is_empty() {
            self.show_toast("Nothing to export yet.", false, cx);
            return;
        }
        if args.trim().eq_ignore_ascii_case("json") {
            let path = crate::config::data_dir()
                .join("exports")
                .join(format!("{}.json", self.session.id));
            let written = std::fs::create_dir_all(path.parent().expect("has a parent"))
                .and_then(|_| std::fs::write(&path, crate::transfer::to_json(&self.session)));
            match written {
                Ok(()) => self.show_toast(
                    format!(
                        "Saved {} (a full copy: nothing is redacted)",
                        path.display()
                    ),
                    false,
                    cx,
                ),
                Err(error) => self.show_toast(format!("Couldn't export: {error}"), true, cx),
            }
            return;
        }
        let html = args.trim().eq_ignore_ascii_case("html");
        match crate::export::save(&self.session, html) {
            Ok((path, redacted)) => {
                let note = if redacted > 0 {
                    format!(" ({redacted} secret-looking item(s) redacted)")
                } else {
                    String::new()
                };
                if html {
                    cx.open_url(&format!("file://{}", path.display()));
                    self.show_toast(format!("Saved {}{note}", path.display()), false, cx);
                } else {
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                    self.show_toast(
                        format!("Copied as Markdown and saved {}{note}", path.display()),
                        false,
                        cx,
                    );
                }
            }
            Err(error) => self.show_toast(format!("Couldn't export: {error:#}"), true, cx),
        }
    }
}

/// A fresh transcript list (entries are added as the session grows).
pub(super) fn new_transcript() -> ListState {
    ListState::new(0, ListAlignment::Top, px(1200.))
}

impl MageView {
    /// With `update_check = true`: once a day, a notice when a newer mage is out.
    fn check_for_update(&mut self, cx: &mut Context<Self>) {
        if !cfg!(feature = "cloud") || self.ws.config.update_check == Some(false) {
            return;
        }
        let http = self.ws.http.clone();
        let task =
            crate::runtime::spawn(async move { crate::update::check_at_launch(&http).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Some(available)) = task.await {
                let _ = this.update(cx, |view, cx| {
                    view.update = Some(UpdateState::Available(available));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The title bar's update button: installs the update where this copy can update
    /// itself, else opens the release page; once installed, restarts into it.
    pub(super) fn update_clicked(&mut self, cx: &mut Context<Self>) {
        match self.update.clone() {
            Some(UpdateState::Available(available)) => {
                if !crate::update::can_self_update() {
                    cx.open_url(&available.url);
                    let how = match crate::update::install_kind() {
                        Ok(crate::update::Install::Nix) => {
                            "This mage was installed with Nix: update it through Nix."
                        }
                        Ok(crate::update::Install::Development) => {
                            "This is a development build: pull and build to update."
                        }
                        _ => "Download it from the release page.",
                    };
                    self.show_toast(
                        format!("mage {} is out. {how}", available.version),
                        false,
                        cx,
                    );
                    return;
                }
                self.update = Some(UpdateState::Installing(available.clone()));
                let http = self.ws.http.clone();
                let task =
                    crate::runtime::spawn(async move { crate::update::install_newer(&http).await });
                cx.spawn(async move |this, cx| {
                    let result = task.await.map_err(anyhow::Error::from).and_then(|r| r);
                    let _ = this.update(cx, |view, cx| {
                        match result {
                            Ok(Some(_)) => view.update = Some(UpdateState::Ready(available)),
                            // The release went away since the check: nothing to do.
                            Ok(None) => {
                                view.update = None;
                                view.show_toast("You have the latest mage.", false, cx);
                            }
                            Err(error) => {
                                view.update = Some(UpdateState::Available(available));
                                view.show_toast(format!("Couldn't update: {error:#}"), true, cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Some(UpdateState::Ready(_)) => {
                if self
                    .tab_summaries()
                    .iter()
                    .any(|(_, _, running, _)| *running)
                {
                    self.show_toast(
                        "A turn is still running: restart when it's done (the update is installed).",
                        true,
                        cx,
                    );
                    return;
                }
                let Some(program) = crate::update::updated_program() else {
                    return;
                };
                // The same arguments (the project, the model), in the new version.
                match crate::procs::command(&program)
                    .args(std::env::args_os().skip(1))
                    .spawn()
                {
                    Ok(_) => cx.quit(),
                    Err(error) => self.show_toast(
                        format!("Couldn't start {}: {error}", program.display()),
                        true,
                        cx,
                    ),
                }
            }
            Some(UpdateState::Installing(_)) | None => {}
        }
        cx.notify();
    }
}

/// A newer mage, and how far installing it has got (the title bar's update button).
#[derive(Clone, Debug)]
pub(super) enum UpdateState {
    Available(crate::update::Available),
    Installing(crate::update::Available),
    /// Installed: restarting runs it.
    Ready(crate::update::Available),
}

/// A file change waiting on approval: each hunk with its file, and which are ticked.
pub(super) type ReviewHunks = (Vec<(String, crate::review::Hunk)>, Vec<bool>);

impl MageView {
    /// Opens a saved session in this tab (or switches to the tab that has it open).
    pub(super) fn open_session(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_with_session(id) {
            self.switch_tab(tab, window, cx);
        } else if self.running.is_some() {
            self.show_toast("Wait for the turn to finish first.", true, cx);
        } else {
            match Session::load(id) {
                Ok(session) => self.show_session(session),
                Err(error) => self.show_toast(format!("{error}"), true, cx),
            }
        }
        cx.notify();
    }

    /// The project's last few sessions, newest first, for the start screen.
    pub(super) fn recent_sessions(&mut self) -> Vec<crate::session::SessionSummary> {
        let root = self.ws.root.clone();
        let key = format!("{}\n{}", root.display(), self.session.id);
        if self.recent.as_ref().is_none_or(|(k, _)| *k != key) {
            let list: Vec<_> = Session::list(&root)
                .into_iter()
                .filter(|s| s.id != self.session.id)
                .take(5)
                .collect();
            self.recent = Some((key, list));
        }
        self.recent
            .as_ref()
            .map(|(_, l)| l.clone())
            .unwrap_or_default()
    }
}

impl MageView {
    /// ctrl-d: the first press arms, a second within 2 seconds closes this tab.
    pub(super) fn close_tab_armed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .close_armed
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
        {
            self.close_armed = None;
            self.toast = None;
            let id = self.tab_id;
            self.close_tab(id, window, cx);
        } else {
            self.close_armed = Some(Instant::now());
            self.show_toast("Press ctrl-d again to close this tab.", false, cx);
        }
        cx.notify();
    }
}

impl MageView {
    /// Pins a session, or unpins it if it's pinned.
    pub(super) fn toggle_pin(&mut self, id: &str, cx: &mut Context<Self>) {
        // Save first, so a session that hasn't been written yet has a row to pin.
        if self.session.id == id {
            let _ = self.session.save();
        }
        let root = self.ws.root.clone();
        let pinned = Session::list(&root).iter().any(|s| s.id == id && s.pinned);
        crate::store::get().set_pinned(id, !pinned);
        self.recent = None;
        self.show_toast(
            if pinned {
                "Unpinned."
            } else {
                "Pinned: it lists first."
            },
            false,
            cx,
        );
        cx.notify();
    }

    /// Continues this session in a new tab from the end of the turn starting at
    /// transcript entry `turn` (or from the end), leaving this one as it is.
    pub(super) fn branch_session(
        &mut self,
        turn: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.entries.is_empty() {
            self.show_toast("Nothing to branch yet.", true, cx);
            return;
        }
        let Some(mut branch) = self.session.branch(turn) else {
            self.show_toast(
                "This turn can't be branched from (it predates checkpoints).",
                true,
                cx,
            );
            return;
        };
        branch.model_choice = ModelChoice::current(&self.selection);
        if let Err(error) = branch.save() {
            self.show_toast(format!("Couldn't save the branch: {error:#}"), true, cx);
            return;
        }
        if !self.new_tab(window, cx) {
            return;
        }
        *self.todos.lock().unwrap() = branch.todos.clone();
        self.session = branch;
        self.follow = true;
        self.recent = None;
        self.show_toast(
            "Branched into a new tab; the original is unchanged.",
            false,
            cx,
        );
        cx.notify();
    }
}

impl MageView {
    /// alt-1..5 on the start screen: open that recent session.
    pub(super) fn open_recent(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.session.is_empty() {
            return;
        }
        if let Some(s) = self.recent_sessions().get(index) {
            let id = s.id.clone();
            self.open_session(&id, window, cx);
        }
    }
}

/// What the background command overlay shows: the command, then the last lines of its
/// log. Everything is indented so the overlay doesn't color lines starting with `+` or
/// `-` as a diff.
fn background_shell_lines(command: &str, log: &[u8]) -> Vec<gpui::SharedString> {
    const TAIL: usize = 200;
    let mut lines: Vec<gpui::SharedString> = vec!["Command".into()];
    lines.extend(command.lines().map(|l| format!("  {l}").into()));
    lines.push("".into());
    let log = String::from_utf8_lossy(log);
    let output: Vec<&str> = log.lines().collect();
    if output.is_empty() {
        lines.push("No output yet".into());
    } else {
        let skipped = output.len().saturating_sub(TAIL);
        lines.push(if skipped > 0 {
            format!("Output (last {TAIL} of {} lines)", output.len()).into()
        } else {
            "Output".into()
        });
        lines.extend(output[skipped..].iter().map(|l| format!("  {l}").into()));
    }
    lines
}

#[derive(Default)]
struct SidebarPreference {
    normal: Option<bool>,
    beside_terminal: bool,
}

impl SidebarPreference {
    fn visible(&self, beside: bool, wide: bool) -> bool {
        if beside {
            self.beside_terminal
        } else {
            self.normal.unwrap_or(wide)
        }
    }

    fn set(&mut self, beside: bool, visible: bool) {
        if beside {
            self.beside_terminal = visible;
        } else {
            self.normal = Some(visible);
        }
    }
}

#[cfg(test)]
mod open_tabs_tests {
    use super::{Agent, OpenTabs, Session};
    use std::path::Path;

    #[test]
    fn side_docked_shells_have_an_independent_sidebar_preference() {
        use crate::state::TerminalDock;
        let mut sidebar = super::SidebarPreference::default();
        for dock in TerminalDock::ALL {
            assert_eq!(
                sidebar.visible(dock.beside(), true),
                matches!(dock, TerminalDock::Top | TerminalDock::Bottom)
            );
        }
        sidebar.set(false, false);
        sidebar.set(true, true);
        assert!(sidebar.visible(true, true));
        assert!(!sidebar.visible(false, true));
    }

    #[test]
    fn keep_order_folders_and_blank_selection() {
        let alpha = Path::new("alpha");
        let beta = Path::new("beta");
        let mut saved = Session::new(alpha);
        saved.push_user("hello", "hello".into(), Agent::Build, None);
        let mut open = OpenTabs::default();
        open.push(&Session::new(alpha), alpha, false);
        open.push(&saved, alpha, false);
        open.push(&Session::new(beta), beta, true);
        let json = serde_json::to_string(&open).unwrap();
        let open: OpenTabs = serde_json::from_str(&json).unwrap();
        let tabs = open.restore(alpha, |id| {
            assert_eq!(id, saved.id);
            Some(saved.clone())
        });
        assert_eq!(tabs.len(), 3);
        assert!(tabs[0].0.is_empty() && !tabs[0].2);
        assert_eq!(tabs[1].0.id, saved.id);
        assert_eq!(tabs[1].1, alpha);
        assert!(tabs[2].0.is_empty() && tabs[2].2);
        assert_eq!(tabs[2].1, beta);
    }

    #[test]
    fn legacy_layout_skips_deleted_sessions() {
        let open: OpenTabs =
            serde_json::from_str(r#"{"sessions":["gone","kept"],"active":"kept"}"#).unwrap();
        let cwd = Path::new("project");
        let tabs = open.restore(cwd, |id| (id == "kept").then(|| Session::new(cwd)));
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].1, cwd);
        assert!(tabs[0].2);
    }
}

#[cfg(test)]
mod model_choice_tests {
    use super::{Agent, Effort, ModelChoice, Registry, Selection, Session};
    use crate::policy::Mode;

    fn selection() -> Selection {
        Selection {
            model: Some("ollama/base".into()),
            effort: Effort::High,
            agent: Agent::Build,
            mode: Mode::Normal,
        }
    }

    #[test]
    fn switching_tabs_restores_only_the_model_and_effort() {
        let registry = Registry::default();
        let mut active = selection();
        let first = ModelChoice::current(&active);
        active.model = Some("ollama/other".into());
        active.effort = Effort::Low;
        active.agent = Agent::Plan;
        active.mode = Mode::Review;
        let second = ModelChoice::current(&active);
        first.activate(&mut active, &registry);
        assert_eq!(active.model, selection().model);
        assert_eq!(active.effort, Effort::High);
        assert_eq!((active.agent, active.mode), (Agent::Plan, Mode::Review));
        second.activate(&mut active, &registry);
        assert_eq!(active.model.as_deref(), Some("ollama/other"));
        assert_eq!(active.effort, Effort::Low);
    }

    #[test]
    fn resume_prefers_launch_flags_then_saved_choices_then_legacy_defaults() {
        let registry = Registry::load(&Default::default());
        let mut session = Session::new(&std::env::temp_dir());
        session.model = "ollama/last".into();
        let legacy = ModelChoice::resume(&session, &selection(), &registry);
        assert_eq!(legacy.model.as_deref(), Some("ollama/last"));
        assert_eq!(legacy.effort, Some(Effort::High));

        session.model_choice.model = Some("ollama/next".into());
        session.model_choice.effort = Some(Effort::Default);
        let mut saved = ModelChoice::resume(&session, &selection(), &registry);
        assert_eq!(saved, session.model_choice);
        saved.apply_overrides(&ModelChoice {
            model: Some("ollama/explicit".into()),
            effort: None,
        });
        assert_eq!(saved.model.as_deref(), Some("ollama/explicit"));
        assert_eq!(saved.effort, Some(Effort::Default));

        let missing = ModelChoice::resume(&session, &selection(), &Registry::default());
        assert_eq!(missing.model, selection().model);
        assert_eq!(missing.effort, Some(Effort::Default));
    }
}

#[cfg(test)]
mod background_tests {
    #[test]
    fn the_overlay_shows_the_command_and_the_end_of_the_output() {
        let log: String = (1..=250).map(|i| format!("-line {i}\n")).collect();
        let lines = super::background_shell_lines("set -e\necho hi", log.as_bytes());
        assert_eq!(lines[..3], ["Command", "  set -e", "  echo hi"]);
        assert_eq!(lines[4], "Output (last 200 of 250 lines)");
        assert_eq!(lines[5], "  -line 51");
        assert_eq!(lines.last().unwrap(), "  -line 250");
        let empty = super::background_shell_lines("true", b"");
        assert_eq!(empty.last().unwrap(), "No output yet");
    }
}

#[cfg(test)]
mod editor_tests {
    use std::path::Path;

    #[test]
    fn editors_get_waited_for_and_terminals() {
        let file = Path::new("/tmp/p.md");
        let has = |names: &'static [&'static str]| move |n: &str| names.contains(&n);
        assert_eq!(
            super::editor_argv("code", file, None, &has(&[])).unwrap(),
            ["code", "--wait", "/tmp/p.md"]
        );
        assert_eq!(
            super::editor_argv("nvim", file, None, &has(&["alacritty"])).unwrap(),
            ["alacritty", "-e", "nvim", "/tmp/p.md"]
        );
        assert_eq!(
            super::editor_argv("vim", file, Some("kitty".into()), &has(&["kitty", "xterm"]))
                .unwrap(),
            ["kitty", "vim", "/tmp/p.md"]
        );
        assert_eq!(
            super::editor_argv("nano", file, None, &has(&[])),
            None,
            "no terminal to run it in"
        );
        assert_eq!(
            super::editor_argv("gedit", file, None, &has(&[])).unwrap(),
            ["gedit", "/tmp/p.md"]
        );
    }
}

#[cfg(test)]
mod interval_tests {
    use std::time::Duration;

    #[test]
    fn intervals_parse() {
        assert_eq!(
            crate::schedule::parse_interval("10m"),
            Some(Duration::from_secs(600))
        );
        assert_eq!(
            crate::schedule::parse_interval("1h30m"),
            Some(Duration::from_secs(5400))
        );
        assert_eq!(
            crate::schedule::parse_interval("15"),
            Some(Duration::from_secs(900))
        );
        assert_eq!(
            crate::schedule::parse_interval("30s"),
            None,
            "under a minute"
        );
        assert_eq!(crate::schedule::parse_interval("soon"), None);
    }
}

#[cfg(test)]
mod history_tests {
    #[test]
    fn going_back_down_past_the_history_restores_the_draft() {
        let history: Vec<String> = ["first".into(), "second".into()].into();
        let (mut pos, mut draft) = (None, None);
        let mut step = |delta, current: &str| {
            super::history_step(&history, &mut pos, &mut draft, delta, current.to_owned())
        };
        // Up twice, one too many, past the start (stays on the oldest).
        assert_eq!(step(-1, "my long unsent text").as_deref(), Some("second"));
        assert_eq!(step(-1, "second").as_deref(), Some("first"));
        assert_eq!(step(-1, "first").as_deref(), Some("first"));
        // Back down: the prompts, then the text being typed.
        assert_eq!(step(1, "first").as_deref(), Some("second"));
        assert_eq!(step(1, "second").as_deref(), Some("my long unsent text"));
        // Down again does nothing.
        assert_eq!(step(1, "my long unsent text"), None);
    }
}

/// A left-bar button's tooltip.
pub(super) struct BarTip(pub gpui::SharedString);

impl gpui::Render for BarTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .px(px(8.))
            .py(px(4.))
            .bg(theme::raised_high())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .child(self.0.clone())
    }
}

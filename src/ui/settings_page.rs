//! The Settings page (ctrl-, or /settings): providers, models and every other setting
//! by section, each with what it does and a control to change it: a switch, a row of
//! choices, a list that opens for long ones (fonts, models), or a button for things
//! that open or run (MCP servers, memory, reloading). The Providers section is the
//! providers view itself. A search box finds a setting by name. Most changes apply at once,
//! as in `settings.rs`. Things done in a conversation (`/goal`, `/review`, `/export`…)
//! are slash commands, not settings.

use super::input::TextInput;
use super::picker::PickerItem;
use super::theme;
use super::view::MageView;
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, IntoElement, MouseButton, ParentElement,
    ScrollHandle, SharedString, Styled, Window, div, prelude::*, px,
};

/// How a setting is changed.
enum Control {
    Switch(bool),
    /// A few choices side by side.
    Choices(Vec<PickerItem>),
    /// Many choices: the current one, opening into the list.
    List(Vec<PickerItem>),
    /// Opens or runs something; the label says what.
    Button(&'static str),
    /// Nothing to change: a fact (a shortcut's keys).
    Info(&'static str),
    #[cfg(feature = "visualizer")]
    /// A picture of a visualizer scene under the text, and buttons under it (each a
    /// key for `settings_button` and its label).
    ScenePreview(
        std::rc::Rc<super::scene::Scene>,
        Vec<(&'static str, &'static str)>,
    ),
    /// Things to tick, under a header for each category (with the first item's
    /// description beside it); a click ticks or unticks one (its id is the value given to
    /// `set_setting`).
    Checklist(Vec<PickerItem>),
    /// A one-line text field, and a button that applies what's typed (enter does too).
    #[cfg_attr(not(feature = "kanban"), allow(dead_code))]
    Text(Entity<TextInput>, &'static str),
}

struct Row {
    key: &'static str,
    pub(super) section: &'static str,
    title: &'static str,
    help: &'static str,
    control: Control,
}

/// The sections, in order.
const SECTIONS: &[(&str, &str)] = &[
    ("Providers", "Accounts, keys and servers"),
    ("Agent", "The model and how it works"),
    ("Appearance", "How mage looks"),
    #[cfg(feature = "visualizer")]
    (
        "Visualizer",
        "Scenery that moves with this computer, and what moves what",
    ),
    ("Permissions", "What runs without asking"),
    ("Sandbox", "Where shell commands run"),
    #[cfg(feature = "assist")]
    ("Assist", "Interface and local command languages"),
    ("Extensions", "Skills, plugins, MCP servers"),
    ("Project", "This project's files and memory"),
    #[cfg(feature = "voice")]
    ("Voice", "Talking and listening"),
    ("Access", "Other ways in"),
    ("Usage", "What mage has spent"),
    ("Keyboard", "Shortcuts"),
];

pub struct Page {
    pub(super) section: &'static str,
    /// The list that's open, if any.
    pub(super) open: Option<&'static str>,
    search: Entity<TextInput>,
    scroll: ScrollHandle,
}

/// The part of a choice's title before a colon ("Normal: ask before…" → "Normal").
fn short(item: &PickerItem) -> String {
    item.title
        .split(':')
        .next()
        .unwrap_or(&item.title)
        .trim()
        .to_owned()
}

/// Whether a row of choices would leave too little room beside it for the setting's
/// name and help, so it goes under them instead: more than six, or labels about 300
/// pixels wide in all (a character is about 8, and each button's padding 20).
fn choices_crowd(items: &[PickerItem]) -> bool {
    let width: usize = items
        .iter()
        .map(|i| short(i).chars().count() * 8 + 20)
        .sum();
    items.len() > 6 || width > 300
}

/// What a choice means: its description, or the part of its title after a colon.
fn meaning(item: &PickerItem) -> Option<String> {
    item.description
        .clone()
        .filter(|d| !d.trim().is_empty())
        .or_else(|| {
            item.title
                .split_once(':')
                .map(|(_, rest)| rest.trim().to_owned())
        })
        .map(|text| {
            let mut chars = text.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        })
}

impl MageView {
    pub(super) fn open_settings_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_page.is_some() {
            return;
        }
        self.picker = None;
        // The kanban server field shows when a server is chosen; it's made here because
        // the rows are built without the means to make it.
        #[cfg(feature = "kanban")]
        self.kanban_server_input(cx);
        let search = cx.new(|cx| TextInput::new(false, "Search settings", cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        window.focus(&search.read(cx).focus_handle(cx));
        self.settings_page = Some(Page {
            section: "Agent",
            open: None,
            search,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    /// Settings on a section, ready to open it (Providers needs its view made).
    pub(super) fn show_settings_section(
        &mut self,
        name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if name == "Providers" && self.providers.is_none() {
            self.open_providers(None, window, cx);
            return;
        }
        if let Some(page) = self.settings_page.as_mut() {
            page.section = name;
            page.open = None;
            page.search.update(cx, |s, cx| s.set_text("", cx));
        }
        cx.notify();
    }

    /// A button on the page: close it and do what the command does.
    fn settings_button(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            "providers" => self.show_settings_section("Providers", window, cx),
            #[cfg(feature = "kanban")]
            "kanban_server_url" => self.connect_kanban_server(cx),
            // These only say what happened, so the page stays.
            "reload" | "trust-hooks" | "export-memory" => {
                self.run_command(key, "", window, cx);
            }
            #[cfg(feature = "visualizer")]
            "visualizer_new_scene" | "visualizer_shuffle_scene" => self.try_visualizer_scene(cx),
            #[cfg(feature = "visualizer")]
            "visualizer_keep_scene" => self.keep_visualizer_trial(None, cx),
            #[cfg(feature = "visualizer")]
            "visualizer_discard_scene" => self.discard_visualizer_trial(cx),
            #[cfg(feature = "visualizer")]
            "visualizer_delete_scene" => self.delete_visualizer_scene(None, cx),
            #[cfg(feature = "local-voice")]
            "voice_sample" => {
                let voice = self
                    .ws
                    .config
                    .voice
                    .voice
                    .clone()
                    .unwrap_or_else(|| crate::local_voice::DEFAULT_VOICE.into());
                self.say(crate::local_voice::sample(&voice), cx);
            }
            _ => {
                self.close_settings_page(window, cx);
                self.run_command(key, "", window, cx);
            }
        }
    }

    fn settings_rows(&self, window: &Window, cx: &gpui::App) -> Vec<Row> {
        let sandbox = crate::policy::Sandbox::resolve(&self.ws.config.permissions);
        #[cfg(feature = "voice")]
        let state = crate::state::State::load();
        let choices = |key: &str| self.setting_choices(key, cx);
        let mut rows = vec![
            Row {
                key: "providers",
                section: "Providers",
                title: "Providers",
                help: "Connect model providers: API keys, cloud sign-in (Bedrock, Vertex, Azure) and local servers.",
                control: Control::Button("Open"),
            },
            Row {
                key: "sidebar",
                section: "Appearance",
                title: "Sidebar",
                help: "The panel beside the conversation: the session's files, todos, context and costs. ctrl-x b also toggles it.",
                control: Control::Switch(self.sidebar_visible(window, cx)),
            },
            Row {
                key: "theme",
                section: "Appearance",
                title: "Theme",
                help: "Colours for the whole window. Your own themes (in the themes folder of mage's config) are listed too.",
                control: {
                    let list = choices("theme");
                    if list.len() <= 4 {
                        Control::Choices(list)
                    } else {
                        Control::List(list)
                    }
                },
            },
            Row {
                key: "font",
                section: "Appearance",
                title: "Font",
                help: "The monospace font for the transcript and the prompt. Only fonts installed on this computer are offered.",
                control: Control::List(choices("font")),
            },
        ];
        #[cfg(feature = "kanban")]
        rows.push(Row {
            key: "kanban",
            section: "Appearance",
            title: "Kanban",
            help: "A bar down the left side to switch between mage and your kanban boards.",
            control: Control::Switch(self.kanban_bar()),
        });
        #[cfg(feature = "visualizer")]
        if crate::vitals::SUPPORTED {
            rows.push(Row {
                key: "visualizer",
                section: "Visualizer",
                title: "Visualizer",
                help: "A strip of scenery under the title bar: a mage's tower at night, in your theme's colours, moving with the processor, memory, graphics card, drives and network. It reads the computer once a second and moves a few times a second (see Motion). ctrl-x g and /visualizer also toggle it.",
                control: Control::Switch(self.visualizer.is_some()),
            });
            rows.push(Row {
                key: "visualizer_drive",
                section: "Visualizer",
                title: "Animation",
                help: "What moves the scene: the computer's readings, each part following the one chosen for it below, or nothing at all, every part drifting on its own while all the readings are shown. /visualizer free and /visualizer readings switch too.",
                control: Control::Choices(choices("visualizer_drive")),
            });
            rows.push(Row {
                key: "visualizer_motion",
                section: "Visualizer",
                title: "Motion",
                help: "How often the scene moves. Each move redraws the window, so this is what the visualizer costs: next to nothing on most computers, more where drawing a window is slow.",
                control: Control::Choices(choices("visualizer_motion")),
            });
            rows.push(Row {
                key: "visualizer_scene",
                section: "Visualizer",
                title: "Scene",
                help: "What the scenery is: the built-in tower, or one of yours. New scene below makes more; each is a small file in the scenes folder of mage's config that you can edit (/reload shows the change). They take their colours from the theme too.",
                control: {
                    let list = choices("visualizer_scene");
                    if list.len() <= 4 {
                        Control::Choices(list)
                    } else {
                        Control::List(list)
                    }
                },
            });
            if let Some(trial) = self.visualizer_trial_scene(cx) {
                rows.push(Row {
                    key: "visualizer_new_scene",
                    section: "Visualizer",
                    title: "New scene",
                    help: "Made by chance and not kept yet. Shuffle for another; Keep adds it to your scenes above and switches to it; Discard goes back. /visualizer keep <name> keeps it under a name.",
                    control: Control::ScenePreview(
                        trial,
                        vec![
                            ("visualizer_shuffle_scene", "Shuffle"),
                            ("visualizer_keep_scene", "Keep"),
                            ("visualizer_discard_scene", "Discard"),
                        ],
                    ),
                });
            } else {
                rows.push(Row {
                    key: "visualizer_new_scene",
                    section: "Visualizer",
                    title: "New scene",
                    help: "Shows a scene made by chance (a landmark, a moon, hills, stars, and colours picked from your theme) without keeping it: shuffle until you like one, then keep it. /visualizer try does the same.",
                    control: Control::Button("Shuffle"),
                });
                if self.visualizer_user_scene().is_some() {
                    rows.push(Row {
                        key: "visualizer_delete_scene",
                        section: "Visualizer",
                        title: "Delete this scene",
                        help: "Takes the scene in use off the list and goes back to the tower. Its file moves to the deleted folder among the scenes, so you can bring it back. /visualizer delete <name> deletes any of yours.",
                        control: Control::Button("Delete"),
                    });
                }
            }
            rows.extend(super::visualizer::Anim::ALL.map(|anim| Row {
                key: anim.setting_key(),
                section: "Visualizer",
                title: anim.title(),
                help: anim.help(),
                control: Control::Choices(choices(anim.setting_key())),
            }));
        }
        if cfg!(feature = "cloud") {
            rows.push(Row {
                key: "update_check",
                section: "Appearance",
                title: "Check for updates",
                help: "When mage opens, ask GitHub whether a newer release is out, and show an \"Update available\" button by the window buttons if so. Nothing is downloaded until you click it.",
                control: Control::Switch(self.ws.config.update_check != Some(false)),
            });
        }
        // Where the boards come from, while the kanban is on.
        #[cfg(feature = "kanban")]
        if self.kanban_bar() {
            rows.push(Row {
                key: "kanban_server",
                section: "Appearance",
                title: "Kanban boards",
                help: "This computer's own boards, or a shared server (`mage kanban serve`) so several mage instances, and their agents, work on the same boards.",
                control: Control::Choices(choices("kanban_server")),
            });
            if (self.kanban_remote || self.ws.config.kanban_server.is_some())
                && let Some(input) = &self.kanban_server_input
            {
                rows.push(Row {
                    key: "kanban_server_url",
                    section: "Appearance",
                    title: "Kanban server",
                    help: "The server's address, e.g. https://kanban.example.com or 192.168.1.20:3000. After connecting, sign in on the kanban page. Saved as kanban_server in the config file.",
                    control: Control::Text(input.clone(), "Connect"),
                });
            }
        }
        rows.extend([
            Row {
                key: "model",
                section: "Agent",
                title: "Model",
                help: "The model this tab uses. Connect more providers in Providers; ctrl-x m switches from the prompt.",
                control: Control::List(choices("model")),
            },
            Row {
                key: "agent",
                section: "Agent",
                title: "Agent",
                help: "Build has every tool; Plan only reads, to investigate and plan. Tab switches from the prompt.",
                control: Control::Choices(choices("agent")),
            },
            Row {
                key: "effort",
                section: "Agent",
                title: "Reasoning effort",
                help: "How hard the model thinks before it answers. More effort is slower and costs more.",
                control: Control::Choices(choices("effort")),
            },
            Row {
                key: "mode",
                section: "Agent",
                title: "Mode",
                help: "How much mage does before asking you. /normal, /accept-edits, /review-edits and /yolo switch from the prompt.",
                control: Control::Choices(choices("mode")),
            },
            Row {
                key: "explorer_model",
                section: "Agent",
                title: "Explorer model",
                help: "The model explore subagents use to search the code. Auto picks a smaller, faster one from the main model's provider.",
                control: Control::List(choices("explorer_model")),
            },
        ]);
        rows.push(Row {
            key: "pool",
            section: "Agent",
            title: "Spread agents across servers",
            help: "When two or more of your servers run the same model, each new agent starts on the one with the least work and stays there, so it keeps its cache. Your own conversation counts as one. Off: agents use the model they ask for.",
            control: Control::Switch(self.ws.config.pool.on()),
        });
        if self.ws.config.pool.on() {
            rows.extend([
                Row {
                    key: "pool_servers",
                    section: "Agent",
                    title: "Servers in the pool (advanced)",
                    help: "Which servers agents may go to. Ticking or unticking one below chooses by hand.",
                    control: Control::Choices(choices("pool_servers")),
                },
                Row {
                    key: "pool_members",
                    section: "Agent",
                    title: "Servers",
                    help: "Automatic: agents only move between servers whose model has the same name. Ticked by hand: any ticked server stands in for any other, so tick only servers that run the same model.",
                    control: Control::Checklist(choices("pool_members")),
                },
            ]);
        }
        rows.extend([
            Row {
                key: "learning",
                section: "Agent",
                title: "Learn from sessions",
                help: "Now and then after a turn, the model looks back over the conversation and saves memories and skills for you to review. Off by default on ChatGPT unless a local helper is configured.",
                control: Control::Switch(self.ws.learning_enabled(&self.selection)),
            },
            Row {
                key: "learning_skill_steps",
                section: "Agent",
                title: "Skill review every",
                help: "Model requests without a skill saved before the model looks for one. More means rarer reviews.",
                control: Control::Choices(choices("learning_skill_steps")),
            },
            Row {
                key: "learning_memory_turns",
                section: "Agent",
                title: "Memory review every",
                help: "Your messages without a memory saved before the model looks for one. More means rarer reviews.",
                control: Control::Choices(choices("learning_memory_turns")),
            },
            Row {
                key: "goal_max_turns",
                section: "Agent",
                title: "Goal turn limit",
                help: "Turns /goal works before it stops and hands back to you, done or not. Any number can be set as goal_max_turns in the config file.",
                control: Control::Choices(choices("goal_max_turns")),
            },
        ]);
        if cfg!(feature = "cloud") {
            rows.extend([
                Row {
                    key: "server_compaction",
                    section: "Agent",
                    title: "Claude: server-side compaction (beta)",
                    help: "Lets Anthropic's servers shorten a long conversation instead of mage.",
                    control: Control::Switch(self.ws.config.server_compaction.unwrap_or(false)),
                },
                Row {
                    key: "clear_tool_results",
                    section: "Agent",
                    title: "Claude: clear old tool results (beta)",
                    help: "Drops the output of old tool calls from long conversations to save tokens.",
                    control: Control::Switch(self.ws.config.clear_tool_results.unwrap_or(false)),
                },
            ]);
        }
        rows.extend([
            Row {
                key: "edits",
                section: "Permissions",
                title: "File edits in the project",
                help: "Whether the model may change files inside the project without asking. Files outside it always ask.",
                control: Control::Choices(choices("edits")),
            },
            Row {
                key: "bash",
                section: "Permissions",
                title: "Shell commands not on the safe list",
                help: "Commands mage doesn't know to be harmless. With the sandbox on, they can't reach outside the project.",
                control: Control::Choices(choices("bash")),
            },
        ]);
        if cfg!(feature = "cloud") {
            rows.push(Row {
                key: "webfetch",
                section: "Permissions",
                title: "Web fetches",
                help: "Whether the model may open web pages without asking.",
                control: Control::Choices(choices("webfetch")),
            });
        }
        if !cfg!(feature = "force-sandbox") {
            rows.push(Row {
                key: "sandbox",
                section: "Sandbox",
                title: "Sandbox",
                help: "Runs shell commands so they can only change the project and temporary files.",
                control: Control::Switch(sandbox.wanted),
            });
        }
        rows.push(Row {
            key: "network",
            section: "Sandbox",
            title: "Network inside the sandbox",
            help: "Whether sandboxed commands can reach the network (to install packages, say).",
            control: Control::Switch(sandbox.network),
        });
        #[cfg(feature = "assist")]
        let assist = super::assist::labels();
        #[cfg(feature = "assist")]
        rows.extend([
            Row {
                key: "assist_ui_language",
                section: "Assist",
                title: assist.ui_language,
                help: assist.ui_help,
                control: Control::List(choices("assist_ui_language")),
            },
            Row {
                key: "assist_language",
                section: "Assist",
                title: assist.command_language,
                help: assist.command_help,
                control: Control::List(choices("assist_language")),
            },
        ]);
        #[cfg(feature = "voice")]
        rows.push(Row {
            key: "speak_replies",
            section: "Voice",
            title: "Speak replies",
            help: "Reads every answer aloud. ctrl-x v talks to mage; /voice on starts the hands-free assistant. [voice] in the config picks the voices.",
            control: Control::Switch(state.speak_replies.unwrap_or(false)),
        });
        #[cfg(feature = "voice")]
        rows.push(Row {
            key: "voice_listener",
            section: "Voice",
            title: "Heard by",
            help: "What turns your speech into text (ctrl-x v, and the hands-free assistant). Moonshine is built in: it hears you on this computer, with nothing to install (its model, about 65 MB, downloads the first time). whisper.cpp and OpenAI are the alternatives.",
            control: Control::List(choices("voice_listener")),
        });
        #[cfg(feature = "voice")]
        rows.push(Row {
            key: "voice_speaker",
            section: "Voice",
            title: "Spoken by",
            help: "What reads answers aloud. Kokoro is built in: natural voices made on this computer, with nothing to install (the model, about 100 MB, downloads the first time). The others need their own program or an OpenAI key.",
            control: Control::List(choices("voice_speaker")),
        });
        #[cfg(feature = "local-voice")]
        if self.ws.config.voice.speaker() == "kokoro" {
            rows.push(Row {
                key: "kokoro_voice",
                section: "Voice",
                title: "Voice",
                help: "Kokoro's American and British English voices, best first (the letter is its makers' grade). Picking one plays a sample.",
                control: Control::List(choices("kokoro_voice")),
            });
            rows.push(Row {
                key: "voice_sample",
                section: "Voice",
                title: "Hear it",
                help: "Plays a short sample in the chosen voice. Esc stops it.",
                control: Control::Button("Play sample"),
            });
        }
        #[cfg(feature = "voice")]
        rows.push(Row {
            key: "voice_assistant",
            section: "Voice",
            title: "Voice assistant",
            help: "Hands-free: say the wake word (\"hey mage\"), pause, then ask; the answer is read aloud. Listens on this machine only.",
            control: Control::Switch(self.voice.assistant.is_some()),
        });
        rows.extend([
            Row {
                key: "mcp",
                section: "Extensions",
                title: "MCP servers",
                help: "The tool servers mage is connected to: their status, their tools, and reconnecting one.",
                control: Control::Button("Manage…"),
            },
            Row {
                key: "extensions",
                section: "Extensions",
                title: "Extensions and plugins",
                help: "Install, update and remove skill packs, plugins and MCP servers from marketplaces.",
                control: Control::Button("Browse…"),
            },
            Row {
                key: "skills",
                section: "Extensions",
                title: "Skills",
                help: "The skills mage has for this project, to read or run one.",
                control: Control::Button("Browse…"),
            },
            Row {
                key: "init",
                section: "Project",
                title: "AGENTS.md",
                help: "Has the model write or update this project's instructions file, read at the start of every session.",
                control: Control::Button("Create or update"),
            },
            Row {
                key: "reload",
                section: "Project",
                title: "Reload",
                help: "Rereads AGENTS.md, skills and the config after you've changed them outside mage.",
                control: Control::Button("Reload"),
            },
            Row {
                key: "trust-hooks",
                section: "Project",
                title: "Project hooks",
                help: "Hooks this project's own config defines stay off until you trust them.",
                control: Control::Button("Trust"),
            },
            Row {
                key: "memory",
                section: "Project",
                title: "Memory",
                help: "What mage remembers about this project: review, pin, edit or delete each memory.",
                control: Control::Button("Open"),
            },
            Row {
                key: "export-memory",
                section: "Project",
                title: "Export memories",
                help: "Writes them to .mage/MEMORY.md, for your team to review and commit.",
                control: Control::Button("Export"),
            },
            Row {
                key: "stats",
                section: "Usage",
                title: "Usage dashboard",
                help: "Spending and tokens by day, model and project, over 7, 30 or 90 days.",
                control: Control::Button("Open"),
            },
        ]);
        for (keys, what) in super::KEYMAP {
            rows.push(Row {
                key: "keymap",
                section: "Keyboard",
                title: what,
                help: "",
                control: Control::Info(keys),
            });
        }
        #[cfg(feature = "web-ui")]
        rows.push(Row {
            key: "web_ui",
            section: "Access",
            title: "Web UI",
            help: "Serves mage in a browser on this machine while the window is open. /web copies its link.",
            control: Control::Switch(self.web.is_some()),
        });
        rows
    }

    pub(super) fn render_settings_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let size = window.viewport_size();
        let Some(page) = self.settings_page.as_ref() else {
            return div().into_any_element();
        };
        let (section, open, search, scroll) = (
            page.section,
            page.open,
            page.search.clone(),
            page.scroll.clone(),
        );
        let query = search.read(cx).text().trim().to_lowercase();
        let providers = self.providers.as_ref().map(|(dialog, _)| dialog.clone());
        let all = self.settings_rows(window, cx);
        // Only sections this build has settings in.
        let sections: Vec<&(&str, &str)> = SECTIONS
            .iter()
            .filter(|(name, _)| all.iter().any(|r| r.section == *name))
            .collect();
        let rows: Vec<Row> = all
            .into_iter()
            .filter(|r| {
                if query.is_empty() {
                    r.section == section
                } else {
                    format!("{} {} {}", r.title, r.help, r.section)
                        .to_lowercase()
                        .contains(&query)
                }
            })
            .collect();

        // The sections, down the left.
        let mut nav = div()
            .id("settings-nav")
            .flex_none()
            .w(px(190.))
            .h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.))
            .py(px(12.))
            .px(px(8.))
            .border_r_1()
            .border_color(theme::border());
        for (name, _) in &sections {
            let chosen = query.is_empty() && *name == section;
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("settings-section-{name}")))
                    .px(px(12.))
                    .py(px(6.))
                    .cursor_pointer()
                    .border_l_2()
                    .border_color(if chosen {
                        theme::primary()
                    } else {
                        theme::raised()
                    })
                    .bg(if chosen {
                        theme::selected_bg()
                    } else {
                        theme::raised()
                    })
                    .hover(|d| d.bg(theme::raised_high()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_settings_section(name, window, cx)
                    }))
                    .child(
                        div()
                            .text_color(if chosen {
                                theme::text()
                            } else {
                                theme::text_soft()
                            })
                            .font_weight(if chosen {
                                FontWeight::BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .child(*name),
                    ),
            );
        }

        // The settings.
        let heading = if query.is_empty() {
            section.to_owned()
        } else {
            format!("Settings matching “{}”", search.read(cx).text().trim())
        };
        // Under the section's name, what it's about.
        let about = sections
            .iter()
            .find(|(name, _)| query.is_empty() && *name == section)
            .map(|(_, about)| *about);
        let mut list = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(24.))
                    .pt(px(20.))
                    .text_size(px(18.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text())
                    .child(heading),
            )
            .child(
                div()
                    .px(px(24.))
                    .pb(px(8.))
                    .text_color(theme::muted())
                    .child(about.unwrap_or("")),
            );
        if rows.is_empty() {
            list = list.child(
                div()
                    .px(px(24.))
                    .py(px(12.))
                    .text_color(theme::muted())
                    .child("No setting matches that."),
            );
        }
        let mut last_section = "";
        for row in rows {
            if !query.is_empty() && row.section != last_section {
                list = list.child(
                    div()
                        .px(px(24.))
                        .pt(px(14.))
                        .pb(px(2.))
                        .text_size(theme::SMALL_SIZE)
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::muted())
                        .child(row.section.to_uppercase()),
                );
                last_section = row.section;
            }
            list = list.child(self.render_setting_row(row, open, cx));
        }
        list = list.child(div().h(px(24.)));

        let config = crate::config::global_dir().map(|d| d.join("config.toml"));
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.))
            .px(px(20.))
            .py(px(12.))
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text())
                    .child("Settings"),
            )
            .child(
                div()
                    .flex_1()
                    .max_w(px(420.))
                    .px(px(10.))
                    .py(px(5.))
                    .bg(theme::prompt_bg())
                    .border_1()
                    .border_color(theme::border())
                    .child(search),
            )
            .child(div().flex_1())
            .when_some(config, |d, path| {
                d.child(
                    div()
                        .id("settings-open-config")
                        .cursor_pointer()
                        .text_color(theme::secondary())
                        .hover(|d| d.underline())
                        .child("Open config file")
                        .on_click(move |_, _, cx| cx.open_with_system(&path)),
                )
            })
            .child(
                div()
                    .id("settings-close")
                    .cursor_pointer()
                    .text_color(theme::muted())
                    .hover(|d| d.text_color(theme::text()))
                    .child("Close (esc)")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.close_settings_page(window, cx)),
                    ),
            );

        div()
            .id("settings-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(theme::backdrop())
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_settings_page(window, cx)),
            )
            .child(
                div()
                    .id("settings-frame")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w((size.width * 0.9).min(px(1100.)))
                    .h(size.height * 0.88)
                    .bg(theme::raised())
                    .border_1()
                    .border_color(theme::border())
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(
                        div().flex_1().min_h_0().flex().flex_row().child(nav).child(
                            match providers.filter(|_| query.is_empty() && section == "Providers") {
                                Some(dialog) => div()
                                    .id("settings-providers")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .child(dialog),
                                None => div()
                                    .id("settings-list")
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&scroll)
                                    .child(list),
                            },
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn close_settings_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_page = None;
        self.providers = None;
        self.focus_prompt(window, cx);
        cx.notify();
    }

    fn render_setting_row(
        &mut self,
        row: Row,
        open: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let key = row.key;
        let mut text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .text_color(theme::text())
                    .font_weight(FontWeight::BOLD)
                    .child(row.title),
            )
            .when(!row.help.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(theme::SMALL_SIZE)
                        .text_color(theme::muted())
                        .child(row.help),
                )
            });
        let compact = row.help.is_empty();
        // A long row of choices goes under the text rather than squeezing it.
        let stacked = match &row.control {
            Control::Choices(items) => choices_crowd(items),
            Control::Checklist(_) => true,
            #[cfg(feature = "visualizer")]
            Control::ScenePreview(..) => true,
            _ => false,
        };
        let control: AnyElement = match &row.control {
            Control::Switch(on) => {
                let on = *on;
                div()
                    .id(SharedString::from(format!("setting-{key}")))
                    .flex_none()
                    .w(px(40.))
                    .h(px(22.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(if on {
                        theme::primary()
                    } else {
                        theme::raised_high()
                    })
                    .border_1()
                    .border_color(if on {
                        theme::primary()
                    } else {
                        theme::border()
                    })
                    .flex()
                    .items_center()
                    .when(on, |d| d.justify_end())
                    .px(px(2.))
                    .child(div().size(px(16.)).rounded_full().bg(if on {
                        theme::bg()
                    } else {
                        theme::muted()
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| match key {
                        "sandbox" | "network" | "server_compaction" | "clear_tool_results"
                        | "learning" | "update_check" | "pool" => this.toggle_setting(key, cx),
                        "sidebar" => this.toggle_sidebar(window, cx),
                        #[cfg(feature = "voice")]
                        "voice_assistant" => {
                            this.voice_command(if on { "off" } else { "on" }, window, cx)
                        }
                        _ => this.set_setting(key, if on { "off" } else { "on" }, window, cx),
                    }))
                    .into_any_element()
            }
            Control::Choices(items) => {
                // What the chosen one means, under the help.
                if let Some(meaning) = items.iter().find(|i| i.current).and_then(meaning) {
                    text = text.child(
                        div()
                            .text_size(theme::SMALL_SIZE)
                            .text_color(theme::text_soft())
                            .child(meaning),
                    );
                }
                let mut group = div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .justify_end()
                    .max_w(px(460.))
                    .border_1()
                    .border_color(theme::border());
                for (n, item) in items.iter().enumerate() {
                    let (value, chosen) = (item.id.clone(), item.current);
                    group = group.child(
                        div()
                            .id(SharedString::from(format!("setting-{key}-{n}")))
                            .px(px(10.))
                            .py(px(4.))
                            .cursor_pointer()
                            .bg(if chosen {
                                theme::selected_bg()
                            } else {
                                theme::raised()
                            })
                            .text_color(if chosen {
                                theme::text()
                            } else {
                                theme::muted()
                            })
                            .when(chosen, |d| d.font_weight(FontWeight::BOLD))
                            .hover(|d| d.bg(theme::raised_high()))
                            .child(short(item))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_setting(key, &value, window, cx)
                            })),
                    );
                }
                group.into_any_element()
            }
            Control::Button(label) => div()
                .id(SharedString::from(format!("setting-{key}")))
                .flex_none()
                .px(px(14.))
                .py(px(5.))
                .cursor_pointer()
                .bg(theme::selected_bg())
                .text_color(theme::text())
                .hover(|d| d.bg(theme::raised_high()))
                .child(*label)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.settings_button(key, window, cx)),
                )
                .into_any_element(),
            Control::Text(input, label) => div()
                .flex_none()
                .flex()
                .flex_row()
                .gap(px(6.))
                .child(
                    div()
                        .w(px(300.))
                        .px(px(8.))
                        .py(px(4.))
                        .bg(theme::prompt_bg())
                        .border_1()
                        .border_color(theme::border())
                        .child(input.clone()),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("setting-{key}")))
                        .px(px(14.))
                        .py(px(5.))
                        .cursor_pointer()
                        .bg(theme::selected_bg())
                        .text_color(theme::text())
                        .hover(|d| d.bg(theme::raised_high()))
                        .child(*label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.settings_button(key, window, cx)
                        })),
                )
                .into_any_element(),
            #[cfg(feature = "visualizer")]
            Control::ScenePreview(scene, buttons) => {
                let mut bar = div().flex().flex_row().gap(px(8.));
                for (button, label) in buttons.iter().copied() {
                    bar = bar.child(
                        div()
                            .id(SharedString::from(format!("setting-{button}")))
                            .px(px(14.))
                            .py(px(5.))
                            .cursor_pointer()
                            .bg(theme::selected_bg())
                            .text_color(theme::text())
                            .hover(|d| d.bg(theme::raised_high()))
                            .child(label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.settings_button(button, window, cx)
                            })),
                    );
                }
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .w_full()
                            .h(px(84.))
                            .border_1()
                            .border_color(theme::border())
                            .child(super::visualizer::scene_preview(scene.clone())),
                    )
                    .child(bar)
                    .into_any_element()
            }
            Control::Checklist(items) => {
                let mut list = div()
                    .w_full()
                    .bg(theme::prompt_bg())
                    .border_1()
                    .border_color(theme::border())
                    .flex()
                    .flex_col();
                if items.is_empty() {
                    list = list.child(
                        div()
                            .px(px(12.))
                            .py(px(6.))
                            .text_color(theme::muted())
                            .child("No local servers are set up; add them in Providers."),
                    );
                }
                // A server's names under its own header, with what it's doing.
                let mut server = None;
                for (n, item) in items.iter().enumerate() {
                    let (value, ticked, disabled) = (item.id.clone(), item.current, item.disabled);
                    if item.category != server {
                        server = item.category.clone();
                        list = list.child(
                            div()
                                .px(px(12.))
                                .pt(px(if n == 0 { 6. } else { 10. }))
                                .pb(px(2.))
                                .flex()
                                .flex_row()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .text_color(theme::text())
                                        .font_weight(FontWeight::BOLD)
                                        .child(server.clone().unwrap_or_default()),
                                )
                                .child(
                                    div()
                                        .text_size(theme::SMALL_SIZE)
                                        .text_color(theme::muted())
                                        .child(item.description.clone().unwrap_or_default()),
                                ),
                        );
                    }
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("setting-{key}-item-{n}")))
                            .pl(px(28.))
                            .pr(px(12.))
                            .py(px(5.))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .when(!disabled, |d| {
                                d.cursor_pointer().hover(|d| d.bg(theme::raised_high()))
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(16.))
                                    .border_1()
                                    .border_color(if ticked {
                                        theme::primary()
                                    } else {
                                        theme::border()
                                    })
                                    .bg(if ticked {
                                        theme::primary()
                                    } else {
                                        theme::raised()
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(theme::SMALL_SIZE)
                                    .text_color(theme::bg())
                                    .child(if ticked { "✓" } else { "" }),
                            )
                            .child(
                                div()
                                    .text_color(if disabled {
                                        theme::muted()
                                    } else {
                                        theme::text()
                                    })
                                    .child(item.title.clone()),
                            )
                            .when(!disabled, |d| {
                                d.on_click(cx.listener(move |this, _, window, cx| {
                                    this.set_setting(key, &value, window, cx)
                                }))
                            }),
                    );
                }
                list = list.child(div().h(px(6.)));
                list.into_any_element()
            }
            Control::Info(text) => div()
                .flex_none()
                .px(px(8.))
                .py(px(2.))
                .bg(theme::raised_high())
                .text_color(theme::text_soft())
                .child(*text)
                .into_any_element(),
            Control::List(items) => {
                let current = items
                    .iter()
                    .find(|i| i.current)
                    .map(short)
                    .unwrap_or_else(|| "Choose…".into());
                div()
                    .id(SharedString::from(format!("setting-{key}")))
                    .flex_none()
                    .min_w(px(220.))
                    .max_w(px(340.))
                    .px(px(10.))
                    .py(px(5.))
                    .cursor_pointer()
                    .bg(theme::prompt_bg())
                    .border_1()
                    .border_color(if open == Some(key) {
                        theme::primary()
                    } else {
                        theme::border()
                    })
                    .flex()
                    .flex_row()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text())
                            .child(current),
                    )
                    .child(
                        div()
                            .text_color(theme::muted())
                            .child(if open == Some(key) { "▴" } else { "▾" }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(page) = this.settings_page.as_mut() {
                            page.open = if page.open == Some(key) {
                                None
                            } else {
                                Some(key)
                            };
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            }
        };
        let mut block = div()
            .mx(px(16.))
            .px(px(8.))
            .py(px(if compact { 7. } else { 14. }))
            .border_b_1()
            .border_color(theme::border())
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .map(|d| {
                        if stacked {
                            d.flex_col().items_start().gap(px(10.))
                        } else {
                            d.flex_row().items_center().gap(px(24.))
                        }
                    })
                    .child(text)
                    .child(control),
            );
        // An open list: every choice, with what it means.
        if let (Control::List(items), true) = (&row.control, open == Some(key)) {
            let mut options = div()
                .id(SharedString::from(format!("setting-{key}-options")))
                .occlude()
                .max_h(px(280.))
                .overflow_y_scroll()
                .bg(theme::prompt_bg())
                .border_1()
                .border_color(theme::border())
                .flex()
                .flex_col();
            for (n, item) in items.iter().enumerate() {
                let (value, chosen) = (item.id.clone(), item.current);
                let mut line = div()
                    .id(SharedString::from(format!("setting-{key}-option-{n}")))
                    .px(px(12.))
                    .py(px(6.))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .gap(px(10.))
                    .bg(if chosen {
                        theme::selected_bg()
                    } else {
                        theme::prompt_bg()
                    })
                    .hover(|d| d.bg(theme::raised_high()))
                    .child(
                        div()
                            .w(px(14.))
                            .text_color(theme::success())
                            .child(if chosen { "✓" } else { "" }),
                    )
                    .child(div().text_color(theme::text()).child(short(item)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_setting(key, &value, window, cx);
                        if let Some(page) = this.settings_page.as_mut() {
                            page.open = None;
                        }
                    }));
                if let Some(meaning) = meaning(item) {
                    line = line.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::SMALL_SIZE)
                            .text_color(theme::muted())
                            .child(meaning),
                    );
                }
                if let Some(category) = item.category.clone().filter(|c| !c.is_empty()) {
                    line = line.child(
                        div()
                            .text_size(theme::SMALL_SIZE)
                            .text_color(theme::muted())
                            .child(category),
                    );
                }
                options = options.child(line);
            }
            block = block.child(options);
        }
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_read_as_a_short_name_and_a_meaning() {
        let item = PickerItem {
            id: "normal".into(),
            title: "Normal: ask before risky actions".into(),
            ..Default::default()
        };
        assert_eq!(short(&item), "Normal");
        assert_eq!(meaning(&item).as_deref(), Some("Ask before risky actions"));
        let effort = PickerItem {
            id: "high".into(),
            title: "high".into(),
            description: Some("Thorough".into()),
            ..Default::default()
        };
        assert_eq!(
            (short(&effort), meaning(&effort).as_deref()),
            ("high".into(), Some("Thorough"))
        );
    }

    #[test]
    fn long_rows_of_choices_go_under_the_text() {
        let row = |labels: &[&str]| -> Vec<PickerItem> {
            labels
                .iter()
                .map(|l| PickerItem {
                    id: (*l).into(),
                    title: (*l).into(),
                    ..Default::default()
                })
                .collect()
        };
        assert!(!choices_crowd(&row(&["Build", "Plan"])));
        assert!(!choices_crowd(&row(&["Automatic", "Chosen"])));
        assert!(choices_crowd(&row(&[
            "5 requests",
            "10 requests",
            "20 requests",
            "50 requests"
        ])));
        assert!(choices_crowd(&row(&[
            "Normal",
            "Accept edits",
            "Review edits",
            "YOLO"
        ])));
    }

    #[test]
    fn every_section_listed_is_one_settings_use() {
        // The sections a setting can name are the ones on the left.
        for name in [
            "Appearance",
            #[cfg(feature = "visualizer")]
            "Visualizer",
            "Agent",
            "Permissions",
            "Sandbox",
            #[cfg(feature = "assist")]
            "Assist",
            #[cfg(feature = "voice")]
            "Voice",
            "Access",
        ] {
            assert!(SECTIONS.iter().any(|(s, _)| *s == name), "{name}");
        }
    }
}

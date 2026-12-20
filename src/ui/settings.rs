//! Settings: theme, font, default effort, mode, permissions and the rest. What each
//! setting can be and how a choice is applied live here, shared by the Settings page
//! (`ui/settings_page.rs`, ctrl-, and /settings) and the keyboard list it replaced.
//! Most choices apply at once; theme and font are remembered in mage's state, the rest is
//! written to the user's own config file.

use gpui::*;

use super::picker::{PickerItem, PickerKind};
use super::theme;
use super::view::MageView;

fn item(id: &str, title: &str, value: String, current: bool) -> PickerItem {
    PickerItem {
        id: id.into(),
        title: title.into(),
        description: Some(value),
        category: None,
        footer: None,
        current,
        disabled: false,
    }
}

#[cfg(feature = "assist")]
fn assist_language_choices(current: Option<&str>) -> Vec<PickerItem> {
    let mut choices: Vec<_> = [
        ("auto", super::assist::labels().automatic),
        ("en", "English"),
        ("ko", "한국어"),
        ("zh-CN", "简体中文"),
        ("zh-TW", "繁體中文"),
    ]
    .iter()
    .map(|&(id, title)| item(id, title, String::new(), current.unwrap_or("auto") == id))
    .collect();
    for (&id, activity) in crate::assist::ACTIVITIES.iter() {
        if !matches!(id, "en" | "ko" | "zh" | "zh-Hant") {
            choices.push(item(id, id, activity.working.into(), current == Some(id)));
        }
    }
    choices
}

impl MageView {
    fn permission(&self, key: &str) -> &str {
        let p = &self.ws.config.permissions;
        let value = match key {
            "edits" => p.edits.as_deref(),
            "bash" => p.bash.as_deref(),
            _ => p.webfetch.as_deref(),
        };
        value.unwrap_or(if key == "bash" { "ask" } else { "allow" })
    }

    pub(super) fn settings_items(&self) -> Vec<PickerItem> {
        let sandbox = crate::policy::Sandbox::resolve(&self.ws.config.permissions);
        let effort = self.selection.effort.as_str().to_owned();
        let mut items = vec![
            item("theme", "Theme", theme::theme_name(), false),
            item("font", "Font", theme::font().to_string(), false),
            item("effort", "Reasoning effort", effort, false),
            item(
                "explorer_model",
                "Explorer model (explore subagents)",
                self.ws
                    .config
                    .explorer_model
                    .clone()
                    .unwrap_or_else(|| "auto: a smaller model from the same provider".into()),
                false,
            ),
            item(
                "pool",
                "Spread agents across servers",
                if self.ws.config.pool.on() {
                    format!("on: {} servers", self.pool_members().len())
                } else {
                    "off".into()
                },
                false,
            ),
            item("mode", "Mode", self.selection.mode.label().into(), false),
            item(
                "edits",
                "File edits in the project",
                self.permission("edits").into(),
                false,
            ),
            item(
                "bash",
                "Shell commands not on the safe list",
                format!("{} (the sandbox lets them run)", self.permission("bash")),
                false,
            ),
        ];
        #[cfg(feature = "kanban")]
        items.push(item(
            "kanban",
            "Kanban (a left bar to switch between mage and your boards)",
            if self.kanban_bar() {
                "on".into()
            } else {
                "off".into()
            },
            false,
        ));
        #[cfg(feature = "voice")]
        items.push(item(
            "speak_replies",
            "Speak replies (read every answer aloud; [voice] in the config picks the voice)",
            if crate::state::State::load().speak_replies.unwrap_or(false) {
                "on".into()
            } else {
                "off".into()
            },
            false,
        ));
        #[cfg(feature = "web-ui")]
        items.push(item(
            "web_ui",
            "Web UI (mage in a browser, on this machine)",
            if self.web.is_some() {
                "on".into()
            } else {
                "off".into()
            },
            false,
        ));
        if cfg!(feature = "cloud") {
            items.push(item(
                "webfetch",
                "Web fetches",
                self.permission("webfetch").into(),
                false,
            ));
        }
        if cfg!(feature = "cloud") {
            let on_off = |v: Option<bool>| if v.unwrap_or(false) { "on" } else { "off" };
            items.push(item(
                "server_compaction",
                "Claude: server-side compaction (beta)",
                on_off(self.ws.config.server_compaction).into(),
                false,
            ));
            items.push(item(
                "clear_tool_results",
                "Claude: clear old tool results (beta)",
                on_off(self.ws.config.clear_tool_results).into(),
                false,
            ));
        }
        items.push(item(
            "learning",
            "Learn from sessions",
            if self.ws.learning_enabled(&self.selection) {
                "on".into()
            } else {
                "off".into()
            },
            false,
        ));
        if !cfg!(feature = "force-sandbox") {
            items.push(item(
                "sandbox",
                "Sandbox",
                if sandbox.wanted {
                    "on".into()
                } else {
                    "off".into()
                },
                false,
            ));
        }
        items.push(item(
            "network",
            "Network inside the sandbox",
            if sandbox.network {
                "allowed".into()
            } else {
                "blocked".into()
            },
            false,
        ));
        #[cfg(feature = "assist")]
        {
            let desktop = &self.ws.config.desktop;
            let l = super::assist::labels();
            let value = |language: Option<&str>| match language {
                None | Some("auto") => l.automatic.into(),
                Some(id) => id.into(),
            };
            items.push(item(
                "assist_ui_language",
                l.ui_language,
                value(desktop.ui_language.as_deref()),
                false,
            ));
            items.push(item(
                "assist_language",
                l.command_language,
                value(desktop.language.as_deref()),
                false,
            ));
        }
        for i in &mut items {
            i.category = Some(match i.id.as_str() {
                #[cfg(feature = "assist")]
                "assist_ui_language" | "assist_language" => "Assist".into(),
                "theme" | "font" => "Appearance".into(),
                "web_ui" => "Access".into(),
                "kanban" => "Appearance".into(),
                "speak_replies" => "Voice".into(),
                "effort" | "explorer_model" | "pool" | "mode" | "server_compaction"
                | "clear_tool_results" | "learning" => "Agent".into(),
                _ => "Permissions".into(),
            });
        }
        items
    }

    pub(super) fn settings_value_items(&self, cx: &App) -> Vec<PickerItem> {
        match self.settings_target.clone() {
            Some(key) => self.setting_choices(&key, cx),
            None => Vec::new(),
        }
    }

    /// What setting `key` can be set to, the current one marked.
    pub(super) fn setting_choices(&self, key: &str, cx: &App) -> Vec<PickerItem> {
        let choice = |id: &str, title: &str, current: bool| item(id, title, String::new(), current);
        match Some(key) {
            #[cfg(feature = "assist")]
            Some("assist_ui_language") => {
                assist_language_choices(self.ws.config.desktop.ui_language.as_deref())
            }
            #[cfg(feature = "assist")]
            Some("assist_language") => {
                assist_language_choices(self.ws.config.desktop.language.as_deref())
            }
            Some("effort") => self.effort_items(),
            Some("agent") => self.agent_items(),
            // The models of connected providers (Providers connects more).
            Some("model") => self
                .model_items()
                .into_iter()
                .filter(|m| {
                    m.category.as_deref() != Some("Recent") && !m.id.starts_with("connect:")
                })
                .collect(),
            Some("theme") => {
                let current = theme::theme_name();
                [
                    ("dark".to_owned(), "Dark".to_owned()),
                    ("light".to_owned(), "Light".to_owned()),
                ]
                .into_iter()
                .chain(theme::user_themes().into_iter().map(|n| (n.clone(), n)))
                .map(|(id, title)| choice(&id, &title, current == id))
                .collect()
            }
            Some("speak_replies") => {
                let on = crate::state::State::load().speak_replies.unwrap_or(false);
                vec![choice("off", "Off", !on), choice("on", "On", on)]
            }
            #[cfg(feature = "kanban")]
            Some("kanban") => vec![
                choice("off", "Off", !self.kanban_bar()),
                choice(
                    "on",
                    "On: a left bar with mage and the kanban",
                    self.kanban_bar(),
                ),
            ],
            #[cfg(feature = "kanban")]
            Some("kanban_server") => {
                let remote = self.kanban_remote || self.ws.config.kanban_server.is_some();
                vec![
                    choice(
                        "local",
                        "This computer: boards kept here, for this mage only",
                        !remote,
                    ),
                    choice(
                        "remote",
                        "A server: shared boards that other mage instances use too",
                        remote,
                    ),
                ]
            }
            #[cfg(feature = "web-ui")]
            Some("web_ui") => vec![
                choice("off", "Off", self.web.is_none()),
                choice(
                    "on",
                    "On: serve it on this machine while the window is open",
                    self.web.is_some(),
                ),
            ],
            Some("font") => {
                let installed = cx.text_system().all_font_names();
                let current = theme::font();
                theme::MONOSPACE_FONTS
                    .iter()
                    .filter(|f| installed.iter().any(|i| i == *f))
                    .map(|f| choice(f, f, current.as_ref() == *f))
                    .chain(std::iter::once(choice(
                        "monospace",
                        "System monospace",
                        current.as_ref() == "monospace",
                    )))
                    .collect()
            }
            Some(key @ ("learning_skill_steps" | "learning_memory_turns")) => {
                let config = &self.ws.config;
                let now = if key == "learning_skill_steps" {
                    config.learning_skill_steps
                } else {
                    config.learning_memory_turns
                }
                .unwrap_or(10);
                let unit = if key == "learning_skill_steps" {
                    "requests"
                } else {
                    "messages"
                };
                [5, 10, 20, 50]
                    .iter()
                    .map(|n| choice(&n.to_string(), &format!("{n} {unit}"), *n == now))
                    .collect()
            }
            Some("goal_max_turns") => {
                let now = self
                    .ws
                    .config
                    .goal_max_turns
                    .unwrap_or(crate::goal::DEFAULT_MAX_TURNS);
                let mut list: Vec<_> = [10, 25, 50, 100]
                    .iter()
                    .map(|n| choice(&n.to_string(), &format!("{n} turns"), *n == now))
                    .collect();
                // A number set in the config file shows as picked too.
                if ![10, 25, 50, 100].contains(&now) {
                    list.push(choice(&now.to_string(), &format!("{now} turns"), true));
                }
                list
            }
            Some("mode") => {
                let mode = self.selection.mode;
                #[allow(unused_mut)]
                let mut list = vec![
                    choice(
                        "normal",
                        "Normal: ask before risky actions",
                        mode == crate::policy::Mode::Normal,
                    ),
                    choice(
                        "accept-edits",
                        "Accept edits: file edits never ask",
                        mode == crate::policy::Mode::AcceptEdits,
                    ),
                    choice(
                        "review",
                        "Review edits: see each change and keep it hunk by hunk",
                        mode == crate::policy::Mode::Review,
                    ),
                ];
                #[cfg(feature = "yolo")]
                list.push(choice(
                    "yolo",
                    "YOLO: run everything except deny rules",
                    mode == crate::policy::Mode::Yolo,
                ));
                list
            }
            Some(key @ ("edits" | "webfetch")) => {
                let now = self.permission(key);
                vec![
                    choice("allow", "Allow", now == "allow"),
                    choice("ask", "Ask first", now == "ask"),
                ]
            }
            Some("explorer_model") => {
                let now = self.ws.config.explorer_model.clone();
                let mut list = vec![item(
                    "auto",
                    "Auto",
                    "a smaller, faster model from the main model's provider".into(),
                    now.is_none(),
                )];
                list.extend(
                    self.model_items()
                        .into_iter()
                        .filter(|m| {
                            m.category.as_deref() != Some("Recent") && !m.id.starts_with("connect:")
                        })
                        .map(|mut m| {
                            m.current = now.as_deref() == Some(m.id.as_str());
                            m
                        }),
                );
                list
            }
            Some("pool_servers") => {
                let chosen = self.ws.config.pool.chosen();
                vec![
                    choice(
                        "auto",
                        "Automatic: local servers that run the same model",
                        !chosen,
                    ),
                    choice("chosen", "Chosen: the servers ticked below", chosen),
                ]
            }
            Some("pool_members") => self.pool_member_items(),
            Some("bash") => {
                let now = self.permission("bash");
                vec![
                    choice("ask", "Ask first", now == "ask"),
                    choice("allow", "Allow", now == "allow"),
                ]
            }
            #[cfg(feature = "visualizer")]
            Some("visualizer_scene") => self.visualizer_scene_choices(),
            #[cfg(feature = "voice")]
            Some("voice_listener") => {
                let current = self.ws.config.voice.listener().to_owned();
                [
                    (
                        cfg!(feature = "local-voice"),
                        "moonshine",
                        "Moonshine: hears you on this computer",
                    ),
                    (
                        true,
                        "whisper",
                        "whisper.cpp: the whisper-cli program and a model",
                    ),
                    (
                        cfg!(feature = "cloud"),
                        "openai",
                        "OpenAI: its transcription, with your OpenAI key",
                    ),
                ]
                .into_iter()
                .filter(|(offered, _, _)| *offered)
                .map(|(_, id, title)| choice(id, title, current == id))
                .collect()
            }
            #[cfg(feature = "voice")]
            Some("voice_speaker") => {
                let current = self.ws.config.voice.speaker().to_owned();
                let options = [
                    (
                        cfg!(feature = "local-voice"),
                        "kokoro",
                        "Kokoro: natural voices made on this computer",
                    ),
                    (
                        cfg!(feature = "cloud"),
                        "openai",
                        "OpenAI: its speech service, with your OpenAI key",
                    ),
                    (true, "piper", "Piper: the piper program and a voice model"),
                    (true, "espeak", "espeak-ng: the espeak-ng program"),
                    (
                        cfg!(target_os = "macos"),
                        "say",
                        "macOS: the system's own voices",
                    ),
                    (true, "off", "Off: never read aloud"),
                ];
                options
                    .into_iter()
                    .filter(|(offered, _, _)| *offered)
                    .map(|(_, id, title)| (id, title))
                    .map(|(id, title)| choice(id, title, current == id))
                    .collect()
            }
            #[cfg(feature = "local-voice")]
            Some("kokoro_voice") => {
                let current = self
                    .ws
                    .config
                    .voice
                    .voice
                    .clone()
                    .unwrap_or_else(|| crate::local_voice::DEFAULT_VOICE.into());
                crate::local_voice::VOICES
                    .iter()
                    .map(|v| choice(v.name, &v.label(), current == v.name))
                    .collect()
            }
            #[cfg(feature = "visualizer")]
            Some("visualizer_motion") => self.visualizer_motion_choices(),
            #[cfg(feature = "visualizer")]
            Some("visualizer_drive") => self.visualizer_drive_choices(),
            #[cfg(feature = "visualizer")]
            Some(key) => super::visualizer::Anim::from_setting_key(key)
                .map(|anim| self.visualizer_choices(anim))
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Settings that are flipped rather than chosen from a list.
    pub(super) fn toggle_setting(&mut self, key: &str, cx: &mut Context<Self>) {
        match key {
            "sandbox" => self.toggle_sandbox(false, cx),
            "network" => self.toggle_sandbox(true, cx),
            "learning" => {
                let on = !self.ws.learning_enabled(&self.selection);
                self.ws.config.learning = Some(on);
                match crate::config::set_user_top_value(key, on.into()) {
                    Ok(path) => self.show_toast(format!("Saved to {}", path.display()), false, cx),
                    Err(error) => self.show_toast(format!("Couldn't save: {error:#}"), true, cx),
                }
            }
            // On unless turned off; off also hides a button already showing.
            "update_check" => {
                let on = self.ws.config.update_check == Some(false);
                self.ws.config.update_check = Some(on);
                if !on {
                    self.update = None;
                }
                match crate::config::set_user_top_value(key, on.into()) {
                    Ok(path) => self.show_toast(format!("Saved to {}", path.display()), false, cx),
                    Err(error) => self.show_toast(format!("Couldn't save: {error:#}"), true, cx),
                }
            }
            "pool" => {
                let on = !self.ws.config.pool.on();
                self.ws.config.pool.enabled = Some(on);
                match crate::config::set_user_value("pool", "enabled", on.into()) {
                    Ok(path) => {
                        let found = self.pool_members().len();
                        let note = if !on {
                            format!(
                                "Agents use the model they ask for. Saved to {}",
                                path.display()
                            )
                        } else if found < 2 {
                            "On, but no two servers run the same model yet; tick them under Servers in the pool.".into()
                        } else {
                            format!(
                                "Agents spread across {found} servers from the next message on. Saved to {}",
                                path.display()
                            )
                        };
                        self.show_toast(note, false, cx)
                    }
                    Err(error) => self.show_toast(format!("Couldn't save: {error:#}"), true, cx),
                }
            }
            "server_compaction" | "clear_tool_results" => {
                let config = &mut self.ws.config;
                let slot = if key == "server_compaction" {
                    &mut config.server_compaction
                } else {
                    &mut config.clear_tool_results
                };
                let on = !slot.unwrap_or(false);
                *slot = Some(on);
                match crate::config::set_user_top_value(key, on.into()) {
                    Ok(path) => self.show_toast(format!("Saved to {}", path.display()), false, cx),
                    Err(error) => self.show_toast(format!("Couldn't save: {error:#}"), true, cx),
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Enter on a setting: open its choices (or toggle it).
    pub(super) fn open_setting(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "effort" => self.open_picker(PickerKind::Effort, window, cx),
            "sandbox" | "network" | "server_compaction" | "clear_tool_results" | "learning"
            | "pool" => {
                self.toggle_setting(id, cx);
                self.open_picker(PickerKind::Settings, window, cx);
            }
            other => {
                self.settings_target = Some(other.to_owned());
                self.open_picker(PickerKind::SettingsValue, window, cx);
            }
        }
    }

    pub(super) fn apply_setting(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.settings_target.take() else {
            return;
        };
        self.set_setting(&key, value, window, cx);
        self.open_picker(PickerKind::Settings, window, cx);
    }

    /// Sets `key` to `value` (one of its [`setting_choices`](Self::setting_choices)).
    pub(super) fn set_setting(
        &mut self,
        key: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key {
            #[cfg(feature = "assist")]
            "assist_ui_language" | "assist_language" => {
                if !assist_language_choices(None)
                    .iter()
                    .any(|row| row.id == value)
                {
                    return;
                }
                let desktop = &mut self.ws.config.desktop;
                let (field, selected) = if key == "assist_ui_language" {
                    ("ui_language", &mut desktop.ui_language)
                } else {
                    ("language", &mut desktop.language)
                };
                match crate::config::set_user_value("desktop", field, value.into()) {
                    Ok(_) => {
                        *selected = Some(value.to_owned());
                        self.show_toast("Restart MAGE to apply the Assist language.", false, cx);
                    }
                    Err(error) => self.show_toast(format!("Couldn't save: {error:#}"), true, cx),
                }
            }
            "effort" => {
                if let Some(effort) = crate::providers::Effort::parse(value) {
                    self.set_effort(effort, cx);
                }
            }
            "learning_skill_steps" | "learning_memory_turns" | "goal_max_turns" => {
                if let Ok(n) = value.parse::<u32>() {
                    if key == "learning_skill_steps" {
                        self.ws.config.learning_skill_steps = Some(n);
                    } else if key == "goal_max_turns" {
                        self.ws.config.goal_max_turns = Some(n);
                    } else {
                        self.ws.config.learning_memory_turns = Some(n);
                    }
                    match crate::config::set_user_top_value(key, i64::from(n).into()) {
                        Ok(path) => {
                            self.show_toast(format!("Saved to {}", path.display()), false, cx)
                        }
                        Err(error) => {
                            self.show_toast(format!("Couldn't save: {error:#}"), true, cx)
                        }
                    }
                }
                cx.notify();
            }
            #[cfg(feature = "voice")]
            "voice_speaker" | "kokoro_voice" | "voice_listener" => {
                let field = match key {
                    "voice_speaker" => "speak",
                    "voice_listener" => "listen",
                    _ => "voice",
                };
                match crate::config::set_user_value("voice", field, value.into()) {
                    Ok(_) => {
                        if key == "voice_listener" {
                            self.ws.config.voice.listen = Some(value.to_owned());
                        } else if key == "voice_speaker" {
                            self.ws.config.voice.speak = Some(value.to_owned());
                        } else {
                            self.ws.config.voice.voice = Some(value.to_owned());
                            // Hear the voice just picked.
                            #[cfg(feature = "local-voice")]
                            self.say(crate::local_voice::sample(value), cx);
                        }
                    }
                    Err(error) => self.show_toast(format!("Couldn't save: {error:#}"), true, cx),
                }
                cx.notify();
            }
            "agent" => {
                if let Some(agent) = crate::tools::Agent::parse(value) {
                    self.selection.agent = agent;
                }
            }
            "model" => self.set_model(value.to_owned(), cx),
            "theme" => {
                theme::set_theme(value);
                crate::state::State::update(|s| s.theme = Some(value.to_owned()));
                cx.refresh_windows();
            }
            #[cfg(feature = "voice")]
            "speak_replies" => {
                let on = value == "on";
                crate::state::State::update(|s| s.speak_replies = Some(on));
                if !on {
                    self.stop_speaking();
                }
                cx.notify();
            }
            #[cfg(feature = "visualizer")]
            "visualizer" => self.set_visualizer(value == "on", cx),
            #[cfg(feature = "visualizer")]
            "visualizer_scene" => self.set_visualizer_scene(value, cx),
            #[cfg(feature = "visualizer")]
            "visualizer_motion" => self.set_visualizer_motion(value, cx),
            #[cfg(feature = "visualizer")]
            "visualizer_drive" => self.set_visualizer_drive(value, cx),
            #[cfg(feature = "visualizer")]
            key if super::visualizer::Anim::from_setting_key(key).is_some() => {
                if let Some(anim) = super::visualizer::Anim::from_setting_key(key) {
                    self.set_visualizer_metric(anim, crate::vitals::Metric::parse(value), cx);
                }
            }
            #[cfg(feature = "kanban")]
            "kanban" => {
                let on = value == "on";
                crate::state::State::update(|s| s.kanban = Some(on));
                if !on {
                    self.show_kanban(false, window, cx);
                }
                cx.notify();
            }
            // This computer's boards, or a server's: "A server" shows the address field,
            // and its Connect button makes the switch.
            #[cfg(feature = "kanban")]
            "kanban_server" => {
                if value == "remote" {
                    self.kanban_remote = true;
                    let input = self.kanban_server_input(cx);
                    window.focus(&input.read(cx).focus_handle(cx));
                } else {
                    self.kanban_remote = false;
                    if self.ws.config.kanban_server.is_some() {
                        match crate::config::remove_user_top_value(&["kanban_server"]) {
                            Ok(_) => {
                                self.use_kanban_server(None, cx);
                                self.show_toast("Kanban: using this computer's boards.", false, cx);
                            }
                            Err(error) => self.show_toast(
                                format!("Couldn't save the change: {error:#}"),
                                true,
                                cx,
                            ),
                        }
                    }
                }
                cx.notify();
            }
            #[cfg(feature = "web-ui")]
            "web_ui" => {
                let on = value == "on";
                crate::state::State::update(|s| s.web_ui = Some(on));
                self.set_web_ui(on, true, cx);
            }
            "font" => {
                theme::set_font(value);
                crate::state::State::update(|s| s.font = Some(value.to_owned()));
                cx.refresh_windows();
            }
            "mode" => match value {
                "accept-edits" => self.set_mode(crate::policy::Mode::AcceptEdits, cx),
                "review" => self.set_mode(crate::policy::Mode::Review, cx),
                #[cfg(feature = "yolo")]
                "yolo" => self.set_mode(crate::policy::Mode::Yolo, cx),
                _ => self.set_mode(crate::policy::Mode::Normal, cx),
            },
            "explorer_model" => {
                let saved = if value == "auto" {
                    self.ws.config.explorer_model = None;
                    crate::config::remove_user_top_value(&["explorer_model", "subagent_model"])
                } else {
                    self.ws.config.explorer_model = Some(value.to_owned());
                    crate::config::remove_user_top_value(&["subagent_model"]).and_then(|_| {
                        crate::config::set_user_top_value("explorer_model", value.into())
                    })
                };
                match saved {
                    Ok(path) => self.show_toast(format!("Saved to {}", path.display()), false, cx),
                    Err(error) => self.show_toast(format!("Couldn't save: {error:#}"), true, cx),
                }
            }
            "pool_servers" => self.set_pool_servers(value == "chosen", cx),
            "pool_members" => self.toggle_pool_member(value, cx),
            key @ ("edits" | "bash" | "webfetch") => {
                let permissions = &mut self.ws.config.permissions;
                let slot = match key {
                    "edits" => &mut permissions.edits,
                    "bash" => &mut permissions.bash,
                    _ => &mut permissions.webfetch,
                };
                *slot = Some(value.to_owned());
                match crate::config::set_user_value("permissions", key, value.into()) {
                    Ok(path) => self.show_toast(format!("Saved to {}", path.display()), false, cx),
                    Err(error) => self.show_toast(format!("Couldn't save: {error:#}"), true, cx),
                }
            }
            _ => {}
        }
        let _ = window;
        cx.notify();
    }
}

/// The node pool's settings: which servers agents are spread across.
impl MageView {
    /// The servers in the pool now: the ticked ones, or the automatic choice.
    pub(super) fn pool_members(&self) -> Vec<String> {
        let mut settings = self.ws.config.pool.clone();
        settings.enabled = Some(true);
        crate::pool::members(&settings, &self.ws.registry.pool_candidates())
    }

    /// Every server the pool could use, ticked when it's in the pool: the models of local
    /// providers, and any chosen by hand elsewhere. Each is a model's name, under its
    /// server (the category), with what the server is doing (the description).
    pub(super) fn pool_member_items(&self) -> Vec<PickerItem> {
        let members = self.pool_members();
        let chosen = &self.ws.config.pool.members;
        let mut items = Vec::new();
        for provider in &self.ws.registry.providers {
            for model in &provider.models {
                let model_ref = format!("{}/{}", provider.id, model.id);
                if !provider.local && !chosen.contains(&model_ref) {
                    continue;
                }
                let agents = crate::pool::agents_on(&provider.id);
                let state = if !provider.available {
                    "not answering".to_owned()
                } else if agents == 1 {
                    "1 agent now".to_owned()
                } else {
                    format!("{agents} agents now")
                };
                items.push(PickerItem {
                    id: model_ref.clone(),
                    title: model.id.clone(),
                    description: Some(state),
                    category: Some(provider.name.clone()),
                    footer: None,
                    current: members.contains(&model_ref),
                    disabled: !provider.available,
                });
            }
        }
        items
    }

    fn save_pool_members(&mut self, members: Vec<String>, cx: &mut Context<Self>) {
        let saved = if members.is_empty() {
            crate::config::remove_user_value("pool", "members")
        } else {
            let list: toml_edit::Array = members.iter().map(String::as_str).collect();
            crate::config::set_user_value("pool", "members", list.into())
        };
        self.ws.config.pool.members = members;
        if let Err(error) = saved {
            self.show_toast(format!("Couldn't save: {error:#}"), true, cx);
        }
    }

    /// Automatic, or the servers ticked by hand (starting from the automatic ones).
    fn set_pool_servers(&mut self, by_hand: bool, cx: &mut Context<Self>) {
        if !by_hand {
            self.save_pool_members(Vec::new(), cx);
            self.show_toast("The pool picks its servers itself.", false, cx);
        } else if !self.ws.config.pool.chosen() {
            let members = self.pool_members();
            if members.is_empty() {
                self.show_toast("Tick the servers to use below.", false, cx);
            } else {
                self.save_pool_members(members, cx);
                self.show_toast("Untick a server to take it out of the pool.", false, cx);
            }
        }
        cx.notify();
    }

    /// Ticks or unticks a server; ticking one while the pool is automatic chooses by hand
    /// from what was automatic.
    fn toggle_pool_member(&mut self, model_ref: &str, cx: &mut Context<Self>) {
        // A chosen server that isn't answering now stays chosen.
        let mut members = if self.ws.config.pool.chosen() {
            self.ws.config.pool.members.clone()
        } else {
            self.pool_members()
        };
        if let Some(at) = members.iter().position(|m| m == model_ref) {
            if members.len() == 1 {
                self.show_toast(
                    "Keep one server at least; the switch above turns spreading off.",
                    true,
                    cx,
                );
                return;
            }
            members.remove(at);
        } else {
            members.push(model_ref.to_owned());
        }
        self.save_pool_members(members, cx);
        cx.notify();
    }
}

#[cfg(all(test, feature = "assist"))]
mod tests {
    #[test]
    fn assist_language_choices_default_to_auto_and_keep_chinese_variants_distinct() {
        let choices = super::assist_language_choices(None);
        assert_eq!(choices.len(), crate::assist::ACTIVITIES.len() + 1);
        assert_eq!(choices[0].title, super::super::assist::labels().automatic);
        assert!(
            super::assist_language_choices(Some("es"))
                .iter()
                .any(|row| row.current && row.id == "es")
        );
        for current in [None, Some("en"), Some("ko"), Some("zh-CN"), Some("zh-TW")] {
            let selected: Vec<_> = super::assist_language_choices(current)
                .into_iter()
                .filter(|choice| choice.current)
                .map(|choice| choice.id)
                .collect();
            assert_eq!(selected, [current.unwrap_or("auto")]);
        }
    }
}

//! Things the interface remembers between launches: window size and effort.
//! (Open tabs are remembered per project; see `ui::view`.) Kept in the database (`kv` table, key `state`), apart from the user's config.

use crate::providers::Effort;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Last window size in logical pixels.
    pub window_width: Option<f32>,
    pub window_height: Option<f32>,
    pub window_maximized: bool,
    /// Last chosen reasoning effort.
    pub effort: Option<Effort>,
    /// Sandbox shell commands (Settings → Sandbox); `None` means the default (on).
    pub sandbox: Option<bool>,
    /// Let sandboxed commands use the network; `None` means the default (yes).
    pub sandbox_network: Option<bool>,
    /// Chosen in Settings: "dark" or "light".
    #[serde(default)]
    pub theme: Option<String>,
    /// Chosen in Settings: the interface font.
    #[serde(default)]
    pub font: Option<String>,
    /// The first-run welcome was dismissed.
    #[serde(default)]
    pub welcomed: bool,
    /// Chosen in Settings: serve the web UI while the window is open.
    #[serde(default)]
    pub web_ui: Option<bool>,
    /// Chosen in Settings: the left bar that switches between mage and the kanban.
    #[serde(default)]
    pub kanban: Option<bool>,
    /// Chosen in Settings: read every answer aloud.
    #[serde(default)]
    pub speak_replies: Option<bool>,
    /// The model last picked (`provider/model`): new tabs and the next start use it.
    #[serde(default)]
    pub model: Option<String>,
    /// The terminal pane's height in logical pixels, as last dragged or resized.
    #[serde(default)]
    pub terminal_height: Option<f32>,
    /// Which side of the window the terminal pane is docked to, from its options menu.
    #[serde(default)]
    pub terminal_dock: Option<TerminalDock>,
    /// The terminal pane's width in logical pixels when it's docked left or right.
    #[serde(default)]
    pub terminal_width: Option<f32>,
    /// Toggled with ctrl-x g, /visualizer or Settings: the scenery under the title bar.
    #[serde(default)]
    pub visualizer: Option<bool>,
    /// Chosen in Settings: what each part of the visualizer's scene follows, by name
    /// ("orb" → "cpu", or "off"). Parts not listed follow their defaults.
    #[serde(default)]
    pub visualizer_map: std::collections::BTreeMap<String, String>,
    /// Chosen in Settings: the visualizer's scene, by name (none: the built-in tower).
    #[serde(default)]
    pub visualizer_scene: Option<String>,
    /// Chosen in Settings: how often the visualizer moves ("still", "calm", "smooth").
    #[serde(default)]
    pub visualizer_motion: Option<String>,
    /// Chosen in Settings: what moves the visualizer's scene ("readings": each part
    /// follows its reading; "free": every part moves on its own, and every reading is
    /// shown).
    #[serde(default)]
    pub visualizer_drive: Option<String>,
}

/// The state as last loaded or saved by this process. Saves go through the store's
/// background writer, so reading back from the database could miss a recent change.
static CACHE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

impl State {
    pub fn load() -> State {
        let mut cache = CACHE.lock().unwrap();
        cache
            .get_or_insert_with(|| {
                crate::store::get()
                    .kv("state")
                    .and_then(|text| serde_json::from_str(&text).ok())
                    .unwrap_or_default()
            })
            .clone()
    }

    pub fn save(&self) {
        *CACHE.lock().unwrap() = Some(self.clone());
        if let Ok(text) = serde_json::to_string_pretty(self) {
            crate::store::get().set_kv("state", text);
        }
    }

    /// Loads, changes and saves in one step.
    pub fn update(change: impl FnOnce(&mut State)) {
        let mut state = State::load();
        let before = state.clone();
        change(&mut state);
        if state != before {
            state.save();
        }
    }
}

/// Where the terminal pane sits in the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalDock {
    Top,
    #[default]
    Bottom,
    Left,
    Right,
}

impl TerminalDock {
    pub const ALL: [TerminalDock; 4] = [Self::Top, Self::Bottom, Self::Left, Self::Right];

    pub fn label(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Bottom => "Bottom",
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }

    /// Whether the pane stands beside the conversation (so its width is what resizes).
    pub fn beside(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

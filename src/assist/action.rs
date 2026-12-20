//! Untrusted proposals become a batch only after every step has been checked.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Open {
        text: String,
    },
    Type {
        text: String,
    },
    // Only a direct, literal local command may temporarily own CLIPBOARD.
    #[serde(skip)]
    Paste {
        text: String,
    },
    Press {
        text: String,
    },
    Label {
        text: String,
        x: f64,
        y: f64,
    },
    Move {
        x: f64,
        y: f64,
    },
    Drag {
        x: f64,
        y: f64,
        to_x: f64,
        to_y: f64,
    },
    Click {
        x: Option<f64>,
        y: Option<f64>,
    },
    DoubleClick {
        x: Option<f64>,
        y: Option<f64>,
    },
    RightClick {
        x: Option<f64>,
        y: Option<f64>,
    },
    Scroll {
        x: Option<f64>,
        y: Option<f64>,
        delta: i32,
    },
    Box {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Line {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    CopyRegion {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Record {
        seconds: u8,
    },
    RecordWebm {
        seconds: u8,
    },
    Wait {
        ms: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValidatedBatch(Vec<Action>);

impl ValidatedBatch {
    pub fn new(actions: Vec<Action>) -> Result<Self, String> {
        Self::with_support(actions, |_| true)
    }

    /// The predicate checks a snapshot of capabilities, not permission to execute.
    pub fn with_support(
        mut actions: Vec<Action>,
        supports: impl Fn(&Action) -> bool,
    ) -> Result<Self, String> {
        if !(1..=8).contains(&actions.len()) {
            return Err("Expected 1–8 actions.".into());
        }
        for (i, action) in actions.iter_mut().enumerate() {
            action
                .validate()
                .map_err(|reason| format!("Step {}: {reason}", i + 1))?;
            if !supports(action) {
                return Err(format!("Step {}: Unsupported action.", i + 1));
            }
        }
        Ok(Self(actions))
    }

    pub fn actions(&self) -> &[Action] {
        &self.0
    }
}

fn point(x: f64, y: f64) -> Result<(), &'static str> {
    if (0.0..=1000.0).contains(&x) && (0.0..=1000.0).contains(&y) {
        Ok(())
    } else {
        Err("Expected a point on the 0–1000 grid.")
    }
}

impl Action {
    pub(super) fn validate(&mut self) -> Result<(), &'static str> {
        if let Self::Open { text }
        | Self::Type { text }
        | Self::Paste { text }
        | Self::Press { text }
        | Self::Label { text, .. } = self
            && (text.trim().is_empty() || text.encode_utf16().count() > 5000)
        {
            return Err("Expected nonblank text of at most 5000 UTF-16 units.");
        }
        match self {
            Self::Open { text } => *text = app_id(text).ok_or("Unsupported app.")?.into(),
            Self::Press { text } => *text = chord(text).ok_or("Unsupported shortcut.")?,
            Self::Move { x, y } | Self::Label { x, y, .. } => point(*x, *y)?,
            Self::Drag { x, y, to_x, to_y } => {
                point(*x, *y)?;
                point(*to_x, *to_y)?;
                if (*x, *y) == (*to_x, *to_y) {
                    return Err("Drag endpoints must differ.");
                }
            }
            Self::Scroll { delta, .. } if delta.unsigned_abs() > 3000 => {
                return Err("Invalid scroll amount.");
            }
            Self::Click { x, y }
            | Self::DoubleClick { x, y }
            | Self::RightClick { x, y }
            | Self::Scroll { x, y, .. } => match (*x, *y) {
                (Some(x), Some(y)) => point(x, y)?,
                (None, None) => (),
                _ => return Err("Provide both coordinates or neither."),
            },
            Self::Box {
                x,
                y,
                width,
                height,
            }
            | Self::Line {
                x,
                y,
                width,
                height,
            }
            | Self::CopyRegion {
                x,
                y,
                width,
                height,
            } => {
                point(*x, *y)?;
                if !(*width > 0.0
                    && *width <= 1000.0 - *x
                    && *height > 0.0
                    && *height <= 1000.0 - *y)
                {
                    return Err("Expected a positive region inside the grid.");
                }
            }
            Self::RecordWebm { .. } if !cfg!(feature = "assist-webm") => {
                return Err("WebM recording requires the assist-webm build feature.");
            }
            Self::Record { seconds } | Self::RecordWebm { seconds }
                if !(1..=15).contains(&*seconds) =>
            {
                return Err("Record for 1–15 seconds.");
            }
            Self::Wait { ms } if !(1..=15_000).contains(&*ms) => {
                return Err("Wait for 1–15000 milliseconds.");
            }
            Self::Type { .. }
            | Self::Paste { .. }
            | Self::Record { .. }
            | Self::RecordWebm { .. }
            | Self::Wait { .. } => (),
        }
        Ok(())
    }
}

pub(super) const FOLDERS: &[&str] = &["desktop", "documents", "downloads", "pictures", "videos"];
const APPS: &[&str] = &[
    "calendar",
    "mail",
    "calculator",
    "notes",
    "files",
    "browser",
    "settings",
    "music",
    "camera",
    "spotify",
    "chrome",
    "slack",
    "textedit",
    "notepad",
    "firefox",
    "edge",
    "word",
    "excel",
    "teams",
    "vscode",
];

/// These IDs are catalogue keys, not paths, URIs or executable names.
pub(super) fn app_id(text: &str) -> Option<&'static str> {
    let name = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let id = match name.strip_suffix(".app").unwrap_or(&name) {
        #[cfg(target_os = "linux")]
        "safari" | "default browser" | "photo booth" => return None,
        #[cfg(not(target_os = "linux"))]
        "safari" | "default browser" => "browser",
        "web browser" => "browser",
        "google chrome" => "chrome",
        "microsoft edge" => "edge",
        "microsoft word" => "word",
        "microsoft excel" => "excel",
        "microsoft teams" => "teams",
        "visual studio code" | "vs code" => "vscode",
        "finder" | "file explorer" => "files",
        "system settings" | "system preferences" => "settings",
        #[cfg(not(target_os = "linux"))]
        "photo booth" => "camera",
        "apple music" => "music",
        other => other,
    };
    APPS.iter().chain(FOLDERS).copied().find(|&name| name == id)
}

fn modifier(part: &str) -> Option<&'static str> {
    Some(match part {
        "ctrl" | "control" | "ctl" => "ctrl",
        "cmd" | "command" | "primary" => "primary",
        "win" | "windows" | "super" | "os" | "gui" | "meta" => "meta",
        "option" | "opt" | "alt" => "alt",
        "shift" => "shift",
        _ => return None,
    })
}

fn chord(text: &str) -> Option<String> {
    let text = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let mut rest = text.as_str();
    let mut parts = Vec::new();
    let separator = if rest.contains('+') { '+' } else { ' ' };
    while let Some((part, tail)) = rest.split_once(separator) {
        let Some(key) = modifier(part.trim()) else {
            break;
        };
        if parts.len() == 4 || parts.contains(&key) {
            return None;
        }
        parts.push(key);
        rest = tail.trim();
    }
    parts.push(match rest {
        "return" | "cr" => "enter",
        "esc" => "escape",
        "del" => "delete",
        "bs" => "backspace",
        "spacebar" | "space bar" => "space",
        "arrowup" | "arrow_up" | "arrow up" => "up",
        "arrowdown" | "arrow_down" | "arrow down" => "down",
        "arrowleft" | "arrow_left" | "arrow left" => "left",
        "arrowright" | "arrow_right" | "arrow right" => "right",
        "pgup" | "page_up" | "page up" | "prior" => "pageup",
        "pgdn" | "page_down" | "page down" | "next" => "pagedown",
        "equal" | "equals" => "=",
        "minus" | "dash" | "hyphen" => "-",
        "comma" => ",",
        "period" | "dot" => ".",
        "slash" | "forwardslash" => "/",
        "bracketleft" | "leftbracket" => "[",
        "bracketright" | "rightbracket" => "]",
        "space" | "enter" | "tab" | "escape" | "backspace" | "delete" | "home" | "end" | "left"
        | "right" | "up" | "down" | "pageup" | "pagedown" => rest,
        key if key.len() == 1
            && (key.as_bytes()[0].is_ascii_alphanumeric() || ",./=[]-".contains(key)) =>
        {
            key
        }
        _ => return None,
    });
    Some(parts.join("+"))
}

/// Derive the wire names and field sets from the same variants Serde accepts.
pub fn schema() -> serde_json::Value {
    use serde_json::json;
    let variants = [
        Action::Open {
            text: String::new(),
        },
        Action::Type {
            text: String::new(),
        },
        Action::Press {
            text: String::new(),
        },
        Action::Label {
            text: String::new(),
            x: 0.,
            y: 0.,
        },
        Action::Move { x: 0., y: 0. },
        #[cfg(target_os = "linux")]
        Action::Drag {
            x: 0.,
            y: 0.,
            to_x: 1.,
            to_y: 1.,
        },
        Action::Click { x: None, y: None },
        Action::DoubleClick { x: None, y: None },
        Action::RightClick { x: None, y: None },
        Action::Scroll {
            x: None,
            y: None,
            delta: 0,
        },
        Action::Box {
            x: 0.,
            y: 0.,
            width: 1.,
            height: 1.,
        },
        Action::Line {
            x: 0.,
            y: 0.,
            width: 1.,
            height: 1.,
        },
        Action::CopyRegion {
            x: 0.,
            y: 0.,
            width: 1.,
            height: 1.,
        },
        Action::Record { seconds: 1 },
        #[cfg(feature = "assist-webm")]
        Action::RecordWebm { seconds: 1 },
        Action::Wait { ms: 1 },
    ];
    let choices = variants.into_iter().map(|action| {
        let mut properties = json!(action);
        let mut required = Vec::new();
        for (key, value) in properties.as_object_mut().unwrap() {
            if !value.is_null() {
                required.push(key.clone());
            }
            *value = match key.as_str() {
                "action" => json!({"type":"string","enum":[value]}),
                "text" => json!({"type":"string","minLength":1,"maxLength":5000}),
                "delta" => json!({"type":"integer","minimum":-3000,"maximum":3000}),
                "ms" => json!({"type":"integer","minimum":1,"maximum":15000}),
                "seconds" => json!({"type":"integer","minimum":1,"maximum":15}),
                "width" | "height" => json!({"type":"number","exclusiveMinimum":0,"maximum":1000}),
                "x" | "y" | "to_x" | "to_y" => json!({"type":"number","minimum":0,"maximum":1000}),
                _ => unreachable!(),
            };
        }
        let mut branch = json!({"type":"object","required":required,"properties":properties,"additionalProperties":false});
        if properties.get("x").is_some() && !required.iter().any(|key| key == "x") {
            branch["dependentRequired"] = json!({"x":["y"],"y":["x"]});
        }
        branch
    }).collect::<Vec<_>>();
    json!({"oneOf": choices})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_wire_format() {
        let expected = 14
            + usize::from(cfg!(feature = "assist-webm"))
            + usize::from(cfg!(target_os = "linux"));
        assert_eq!(schema()["oneOf"].as_array().unwrap().len(), expected);
        for input in [
            r#"{"action":"click","origin":"user"}"#,
            r#"{"action":"click","text":"extra"}"#,
            r#"{"action":"move","x":1}"#,
            r#"{"action":"scroll","delta":1.5}"#,
            r#"{"action":"record","seconds":1.5}"#,
            r#"{"action":"shell"}"#,
        ] {
            assert!(serde_json::from_str::<Action>(input).is_err(), "{input}");
        }
        let click = Action::DoubleClick { x: None, y: None };
        assert_eq!(
            serde_json::from_str::<Action>(r#"{"action":"double_click"}"#).unwrap(),
            click
        );
        assert_eq!(
            serde_json::to_value(click).unwrap()["action"],
            "double_click"
        );
    }

    #[test]
    fn invalid_or_unsupported_tail_rejects_entire_batch() {
        let wait = Action::Wait { ms: 15_000 };
        assert!(ValidatedBatch::new(vec![]).is_err());
        assert!(ValidatedBatch::new(vec![wait.clone(); 9]).is_err());
        let mut steps = vec![wait; 8];
        assert!(ValidatedBatch::new(steps.clone()).is_ok());
        steps[7] = Action::Record { seconds: 15 };
        assert!(
            ValidatedBatch::with_support(steps.clone(), |a| matches!(a, Action::Wait { .. }))
                .is_err()
        );
        for bad in [
            Action::Record { seconds: 0 },
            Action::Record { seconds: 16 },
            Action::Wait { ms: 0 },
            Action::Wait { ms: 15_001 },
        ] {
            steps[7] = bad;
            assert!(
                ValidatedBatch::new(steps.clone())
                    .unwrap_err()
                    .contains("Step 8")
            );
        }
    }

    #[test]
    fn text_length_counts_surrogate_pairs() {
        let mut text = "😀".repeat(2500);
        assert!(Action::Type { text: text.clone() }.validate().is_ok());
        text.push('a');
        assert!(Action::Type { text }.validate().is_err());
    }

    #[test]
    fn positions_must_be_complete_finite_and_in_bounds() {
        assert!(Action::Move { x: 0., y: 1000. }.validate().is_ok());
        for x in [f64::NAN, f64::INFINITY, -0.01, 1000.01] {
            assert!(
                Action::Label {
                    text: "note".into(),
                    x,
                    y: 1.
                }
                .validate()
                .is_err()
            );
        }
        for mut action in [
            Action::Click {
                x: Some(1.),
                y: None,
            },
            Action::RightClick {
                x: None,
                y: Some(1.),
            },
            Action::DoubleClick {
                x: Some(-1.),
                y: Some(1.),
            },
            Action::Scroll {
                x: Some(1.),
                y: None,
                delta: 200,
            },
            Action::Scroll {
                x: None,
                y: None,
                delta: i32::MIN,
            },
            Action::Line {
                x: 0.,
                y: 0.,
                width: f64::NAN,
                height: 1.,
            },
            Action::Box {
                x: 0.,
                y: 0.,
                width: 1.,
                height: 0.,
            },
            Action::CopyRegion {
                x: 999.,
                y: 0.,
                width: 2.,
                height: 1.,
            },
        ] {
            assert!(action.validate().is_err());
        }
    }
}

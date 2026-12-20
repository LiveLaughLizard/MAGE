//! Saved workflows contain templates only. The executor must observe each named
//! target afresh, check Expect once and poll WaitFor only until its deadline.
use super::action::{Action, ValidatedBatch};
use super::commands;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Act(Action),
    Click(String),
    Expect(String),
    WaitFor(String),
    SwitchWindow(String),
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Text,
    Target,
    TextAndTarget,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    #[serde(deserialize_with = "unique_map")]
    inputs: BTreeMap<String, Role>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    Insert { index: usize, step: String },
    Replace { index: usize, step: String },
    Remove { index: usize },
}

impl Definition {
    fn new(steps: Vec<Step>) -> Result<Self, String> {
        let inputs = validate(&steps)?;
        Ok(Self { inputs, steps })
    }

    fn edit(&mut self, args: &str) -> Result<(), String> {
        let edit = serde_json::from_str::<Edit>(args)
            .map_err(|_| "Expected a workflow edit with op, index and a step unless removing.")?;
        // Use the same one-based numbering as inspection. Recompute roles before committing.
        let mut steps = self.steps.clone();
        let parse = |step: &str| compile(step).map_err(|_| "Invalid local workflow step.");
        match edit {
            Edit::Insert { index, step } if (1..=steps.len() + 1).contains(&index) => {
                steps.insert(index - 1, parse(&step)?);
            }
            Edit::Replace { index, step } if (1..=steps.len()).contains(&index) => {
                steps[index - 1] = parse(&step)?;
            }
            Edit::Remove { index } if (1..=steps.len()).contains(&index) => {
                steps.remove(index - 1);
            }
            _ => return Err("Workflow step index out of range.".into()),
        }
        *self = Self::new(steps)?;
        Ok(())
    }

    fn describe_inputs(&self) -> String {
        if self.inputs.is_empty() {
            return "No workflow inputs.".into();
        }
        self.inputs
            .iter()
            .map(|(key, role)| {
                let label = match role {
                    Role::Text => "text (max 5000 UTF-16 units)",
                    Role::Target => "target (max 96 UTF-16 units)",
                    Role::TextAndTarget => "text and target (max 96 UTF-16 units)",
                };
                format!("{key}: {label}")
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

const VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "T: Deserialize<'de>"))]
struct Store<T = Definition> {
    version: u32,
    #[serde(deserialize_with = "unique_map")]
    workflows: BTreeMap<String, T>,
}

// Serde's default map decoder silently replaces repeated inputs and definitions.
fn unique_map<'de, D, T>(decoder: D) -> Result<BTreeMap<String, T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Unique<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Unique<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object with unique keys")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> Result<Self::Value, M::Error> {
            let mut values = BTreeMap::new();
            while let Some((key, value)) = map.next_entry()? {
                if values.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("Duplicate key."));
                }
            }
            Ok(values)
        }
    }
    decoder.deserialize_map(Unique(std::marker::PhantomData))
}

fn object<T: serde::de::DeserializeOwned>(text: &str) -> Result<BTreeMap<String, T>, String> {
    let mut decoder = serde_json::Deserializer::from_str(text);
    let values = unique_map(&mut decoder).map_err(|_| "Invalid workflow JSON object.")?;
    decoder
        .end()
        .map_err(|_| "Unexpected text after workflow JSON.")?;
    Ok(values)
}

fn name(raw: &str) -> Result<String, String> {
    let key = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    if !key.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || key.len() > 48
        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(
            "Use a workflow name starting with a letter and up to 48 letters, digits or hyphens."
                .into(),
        );
    }
    Ok(key)
}

impl Store {
    fn load(root: &Path) -> Result<Self, String> {
        let bytes = match fs::read(root.join("workflows.json")) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: VERSION,
                    workflows: BTreeMap::new(),
                });
            }
            Err(e) => return Err(format!("Cannot read workflows: {e}")),
        };
        // Decode the original bytes for each schema so duplicate keys cannot
        // disappear through an intermediate JSON value. Reads never write.
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }
        let invalid = "Invalid saved workflow JSON.";
        let header: Header = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
        let store: Self = match header.version {
            1 => {
                let old: Store<Vec<Step>> = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
                let mut workflows = BTreeMap::new();
                for (key, steps) in old.workflows {
                    workflows.insert(key, Definition::new(steps)?);
                }
                Self {
                    version: VERSION,
                    workflows,
                }
            }
            VERSION => serde_json::from_slice(&bytes).map_err(|_| invalid)?,
            _ => return Err("Unsupported workflow version.".into()),
        };
        for (key, definition) in &store.workflows {
            if name(key)? != *key {
                return Err("Invalid saved workflow name.".into());
            }
            if validate(&definition.steps)? != definition.inputs {
                return Err("Workflow inputs do not match the declared steps.".into());
            }
        }
        Ok(store)
    }

    fn save(&self, root: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|_| "Cannot encode workflows.")?;
        fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let tmp = root.join(format!(".workflows-{}", uuid::Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
        let written = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        written
            .and_then(|()| fs::rename(&tmp, root.join("workflows.json")))
            .map_err(|e| {
                let _ = fs::remove_file(tmp);
                format!("Cannot save workflows: {e}")
            })
    }

    fn insert(&mut self, key: String, lines: Vec<String>) -> Result<String, String> {
        if self.workflows.contains_key(&key) {
            return Err("Workflow already exists.".into());
        }
        check_count(lines.len())?;
        let steps = lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                compile(line)
                    .map_err(|_| format!("Invalid local command at workflow step {}.", i + 1))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let definition = Definition::new(steps)?;
        let summary = std::iter::once(key.as_str())
            .chain(definition.inputs.keys().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" · ");
        self.workflows.insert(key, definition);
        Ok(summary)
    }
}

/// Do not hold the session lease while the user edits. Compare the original
/// definition under the lease so CLI changes cannot be silently overwritten.
#[derive(Default)]
pub(crate) struct Draft {
    original: Option<(String, Definition)>,
    steps: Vec<Step>,
}

impl Draft {
    pub fn names(root: &Path) -> Result<Vec<String>, String> {
        Ok(Store::load(root)?.workflows.into_keys().collect())
    }

    pub fn open(root: &Path, key: &str) -> Result<Self, String> {
        let saved = Store::load(root)?
            .workflows
            .remove(key)
            .ok_or("Workflow not found.")?;
        Ok(Self {
            steps: saved.steps.clone(),
            original: Some((key.into(), saved)),
        })
    }

    pub fn key(&self) -> Option<&str> {
        self.original.as_ref().map(|(key, _)| key.as_str())
    }

    pub fn rows(&self) -> Vec<String> {
        redacted_summary("", &self.steps)
            .lines()
            .skip(1)
            .map(str::to_owned)
            .collect()
    }

    pub fn edit(&mut self, index: usize, line: Option<&str>, insert: bool) -> Result<(), String> {
        let mut steps = self.steps.clone();
        match line {
            Some(line) if insert && index <= steps.len() => steps.insert(index, compile(line)?),
            Some(line) if index < steps.len() => steps[index] = compile(line)?,
            None if index < steps.len() => {
                steps.remove(index);
            }
            _ => return Err("Invalid workflow step index.".into()),
        }
        if !steps.is_empty() {
            validate(&steps)?;
        }
        self.steps = steps;
        Ok(())
    }

    pub fn reorder(&mut self, from: usize, to: usize) {
        if from < self.steps.len() && to < self.steps.len() {
            self.steps.swap(from, to);
        }
    }

    pub fn save(&mut self, root: &Path, raw: &str, delete: bool) -> Result<(), String> {
        let _lease = super::lease(root)?;
        let mut store = Store::load(root)?;
        if let Some((key, saved)) = &self.original {
            if store.workflows.remove(key).as_ref() != Some(saved) {
                return Err("Workflow changed. Reopen it before saving.".into());
            }
        } else if delete {
            return Err("Workflow not found.".into());
        }
        if delete {
            store.save(root)?;
            *self = Self::default();
        } else {
            let key = name(raw)?;
            if store.workflows.contains_key(&key) {
                return Err("Workflow already exists.".into());
            }
            let definition = Definition::new(self.steps.clone())?;
            store.workflows.insert(key.clone(), definition.clone());
            store.save(root)?;
            self.original = Some((key, definition));
        }
        Ok(())
    }

    pub fn run_command(&self) -> Result<String, String> {
        let (key, saved) = self.original.as_ref().ok_or("Save the workflow first.")?;
        if self.steps != saved.steps {
            return Err("Save the workflow first.".into());
        }
        let mut text = format!("run workflow {key}");
        if !saved.inputs.is_empty() {
            let fields: BTreeMap<_, _> = saved.inputs.keys().map(|key| (key, "")).collect();
            text.push_str(&format!(" {}", serde_json::json!(fields)));
        }
        Ok(text)
    }
}

fn check_count(count: usize) -> Result<(), String> {
    if !(1..=8).contains(&count) {
        return Err("Expected 1–8 workflow steps.".into());
    }
    Ok(())
}

fn compile(line: &str) -> Result<Step, String> {
    static TARGET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(click|expect|wait\s+for)\s+(.+)$").unwrap());
    if line.encode_utf16().count() > 5000 || line.contains(['\n', '\r', '\0']) {
        return Err("Invalid workflow command.".into());
    }
    let line = commands::request_text(line);
    const SWITCH: &str = "switch window ";
    if line
        .get(..SWITCH.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(SWITCH))
    {
        return Ok(Step::SwitchWindow(line[SWITCH.len()..].to_owned()));
    }
    if line.eq_ignore_ascii_case("wait") {
        return Ok(Step::Act(Action::Wait { ms: 400 }));
    }
    if let Some(parts) = TARGET.captures(line) {
        let target = parts[2].trim().to_owned();
        return Ok(match parts[1].to_ascii_lowercase().as_str() {
            "click" => Step::Click(target),
            "expect" => Step::Expect(target),
            _ => Step::WaitFor(target),
        });
    }
    let action = commands::parse(line)?.ok_or("Unknown workflow step.")?;
    if matches!(action, Action::Paste { .. }) {
        return Err("Clipboard paste requires a direct local command.".into());
    }
    if line.contains(['{', '}']) && !matches!(action, Action::Type { .. }) {
        return Err("Unexpected workflow parameter.".into());
    }
    Ok(Step::Act(action))
}

fn field(text: &str) -> Option<&str> {
    static FIELD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\{\{([a-zA-Z][a-zA-Z0-9_]{0,31})\}\}$").unwrap());
    FIELD.captures(text)?.get(1).map(|m| m.as_str())
}

fn valid_target(text: &str) -> bool {
    !text.trim().is_empty()
        && text.encode_utf16().count() <= 96
        && !text.chars().any(char::is_control)
}

fn validate(steps: &[Step]) -> Result<BTreeMap<String, Role>, String> {
    check_count(steps.len())?;
    let mut fields = BTreeMap::new();
    let mut declare = |key: &str, role: Role| {
        fields
            .entry(key.to_owned())
            .and_modify(|previous| {
                if *previous != role {
                    *previous = Role::TextAndTarget;
                }
            })
            .or_insert(role);
    };
    for (i, step) in steps.iter().enumerate() {
        let invalid = || format!("Invalid workflow step {}.", i + 1);
        match step {
            Step::Act(Action::Type { text }) => {
                declare(field(text).ok_or_else(invalid)?, Role::Text);
            }
            Step::Act(action) => {
                ValidatedBatch::new(vec![action.clone()]).map_err(|_| invalid())?;
            }
            Step::SwitchWindow(title) => {
                if !valid_target(title) || title.contains(['{', '}']) {
                    return Err(invalid());
                }
            }
            Step::Click(text) | Step::Expect(text) | Step::WaitFor(text) => {
                if let Some(key) = field(text) {
                    declare(key, Role::Target);
                } else if text.contains(['{', '}']) || !valid_target(text) {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(fields)
}

fn bind(definition: Definition, argument: &str) -> Result<Vec<Step>, String> {
    let fields = definition.inputs;
    let mut steps = definition.steps;
    let inputs: BTreeMap<String, String> = if argument.is_empty() {
        BTreeMap::new()
    } else if argument.starts_with('{') {
        object(argument)?
    } else if !fields.is_empty()
        && let Some((prefix, value)) = argument.split_once(char::is_whitespace)
        && prefix.eq_ignore_ascii_case("with")
    {
        // A single field has always accepted literal JSON as its value.
        if fields.len() == 1 {
            let (key, _) = fields.first_key_value().unwrap();
            BTreeMap::from([(key.clone(), value.to_owned())])
        } else {
            object(value)?
        }
    } else {
        return Err("Expected a workflow input object or one value after 'with'.".into());
    };
    if inputs.keys().ne(fields.keys())
        || fields.iter().any(|(key, role)| {
            let value = &inputs[key];
            match role {
                Role::Text => value.trim().is_empty() || value.encode_utf16().count() > 5000,
                Role::Target | Role::TextAndTarget => !valid_target(value),
            }
        })
    {
        return Err("Supply exactly the declared nonempty workflow inputs.".into());
    }
    // Never parse or interpolate an input again, even if it looks like a command.
    for (i, step) in steps.iter_mut().enumerate() {
        let invalid = || format!("Invalid input for workflow step {}.", i + 1);
        match step {
            Step::Act(action) => {
                if let Action::Type { text } = action {
                    *text = inputs[field(text).ok_or_else(invalid)?].clone();
                }
                let checked = ValidatedBatch::new(vec![action.clone()]).map_err(|_| invalid())?;
                *action = checked.actions()[0].clone();
            }
            Step::SwitchWindow(_) => {}
            Step::Click(text) | Step::Expect(text) | Step::WaitFor(text) => {
                if let Some(key) = field(text) {
                    *text = inputs[key].clone();
                }
                if !valid_target(text) {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(steps)
}

static REQUEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?ix)^\s*(?:(?:hey,?\s+)?(?:mage|open\s*sky),?\s+)?(?:please,?\s+)?(?:(?:can|could)\s+you\s+)?(?:please,?\s+)?(save|delete|list|inspect|edit|run|import|dry[- ]run|preview)\s+(workflows?)\b"
).unwrap()
});

fn request(text: &str) -> Option<(String, bool, &str)> {
    let parts = REQUEST.captures(text)?;
    let rest = &text[parts.get(0)?.end()..];
    Some((
        parts[1].to_ascii_lowercase(),
        parts[2].ends_with(['s', 'S']),
        rest,
    ))
}

fn arguments(rest: &str) -> Result<(String, &str), String> {
    static START: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\s+(?:with\b|[\[{])").unwrap());
    let rest = rest.trim_start();
    let (key, args) = rest.split_at(START.find(rest).map_or(rest.len(), |m| m.start()));
    Ok((name(key)?, args.trim_start()))
}

fn replay(root: &Path, rest: &str) -> Result<Vec<Step>, String> {
    let (key, args) = arguments(rest)?;
    let definition = Store::load(root)?
        .workflows
        .remove(&key)
        .ok_or("Workflow not found.")?;
    bind(definition, args)
}

pub fn resolve(root: &Path, text: &str) -> Result<Option<Vec<Step>>, String> {
    match request(text) {
        Some((verb, plural, rest)) if verb == "run" => {
            if plural {
                return Err("Specify one workflow to run.".into());
            }
            replay(root, rest).map(Some)
        }
        _ => Ok(None),
    }
}

fn preview(steps: &[Step]) -> String {
    redacted_summary("Workflow dry run:", steps)
}

pub(super) fn redacted_summary(title: &str, steps: &[Step]) -> String {
    let mut output = String::from(title);
    for (i, step) in steps.iter().enumerate() {
        let label = match step {
            Step::Act(Action::Type { .. }) => "type [redacted]".into(),
            Step::Act(Action::Wait { ms }) => format!("wait {ms} ms"),
            Step::Act(action) => {
                let json = serde_json::to_value(action).unwrap_or_default();
                json["action"].as_str().unwrap_or("local action").to_owned()
            }
            Step::Click(_) => "click [redacted]".into(),
            Step::Expect(_) => "expect [redacted]".into(),
            Step::WaitFor(_) => "wait for [redacted]".into(),
            Step::SwitchWindow(_) => "switch window [redacted]".into(),
        };
        output.push_str(&format!("\n{}. {label}", i + 1));
    }
    output
}

/// Run requests are handled separately by `resolve`, never by the preview path.
pub fn command(root: &Path, text: &str) -> Result<Option<String>, String> {
    let Some((verb, plural, rest)) = request(text) else {
        return Ok(None);
    };
    match (verb.as_str(), plural) {
        ("run", false) => return Ok(None),
        ("list" | "inspect", false) => {
            let (key, args) = arguments(rest)?;
            if !args.is_empty() {
                return Err("Specify only a workflow name.".into());
            }
            let store = Store::load(root)?;
            let definition = store.workflows.get(&key).ok_or("Workflow not found.")?;
            let inputs = definition.describe_inputs();
            return Ok(Some(if verb == "inspect" {
                redacted_summary(&inputs, &definition.steps)
            } else {
                inputs
            }));
        }
        ("list", true) => {
            let suffix = rest
                .trim()
                .trim_end_matches(['.', '!', '?'])
                .to_ascii_lowercase();
            if !matches!(suffix.as_str(), "" | "please" | ", please") {
                return Err("Expected 'list workflows'.".into());
            }
            let names = Store::load(root)?.workflows.into_keys().collect::<Vec<_>>();
            return Ok(Some(if names.is_empty() {
                "No saved workflows".into()
            } else {
                names.join(", ")
            }));
        }
        ("dry-run" | "dry run" | "preview", false) => {
            return Ok(Some(preview(&replay(root, rest)?)));
        }
        _ => {}
    }
    let mut store = Store::load(root)?;
    let summary = match (verb.as_str(), plural) {
        ("edit", false) => {
            let (key, args) = arguments(rest)?;
            let definition = store.workflows.get_mut(&key).ok_or("Workflow not found.")?;
            definition.edit(args)?;
            format!("Edited {key}.")
        }
        ("import", true) => {
            let definitions = object::<Vec<String>>(rest)?;
            if definitions.is_empty() {
                return Err("No workflow definitions to import.".into());
            }
            let count = definitions.len();
            for (key, lines) in definitions {
                store.insert(name(&key)?, lines)?;
            }
            format!("Imported {count} workflow(s).")
        }
        ("save" | "import", false) => {
            let (key, args) = arguments(rest)?;
            let lines = serde_json::from_str(args)
                .map_err(|_| "Expected a JSON array of local commands.")?;
            format!("Saved {}", store.insert(key, lines)?)
        }
        ("delete", false) => {
            let (key, args) = arguments(rest)?;
            if !args.is_empty() {
                return Err("Specify only a workflow name.".into());
            }
            store.workflows.remove(&key).ok_or("Workflow not found.")?;
            format!("Deleted {key}")
        }
        _ => return Err("Invalid workflow command.".into()),
    };
    store.save(root)?;
    Ok(Some(summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("mage-workflows-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn switches_are_literal_and_redacted() {
        let step = compile("switch window Exact  Case.*").unwrap();
        assert_eq!(step, Step::SwitchWindow("Exact  Case.*".into()));
        assert!(validate(std::slice::from_ref(&step)).unwrap().is_empty());
        assert!(!preview(&[step]).contains("Exact"));
        for bad in [" ", "{{title}}", "a {{name}}", "a\tb"] {
            assert!(validate(&[Step::SwitchWindow(bad.into())]).is_err());
        }
    }

    #[test]
    fn literal_spacing_survives_command_and_workflow_normalization() {
        assert!(
            matches!(compile("  TYPE  one  ").unwrap(), Step::Act(Action::Type { text }) if text == " one  ")
        );
        assert_eq!(commands::request_text("  observe  "), "observe");
        assert_eq!(
            commands::request_text(" target type x  "),
            "target type x  "
        );
    }

    #[test]
    fn editor_round_trip_uses_the_same_binding_and_store_as_commands() {
        let root = directory();
        let mut draft = Draft::default();
        assert!(draft.save(&root, "Test", false).is_err());
        draft.edit(0, Some("wait"), true).unwrap();
        draft.edit(0, Some("press tab"), true).unwrap();
        draft.reorder(0, 1);
        draft.edit(0, Some("type {{body}}"), false).unwrap();
        assert!(draft.edit(0, Some("type secret"), false).is_err());
        assert!(draft.rows().iter().all(|s| !s.contains("body")));
        draft.save(&root, "Draft", false).unwrap();
        let mut stale = Draft::open(&root, "draft").unwrap();
        assert_eq!(
            stale.run_command().unwrap(),
            r#"run workflow draft {"body":""}"#
        );
        draft.edit(0, None, false).unwrap();
        assert!(draft.run_command().is_err());
        draft.save(&root, "Final", false).unwrap();
        assert!(stale.save(&root, "draft", true).is_err());
        assert_eq!(Draft::names(&root).unwrap(), ["final"]);
        let mut saved = Draft::open(&root, "final").unwrap();
        assert_eq!(
            resolve(&root, &saved.run_command().unwrap()).unwrap(),
            Some(vec![compile("press tab").unwrap()])
        );
        assert_eq!(saved.rows(), ["1. press"]);
        saved.save(&root, "", true).unwrap();
        assert!(Draft::names(&root).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn templates_are_bound_once_and_never_persist_or_preview_values() {
        let root = directory();
        command(&root, r#"save workflow Compose Note ["click {{box}}","type {{body}}","wait","wait for Ready","expect {{box}}"]"#).unwrap();
        let path = root.join("workflows.json");
        let original = fs::read_to_string(&path).unwrap();
        assert_eq!(
            command(&root, "Please list workflows.").unwrap().unwrap(),
            "compose-note"
        );
        let suffix = r#"workflow compose note {"box":"Private","body":"type {{box}}  "}"#;
        let output = command(&root, &format!("dry-run {suffix}"))
            .unwrap()
            .unwrap();
        assert!(output.contains("5. expect [redacted]"));
        assert!(!output.contains("Private") && !output.contains("{{box}}"));
        assert_eq!(
            resolve(&root, &format!("run {suffix}")).unwrap().unwrap(),
            vec![
                Step::Click("Private".into()),
                Step::Act(Action::Type {
                    text: "type {{box}}  ".into()
                }),
                Step::Act(Action::Wait { ms: 400 }),
                Step::WaitFor("Ready".into()),
                Step::Expect("Private".into()),
            ]
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        command(&root, "delete workflow Compose-Note").unwrap();
        assert!(resolve(&root, &format!("run {suffix}")).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn import_is_atomic_and_rejects_invalid_steps_and_collisions() {
        let root = directory();
        for line in [
            r#"import workflows {"a":["wait"],"b":["type private"]}"#,
            r#"import workflows {"a":["wait"],"A":["wait"]}"#,
            r#"import workflows {"a":["wait"],"a":["wait"]}"#,
            r#"save workflow a ["type {{bad name}}"]"#,
            r#"save workflow a ["click Submit {{x}}"]"#,
            r#"save workflow a ["press {{key}}"]"#,
            r#"save workflow a ["run workflow other"]"#,
            r#"save workflow a ["wait","wait","wait","wait","wait","wait","wait","wait","wait"]"#,
            "save workflow a []",
            "delete workflow",
            "list workflows garbage",
        ] {
            assert!(command(&root, line).is_err(), "{line}");
        }
        assert!(!root.exists());
        command(
            &root,
            r#"import workflows {"a":["wait"],"b":["click {{name}}"]}"#,
        )
        .unwrap();
        assert!(command(&root, r#"save workflow A ["wait"]"#).is_err());
        assert_eq!(
            resolve(&root, "run workflow b with Send").unwrap().unwrap(),
            vec![Step::Click("Send".into())]
        );
        for args in [
            "",
            "with  ",
            r#"{"name":"secret","extra":"x"}"#,
            r#"{"name":"secret","name":"x"}"#,
            r#"{"name":1}"#,
        ] {
            let error = resolve(&root, &format!("run workflow b {args}")).unwrap_err();
            assert!(!error.contains("secret"));
        }
        assert!(resolve(&root, &format!("run workflow b with {}", "x".repeat(97))).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_templates_migrate_only_on_a_successful_write() {
        let root = directory();
        fs::create_dir(&root).unwrap();
        let path = root.join("workflows.json");
        let legacy = r#"{"version":1,"workflows":{"draft":[{"act":{"action":"type","text":"{{body}}"}},{"expect":"{{body}}"},{"click":"Private"}]}}"#;
        fs::write(&path, legacy).unwrap();
        assert_eq!(
            command(&root, "list workflow draft").unwrap().unwrap(),
            "body: text and target (max 96 UTF-16 units)"
        );
        let run = r#"run workflow draft with {"body":"literal"}"#;
        let before = resolve(&root, run).unwrap().unwrap();
        assert_eq!(before[1], Step::Expect(r#"{"body":"literal"}"#.into()));
        assert!(resolve(&root, "run workflow draft with line\nbreak").is_err());
        assert!(command(&root, r#"save workflow draft ["wait"]"#).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), legacy);

        command(&root, r#"save workflow pause ["wait"]"#).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        let json: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(json["version"], 2);
        assert_eq!(
            json["workflows"]["draft"]["inputs"]["body"],
            "text_and_target"
        );
        assert!(!saved.contains("literal"));
        assert_eq!(resolve(&root, run).unwrap().unwrap(), before);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn named_inputs_after_with_are_exact_redacted_and_bound_once() {
        let root = directory();
        command(
            &root,
            r#"save workflow draft ["click {{box}}","type {{body}}"]"#,
        )
        .unwrap();
        let suffix = r#"workflow draft with {"body":"{{box}}","box":"Secret"}"#;
        assert_eq!(
            resolve(&root, &format!("run {suffix}")).unwrap().unwrap(),
            vec![
                Step::Click("Secret".into()),
                Step::Act(Action::Type {
                    text: "{{box}}".into()
                })
            ]
        );
        let preview = command(&root, &format!("preview {suffix}"))
            .unwrap()
            .unwrap();
        assert!(!preview.contains("Secret") && !preview.contains("{{box}}"));
        for args in [
            r#"{"box":"Secret"}"#,
            r#"{"box":"Secret","box":"x","body":"x"}"#,
            r#"{"box":"Secret","body":"x","extra":"x"}"#,
            r#"{"box":"Secret\n","body":"x"}"#,
        ] {
            let error = resolve(&root, &format!("run workflow draft with {args}")).unwrap_err();
            assert!(!error.contains("Secret"));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn edits_recompute_inputs_and_inspect_without_binding_or_executing() {
        let root = directory();
        command(&root, r#"save workflow note pad ["click Secret","wait"]"#).unwrap();
        for edit in [
            r#"{"op":"insert","index":2,"step":"type {{body}}"}"#,
            r#"{"op":"replace","index":3,"step":"expect {{body}}"}"#,
            r#"{"op":"insert","index":4,"step":"wait"}"#,
        ] {
            let request = format!("edit workflow Note Pad {edit}");
            assert_eq!(resolve(&root, &request).unwrap(), None);
            command(&root, &request).unwrap().unwrap();
        }
        let path = root.join("workflows.json");
        let saved = fs::read(&path).unwrap();
        let request = "inspect workflow note-pad";
        assert_eq!(resolve(&root, request).unwrap(), None);
        assert_eq!(
            command(&root, request).unwrap().unwrap(),
            "body: text and target (max 96 UTF-16 units)\n1. click [redacted]\n2. type [redacted]\n3. expect [redacted]\n4. wait 400 ms"
        );
        assert_eq!(fs::read(&path).unwrap(), saved);
        command(&root, r#"edit workflow note-pad {"op":"remove","index":3}"#).unwrap();
        assert_eq!(
            command(&root, "list workflow note-pad").unwrap().unwrap(),
            "body: text (max 5000 UTF-16 units)"
        );
        assert_eq!(
            resolve(&root, r#"run workflow note-pad {"body":"Hi"}"#)
                .unwrap()
                .unwrap(),
            vec![
                Step::Click("Secret".into()),
                Step::Act(Action::Type { text: "Hi".into() }),
                Step::Act(Action::Wait { ms: 400 })
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejected_edits_never_expose_values_or_change_the_store() {
        let root = directory();
        command(&root, r#"save workflow one ["wait"]"#).unwrap();
        command(
            &root,
            r#"save workflow full ["wait","wait","wait","wait","wait","wait","wait","wait"]"#,
        )
        .unwrap();
        let path = root.join("workflows.json");
        let saved = fs::read(&path).unwrap();
        for args in [
            r#"missing {"op":"insert","index":1,"step":"wait"}"#,
            r#"one {"op":"insert","index":0,"step":"wait"}"#,
            r#"one {"op":"replace","index":2,"step":"wait"}"#,
            r#"one {"op":"remove","index":1}"#,
            r#"one {"op":"replace","index":1,"step":"type Secret"}"#,
            r#"one {"op":"insert","index":1,"step":"paste Secret"}"#,
            r#"one {"op":"insert","index":1,"step":"run workflow Secret"}"#,
            r#"one {"op":"insert","index":1,"step":"click {{Secret}} extra"}"#,
            r#"one {"op":"insert","index":1,"index":2,"step":"wait"}"#,
            r#"full {"op":"insert","index":9,"step":"wait"}"#,
            r#"full {"op":"remove","index":2,"step":"Secret"}"#,
            r#"full {"op":"remove","index":2} Secret"#,
        ] {
            let error = command(&root, &format!("edit workflow {args}")).unwrap_err();
            assert!(!error.contains("Secret"));
            assert_eq!(fs::read(&path).unwrap(), saved);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_stores_fail_closed_without_overwriting() {
        let root = directory();
        fs::create_dir(&root).unwrap();
        let path = root.join("workflows.json");
        for bytes in [
            "{",
            r#"{"version":3,"workflows":{}}"#,
            r#"{"version":2,"workflows":{"x":[{"click":"Ready"}]}}"#,
            r#"{"version":2,"workflows":{"x":{"inputs":{"a":"text"},"steps":[{"click":"{{a}}"}]}}}"#,
            r#"{"version":2,"workflows":{"x":{"inputs":{"a":"target","a":"target"},"steps":[{"click":"{{a}}"}]}}}"#,
            r#"{"version":1,"workflows":{"x":[{"click":"A"}],"x":[{"click":"B"}]}}"#,
            r#"{"version":1,"workflows":{"x":[{"act":{"action":"type","text":"literal"}}]}}"#,
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(command(&root, r#"save workflow good ["wait"]"#).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        }
        assert_eq!(command(&root, "open calendar").unwrap(), None);
        assert_eq!(resolve(&root, "open calendar").unwrap(), None);
        fs::remove_dir_all(root).unwrap();
    }
}

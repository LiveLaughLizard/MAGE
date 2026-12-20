//! Saved workflows contain templates only. The executor must observe each named
//! target afresh, check Expect once and poll WaitFor only until its deadline.
use super::action::{Action, ValidatedBatch};
use super::commands;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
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
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    version: u32,
    #[serde(deserialize_with = "unique_map")]
    workflows: BTreeMap<String, Vec<Step>>,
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
                    version: 1,
                    workflows: BTreeMap::new(),
                });
            }
            Err(e) => return Err(format!("Cannot read workflows: {e}")),
        };
        let store: Self =
            serde_json::from_slice(&bytes).map_err(|_| "Invalid saved workflow JSON.")?;
        if store.version != 1 {
            return Err("Unsupported workflow version.".into());
        }
        for (key, steps) in &store.workflows {
            if name(key)? != *key {
                return Err("Invalid saved workflow name.".into());
            }
            validate(steps)?;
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
        let fields = validate(&steps)?;
        let summary = std::iter::once(key.as_str())
            .chain(fields)
            .collect::<Vec<_>>()
            .join(" · ");
        self.workflows.insert(key, steps);
        Ok(summary)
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
    let line = line.trim();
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

fn validate(steps: &[Step]) -> Result<BTreeSet<&str>, String> {
    check_count(steps.len())?;
    let mut fields = BTreeSet::new();
    for (i, step) in steps.iter().enumerate() {
        let invalid = || format!("Invalid workflow step {}.", i + 1);
        match step {
            Step::Act(Action::Type { text }) => {
                fields.insert(field(text).ok_or_else(invalid)?);
            }
            Step::Act(action) => {
                ValidatedBatch::new(vec![action.clone()]).map_err(|_| invalid())?;
            }
            Step::Click(text) | Step::Expect(text) | Step::WaitFor(text) => {
                if let Some(key) = field(text) {
                    fields.insert(key);
                } else if text.contains(['{', '}']) || !valid_target(text) {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(fields)
}

fn bind(mut steps: Vec<Step>, argument: &str) -> Result<Vec<Step>, String> {
    let fields = validate(&steps)?;
    let inputs: BTreeMap<String, String> = if argument.is_empty() {
        BTreeMap::new()
    } else if argument.starts_with('{') {
        object(argument)?
    } else if fields.len() == 1
        && let Some((prefix, value)) = argument.split_once(char::is_whitespace)
        && prefix.eq_ignore_ascii_case("with")
    {
        BTreeMap::from([(fields.first().unwrap().to_string(), value.to_owned())])
    } else {
        return Err("Expected a workflow input object or one value after 'with'.".into());
    };
    if inputs.len() != fields.len()
        || inputs.iter().any(|(key, value)| {
            !fields.contains(key.as_str())
                || value.trim().is_empty()
                || value.encode_utf16().count() > 5000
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
    r"(?ix)^\s*(?:(?:hey,?\s+)?(?:mage|open\s*sky),?\s+)?(?:please,?\s+)?(?:(?:can|could)\s+you\s+)?(?:please,?\s+)?(save|delete|list|run|import|dry[- ]run|preview)\s+(workflows?)\b"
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
    let steps = Store::load(root)?
        .workflows
        .remove(&key)
        .ok_or("Workflow not found.")?;
    bind(steps, args)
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
    let mut output = String::from("Workflow dry run:");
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
    fn malformed_stores_fail_closed_without_overwriting() {
        let root = directory();
        fs::create_dir(&root).unwrap();
        let path = root.join("workflows.json");
        for bytes in [
            "{",
            r#"{"version":2,"workflows":{}}"#,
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

//! Skills: folders with a `SKILL.md` (YAML frontmatter `name` and `description`, then
//! instructions). The model sees each skill's name and description and loads the
//! full text with the `skill` tool; the user can invoke one with `/<name>`.
//!
//! Searched, nearest first (a nearer skill shadows a farther one of the same name):
//! `.crack/skills`, `.claude/skills` and `.agents/skills` in the working directory and
//! each parent up to the project root, then the same folders under `~/.config/crack`,
//! `~/.claude` and `~/.agents`, then the config file's `skills` entries.

use crate::config::{self, Config};
use crate::context::project_root;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    /// Only the user can invoke it; it isn't offered to the model.
    pub user_only: bool,
}

impl Skill {
    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// The skill's instructions as the model receives them.
    pub fn load(&self) -> anyhow::Result<String> {
        let text = std::fs::read_to_string(&self.path)?;
        let body = split_frontmatter(&text).1.trim();
        let dir = self.dir();
        let mut files: Vec<String> = ignore::WalkBuilder::new(dir)
            .max_depth(Some(3))
            .build()
            .flatten()
            .filter(|e| e.file_type().is_some_and(|t| t.is_file()) && e.path() != self.path)
            .filter_map(|e| {
                e.path()
                    .strip_prefix(dir)
                    .ok()
                    .map(|p| p.display().to_string())
            })
            .take(100)
            .collect();
        files.sort();
        let mut out = format!(
            "<skill_content name=\"{}\">\n# Skill: {}\n\n{body}\n\nBase directory for this skill: {}\n\
             Relative paths in this skill are relative to that directory.\n",
            self.name,
            self.name,
            dir.display()
        );
        if !files.is_empty() {
            out.push_str("<skill_files>\n");
            for file in files {
                out.push_str(&format!("<file>{file}</file>\n"));
            }
            out.push_str("</skill_files>\n");
        }
        out.push_str("</skill_content>");
        Ok(out)
    }
}

/// Splits `---\nfrontmatter\n---\nbody`.
pub(crate) fn split_frontmatter(text: &str) -> (&str, &str) {
    let trimmed = text.trim_start_matches('\u{feff}');
    if let Some(rest) = trimmed.strip_prefix("---") {
        let rest = rest
            .trim_start_matches(['\r'])
            .strip_prefix('\n')
            .unwrap_or(rest);
        if let Some(end) = rest.find("\n---") {
            let front = &rest[..end];
            let after = &rest[end + 4..];
            let body = after.split_once('\n').map_or("", |(_, b)| b);
            return (front, body);
        }
    }
    ("", trimmed)
}

/// Reads simple `key: value` frontmatter, including `>`/`|` blocks and indented
/// continuation lines.
pub(crate) fn frontmatter_value(front: &str, key: &str) -> Option<String> {
    let mut lines = front.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(rest) = line.strip_prefix(key).and_then(|r| r.strip_prefix(':')) else {
            continue;
        };
        let mut value = rest.trim().to_owned();
        if matches!(value.as_str(), ">" | "|" | ">-" | "|-" | "") {
            value.clear();
        }
        while let Some(next) = lines.peek() {
            if next.starts_with(' ') || next.starts_with('\t') {
                if !value.is_empty() {
                    value.push(' ');
                }
                value.push_str(next.trim());
                lines.next();
            } else {
                break;
            }
        }
        let value = value.trim();
        // YAML quoting: "..." takes backslash escapes, '...' doubles its quotes.
        let value = if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            value[1..value.len() - 1]
                .replace("\\\"", "\"")
                .replace("\\\\", "\\")
        } else if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
            value[1..value.len() - 1].replace("''", "'")
        } else {
            value.to_owned()
        };
        return (!value.is_empty()).then_some(value);
    }
    None
}

fn parse(path: &Path) -> Option<Skill> {
    let text = std::fs::read_to_string(path).ok()?;
    let (front, body) = split_frontmatter(&text);
    let folder = path.parent()?.file_name()?.to_string_lossy().into_owned();
    let name = frontmatter_value(front, "name").unwrap_or(folder);
    let description = frontmatter_value(front, "description").unwrap_or_else(|| {
        body.lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .unwrap_or("")
            .chars()
            .take(200)
            .collect()
    });
    let user_only = frontmatter_value(front, "disable-model-invocation").as_deref() == Some("true");
    Some(Skill {
        name,
        description,
        path: path.to_owned(),
        user_only,
    })
}

fn scan(dir: &Path, out: &mut Vec<Skill>) {
    if !dir.is_dir() {
        return;
    }
    let mut found: Vec<PathBuf> = walk_for_skills(dir, 0);
    found.sort();
    for path in found {
        if let Some(skill) = parse(&path)
            && !out.iter().any(|s| s.name == skill.name)
        {
            out.push(skill);
        }
    }
}

fn walk_for_skills(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if entry.file_name().to_string_lossy().starts_with('.') || depth >= 4 {
                continue;
            }
            let skill_file = path.join("SKILL.md");
            if skill_file.is_file() {
                found.push(skill_file);
            } else {
                found.extend(walk_for_skills(&path, depth + 1));
            }
        }
    }
    found
}

/// Finds a skill by name. Plugins written for Claude Code name their skills
/// `plugin:skill`; without an exact match, the part after the last `:` is tried.
pub fn find<'a>(skills: &'a [Skill], name: &str) -> Option<&'a Skill> {
    skills.iter().find(|s| s.name == name).or_else(|| {
        let short = name.rsplit_once(':')?.1;
        skills.iter().find(|s| s.name == short)
    })
}

pub fn discover(cwd: &Path, config: &Config) -> Vec<Skill> {
    let mut skills = Vec::new();
    let root = project_root(cwd);
    for dir in cwd.ancestors() {
        for sub in [".crack/skills", ".claude/skills", ".agents/skills"] {
            scan(&dir.join(sub), &mut skills);
        }
        if dir == root {
            break;
        }
    }
    if let Some(global) = config::global_dir() {
        scan(&global.join("skills"), &mut skills);
    }
    if let Some(home) = dirs::home_dir() {
        scan(&home.join(".claude/skills"), &mut skills);
        scan(&home.join(".agents/skills"), &mut skills);
    }
    for extra in &config.skills {
        let path = config::expand_home(extra);
        let path = if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        };
        if path.join("SKILL.md").is_file() {
            if let Some(skill) = parse(&path.join("SKILL.md"))
                && !skills.iter().any(|s| s.name == skill.name)
            {
                skills.push(skill);
            }
        } else {
            scan(&path, &mut skills);
        }
    }
    skills
}

/// Where crack writes the skills it learns: `.crack/skills` in the project, or the
/// global `~/.config/crack/skills`.
pub fn learned_dir(cwd: &Path, global: bool) -> Option<PathBuf> {
    if global {
        config::global_dir().map(|d| d.join("skills"))
    } else {
        Some(project_root(cwd).join(".crack/skills"))
    }
}

/// Folders whose skills `skill_manage` may change: the project's own skill folders and
/// the user's (not plugins' or extra configured ones, which belong to someone else).
fn writable_dirs(cwd: &Path) -> Vec<PathBuf> {
    let root = project_root(cwd);
    let mut dirs: Vec<PathBuf> = [".crack/skills", ".claude/skills", ".agents/skills"]
        .iter()
        .map(|sub| root.join(sub))
        .collect();
    if let Some(global) = config::global_dir() {
        dirs.push(global.join("skills"));
    }
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".claude/skills"));
        dirs.push(home.join(".agents/skills"));
    }
    dirs
}

fn is_writable(cwd: &Path, path: &Path) -> bool {
    writable_dirs(cwd).iter().any(|d| path.starts_with(d))
}

/// A skill in one of the writable folders, read from disk (it may be newer than the
/// session's list).
pub fn find_writable(cwd: &Path, name: &str) -> Option<Skill> {
    let mut found = Vec::new();
    for dir in writable_dirs(cwd) {
        scan(&dir, &mut found);
    }
    found.into_iter().find(|s| s.name == name)
}

/// Lowercase letters, digits and dashes, up to 64 characters.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

const MAX_SKILL_CHARS: usize = 100_000;
const MAX_FILE_BYTES: usize = 1 << 20;

/// Checks a SKILL.md: frontmatter with the right name and a description.
fn check_skill_md(name: &str, content: &str) -> anyhow::Result<()> {
    if content.len() > MAX_SKILL_CHARS {
        anyhow::bail!(
            "SKILL.md is {} characters; keep it under {MAX_SKILL_CHARS} and move detail into reference files (write_file)",
            content.len()
        );
    }
    let (front, body) = split_frontmatter(content);
    if front.is_empty() {
        anyhow::bail!(
            "SKILL.md needs frontmatter: ---\nname: {name}\ndescription: when to use it\n---\nthen the instructions"
        );
    }
    match frontmatter_value(front, "name") {
        Some(n) if n == name => {}
        Some(n) => anyhow::bail!("the frontmatter names the skill '{n}', not '{name}'"),
        None => anyhow::bail!("the frontmatter needs `name: {name}`"),
    }
    match frontmatter_value(front, "description") {
        Some(d) if d.len() <= 1024 => {}
        Some(_) => anyhow::bail!("keep the description under 1024 characters"),
        None => anyhow::bail!(
            "the frontmatter needs a `description`: what the skill does and when to use it"
        ),
    }
    if body.trim().is_empty() {
        anyhow::bail!("the skill has no instructions after the frontmatter");
    }
    if crate::policy::looks_secret(content) {
        anyhow::bail!("that looks like it holds a secret; skills aren't the place for credentials");
    }
    Ok(())
}

/// A path inside a skill's folder for a support file: relative, no `..`, not SKILL.md.
fn support_path(dir: &Path, file: &str) -> anyhow::Result<PathBuf> {
    let relative = Path::new(file);
    if file.is_empty()
        || relative.is_absolute()
        || relative
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        anyhow::bail!("file_path must be relative to the skill's folder, like references/api.md");
    }
    if relative == Path::new("SKILL.md") {
        anyhow::bail!("change SKILL.md with patch, not write_file");
    }
    Ok(dir.join(relative))
}

pub fn manage_spec() -> crate::providers::ToolSpec {
    crate::providers::ToolSpec {
        name: "skill_manage".into(),
        description: "Create or improve a skill: a reusable procedure for a class of task, saved as a SKILL.md \
            (frontmatter `name` and `description`, then instructions) plus optional support files (references/, \
            templates/, scripts/). Record a workflow you worked out that will come up again, or fix a skill you \
            loaded that was wrong or missing steps, before you finish. Prefer patching an existing skill over \
            creating a near-duplicate. Actions: `create` (name, content: the whole SKILL.md; scope `project` \
            (default) or `global` for skills useful in any project), `patch` (name, old_string, new_string: an \
            exact, unique replacement in SKILL.md or in file_path), `write_file` (name, file_path, content: a \
            support file), `delete` (name: archives a skill crack created). Never put secrets in a skill."
            .into(),
        schema: serde_json::json!({"type": "object", "properties": {
            "action": {"type": "string", "enum": ["create", "patch", "write_file", "delete"]},
            "name": {"type": "string", "description": "The skill's name: lowercase letters, digits and dashes."},
            "content": {"type": "string", "description": "create: the whole SKILL.md. write_file: the file's content."},
            "scope": {"type": "string", "enum": ["project", "global"]},
            "old_string": {"type": "string"},
            "new_string": {"type": "string"},
            "file_path": {"type": "string", "description": "A support file, relative to the skill's folder."},
            "reason": {"type": "string", "description": "What was learned, in a few words (shown to the user)."}
        }, "required": ["action", "name"]}),
    }
}

/// Runs `skill_manage`.
pub fn manage(
    input: &serde_json::Value,
    ctx: &crate::tools::ToolContext,
) -> anyhow::Result<crate::tools::ToolOutput> {
    use crate::tools::{ToolMeta, ToolOutput};
    let arg = |key: &str| input.get(key).and_then(serde_json::Value::as_str);
    let action = arg("action").ok_or_else(|| anyhow::anyhow!("missing action"))?;
    let name = arg("name")
        .ok_or_else(|| anyhow::anyhow!("missing name"))?
        .trim();
    let title = format!("Skill {action}: {name}");
    let done = |text: String| {
        Ok(ToolOutput::ok(
            text,
            ToolMeta {
                title: title.clone(),
                ..Default::default()
            },
        ))
    };
    let existing = find(&ctx.skills, name)
        .filter(|s| s.path.is_file())
        .cloned()
        .or_else(|| find_writable(&ctx.cwd, name));
    if action == "create" {
        if !valid_name(name) {
            anyhow::bail!("name the skill with lowercase letters, digits and dashes (at most 64)");
        }
        if let Some(skill) = &existing {
            anyhow::bail!(
                "a skill named '{name}' already exists ({}); load it and patch it instead",
                skill.path.display()
            );
        }
        let content = arg("content").ok_or_else(|| anyhow::anyhow!("missing content"))?;
        check_skill_md(name, content)?;
        let global = arg("scope") == Some("global");
        let dir = learned_dir(&ctx.cwd, global)
            .ok_or_else(|| anyhow::anyhow!("no config folder for global skills"))?
            .join(name);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("SKILL.md");
        std::fs::write(&path, content)?;
        crate::learn::skill_written(&path, name, ctx, true, arg("reason").unwrap_or(""));
        return done(format!(
            "Created the skill '{name}' at {}. The user can review it in the Memory panel.",
            path.display()
        ));
    }
    let skill = existing.ok_or_else(|| anyhow::anyhow!("no skill named '{name}'"))?;
    if !is_writable(&ctx.cwd, &skill.path) {
        anyhow::bail!(
            "'{name}' comes from {}, which crack doesn't change; create a skill of your own instead",
            skill.dir().display()
        );
    }
    match action {
        "patch" => {
            let old = arg("old_string").ok_or_else(|| anyhow::anyhow!("missing old_string"))?;
            let new = arg("new_string").ok_or_else(|| anyhow::anyhow!("missing new_string"))?;
            if old.is_empty() {
                anyhow::bail!("old_string is empty; give the exact text to replace");
            }
            let path = match arg("file_path") {
                Some(file) if file != "SKILL.md" => support_path(skill.dir(), file)?,
                _ => skill.path.clone(),
            };
            let before = std::fs::read_to_string(&path)?;
            match before.matches(old).count() {
                0 => anyhow::bail!(
                    "old_string isn't in {}; load the skill and copy the text exactly",
                    path.display()
                ),
                1 => {}
                n => anyhow::bail!("old_string occurs {n} times; add context to make it unique"),
            }
            let after = before.replacen(old, new, 1);
            if path == skill.path {
                check_skill_md(&skill.name, &after)?;
            } else if crate::policy::looks_secret(new) {
                anyhow::bail!("that looks like a secret; skills aren't the place for credentials");
            }
            std::fs::write(&path, after)?;
            crate::learn::skill_written(
                &skill.path,
                &skill.name,
                ctx,
                false,
                arg("reason").unwrap_or(""),
            );
            done(format!("Patched {}.", path.display()))
        }
        "write_file" => {
            let file = arg("file_path").ok_or_else(|| anyhow::anyhow!("missing file_path"))?;
            let content = arg("content").ok_or_else(|| anyhow::anyhow!("missing content"))?;
            if content.len() > MAX_FILE_BYTES {
                anyhow::bail!("support files are limited to 1 MiB");
            }
            if crate::policy::looks_secret(content) {
                anyhow::bail!("that looks like a secret; skills aren't the place for credentials");
            }
            let path = support_path(skill.dir(), file)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, content)?;
            crate::learn::skill_written(
                &skill.path,
                &skill.name,
                ctx,
                false,
                arg("reason").unwrap_or(""),
            );
            done(format!("Wrote {}.", path.display()))
        }
        "delete" => {
            if ctx.review {
                anyhow::bail!("the review doesn't delete skills; leave it for the user");
            }
            if !crate::learn::created_by_crack(&skill.path) {
                anyhow::bail!(
                    "'{name}' wasn't created by crack; ask the user to remove {} themselves",
                    skill.dir().display()
                );
            }
            let archived = archive(&skill)?;
            done(format!("Archived '{name}' to {}.", archived.display()))
        }
        other => anyhow::bail!("unknown action '{other}' (create, patch, write_file, delete)"),
    }
}

/// Moves a skill's folder into `.archive` beside it (skipped when skills are found), so
/// it can be restored by moving it back.
pub fn archive(skill: &Skill) -> anyhow::Result<PathBuf> {
    let dir = skill.dir();
    let parent = dir
        .parent()
        .ok_or_else(|| anyhow::anyhow!("the skill has no parent folder"))?;
    let archive = parent.join(".archive");
    std::fs::create_dir_all(&archive)?;
    let folder = dir.file_name().unwrap_or_default().to_string_lossy();
    let mut target = archive.join(&*folder);
    if target.exists() {
        target = archive.join(format!("{folder}-{}", chrono::Utc::now().timestamp()));
    }
    std::fs::rename(dir, &target)?;
    crate::learn::skill_archived(&skill.path);
    Ok(target)
}

/// The skill whose SKILL.md is at `path`, read from disk.
pub fn at(path: &Path) -> Option<Skill> {
    parse(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn skill_manage_creates_patches_and_guards() {
        let dir = std::env::temp_dir().join(format!("crack-skills-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let dir = dir.canonicalize().unwrap();
        let mut ctx = crate::tools::tests::ctx(&dir);
        let name = format!(
            "release-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        );
        let content =
            format!("---\nname: {name}\ndescription: Cut a release.\n---\n1. Bump the version.\n");
        let run = |input: serde_json::Value, ctx: &crate::tools::ToolContext| manage(&input, ctx);

        // Bad names and frontmatter are refused.
        assert!(
            run(
                json!({"action": "create", "name": "Bad Name", "content": content}),
                &ctx
            )
            .is_err()
        );
        assert!(
            run(
                json!({"action": "create", "name": name, "content": "no frontmatter"}),
                &ctx
            )
            .is_err()
        );
        let wrong = content.replace(&format!("name: {name}"), "name: other");
        assert!(
            run(
                json!({"action": "create", "name": name, "content": wrong}),
                &ctx
            )
            .is_err()
        );

        let out = run(
            json!({"action": "create", "name": name, "content": content}),
            &ctx,
        )
        .unwrap();
        assert!(!out.is_error);
        let path = dir.join(".crack/skills").join(&name).join("SKILL.md");
        assert!(path.is_file());
        assert!(crate::learn::created_by_crack(&path));
        // Twice: patch it instead.
        assert!(
            run(
                json!({"action": "create", "name": name, "content": content}),
                &ctx
            )
            .is_err()
        );
        // Found on disk though the session's list is older.
        assert!(find_writable(&dir, &name).is_some());

        run(json!({"action": "patch", "name": name, "old_string": "1. Bump the version.", "new_string": "1. Bump the version.\n2. Tag it."}), &ctx).unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("2. Tag it.")
        );
        // A patch may not break the frontmatter or miss.
        assert!(run(json!({"action": "patch", "name": name, "old_string": "description: Cut a release.", "new_string": ""}), &ctx).is_err());
        assert!(run(json!({"action": "patch", "name": name, "old_string": "nowhere", "new_string": "x"}), &ctx).is_err());

        run(json!({"action": "write_file", "name": name, "file_path": "references/notes.md", "content": "more"}), &ctx).unwrap();
        assert!(path.parent().unwrap().join("references/notes.md").is_file());
        assert!(run(json!({"action": "write_file", "name": name, "file_path": "../escape.md", "content": "x"}), &ctx).is_err());

        // The background review can't delete; a turn archives.
        ctx.review = true;
        assert!(run(json!({"action": "delete", "name": name}), &ctx).is_err());
        ctx.review = false;
        run(json!({"action": "delete", "name": name}), &ctx).unwrap();
        assert!(!path.exists());
        assert!(
            dir.join(".crack/skills/.archive")
                .join(&name)
                .join("SKILL.md")
                .is_file()
        );
        assert!(
            find_writable(&dir, &name).is_none(),
            "archived skills aren't found"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn frontmatter_forms() {
        let text = "---\nname: \"my-skill\"\ndescription: >\n  Folded \\\"text\\\"\n  over lines.\nother: 'it''s'\n---\n# Body\n";
        let (front, body) = split_frontmatter(text);
        assert_eq!(
            frontmatter_value(front, "name").as_deref(),
            Some("my-skill")
        );
        assert_eq!(
            frontmatter_value(front, "description").as_deref(),
            Some("Folded \\\"text\\\" over lines.")
        );
        assert_eq!(frontmatter_value(front, "other").as_deref(), Some("it's"));
        assert_eq!(body.trim(), "# Body");
        assert_eq!(
            frontmatter_value("description: \"say \\\"hi\\\"\"", "description").as_deref(),
            Some("say \"hi\"")
        );
    }
}

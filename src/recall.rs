//! `search_sessions`: the model looks through this project's earlier sessions, first
//! by full-text search (a snippet from each match), then by reading the messages of
//! one. Real messages, not summaries: the model reads around what it found.

use crate::providers::{Message, Part, Role, ToolSpec};
use crate::tools::{ToolContext, ToolMeta, ToolOutput};
use serde_json::{Value, json};

/// How much of a session one call returns.
const PAGE_CHARS: usize = 12_000;
/// How much of one message is shown.
const MESSAGE_CHARS: usize = 2_000;

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "search_sessions".into(),
        description: "Search this project's earlier sessions (conversations with the user, before this one): how \
            something was done before, what the user said about it, an error seen before. With `query`, the best \
            matching sessions with a snippet each; then pass a `session` id to read its messages (with `query` \
            too, only the messages that match and their neighbours; `offset` pages through a long one)."
            .into(),
        schema: json!({"type": "object", "properties": {
            "query": {"type": "string", "description": "Words to look for."},
            "session": {"type": "string", "description": "A session id from a search, to read it."},
            "offset": {"type": "integer", "description": "Reading: start at this message number."}
        }}),
    }
}

pub fn tool(input: &Value, ctx: &ToolContext) -> anyhow::Result<ToolOutput> {
    let query = input
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty());
    let session = input
        .get("session")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let root = crate::context::project_root(&ctx.cwd);
    match (session, query) {
        (Some(id), _) => {
            let offset = input.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
            let row = crate::store::get().load_session(id)?;
            if !row.cwd.starts_with(&root) {
                anyhow::bail!("session {id} belongs to another project");
            }
            let messages: Vec<Message> = row
                .messages
                .iter()
                .filter_map(|m| serde_json::from_str(m).ok())
                .collect();
            let text = read(&row.title, &messages, query, offset);
            Ok(ToolOutput::ok(
                text,
                ToolMeta {
                    title: format!("Read session \"{}\"", row.title),
                    ..Default::default()
                },
            ))
        }
        (None, Some(query)) => {
            let found: Vec<_> = crate::store::get()
                .search_snippets(&root, query, 8)
                .into_iter()
                .filter(|(s, _)| s.id != ctx.session_id)
                .take(5)
                .collect();
            let text = if found.is_empty() {
                format!("No earlier session mentions \"{query}\".")
            } else {
                let mut out = String::new();
                for (s, snippet) in &found {
                    out.push_str(&format!(
                        "- session {} \"{}\" ({})\n  {}\n",
                        s.id,
                        s.title,
                        date(s.updated),
                        snippet.split_whitespace().collect::<Vec<_>>().join(" ")
                    ));
                }
                out.push_str("\nRead one with search_sessions {session, query}.");
                out
            };
            Ok(ToolOutput::ok(
                text,
                ToolMeta {
                    title: format!("Search sessions \"{query}\" ({})", found.len()),
                    ..Default::default()
                },
            ))
        }
        (None, None) => {
            // The latest sessions, to browse.
            let recent: Vec<_> = crate::store::get()
                .list_sessions(&root, None)
                .into_iter()
                .filter(|s| s.id != ctx.session_id && !s.id.starts_with("sub-"))
                .take(10)
                .collect();
            let mut out = String::from("Recent sessions in this project:\n");
            for s in &recent {
                out.push_str(&format!(
                    "- session {} \"{}\" ({})\n",
                    s.id,
                    s.title,
                    date(s.updated)
                ));
            }
            if recent.is_empty() {
                out = "No earlier sessions in this project.".into();
            }
            Ok(ToolOutput::ok(
                out,
                ToolMeta {
                    title: "Recent sessions".into(),
                    ..Default::default()
                },
            ))
        }
    }
}

fn date(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp(timestamp, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

/// One message as text: what was said, and the tools called.
fn render(message: &Message) -> String {
    let mut parts = Vec::new();
    for part in &message.parts {
        match part {
            Part::Text { text } if !text.trim().is_empty() => parts.push(text.trim().to_owned()),
            Part::ToolUse { name, input, .. } => {
                parts.push(format!("[tool] {}", crate::tools::title(name, input)))
            }
            Part::ToolResult {
                content, is_error, ..
            } => {
                let first: String = content
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(200)
                    .collect();
                parts.push(format!(
                    "[{}] {first}",
                    if *is_error { "tool error" } else { "result" }
                ));
            }
            _ => {}
        }
    }
    let text = parts.join("\n");
    if text.len() > MESSAGE_CHARS {
        crate::tools::truncate_middle(&text, MESSAGE_CHARS)
    } else {
        text
    }
}

fn read(title: &str, messages: &[Message], query: Option<&str>, offset: usize) -> String {
    let rendered: Vec<String> = messages.iter().map(render).collect();
    let label = |i: usize| match messages[i].role {
        Role::User => "user",
        Role::Assistant => "assistant",
    };
    // With a query: the matching messages and one either side.
    let chosen: Vec<usize> = match query {
        Some(query) => {
            let words: Vec<String> = query
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .filter(|w| w.len() > 2)
                .map(str::to_lowercase)
                .collect();
            let hits: Vec<usize> = rendered
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    let t = t.to_lowercase();
                    words.iter().any(|w| t.contains(w.as_str()))
                })
                .map(|(i, _)| i)
                .collect();
            let mut chosen: Vec<usize> = hits
                .iter()
                .flat_map(|&i| i.saturating_sub(1)..=(i + 1).min(rendered.len().saturating_sub(1)))
                .filter(|&i| i >= offset)
                .collect();
            chosen.dedup();
            chosen
        }
        None => (offset..rendered.len()).collect(),
    };
    let mut out = format!("Session \"{title}\" ({} messages)\n", messages.len());
    let mut used = 0;
    let mut last = None;
    for &i in &chosen {
        if rendered[i].is_empty() {
            continue;
        }
        if used > PAGE_CHARS {
            out.push_str(&format!("\n… more from message {i}: pass offset={i}.\n"));
            return out;
        }
        if last.is_some_and(|l: usize| i > l + 1) {
            out.push_str("\n…\n");
        }
        let block = format!("\n[{i}] {}:\n{}\n", label(i), rendered[i]);
        used += block.len();
        out.push_str(&block);
        last = Some(i);
    }
    if chosen.is_empty() {
        out.push_str("\nNothing there matches.");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_matches_with_neighbours_and_pages() {
        let messages: Vec<Message> = (0..10)
            .map(|i| {
                if i == 5 {
                    Message::user_text("the flaky migration test again")
                } else {
                    Message::user_text(format!("message {i}"))
                }
            })
            .collect();
        let text = read("t", &messages, Some("migration"), 0);
        assert!(text.contains("[4]") && text.contains("[5]") && text.contains("[6]"));
        assert!(!text.contains("[3]") && !text.contains("[7]"));
        let all = read("t", &messages, None, 8);
        assert!(all.contains("[8]") && all.contains("[9]") && !all.contains("[7]"));
    }
}

//! `search_sessions`: the model looks through this project's earlier sessions. A
//! search finds the messages that match (any part of a word, best first, grouped by
//! session); then it reads around one of them, or pages through a session. Real
//! messages, not summaries: the model reads around what it found.

use crate::providers::{Message, Part, Role, ToolSpec};
use crate::tools::{ToolContext, ToolMeta, ToolOutput};
use serde_json::{Value, json};

/// How much of a session one call returns.
const PAGE_CHARS: usize = 12_000;
/// How much of one message is shown.
const MESSAGE_CHARS: usize = 2_000;
/// Messages shown either side of `around`.
const AROUND: usize = 3;

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: "search_sessions".into(),
        description: "Search this project's earlier sessions (conversations with the user before this one): how \
            something was done before, what the user said about it, an error seen before. `query` finds the \
            messages that contain its words (all of them if any message has all, else any; parts of words match \
            too), grouped by session with the message numbers. Then read: `session` with `around` (a message \
            number) shows the messages either side of it; `session` with `query`, the matching messages and \
            their neighbours; `session` alone pages through it from `offset`. `after`/`before` (YYYY-MM-DD) \
            limit sessions by date. With nothing, the most recent sessions."
            .into(),
        schema: json!({"type": "object", "properties": {
            "query": {"type": "string", "description": "Words to look for (3 letters or more each)."},
            "session": {"type": "string", "description": "A session id, to read it."},
            "around": {"type": "integer", "description": "Reading: the message number to centre on."},
            "offset": {"type": "integer", "description": "Reading: start at this message number."},
            "after": {"type": "string", "description": "Only sessions active on or after this date (YYYY-MM-DD)."},
            "before": {"type": "string", "description": "Only sessions started on or before this date (YYYY-MM-DD)."}
        }}),
    }
}

/// `YYYY-MM-DD` as local midnight (`end`: the end of that day), in Unix seconds.
fn day(input: &Value, key: &str, end: bool) -> anyhow::Result<Option<i64>> {
    let Some(text) = input
        .get(key)
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    else {
        return Ok(None);
    };
    let date = chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| anyhow::anyhow!("{key} should be a date like 2026-01-31"))?;
    let time = if end {
        date.and_hms_opt(23, 59, 59)
    } else {
        date.and_hms_opt(0, 0, 0)
    }
    .expect("valid time");
    Ok(Some(
        time.and_local_timezone(chrono::Local)
            .earliest()
            .map_or_else(|| time.and_utc().timestamp(), |t| t.timestamp()),
    ))
}

pub fn tool(input: &Value, ctx: &ToolContext) -> anyhow::Result<ToolOutput> {
    let text_arg = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|q| !q.is_empty())
    };
    let query = text_arg("query");
    let session = text_arg("session");
    let after = day(input, "after", false)?;
    let before = day(input, "before", true)?;
    let root = crate::context::project_root(&ctx.cwd);
    let ok = |text: String, title: String| {
        Ok(ToolOutput::ok(
            text,
            ToolMeta {
                title,
                ..Default::default()
            },
        ))
    };
    if let Some(id) = session {
        let row = crate::store::get().load_session(id)?;
        if !row.cwd.starts_with(&root) {
            anyhow::bail!("session {id} belongs to another project");
        }
        let messages: Vec<Message> = row
            .messages
            .iter()
            .filter_map(|m| serde_json::from_str(m).ok())
            .collect();
        let at = |key: &str| input.get(key).and_then(Value::as_u64).map(|n| n as usize);
        let view = match (at("around"), query) {
            (Some(around), _) => View::Around(around),
            (None, Some(query)) => View::Matching(query),
            (None, None) => View::From(at("offset").unwrap_or(0)),
        };
        return ok(
            read(&row.title, &messages, view),
            format!("Read session \"{}\"", row.title),
        );
    }
    if let Some(query) = query {
        let found = crate::store::get().search_messages(
            &root,
            &crate::store::MessageQuery {
                text: query,
                except: &ctx.session_id,
                after,
                before,
                limit: 5,
            },
        );
        let text = if found.is_empty() {
            if query.split_whitespace().all(|w| w.chars().count() < 3) {
                "Search for words of 3 letters or more.".to_owned()
            } else {
                format!("No earlier session mentions \"{query}\".")
            }
        } else {
            let mut out = String::new();
            for (s, hits) in &found {
                out.push_str(&format!(
                    "session {} \"{}\" ({})\n",
                    s.id,
                    s.title,
                    date(s.updated)
                ));
                for hit in hits {
                    out.push_str(&format!(
                        "  [{}] {}: {}\n",
                        hit.seq,
                        hit.role,
                        hit.snippet.split_whitespace().collect::<Vec<_>>().join(" ")
                    ));
                }
            }
            out.push_str("\nRead around a hit with search_sessions {session, around: <number>}.");
            out
        };
        let sessions = found.len();
        return ok(text, format!("Search sessions \"{query}\" ({sessions})"));
    }
    // Nothing to look for: the latest sessions, to browse.
    let recent: Vec<_> = crate::store::get()
        .list_sessions(&root, None)
        .into_iter()
        .filter(|s| s.id != ctx.session_id && !s.id.starts_with("sub-"))
        .filter(|s| after.is_none_or(|a| s.updated >= a))
        .filter(|s| before.is_none_or(|b| s.updated <= b))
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
    ok(out, "Recent sessions".into())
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

/// Which messages of a session to show.
enum View<'a> {
    /// Those either side of this one.
    Around(usize),
    /// Those that contain the words, and one either side.
    Matching(&'a str),
    /// Everything from this one on, a page at a time.
    From(usize),
}

fn read(title: &str, messages: &[Message], view: View) -> String {
    let rendered: Vec<String> = messages.iter().map(render).collect();
    let last = rendered.len().saturating_sub(1);
    let label = |i: usize| match messages[i].role {
        Role::User => "user",
        Role::Assistant => "assistant",
    };
    let chosen: Vec<usize> = match view {
        View::Around(at) => {
            let at = at.min(last);
            (at.saturating_sub(AROUND)..=(at + AROUND).min(last)).collect()
        }
        View::Matching(query) => {
            let words: Vec<String> = query
                .split_whitespace()
                .filter(|w| w.chars().count() >= 3)
                .map(str::to_lowercase)
                .collect();
            let mut chosen: Vec<usize> = rendered
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    let t = t.to_lowercase();
                    words.iter().any(|w| t.contains(w.as_str()))
                })
                .flat_map(|(i, _)| i.saturating_sub(1)..=(i + 1).min(last))
                .collect();
            chosen.dedup();
            chosen
        }
        View::From(offset) => (offset..rendered.len()).collect(),
    };
    let mut out = format!("Session \"{title}\" ({} messages)\n", messages.len());
    let mut used = 0;
    let mut previous = None;
    for &i in &chosen {
        if rendered.get(i).is_none_or(|r| r.is_empty()) {
            continue;
        }
        if used > PAGE_CHARS {
            out.push_str(&format!("\n… more from message {i}: pass offset={i}.\n"));
            return out;
        }
        if previous.is_some_and(|p: usize| i > p + 1) {
            out.push_str("\n…\n");
        }
        let block = format!("\n[{i}] {}:\n{}\n", label(i), rendered[i]);
        used += block.len();
        out.push_str(&block);
        previous = Some(i);
    }
    if previous.is_none() {
        out.push_str("\nNothing there matches.");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Vec<Message> {
        (0..10)
            .map(|i| {
                if i == 5 {
                    Message::user_text("the flaky migration test again")
                } else {
                    Message::user_text(format!("message {i}"))
                }
            })
            .collect()
    }

    #[test]
    fn reads_matches_around_and_pages() {
        let messages = session();
        let text = read("t", &messages, View::Matching("migration"));
        assert!(text.contains("[4]") && text.contains("[5]") && text.contains("[6]"));
        assert!(!text.contains("[3]") && !text.contains("[7]"));
        let around = read("t", &messages, View::Around(5));
        assert!(around.contains("[2]") && around.contains("[8]") && !around.contains("[9]"));
        let all = read("t", &messages, View::From(8));
        assert!(all.contains("[8]") && all.contains("[9]") && !all.contains("[7]"));
        // Past the end: the last messages.
        assert!(read("t", &messages, View::Around(99)).contains("[9]"));
    }

    #[test]
    fn dates_parse_as_whole_days() {
        let input = json!({"after": "2026-03-01", "before": "2026-03-01"});
        let start = day(&input, "after", false).unwrap().unwrap();
        let end = day(&input, "before", true).unwrap().unwrap();
        assert_eq!(end - start, 86_399);
        assert!(day(&json!({"after": "March"}), "after", false).is_err());
        assert_eq!(day(&json!({}), "after", false).unwrap(), None);
    }
}

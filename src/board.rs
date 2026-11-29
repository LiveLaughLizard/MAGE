//! A kanban board per project: cards in Todo, Doing and Done that the user and the
//! model both keep, so work is tracked across sessions. `/board` shows it; the `board`
//! tool lets the model read and change it. Each project's board is a JSON file in
//! crack's data directory, replaced whole on each change.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: u32,
    pub title: String,
    #[serde(default)]
    pub notes: String,
    pub column: Column,
    /// The session working on it, when one was started from the board.
    #[serde(default)]
    pub session: Option<String>,
    pub updated: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Todo,
    Doing,
    Done,
}

impl Column {
    pub const ALL: [Column; 3] = [Column::Todo, Column::Doing, Column::Done];

    pub fn title(self) -> &'static str {
        match self {
            Column::Todo => "Todo",
            Column::Doing => "Doing",
            Column::Done => "Done",
        }
    }

    pub fn parse(text: &str) -> Option<Column> {
        match text.trim().to_ascii_lowercase().as_str() {
            "todo" | "to do" | "backlog" => Some(Column::Todo),
            "doing" | "in progress" | "wip" => Some(Column::Doing),
            "done" | "finished" => Some(Column::Done),
            _ => None,
        }
    }

    /// The column to the left (-1) or right (+1).
    pub fn step(self, by: i32) -> Column {
        let i = Column::ALL.iter().position(|c| *c == self).unwrap_or(0) as i32;
        Column::ALL[(i + by).clamp(0, 2) as usize]
    }
}

fn file(project: &Path) -> PathBuf {
    let key: String = crate::memory::project_key(project)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    crate::config::data_dir()
        .join("boards")
        .join(format!("{key}.json"))
}

pub fn load(project: &Path) -> Vec<Card> {
    std::fs::read_to_string(file(project))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(project: &Path, cards: &[Card]) -> anyhow::Result<()> {
    let path = file(project);
    std::fs::create_dir_all(path.parent().expect("has a parent"))?;
    let tmp = path.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(cards)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Changes the board with `change`, saving it; returns what `change` returned.
pub fn edit<T>(
    project: &Path,
    change: impl FnOnce(&mut Vec<Card>) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let mut cards = load(project);
    let out = change(&mut cards)?;
    save(project, &cards)?;
    Ok(out)
}

pub fn add(cards: &mut Vec<Card>, title: &str, notes: &str, column: Column) -> Card {
    let id = cards.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    let card = Card {
        id,
        title: title.trim().to_owned(),
        notes: notes.trim().to_owned(),
        column,
        session: None,
        updated: chrono::Utc::now().timestamp(),
    };
    cards.push(card.clone());
    card
}

pub fn find(cards: &mut [Card], id: u32) -> anyhow::Result<&mut Card> {
    cards
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| anyhow::anyhow!("no card #{id} on the board"))
}

/// The board as text, a column at a time.
pub fn render(cards: &[Card]) -> String {
    let mut out = String::new();
    for column in Column::ALL {
        let mine: Vec<&Card> = cards.iter().filter(|c| c.column == column).collect();
        out.push_str(&format!("{} ({})\n", column.title(), mine.len()));
        for card in mine {
            out.push_str(&format!("  #{} {}\n", card.id, card.title));
            if !card.notes.is_empty() {
                for line in card.notes.lines().take(4) {
                    out.push_str(&format!("      {line}\n"));
                }
            }
        }
    }
    out.trim_end().to_owned()
}

pub fn spec() -> crate::providers::ToolSpec {
    crate::providers::ToolSpec {
        name: "board".into(),
        description: "The project's kanban board (Todo, Doing, Done), shared with the user and kept across \
            sessions. `list` it to see what's planned; `add` a card for work found along the way; `move` a card \
            to doing when you start it and to done when it's finished; `update` its notes with what's left or \
            what you learned."
            .into(),
        schema: json!({"type": "object", "properties": {
            "action": {"type": "string", "enum": ["list", "add", "move", "update", "remove"]},
            "id": {"type": "integer", "description": "The card (for move, update, remove)."},
            "title": {"type": "string"},
            "notes": {"type": "string"},
            "column": {"type": "string", "enum": ["todo", "doing", "done"]}
        }, "required": ["action"]}),
    }
}

/// The `board` tool.
pub fn tool(input: &Value, project: &Path) -> anyhow::Result<String> {
    let id = || {
        input["id"]
            .as_u64()
            .map(|i| i as u32)
            .ok_or_else(|| anyhow::anyhow!("which card? give its `id`"))
    };
    let column = || input["column"].as_str().and_then(Column::parse);
    let text = |key: &str| input[key].as_str().unwrap_or_default().to_owned();
    match input["action"].as_str().unwrap_or("list") {
        "list" => Ok(render(&load(project))),
        "add" => {
            let title = text("title");
            if title.trim().is_empty() {
                anyhow::bail!("a card needs a title");
            }
            let card = edit(project, |cards| {
                Ok(add(
                    cards,
                    &title,
                    &text("notes"),
                    column().unwrap_or(Column::Todo),
                ))
            })?;
            Ok(format!("Added #{} to {}.", card.id, card.column.title()))
        }
        "move" => {
            let (id, to) = (
                id()?,
                column().ok_or_else(|| anyhow::anyhow!("move it where? todo, doing or done"))?,
            );
            edit(project, |cards| {
                let card = find(cards, id)?;
                card.column = to;
                card.updated = chrono::Utc::now().timestamp();
                Ok(format!("Moved #{id} \"{}\" to {}.", card.title, to.title()))
            })
        }
        "update" => {
            let id = id()?;
            edit(project, |cards| {
                let card = find(cards, id)?;
                if input["title"].is_string() {
                    card.title = text("title");
                }
                if input["notes"].is_string() {
                    card.notes = text("notes");
                }
                if let Some(to) = column() {
                    card.column = to;
                }
                card.updated = chrono::Utc::now().timestamp();
                Ok(format!("Updated #{id}."))
            })
        }
        "remove" => {
            let id = id()?;
            edit(project, |cards| {
                let before = cards.len();
                cards.retain(|c| c.id != id);
                anyhow::ensure!(cards.len() < before, "no card #{id} on the board");
                Ok(format!("Removed #{id}."))
            })
        }
        other => anyhow::bail!("unknown action {other}: list, add, move, update or remove"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_are_added_moved_and_listed() {
        let mut cards = Vec::new();
        let a = add(
            &mut cards,
            "Fix the flaky test",
            "it fails on CI only",
            Column::Todo,
        );
        let b = add(&mut cards, "Write docs", "", Column::Todo);
        assert_eq!((a.id, b.id), (1, 2));
        find(&mut cards, 1).unwrap().column = Column::Doing;
        let text = render(&cards);
        assert!(text.starts_with("Todo (1)\n  #2 Write docs\nDoing (1)\n  #1 Fix the flaky test\n      it fails on CI only"), "{text}");
        assert!(find(&mut cards, 9).is_err());
        assert_eq!(Column::Todo.step(-1), Column::Todo);
        assert_eq!(Column::Doing.step(1), Column::Done);
        assert_eq!(Column::parse("In Progress"), Some(Column::Doing));
    }
}

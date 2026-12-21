//! The transcript keeps its entry numbers for selection and rewind. The window
//! groups adjacent tools and interleaved reasoning without rewriting the saved
//! session or the model history.

use super::{render::spinner, theme, view::MageView};
use crate::providers::{Message, Part, Role};
use crate::session::{Entry, ToolState};
use crate::tools::DisplayKind;
use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, Context, FocusHandle, FontWeight, Hsla, ListAlignment, ListState,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Window, canvas, div, fill, list, point,
    px, size,
};
use std::sync::LazyLock;

#[derive(Debug, PartialEq)]
pub(super) enum ToolLine<'a> {
    File(&'a str),
    Text(&'a str),
}

pub(super) fn tool_lines(detail: &str, kind: DisplayKind) -> Vec<ToolLine<'_>> {
    let mut lines = detail.lines().peekable();
    let mut rows = Vec::new();
    while let Some(line) = lines.next() {
        // Collapse matching unified diff headers, not arbitrary removed or added text.
        if kind == DisplayKind::Diff
            && let Some(path) = line.strip_prefix("--- a/")
            && lines.peek().and_then(|s| s.strip_prefix("+++ b/")) == Some(path)
            && lines.clone().nth(1).is_some_and(|s| s.starts_with("@@ "))
        {
            lines.next();
            rows.push(ToolLine::File(path));
        } else {
            rows.push(ToolLine::Text(line));
        }
    }
    rows
}

#[derive(Debug, PartialEq)]
pub(super) enum Row {
    Entry(usize),
    Thought(std::ops::Range<usize>),
    Answer(std::ops::Range<usize>),
    Calls(Vec<usize>),
}

impl Row {
    /// Keep indices, not strings: deltas can change the last entry without changing the
    /// row count. Give selection and expansion stable keys in display order.
    pub fn joined(&self, entries: &[Entry], history: &[Message]) -> (usize, Entry) {
        match self {
            Row::Thought(range) => {
                let mut text = String::new();
                let mut done = true;
                for entry in &entries[range.clone()] {
                    if let Entry::Thinking {
                        text: piece,
                        done: closed,
                    } = entry
                    {
                        text.push_str(piece);
                        done = *closed;
                    }
                }
                (range.start, Entry::Thinking { text, done })
            }
            Row::Answer(range) => {
                let pieces: Vec<_> = entries[range.clone()]
                    .iter()
                    .filter_map(|entry| match entry {
                        Entry::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                // A live prefix could match an earlier message by chance. Only try
                // legacy recovery once something else has closed this run.
                let restored = if range.end < entries.len() {
                    restore_spaces(&pieces, &entries[range.clone()], history)
                } else {
                    None
                };
                let text = restored.unwrap_or_else(|| pieces.concat());
                (range.start + 1, Entry::Text { text })
            }
            _ => unreachable!(),
        }
    }
}

/// Older sessions trimmed the start of every resumed fragment. Recover only whitespace
/// at those boundaries, and only when the saved assistant reply is unambiguous.
fn restore_spaces(pieces: &[&str], run: &[Entry], history: &[Message]) -> Option<String> {
    if pieces.len() < 2 || pieces.iter().any(|s| s.starts_with(char::is_whitespace)) {
        return None;
    }
    let thought: String = run
        .iter()
        .filter_map(|e| match e {
            Entry::Thinking { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let mut matches = history
        .iter()
        .filter(|m| m.role == Role::Assistant)
        .filter_map(|m| {
            let [
                Part::Thinking {
                    text: reasoning, ..
                },
                Part::Text { text },
                ..,
            ] = m.parts.as_slice()
            else {
                return None;
            };
            if *reasoning != thought {
                return None;
            }
            let mut rest = text.strip_prefix(pieces[0])?;
            for piece in &pieces[1..] {
                rest = rest.trim_start().strip_prefix(piece)?;
            }
            rest.is_empty().then_some(text)
        });
    let text = matches.next()?;
    matches.next().is_none().then(|| text.clone())
}

#[derive(Default)]
pub(super) struct Transcript {
    pub rows: Vec<Row>,
}

impl Transcript {
    pub fn response(&self, entries: &[Entry], history: &[Message], end: usize) -> String {
        let start = entries[..end]
            .iter()
            .rposition(|e| matches!(e, Entry::User { .. }))
            .unwrap_or(0);
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::Entry(i) if (start..end).contains(i) => match &entries[*i] {
                    Entry::Text { text } => Some(text.clone()),
                    _ => None,
                },
                Row::Answer(range) if (start..end).contains(&range.start) => {
                    let (_, Entry::Text { text }) = row.joined(entries, history) else {
                        unreachable!()
                    };
                    Some(text)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn new(entries: &[Entry]) -> Self {
        // Older sessions store notices as plain text. Match only the complete
        // routine messages, leaving errors, hard limits and user text alone.
        static ROUTINE: LazyLock<regex::RegexSet> = LazyLock::new(|| {
            regex::RegexSet::new([
                r"^Updates from background work reached the model\.$",
                r"^Sending a request to .+ estimated at [0-9]+ input tokens before cache reuse\.$",
                concat!(
                    r"^Trimmed [0-9]+ old tool output\(s\), about [0-9,]+ tokens\. ",
                    r"The calls stay; the model can run them again\.$",
                ),
                concat!(
                    r"^.+ may exceed the (turn|session|daily) warning threshold of [0-9]+ input tokens\. ",
                    r"Used or reserved so far: [0-9]+\. Continuing because cache reuse is unknown\. See /usage\.$"
                ),
            ])
            .unwrap()
        });

        let mut transcript = Self::default();
        let mut iter = entries.iter().enumerate().peekable();
        while let Some((i, entry)) = iter.next() {
            if matches!(entry, Entry::Thinking { .. } | Entry::Text { .. }) {
                let mut end = i + 1;
                while iter
                    .next_if(|(_, e)| matches!(e, Entry::Thinking { .. } | Entry::Text { .. }))
                    .is_some()
                {
                    end += 1;
                }
                if entries[i..end]
                    .windows(2)
                    .any(|pair| matches!(pair, [Entry::Text { .. }, Entry::Thinking { .. }]))
                {
                    transcript.rows.push(Row::Thought(i..end));
                    transcript.rows.push(Row::Answer(i..end));
                } else {
                    transcript.rows.extend((i..end).map(Row::Entry));
                }
                continue;
            }
            if let Entry::Notice { text } = entry
                && ROUTINE.is_match(text)
            {
                continue;
            }
            if matches!(entry, Entry::Tool { .. })
                && let Some(row) = transcript.rows.last_mut()
            {
                match row {
                    Row::Calls(indices) => {
                        indices.push(i);
                        continue;
                    }
                    Row::Entry(previous) if matches!(entries[*previous], Entry::Tool { .. }) => {
                        *row = Row::Calls(vec![*previous, i]);
                        continue;
                    }
                    _ => {}
                }
            }
            transcript.rows.push(Row::Entry(i));
        }
        transcript
    }

    /// Keep even short commands out of the status line when their group is closed.
    pub fn active_label(&self, entries: &[Entry], active: &str) -> Option<String> {
        for row in self.rows.iter().rev() {
            match row {
                Row::Calls(indices) => {
                    for (n, &i) in indices.iter().enumerate() {
                        if let Entry::Tool { id, name, .. } = &entries[i]
                            && id == active
                        {
                            return Some(format!("{name} · {} of {}", n + 1, indices.len()));
                        }
                    }
                }
                Row::Entry(i)
                    if matches!(&entries[*i], Entry::User { .. } | Entry::Footer { .. }) =>
                {
                    break;
                }
                Row::Entry(i) if matches!(&entries[*i], Entry::Tool {id, ..} if id == active) => {
                    break;
                }
                _ => {}
            }
        }
        None
    }
}

pub(super) struct ToolPage {
    pub row: usize,
    pub scroll: ListState,
    focus: FocusHandle,
    drag: Option<Pixels>,
}

fn state_label(state: ToolState) -> (&'static str, Hsla) {
    match state {
        ToolState::Pending => ("Preparing", theme::muted()),
        ToolState::Queued => ("Queued", theme::muted()),
        ToolState::Waiting => ("Waiting for approval", theme::warning()),
        ToolState::Running => ("Running", theme::secondary()),
        ToolState::Done => ("Done", theme::success()),
        ToolState::Error => ("Failed", theme::error()),
    }
}

impl MageView {
    pub(super) fn render_tool_summary(
        &self,
        row: usize,
        indices: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut counts = [0usize; 5];
        for &i in indices {
            if let Entry::Tool { state, .. } = self.session.entries[i] {
                match state {
                    ToolState::Running => counts[0] += 1,
                    ToolState::Queued => counts[1] += 1,
                    ToolState::Waiting => counts[2] += 1,
                    ToolState::Error => counts[3] += 1,
                    ToolState::Pending => counts[4] += 1,
                    ToolState::Done => {}
                }
            }
        }
        let mut summary = div()
            .id(("tool-group", row))
            .ml(px(24.))
            .px(px(8.))
            .py(px(4.))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .text_color(theme::muted())
            .hover(|d| d.bg(theme::raised()).text_color(theme::text()));
        if counts[0] > 0 {
            summary = summary.child(spinner(("batch-spin", row), theme::secondary()));
        }
        summary = summary.child(
            div()
                .text_color(theme::text_soft())
                .child(format!("{} tool calls", indices.len())),
        );
        for (count, label, color) in [
            (counts[0], "running", theme::secondary()),
            (counts[1], "queued", theme::muted()),
            (counts[2], "awaiting approval", theme::warning()),
            (counts[3], "failed", theme::error()),
            (counts[4], "preparing", theme::muted()),
        ] {
            if count > 0 {
                summary =
                    summary.child(div().text_color(color).child(format!("· {count} {label}")));
            }
        }
        summary
            .child("›")
            .on_click(cx.listener(move |this, _, window, cx| {
                let focus = cx.focus_handle();
                window.focus(&focus);
                this.tool_page = Some(ToolPage {
                    row,
                    scroll: ListState::new(0, ListAlignment::Top, px(500.)).measure_all(),
                    focus,
                    drag: None,
                });
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn close_tool_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tool_page = None;
        if self.approvals.contains_key(&self.tab_id) {
            window.focus(&self.approval_focus);
        } else {
            self.focus_prompt(window, cx);
        }
        cx.notify();
    }

    pub(super) fn render_tool_page(
        &self,
        page: &ToolPage,
        indices: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.text_selection
            .show(&format!("{}-tools-{}", self.session.id, page.row));
        let scroll = &page.scroll;
        let count = indices.len();
        let previous = scroll.item_count();
        if count < previous {
            scroll.reset(count);
        } else if count > previous {
            scroll.splice(previous..previous, count - previous);
        }
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(20.))
            .px(px(20.))
            .py(px(12.))
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .id("back-to-output")
                    .px(px(10.))
                    .py(px(5.))
                    .bg(theme::raised())
                    .text_color(theme::secondary())
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::raised_high()))
                    .child("← Back")
                    .on_click(cx.listener(|this, _, window, cx| this.close_tool_page(window, cx))),
            )
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(format!("{count} tool calls")),
            );
        let view = cx.entity();
        let indices = indices.to_vec();
        let calls = list(scroll.clone(), move |n, _, cx| {
            view.update(cx, |this, cx| this.render_call(indices[n], n, cx))
        })
        .size_full();

        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&page.focus)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, _| {
                        if !event.modifiers.shift {
                            this.text_selection.clear();
                        }
                    }))
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        if let Some(page) = &this.tool_page
                            && let Some(grab) = page.drag
                        {
                            page.scroll_to(event.position.y - grab);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::end_scroll_drag))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::end_scroll_drag))
                    .child(div().flex_1().min_w_0().h_full().child(calls))
                    .child(page.scrollbar(cx)),
            )
            .into_any_element()
    }

    fn end_scroll_drag(&mut self, _: &gpui::MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if let Some(page) = &mut self.tool_page
            && page.drag.take().is_some()
        {
            page.scroll.scrollbar_drag_ended();
        }
    }

    fn render_call(&self, index: usize, ordinal: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(Entry::Tool {
            id,
            name,
            input,
            state,
            meta,
        }) = self.session.entries.get(index)
        else {
            return div().into_any_element();
        };
        let (label, color) = state_label(*state);
        let mut card = div()
            .w_full()
            .px(px(24.))
            .py(px(18.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_color(theme::muted())
                            .child(format!("{:02}", ordinal + 1)),
                    )
                    .child(div().font_weight(FontWeight::BOLD).child(name.clone()))
                    .child(div().text_color(color).child(label)),
            );
        if !input.is_null() || meta.title != *name {
            let args = if input.is_null() {
                meta.title.clone()
            } else {
                display_input(name, input)
            };
            card = card.child(
                div()
                    .bg(theme::raised())
                    .px(px(14.))
                    .py(px(10.))
                    .child(self.text_selection.line((index, 0), args)),
            );
        }
        if meta.kind == DisplayKind::Media || meta.link.is_some() {
            card = card.child(self.render_tool(index, id, name, *state, meta, cx));
        }
        let detail = meta.detail.as_deref().or_else(|| {
            if !matches!(state, ToolState::Done | ToolState::Error) {
                return None;
            }
            // Some providers reuse the same call IDs on later turns.
            let newer = self.session.entries[index+1..].iter().filter(|entry| {
                matches!(entry, Entry::Tool { id: other, state: ToolState::Done | ToolState::Error, .. } if other == id)
            }).count();
            self.session.messages.iter().rev().flat_map(|m| m.parts.iter().rev())
                .filter_map(|part| match part {
                    Part::ToolResult { id: other, content, .. } if other == id => Some(content.as_str()),
                    _ => None,
                }).nth(newer)
        });
        if let Some(text) = detail.filter(|s| !s.is_empty()) {
            card = card.child(
                div()
                    .pl(px(14.))
                    .text_color(if *state == ToolState::Error {
                        theme::error()
                    } else {
                        theme::text_soft()
                    })
                    .child(self.text_selection.line((index, 1), text.to_owned())),
            );
        }
        card.into_any_element()
    }
}

fn display_input(name: &str, input: &serde_json::Value) -> String {
    if name == "bash"
        && let Some(command) = input["command"].as_str()
    {
        let mut args = input.clone();
        args.as_object_mut().unwrap().remove("command");
        let mut text = format!("$ {command}");
        if args != serde_json::json!({}) {
            text.push_str(&format!("\n{args:#}"));
        }
        return text;
    }
    format!("{input:#}")
}

impl ToolPage {
    fn thumb(&self) -> (Pixels, Pixels) {
        let height = self.scroll.viewport_bounds().size.height;
        let max = self.scroll.max_offset_for_scrollbar().height;
        if max <= px(0.) || height <= px(0.) {
            return (px(0.), height);
        }
        let length = (height * (height / (height + max)))
            .max(px(26.))
            .min(height);
        let fraction = (-self.scroll.scroll_px_offset_for_scrollbar().y / max).clamp(0., 1.);
        ((height - length) * fraction, length)
    }

    fn scroll_to(&self, y: Pixels) {
        let bounds = self.scroll.viewport_bounds();
        let room = bounds.size.height - self.thumb().1;
        if room > px(0.) {
            let fraction = ((y - bounds.top()) / room).clamp(0., 1.);
            self.scroll.set_offset_from_scrollbar(point(
                px(0.),
                -self.scroll.max_offset_for_scrollbar().height * fraction,
            ));
        }
    }

    fn scrollbar(&self, cx: &mut Context<MageView>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        div()
            .id("tool-scrollbar")
            .w(px(16.))
            .h_full()
            .flex_none()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let Some(page) = &mut this.tool_page else {
                        return;
                    };
                    let (top, length) = page.thumb();
                    let offset = event.position.y - page.scroll.viewport_bounds().top() - top;
                    let grab = if offset >= px(0.) && offset <= length {
                        offset
                    } else {
                        length * 0.5
                    };
                    page.drag = Some(grab);
                    page.scroll.scrollbar_drag_started();
                    page.scroll_to(event.position.y - grab);
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let _ = view.read_with(cx, |this, _| {
                            let Some(page) = &this.tool_page else { return };
                            let (top, length) = page.thumb();
                            if length < bounds.size.height {
                                window.paint_quad(
                                    fill(
                                        Bounds::new(
                                            point(bounds.left() + px(4.), bounds.top() + top),
                                            size(px(7.), length),
                                        ),
                                        theme::muted(),
                                    )
                                    .corner_radii(px(4.)),
                                );
                            }
                        });
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_reasoning_stays_out_of_live_and_replayed_answers() {
        use crate::agent::AgentEvent as Event;
        use crate::session::Session;
        use crate::tools::Agent;

        let mut session = Session::new(std::path::Path::new("."));
        for event in [
            Event::Text("The runtime".into()),
            Event::Thinking(".".into()),
            Event::Text(" ".into()),
            Event::Text("is actually well-built.\n    game".into()),
            Event::Thinking("shape.".into()),
        ] {
            session.apply(&event, Agent::Build, "nova-code");
        }
        let live = Transcript::new(&session.entries);
        let [thought, answer] = &live.rows[..] else {
            panic!()
        };
        assert!(matches!(thought.joined(&session.entries, &[]).1,
            Entry::Thinking { text, done: false } if text == ".shape."));
        assert!(matches!(answer.joined(&session.entries, &[]).1,
            Entry::Text { text } if text == "The runtime is actually well-built.\n    game"));
        session.apply(
            &Event::Text("play-sdk now compiles".into()),
            Agent::Build,
            "nova-code",
        );
        let expected = "The runtime is actually well-built.\n    gameplay-sdk now compiles";
        let saved = serde_json::to_string(&session.entries).unwrap();
        let entries: Vec<Entry> = serde_json::from_str(&saved).unwrap();
        let replay = Transcript::new(&entries);
        assert!(matches!(replay.rows[0].joined(&entries, &[]).1,
            Entry::Thinking { text, done: true } if text == ".shape."));
        assert!(matches!(replay.rows[1].joined(&entries, &[]).1,
            Entry::Text { text } if text == expected));
        assert_eq!(replay.response(&entries, &[], entries.len()), expected);
    }

    #[test]
    fn answers_do_not_join_across_tools() {
        let thought = || Entry::Thinking {
            text: "thinking".into(),
            done: true,
        };
        let text = |s: &str| Entry::Text { text: s.into() };
        let entries = [
            thought(),
            text("Checking"),
            thought(),
            text(" now."),
            tool("1"),
            thought(),
            text("Done."),
        ];
        let transcript = Transcript::new(&entries);
        assert_eq!(
            transcript.rows,
            [
                Row::Thought(0..4),
                Row::Answer(0..4),
                Row::Entry(4),
                Row::Entry(5),
                Row::Entry(6)
            ]
        );
        assert_eq!(
            transcript.response(&entries, &[], entries.len()),
            "Checking now.\n\nDone."
        );
    }

    #[test]
    fn old_transcripts_restore_only_confirmed_whitespace() {
        let entries = [
            Entry::Text {
                text: "The runtime".into(),
            },
            Entry::Thinking {
                text: ".".into(),
                done: true,
            },
            Entry::Text {
                text: "is ready".into(),
            },
            tool("1"),
        ];
        let transcript = Transcript::new(&entries);
        let message = |text: &str| Message {
            role: Role::Assistant,
            parts: vec![
                Part::Thinking {
                    text: ".".into(),
                    signature: None,
                    redacted: None,
                    model: None,
                },
                Part::Text { text: text.into() },
            ],
        };
        let history = [
            message("The runtime is ready"),
            message("The runtime\nis ready"),
        ];
        assert_eq!(
            transcript.response(&entries, &history[..1], entries.len()),
            "The runtime is ready"
        );
        assert_eq!(
            transcript.response(&entries, &history, entries.len()),
            "The runtimeis ready"
        );
    }

    #[test]
    fn patch_labels_each_file_and_preserves_header_like_content() {
        use ToolLine::{File, Text};
        let diff = format!(
            "{}{}",
            crate::tools::unified_diff("src/a b", "-- a/code\n", "++ b/code\n"),
            crate::tools::unified_diff("tests/a b", "", "new\n")
        );
        let rows = tool_lines(&diff, DisplayKind::Diff);
        assert_eq!(rows[0], File("src/a b"));
        assert_eq!(
            rows[2..5],
            [Text("--- a/code"), Text("+++ b/code"), File("tests/a b")]
        );
        assert_eq!(
            tool_lines(&diff, DisplayKind::Write)[0],
            Text("--- a/src/a b")
        );
    }

    fn tool(id: &str) -> Entry {
        Entry::Tool {
            id: id.into(),
            name: "bash".into(),
            input: serde_json::json!({"command": "echo ok"}),
            meta: Default::default(),
            state: ToolState::Done,
        }
    }

    fn notice(text: &str) -> Entry {
        Entry::Notice { text: text.into() }
    }

    #[test]
    fn only_visible_messages_break_a_run_of_tools() {
        let update = "Updates from background work reached the model.";
        let entries = [
            tool("1"),
            notice(update),
            tool("2"),
            notice(
                "Sending a request to chatgpt estimated at 75213 input tokens before cache reuse.",
            ),
            notice(
                "Trimmed 6 old tool output(s), about 2,029 tokens. The calls stay; the model can run them again.",
            ),
            tool("3"),
            Entry::Text {
                text: update.into(),
            },
            tool("4"),
            notice("A hook ended the turn."),
            tool("5"),
            tool("6"),
        ];
        let transcript = Transcript::new(&entries);
        assert_eq!(
            transcript.rows,
            [
                Row::Calls(vec![0, 2, 5]),
                Row::Entry(6),
                Row::Entry(7),
                Row::Entry(8),
                Row::Calls(vec![9, 10]),
            ]
        );
        assert_eq!(
            transcript.active_label(&entries, "2").as_deref(),
            Some("bash · 2 of 3")
        );
        assert_eq!(transcript.active_label(&entries, "4"), None);
    }

    #[test]
    fn old_advisories_are_hidden_and_hard_limits_stay_visible() {
        let mut entries: Vec<_> = ["turn", "session", "daily"].into_iter().map(|scope|
            notice(&format!("chatgpt may exceed the {scope} warning threshold of 250000 input tokens. Used or reserved so far: 475604. Continuing because cache reuse is unknown. See /usage."))
        ).collect();
        entries.push(Entry::Error {
            text: "Stopped before another chatgpt request.".into(),
        });
        entries.push(notice("Sending a request to chatgpt failed."));
        let transcript = Transcript::new(&entries);
        assert_eq!(transcript.rows, [Row::Entry(3), Row::Entry(4)]);
    }

    #[test]
    fn commands_keep_line_breaks_and_all_options() {
        let command = "echo first\n".repeat(64);
        let input = serde_json::json!({"command": command, "timeout": 45});
        let full = display_input("bash", &input);
        assert!(full.contains(&command) && full.contains("\"timeout\": 45"));
        assert_eq!(display_input("read", &input), format!("{input:#}"));
    }
}

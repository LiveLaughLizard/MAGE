//! The board view (`/board`): the project's cards in three columns. A card can be
//! started (a new tab works on it), moved left or right, or removed.

use super::theme;
use super::view::CrackView;
use crate::board::{Card, Column};
use gpui::{
    Context, FontWeight, IntoElement, MouseButton, ParentElement, Styled, Window, div, prelude::*,
    px,
};

impl CrackView {
    pub(super) fn open_board(&mut self, cx: &mut Context<Self>) {
        let project = crate::context::project_root(&self.ws.cwd);
        self.board = Some(crate::board::load(&project));
        cx.notify();
    }

    /// Applies `change` to the board, saves it, and shows the result.
    fn change_board(
        &mut self,
        change: impl FnOnce(&mut Vec<Card>) -> anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let project = crate::context::project_root(&self.ws.cwd);
        match crate::board::edit(&project, change) {
            Ok(()) => self.board = Some(crate::board::load(&project)),
            Err(error) => self.show_toast(format!("{error:#}"), true, cx),
        }
        cx.notify();
    }

    /// `/board`, `/board add <title>`.
    pub(super) fn board_command(&mut self, args: &str, cx: &mut Context<Self>) {
        if let Some(title) = args
            .strip_prefix("add")
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            let title = title.to_owned();
            self.change_board(
                move |cards| {
                    crate::board::add(cards, &title, "", Column::Todo);
                    Ok(())
                },
                cx,
            );
        }
        self.open_board(cx);
    }

    /// A new tab starts on the card, and the card moves to Doing.
    fn start_card(&mut self, card: Card, window: &mut Window, cx: &mut Context<Self>) {
        if !self.new_tab(window, cx) {
            return;
        }
        let prompt = format!(
            "Work on this card from the project's board (#{}): {}\n{}\n\nKeep the card up to date with the \
             board tool: it's in Doing now; move it to done when it's finished, or update its notes with what's left.",
            card.id, card.title, card.notes
        );
        let (id, session) = (card.id, self.session.id.clone());
        self.change_board(
            move |cards| {
                let card = crate::board::find(cards, id)?;
                card.column = Column::Doing;
                card.session = Some(session);
                Ok(())
            },
            cx,
        );
        self.board = None;
        self.submit_text(prompt, window, cx);
    }

    pub(super) fn render_board(
        &self,
        cards: &[Card],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let size = window.viewport_size();
        let mut columns = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .gap(px(12.))
            .px(px(16.))
            .pb(px(16.));
        for column in Column::ALL {
            let mine: Vec<&Card> = cards.iter().filter(|c| c.column == column).collect();
            let mut list = div()
                .id(("board-column", column as usize))
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(10.))
                .bg(theme::bg())
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::text())
                        .child(format!("{}  {}", column.title(), mine.len())),
                );
            for card in mine {
                let button = |id: &'static str, label: &'static str| {
                    div()
                        .id((id, card.id as usize))
                        .px(px(6.))
                        .cursor_pointer()
                        .text_color(theme::secondary())
                        .hover(|d| d.text_color(theme::text()))
                        .child(label)
                };
                let (left, right, start, remove, done) = (
                    card.id,
                    card.id,
                    card.clone(),
                    card.id,
                    column == Column::Done,
                );
                let mut actions = div()
                    .flex()
                    .flex_row()
                    .gap(px(4.))
                    .text_size(theme::SMALL_SIZE);
                if !done {
                    actions = actions.child(button("card-start", "start").on_click(cx.listener(
                        move |this, _, window, cx| this.start_card(start.clone(), window, cx),
                    )));
                }
                if column != Column::Todo {
                    actions = actions.child(button("card-left", "\u{25c0}").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.change_board(
                                move |cards| {
                                    crate::board::find(cards, left)
                                        .map(|c| c.column = c.column.step(-1))
                                },
                                cx,
                            )
                        },
                    )));
                }
                if !done {
                    actions = actions.child(button("card-right", "\u{25b6}").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.change_board(
                                move |cards| {
                                    crate::board::find(cards, right)
                                        .map(|c| c.column = c.column.step(1))
                                },
                                cx,
                            )
                        }),
                    ));
                }
                actions = actions.child(button("card-remove", "\u{2715}").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.change_board(
                            move |cards| {
                                cards.retain(|c| c.id != remove);
                                Ok(())
                            },
                            cx,
                        )
                    },
                )));
                let mut body = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(10.))
                    .bg(theme::raised_high())
                    .border_l_2()
                    .border_color(match column {
                        Column::Todo => theme::muted(),
                        Column::Doing => theme::warning(),
                        Column::Done => theme::success(),
                    })
                    .child(
                        div()
                            .text_color(theme::text())
                            .child(format!("#{} {}", card.id, card.title)),
                    );
                if !card.notes.is_empty() {
                    body = body.child(
                        div()
                            .text_size(theme::SMALL_SIZE)
                            .text_color(theme::muted())
                            .child(card.notes.lines().take(3).collect::<Vec<_>>().join("\n")),
                    );
                }
                list = list.child(body.child(actions));
            }
            columns = columns.child(list);
        }
        div()
            .id("board-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(theme::backdrop())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.board = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("board-frame")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(size.width * 0.9)
                    .h(size.height * 0.8)
                    .bg(theme::raised())
                    .border_1()
                    .border_color(theme::border())
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .px(px(16.))
                            .py(px(10.))
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Board"),
                            )
                            .child(
                                div()
                                    .text_color(theme::muted())
                                    .child("/board add <title> adds a card  \u{b7}  esc"),
                            ),
                    )
                    .child(columns),
            )
    }
}

//! Desktop Assist uses a separate input and never writes to the session or prompt history.
use super::{
    input::{InputEvent, TextInput},
    theme,
    view::MageView,
};
use gpui::{
    AnyElement, Context, Entity, Image, ImageFormat, Subscription, Task, Window, actions, div, img,
    prelude::*, px,
};
use std::sync::{Arc, mpsc};

actions!(mage, [ToggleAssist, ApproveAssist]);

const HELP: &str = "Setup: allow screen capture and accessibility for MAGE. Try displays, then display 0 and observe.\nUse target controls or target type TEXT. Switch to the other app in 3s, then return for review. Escape stops.";

// Read once at UI startup, not from the GPUI render loop. The service checks
// the current user settings again on every request.
pub(super) static ENABLED: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(crate::assist::enabled);

struct Review {
    summary: String,
    reply: mpsc::Sender<bool>,
}

enum Update {
    Progress(String),
    Review(Review),
    Done(String, Option<Vec<u8>>),
}

fn review(tx: &tokio::sync::mpsc::UnboundedSender<Update>, summary: String) -> bool {
    let (reply, answer) = mpsc::channel();
    tx.send(Update::Review(Review { summary, reply })).is_ok()
        && answer
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap_or(false)
}

pub(super) struct Bar {
    pub(super) input: Entity<TextInput>,
    _subscription: Subscription,
    _activation: Subscription,
    task: Option<Task<()>>,
    pending: Option<Review>,
    status: String,
    image: Option<Arc<Image>>,
}

impl Drop for Bar {
    fn drop(&mut self) {
        // Dropping both the visible review and the receiver denies even a queued review.
        self.pending = None;
        self.task = None;
        crate::assist::stop();
    }
}

impl MageView {
    pub(super) fn toggle_assist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.assist.take().is_none() && crate::assist::enabled() {
            let input = cx.new(|cx| TextInput::new(false, "Desktop command…", cx));
            let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Submit) {
                    this.run_assist(window, cx);
                }
            });
            let activation = cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.answer_assist(false, cx);
                }
            });
            self.assist = Some(Bar {
                input,
                _subscription: subscription,
                _activation: activation,
                task: None,
                pending: None,
                status: HELP.into(),
                image: None,
            });
        }
        self.focus_prompt(window, cx);
        cx.notify();
    }

    fn answer_assist(&mut self, allow: bool, cx: &mut Context<Self>) {
        if let Some(bar) = &mut self.assist
            && let Some(review) = bar.pending.take()
        {
            let _ = review.reply.send(allow);
            bar.status = if allow { "Approved once." } else { "Denied." }.into();
            cx.notify();
        }
    }

    fn run_assist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.assist else { return };
        let text = bar.input.read(cx).text().trim().to_owned();
        if text.eq_ignore_ascii_case("stop") {
            self.toggle_assist(window, cx);
            return;
        }
        if text.is_empty() || bar.task.is_some() || !crate::assist::enabled() {
            return;
        }
        bar.input.update(cx, |input, cx| input.set_text("", cx));
        if text.eq_ignore_ascii_case("setup") {
            bar.status = HELP.into();
            bar.image = None;
            cx.notify();
            return;
        }
        bar.status = if text.starts_with("target ") {
            "Switch to target in 3s, then return for review. Escape stops."
        } else if text.starts_with("listen") {
            "Listening…"
        } else {
            "Working…"
        }
        .into();
        bar.image = None;
        cx.notify();
        let owner = format!("window-{}-tab-{}", cx.entity_id(), self.tab_id);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let worker = std::thread::Builder::new()
            .name("desktop-assist".into())
            .spawn(move || {
                if tx.is_closed() {
                    return;
                }
                let reviews = tx.clone();
                let result = crate::assist::request(
                    owner,
                    text,
                    move |summary| review(&reviews, summary),
                    |status| tx.send(Update::Progress(status)).is_ok(),
                );
                let image = result.is_ok().then(crate::assist::preview).flatten();
                let _ = tx.send(Update::Done(result.unwrap_or_else(|error| error), image));
            });
        if let Err(error) = worker {
            bar.status = error.to_string();
            return;
        }
        let id = bar.input.entity_id();
        bar.task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let update = rx
                    .recv()
                    .await
                    .unwrap_or_else(|| Update::Done("Assist stopped unexpectedly.".into(), None));
                let done = matches!(update, Update::Done(..));
                let _ = this.update_in(cx, |this, _window, cx| {
                    let Some(bar) = this
                        .assist
                        .as_mut()
                        .filter(|bar| bar.input.entity_id() == id)
                    else {
                        return;
                    };
                    match update {
                        Update::Progress(status) => {
                            bar.image = None;
                            bar.status = status;
                        }
                        Update::Review(review) => {
                            bar.image = crate::assist::preview()
                                .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
                            bar.pending = Some(review);
                        }
                        Update::Done(status, image) => {
                            bar.pending = None;
                            bar.status = status;
                            bar.image = image
                                .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
                            bar.task = None;
                        }
                    }
                    cx.notify();
                });
                if done {
                    break;
                }
            }
        }));
    }
}

impl Bar {
    pub(super) fn render(&self, tab: u64, cx: &mut Context<MageView>) -> AnyElement {
        let button = |label: &'static str| {
            div()
                .id(label)
                .cursor_pointer()
                .text_color(theme::text())
                .hover(|d| d.underline())
                .child(label)
        };
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .text_color(theme::text())
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(format!("Desktop Assist · Tab {tab} · Ctrl-X J"))
                    .child(button("Stop (Esc)").on_click(
                        cx.listener(|this, _, window, cx| this.toggle_assist(window, cx)),
                    )),
            );
        let mut output = div()
            .id("assist-output")
            .max_h(px(230.))
            .overflow_y_scroll();
        if let Some(review) = &self.pending {
            output = output.child(review.summary.clone());
            if let Some(image) = &self.image {
                panel = panel.child(
                    img(image.clone())
                        .w_full()
                        .h(px(160.))
                        .object_fit(gpui::ObjectFit::Contain),
                );
            }
            panel = panel
                .key_context("AssistReview")
                .on_action(cx.listener(|this, _: &ApproveAssist, window, cx| {
                    this.answer_assist(window.is_window_active(), cx)
                }))
                .child(output)
                .child(
                    div()
                        .flex()
                        .gap(px(16.))
                        .child(
                            button("Deny").on_click(
                                cx.listener(|this, _, _, cx| this.answer_assist(false, cx)),
                            ),
                        )
                        .child(button("Allow once (Ctrl-Shift-Y)").on_click(cx.listener(
                            |this, _, window, cx| this.answer_assist(window.is_window_active(), cx),
                        ))),
                );
        } else {
            if let Some(image) = &self.image {
                output = output.child(
                    img(image.clone())
                        .w_full()
                        .h(px(160.))
                        .object_fit(gpui::ObjectFit::Contain),
                );
            }
            panel = panel.child(output.child(self.status.clone()));
        }
        panel
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(self.input.clone()))
                    .child(
                        button("Run").on_click(
                            cx.listener(|this, _, window, cx| this.run_assist(window, cx)),
                        ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_approval_allows_an_action() {
        for answer in [Some(true), Some(false), None] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let worker = std::thread::spawn(move || review(&tx, "Click Save".into()));
            let Some(Update::Review(request)) = rx.blocking_recv() else {
                panic!("missing review")
            };
            assert_eq!(request.summary, "Click Save");
            if let Some(answer) = answer {
                request.reply.send(answer).unwrap();
            }
            drop(request);
            assert_eq!(worker.join().unwrap(), answer == Some(true));
        }
    }

    #[test]
    fn closed_tab_rejects_late_review() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        drop(rx);
        assert!(!review(&tx, "Click Save".into()));
    }
}

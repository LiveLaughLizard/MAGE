//! Desktop Assist uses a separate input and never writes to the session or prompt history.
mod editor;
mod locale;
mod messages;

use super::{
    Interrupt,
    input::{InputEvent, TextInput},
    theme,
    view::MageView,
};
use gpui::{
    AnyElement, AnyWindowHandle, Bounds, Context, Entity, Focusable, Image, ImageFormat,
    Subscription, Task, WeakEntity, Window, WindowBounds, WindowKind, WindowOptions, actions, div,
    img, point, prelude::*, px, size,
};
use std::sync::{Arc, mpsc};
use std::time::Duration;

#[derive(Clone, Copy)]
enum Local {
    Suggest,
    Preview,
    Setup,
}

actions!(
    mage,
    [
        ToggleAssist,
        ApproveAssist,
        PauseAssist,
        ResumeAssist,
        PreviewAssist,
        SuggestAssist,
        SetupAssist
    ]
);

pub(super) fn labels() -> &'static locale::Labels {
    locale::labels(crate::assist::ui_language())
}

fn suggestions(prefix: &str) -> String {
    let matches = crate::assist::COMPLETIONS
        .iter()
        .copied()
        .filter(|s| !s.starts_with("--") && s.starts_with(prefix.trim_start()))
        .take(8)
        .collect::<Vec<_>>();
    if matches.is_empty() {
        labels().no_matches.into()
    } else {
        matches.join(" · ")
    }
}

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
    let summary = labels().target_text(summary, true);
    let (reply, answer) = mpsc::channel();
    if tx.send(Update::Review(Review { summary, reply })).is_err() {
        return false;
    }
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 30 && !crate::assist::cancelled() {
        match answer.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    false
}

pub(super) struct Bar {
    overlay: AnyWindowHandle,
    pub(super) input: Entity<TextInput>,
    _subscription: Subscription,
    _activation: Subscription,
    task: Option<Task<()>>,
    profile: Option<crate::assist::ProfileStatus>,
    changing: bool,
    guard: Arc<crate::assist::RequestGuard>,
    pending: Option<Review>,
    editor: Option<editor::Editor>,
    status: String,
    image: Option<Arc<Image>>,
}

// Keep the request guard on the originating tab. A late close or redraw from
// an old window must never affect a newly opened review.
struct Overlay {
    owner: WeakEntity<MageView>,
    _updates: Subscription,
    _closed: Subscription,
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self
            .owner
            .update(cx, |owner, cx| {
                owner
                    .assist
                    .as_ref()
                    .filter(|bar| bar.overlay == window.window_handle())
                    .map(|bar| bar.render(owner.tab_id, cx))
            })
            .ok()
            .flatten();
        if panel.is_none() {
            window.remove_window();
        }
        div()
            .id("assist-overlay")
            .size_full()
            .bg(theme::bg())
            .overflow_y_scroll()
            .children(panel)
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        // Dropping both the visible review and the receiver denies even a queued review.
        self.pending = None;
        self.guard.close();
    }
}

impl MageView {
    #[cfg(target_os = "linux")]
    pub(super) fn show_assist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = &self.assist {
            let _ = bar
                .overlay
                .update(cx, |_, window, _| window.activate_window());
        } else {
            self.toggle_assist(window, cx);
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn can_show_assist(&self) -> bool {
        self.settings_page.is_none()
            && self.picker.is_none()
            && self
                .assist
                .as_ref()
                .is_none_or(|bar| bar.task.is_none() && bar.pending.is_none() && !bar.changing)
    }

    pub(super) fn monitor_assist(cx: &mut Context<Self>) -> Option<Task<()>> {
        if !*ENABLED {
            return None;
        }
        Some(cx.spawn(async move |this, cx| {
            loop {
                let profile = cx
                    .background_executor()
                    .spawn(async { crate::assist::profile_status() })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        let recording = profile.recording == "recording";
                        if this.assist_recording != recording {
                            this.assist_recording = recording;
                            cx.notify();
                        }
                        if let Some(bar) = &mut this.assist
                            && bar.profile.as_ref() != Some(&profile)
                        {
                            if profile.paused && !bar.changing {
                                bar.cancel();
                                bar.status = labels().paused_hint.into();
                            } else if bar.paused() && !profile.paused && bar.task.is_none() {
                                bar.status = labels().help.into();
                            }
                            bar.profile = Some(profile);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
            }
        }))
    }

    pub(super) fn toggle_assist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.assist.take().is_some() || !crate::assist::enabled() {
            cx.notify();
            return;
        }
        let display = window.display(cx);
        let screen = display
            .as_ref()
            .map(|d| d.bounds())
            .unwrap_or_else(|| window.bounds());
        let width = px(780.).min(screen.size.width);
        let height = px(380.).min(screen.size.height);
        let bounds = Bounds::new(
            point(
                screen.origin.x + (screen.size.width - width) / 2.,
                screen.origin.y + screen.size.height - height,
            ),
            size(width, height),
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id: display.map(|d| d.id()),
            kind: WindowKind::Floating,
            app_id: Some("mage-assist".into()),
            ..Default::default()
        };
        let owner = cx.entity();
        cx.defer(move |app| {
            if owner.read(app).assist.is_some() {
                return;
            }
            let result = app.open_window(options, |window, app| {
                window.set_window_title("MAGE Desktop Assist");
                let overlay = window.window_handle();
                let weak = owner.downgrade();
                window.on_window_should_close(app, move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.assist.as_ref().is_some_and(|b| b.overlay == overlay) {
                            this.assist = None;
                            cx.notify();
                        }
                    });
                    true
                });
                owner.update(app, |this, cx| this.attach_bar(window, cx));
                app.new(|cx| Overlay {
                    owner: owner.downgrade(),
                    _updates: cx.observe(&owner, |_, _, cx| cx.notify()),
                    _closed: cx.observe_release(&owner, |_, _, cx| cx.notify()),
                })
            });
            if let Err(error) = result {
                tracing::warn!("Could not open the Desktop Assist window: {error}");
            }
        });
    }

    fn attach_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        if !crate::assist::wayland() {
            let title = format!("MAGE Desktop Assist {}", uuid::Uuid::new_v4());
            window.set_window_title(&title);
            if let Err(error) = float_on_x11(&title) {
                tracing::warn!("Could not set Desktop Assist window hints: {error}");
            }
            window.set_window_title("MAGE Desktop Assist");
        }
        let input = cx.new(|cx| TextInput::new(false, labels().placeholder, cx));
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
        window.focus(&input.focus_handle(cx));
        window.activate_window();
        self.assist = Some(Bar {
            overlay: window.window_handle(),
            input,
            _subscription: subscription,
            _activation: activation,
            task: None,
            profile: None,
            changing: false,
            guard: Arc::default(),
            pending: None,
            editor: None,
            status: labels().help.into(),
            image: None,
        });
        cx.notify();
    }

    fn change_pause(&mut self, pause: bool, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.assist else { return };
        if bar.changing || (!pause && !bar.paused()) {
            return;
        }
        bar.cancel();
        bar.changing = true;
        bar.status = labels().updating_profile.into();
        let change = cx.background_executor().spawn(async move {
            let result = crate::assist::set_paused(pause);
            (result, crate::assist::profile_status())
        });
        bar.task = Some(cx.spawn(async move |this, cx| {
            let (result, profile) = change.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(bar) = &mut this.assist {
                    bar.task = None;
                    bar.changing = false;
                    bar.status = match result {
                        Err(e) => labels().diagnostic(e),
                        Ok(()) if profile.paused => labels().paused_result.into(),
                        Ok(()) => labels().ready_hint.into(),
                    };
                    bar.profile = Some(profile);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn local_assist(&mut self, action: Local, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.assist else { return };
        if bar.task.is_some() {
            return;
        }
        let text = bar.input.read(cx).text().to_owned();
        bar.image = None;
        bar.status = match action {
            Local::Suggest => suggestions(&text),
            Local::Setup => labels().setup_text(),
            Local::Preview => {
                bar.task = Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { crate::assist::preview_local(&text) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(bar) = &mut this.assist {
                            bar.task = None;
                            bar.status = match result {
                                Ok(text) => labels().preview_text(text),
                                Err(error) => labels().diagnostic(error),
                            };
                            cx.notify();
                        }
                    });
                }));
                labels().checking_syntax.into()
            }
        };
        cx.notify();
    }

    fn answer_assist(&mut self, allow: bool, cx: &mut Context<Self>) {
        if let Some(bar) = &mut self.assist
            && let Some(review) = bar.pending.take()
        {
            let _ = review.reply.send(allow);
            bar.status = if allow {
                labels().approved_once
            } else {
                labels().denied
            }
            .into();
            cx.notify();
        }
    }

    fn run_assist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.assist else { return };
        if bar.editor.is_some() {
            return;
        }
        let text = bar.input.read(cx).text().trim_start().to_owned();
        if text.trim_end().eq_ignore_ascii_case("stop") && bar.task.is_some() && !bar.changing {
            bar.cancel();
            bar.input.update(cx, |input, cx| input.set_text("", cx));
            bar.status = labels().stopping.into();
            cx.notify();
            return;
        }
        if text.trim_end().eq_ignore_ascii_case("stop") {
            self.toggle_assist(window, cx);
            return;
        }
        if text.trim_end().eq_ignore_ascii_case("pause")
            || text.trim_end().eq_ignore_ascii_case("resume")
        {
            let pause = text.trim_end().eq_ignore_ascii_case("pause");
            bar.input.update(cx, |input, cx| input.set_text("", cx));
            self.change_pause(pause, cx);
            return;
        }
        if text.is_empty() || bar.task.is_some() || bar.paused() {
            return;
        }
        bar.input.update(cx, |input, cx| input.set_text("", cx));
        if text.trim_end().eq_ignore_ascii_case("setup") {
            bar.status = labels().setup_text();
            bar.image = None;
            cx.notify();
            return;
        }
        bar.status = if text.starts_with("target ") {
            labels().handoff
        } else if text.starts_with("listen") {
            crate::assist::activity_labels().listening
        } else {
            crate::assist::activity_labels().working
        }
        .into();
        bar.image = None;
        cx.notify();
        let guard = bar.guard.clone();
        let owner = format!(
            "window-{}-tab-{}-bar-{}",
            cx.entity_id(),
            self.tab_id,
            bar.input.entity_id()
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let worker = std::thread::Builder::new()
            .name("desktop-assist".into())
            .spawn(move || {
                if tx.is_closed() {
                    return;
                }
                let reviews = tx.clone();
                let command = text.strip_prefix("target ").unwrap_or(&text).trim();
                let observe = command == "observe";
                let result = crate::assist::request(
                    owner,
                    text,
                    &guard,
                    move |summary| review(&reviews, summary),
                    |status| {
                        tx.send(Update::Progress(labels().progress_text(status)))
                            .is_ok()
                    },
                );
                let (message, image) = result
                    .map(|r| {
                        let message = match r.message.as_str() {
                            "Completed." => crate::assist::activity_labels().done.into(),
                            "Assist paused." => labels().paused_result.into(),
                            "Assist ready. Start a new request." => labels().ready_hint.into(),
                            "Stopped." => labels().stopped.into(),
                            _ if observe => labels().target_text(r.message, false),
                            _ => labels().preview_text(r.message),
                        };
                        (message, r.preview)
                    })
                    .unwrap_or_else(|error| (labels().diagnostic(error), None));
                let _ = tx.send(Update::Done(message, image));
            });
        if let Err(error) = worker {
            bar.status = format!("{}: {error}", labels().error);
            return;
        }
        let id = bar.input.entity_id();
        bar.task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let update = rx
                    .recv()
                    .await
                    .unwrap_or_else(|| Update::Done(labels().unexpected_stop.into(), None));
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
                            if let Some(bytes) = bar.guard.review_preview() {
                                bar.image =
                                    Some(Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
                            }
                            bar.status = status;
                        }
                        Update::Review(review) => {
                            bar.image = bar
                                .guard
                                .review_preview()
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

// GPUI's X11 backend treats Floating like Normal. Set initial hints before
// mapping and send EWMH requests if the manager already owns the client.
#[cfg(target_os = "linux")]
fn float_on_x11(title: &str) -> anyhow::Result<()> {
    use x11rb::{connection::Connection, protocol::xproto::*, wrapper::ConnectionExt as _};
    let (c, screen) = x11rb::connect(None)?;
    let root = c.setup().roots[screen].root;
    let id = crate::assist::overlay_window(&c, root, title)?;
    let atom = |name: &[u8]| -> anyhow::Result<_> { Ok(c.intern_atom(false, name)?.reply()?.atom) };
    let state = atom(b"_NET_WM_STATE")?;
    let above = atom(b"_NET_WM_STATE_ABOVE")?;
    let desktop = atom(b"_NET_WM_DESKTOP")?;
    if c.get_window_attributes(id)?.reply()?.map_state == MapState::UNMAPPED
        || !c
            .get_window_attributes(root)?
            .reply()?
            .all_event_masks
            .contains(EventMask::SUBSTRUCTURE_REDIRECT)
    {
        c.change_property32(PropMode::APPEND, id, state, AtomEnum::ATOM, &[above])?
            .check()?;
        c.change_property32(
            PropMode::REPLACE,
            id,
            desktop,
            AtomEnum::CARDINAL,
            &[u32::MAX],
        )?
        .check()?;
    }
    for (property, data) in [
        (state, [1, above, 0, 1, 0]),
        (desktop, [u32::MAX, 1, 0, 0, 0]),
    ] {
        c.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            ClientMessageEvent::new(32, id, property, data),
        )?
        .check()?;
    }
    Ok(())
}

impl Bar {
    fn paused(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| p.paused)
    }

    fn cancel(&mut self) {
        self.guard.close();
        self.guard = Arc::default();
        self.pending = None;
        self.task = None;
        self.image = None;
    }

    pub(super) fn render(&self, tab: u64, cx: &mut Context<MageView>) -> AnyElement {
        if let Some(editor) = &self.editor {
            return editor.render(cx);
        }
        let ui = labels();
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .cursor_pointer()
                .text_color(theme::text())
                .hover(|d| d.underline())
                .child(label)
        };
        let state = match &self.profile {
            Some(p) if p.recording == "recording" => ui.recording,
            _ if self.changing => ui.updating,
            Some(p) if p.paused => ui.paused,
            _ if self.pending.is_some() => ui.reviewing,
            _ if self.task.is_some() => crate::assist::activity_labels().working,
            None => ui.checking,
            _ => ui.ready,
        };
        let mut tools = div().flex().flex_wrap().gap(px(16.));
        if self.paused() {
            tools = tools.child(
                button("assist-resume", ui.resume)
                    .on_click(cx.listener(|this, _, _, cx| this.change_pause(false, cx))),
            );
        } else {
            tools = tools.child(
                button("assist-pause", ui.pause)
                    .on_click(cx.listener(|this, _, _, cx| this.change_pause(true, cx))),
            );
        }
        if self.task.is_none() {
            tools = tools.child(button("assist-workflows", ui.workflows).on_click(
                cx.listener(|this, _, window, cx| editor::Editor::launch(this, window, cx)),
            ));
            for (id, name, action) in [
                ("assist-setup", ui.setup, Local::Setup),
                ("assist-suggest", ui.suggest, Local::Suggest),
                ("assist-preview", ui.preview, Local::Preview),
            ] {
                tools = tools
                    .child(button(id, name).on_click(
                        cx.listener(move |this, _, _, cx| this.local_assist(action, cx)),
                    ));
            }
        }
        let mut panel = div()
            .key_context("AssistBar")
            .on_action(
                cx.listener(|this, _: &Interrupt, window, cx| this.toggle_assist(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleAssist, window, cx| this.toggle_assist(window, cx)),
            )
            .on_action(cx.listener(|this, _: &PauseAssist, _, cx| this.change_pause(true, cx)))
            .on_action(cx.listener(|this, _: &ResumeAssist, _, cx| this.change_pause(false, cx)))
            .on_action(
                cx.listener(|this, _: &PreviewAssist, _, cx| this.local_assist(Local::Preview, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SuggestAssist, _, cx| this.local_assist(Local::Suggest, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SetupAssist, _, cx| this.local_assist(Local::Setup, cx)),
            )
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
                    .child(format!("{} {tab} · {state}", ui.title))
                    .child(tools)
                    .child(button("assist-stop", ui.stop).on_click(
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
            let deny = button("assist-deny", ui.deny)
                .on_click(cx.listener(|this, _, _, cx| this.answer_assist(false, cx)));
            let allow =
                button("assist-allow-once", ui.allow_once).on_click(cx.listener(
                    |this, _, window, cx| this.answer_assist(window.is_window_active(), cx),
                ));
            panel = panel
                .key_context("AssistReview")
                .on_action(cx.listener(|this, _: &ApproveAssist, window, cx| {
                    this.answer_assist(window.is_window_active(), cx)
                }))
                .child(output)
                .child(div().flex().gap(px(16.)).child(deny).child(allow));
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
                    .child(div().when(!self.paused() && self.task.is_none(), |d| {
                        d.child(button("assist-run", ui.run).on_click(
                            cx.listener(|this, _, window, cx| this.run_assist(window, cx)),
                        ))
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localized_target_preserves_identifiers_and_action_text() {
        let ui = locale::labels("de");
        let summary = "Display 2, window 84, PID 12: type Display 0, window 1";
        let handoff = " · Switch back to the target within 3s after approval.";
        assert_eq!(
            ui.target_text(format!("{summary}{handoff}"), true),
            format!(
                "{} 2, {} 84, PID 12: type Display 0, window 1 · {}",
                ui.display, ui.window, ui.after_approval
            )
        );
        assert_eq!(
            ui.target_text("Display 1: 800×600, window 5, PID 4.".into(), false),
            format!("{} 1: 800×600, {} 5, PID 4.", ui.display, ui.window)
        );
        assert_eq!(ui.target_text("Click Save".into(), true), "Click Save");
    }

    #[test]
    fn diagnostics_only_translate_exact_backend_messages() {
        let en = locale::labels("en");
        let ui = locale::labels("de");
        for (source, expected) in [
            (en.stopped, ui.stopped),
            (en.review_expired, ui.review_expired),
            ("Review declined.", ui.denied),
            (en.target_changed, ui.target_changed),
            (en.unknown_action, ui.unknown_action),
            (en.workflow_exists, ui.workflow_exists),
            (en.workflow_changed, ui.workflow_changed),
            (en.workflow_missing, ui.workflow_missing),
            (en.invalid_command, ui.invalid_command),
            (en.step_count, ui.step_count),
        ] {
            assert_eq!(ui.diagnostic(source.into()), expected);
        }
        let details = "Workflow not found. Path: test";
        assert_eq!(ui.diagnostic(details.into()), details);
    }

    #[test]
    fn suggestions_are_local_and_never_repeat_unknown_arguments() {
        assert!(suggestions("  list w").contains("list workflows"));
        assert!(!suggestions("type private").contains("private"));
        assert!(suggestions("").split(" · ").count() <= 8);
        assert!(crate::assist::preview_local("ask private").is_err());
        let result = crate::assist::preview_local("type private").unwrap();
        assert!(!result.contains("private"));
    }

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

use super::*;
use crate::assist::workflow::Draft;

pub(super) struct Editor {
    draft: Draft,
    names: Vec<String>,
    name: Entity<TextInput>,
    command: Entity<TextInput>,
    message: String,
    deleting: bool,
}

#[derive(Clone)]
enum Operation {
    Back,
    Open(String),
    Save,
    Delete,
    Insert(usize),
    Replace(usize),
    Remove(usize),
    Move(usize, usize),
    Run,
}

fn root() -> std::path::PathBuf {
    crate::config::data_dir().join("assist")
}

impl Editor {
    pub(super) fn launch(view: &mut MageView, window: &mut Window, cx: &mut Context<MageView>) {
        let Some(bar) = &mut view.assist else { return };
        if bar.task.is_some() || bar.changing {
            return;
        }
        match Draft::names(&root()) {
            Ok(names) => {
                let name = cx.new(|cx| TextInput::new(false, labels().workflow_name, cx));
                window.focus(&name.focus_handle(cx));
                bar.editor = Some(Self {
                    draft: Draft::default(),
                    names,
                    name,
                    command: cx.new(|cx| TextInput::new(false, labels().step_command, cx)),
                    message: String::new(),
                    deleting: false,
                });
            }
            Err(error) => bar.status = labels().diagnostic(error),
        }
        cx.notify();
    }

    fn apply(&mut self, op: Operation, cx: &mut Context<MageView>) -> Result<(), String> {
        let confirmed = std::mem::take(&mut self.deleting);
        self.message.clear();
        match op {
            Operation::Open(key) => {
                self.draft = if key.is_empty() {
                    Draft::default()
                } else {
                    Draft::open(&root(), &key)?
                };
                self.name.update(cx, |field, cx| field.set_text(key, cx));
            }
            Operation::Delete if !confirmed => {
                self.deleting = true;
                return Ok(());
            }
            Operation::Save | Operation::Delete => {
                let delete = matches!(op, Operation::Delete);
                self.draft
                    .save(&root(), self.name.read(cx).text(), delete)?;
                self.names = Draft::names(&root())?;
                let key = self.draft.key().unwrap_or_default();
                self.name.update(cx, |field, cx| field.set_text(key, cx));
                self.message = labels().ready.into();
                if !delete {
                    return Ok(());
                }
            }
            Operation::Insert(i) | Operation::Replace(i) => {
                self.draft.edit(
                    i,
                    Some(self.command.read(cx).text()),
                    matches!(op, Operation::Insert(_)),
                )?;
            }
            Operation::Remove(i) => return self.draft.edit(i, None, false),
            Operation::Move(i, j) => {
                self.draft.reorder(i, j);
                return Ok(());
            }
            Operation::Back | Operation::Run => unreachable!(),
        }
        self.command.update(cx, |field, cx| field.set_text("", cx));
        Ok(())
    }

    fn dispatch(
        view: &mut MageView,
        op: Operation,
        window: &mut Window,
        cx: &mut Context<MageView>,
    ) {
        let Some(bar) = &mut view.assist else { return };
        let Some(editor) = &mut bar.editor else {
            return;
        };
        cx.notify();
        match op {
            Operation::Run => match editor.draft.run_command() {
                Ok(text) if editor.draft.key() == Some(editor.name.read(cx).text().trim()) => {
                    bar.input.update(cx, |field, cx| field.set_text(text, cx));
                }
                _ => {
                    editor.message = labels().save.into();
                    return;
                }
            },
            Operation::Back => {}
            _ => {
                if let Err(error) = editor.apply(op, cx) {
                    editor.message = labels().diagnostic(error);
                }
                return;
            }
        }
        // Stage the exact command for preview, input binding and normal approval.
        bar.editor = None;
        window.focus(&bar.input.focus_handle(cx));
    }

    pub(super) fn render(&self, cx: &mut Context<MageView>) -> AnyElement {
        use Operation::*;
        let l = labels();
        let button = |id: &'static str, index: usize, title: String, op: Operation| {
            div()
                .id((id, index))
                .cursor_pointer()
                .hover(|d| d.underline())
                .child(title)
                .on_click(cx.listener(move |view, _, window, cx| {
                    Self::dispatch(view, op.clone(), window, cx)
                }))
        };
        let row = || div().flex().gap(px(12.)).items_center();
        let rows = self.draft.rows();
        let mut library =
            row()
                .flex_wrap()
                .child(button("new", 0, l.new_workflow.into(), Open(String::new())));
        for (i, key) in self.names.iter().enumerate() {
            library = library.child(button("open", i, key.clone(), Open(key.clone())));
        }
        let mut steps = div().flex().flex_col().gap(px(6.));
        for (i, label) in rows.iter().enumerate() {
            steps = steps.child(
                row()
                    .child(div().flex_1().child(l.workflow_row(label)))
                    .child(button("insert", i, "+".into(), Insert(i)))
                    .when(i > 0, |d| {
                        d.child(button("up", i, "↑".into(), Move(i, i - 1)))
                    })
                    .when(i + 1 < rows.len(), |d| {
                        d.child(button("down", i, "↓".into(), Move(i, i + 1)))
                    })
                    .child(button("replace", i, l.replace.into(), Replace(i)))
                    .child(button("remove", i, l.remove.into(), Remove(i))),
            );
        }
        div()
            .key_context("AssistBar")
            .on_action(
                cx.listener(|view, _: &Interrupt, window, cx| {
                    Self::dispatch(view, Back, window, cx)
                }),
            )
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .text_color(theme::text())
            .text_size(px(13.))
            .child(
                row()
                    .child(l.workflows)
                    .child(button("back", 0, l.back.into(), Back))
                    .child(self.message.clone()),
            )
            .child(
                div()
                    .id("library")
                    .max_h(px(54.))
                    .overflow_y_scroll()
                    .child(library),
            )
            .child(
                row()
                    .child(div().flex_1().min_w_0().child(self.name.clone()))
                    .child(button("save", 0, l.save.into(), Save))
                    .when(self.draft.key().is_some(), |d| {
                        d.child(button("run", 0, format!("{} →", l.run), Run))
                            .child(button(
                                "delete",
                                0,
                                if self.deleting {
                                    l.confirm_delete
                                } else {
                                    l.delete
                                }
                                .into(),
                                Delete,
                            ))
                    }),
            )
            .child(
                row()
                    .child(div().flex_1().min_w_0().child(self.command.clone()))
                    .child(button("append", 0, l.add_step.into(), Insert(rows.len()))),
            )
            .child(
                div()
                    .id("steps")
                    .max_h(px(150.))
                    .overflow_y_scroll()
                    .child(steps),
            )
            .into_any_element()
    }
}

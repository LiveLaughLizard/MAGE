//! The terminal pane: a real shell in the window (ctrl-`), drawn from an
//! `alacritty_terminal` grid. It starts in the project directory; keys go to the shell
//! while it has focus, except mage's ctrl-x chords and the pane's own: ctrl-shift-c and
//! ctrl-shift-v copy and paste, and ctrl-(shift-)up/down resize it. The mouse selects
//! text, and drags the divider on the pane's inner edge to resize. The ⋯ button at its
//! top right docks it to the top, bottom, left or right of the window.

use super::theme;
use crate::state::TerminalDock;
use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use gpui::{
    AnchoredPositionMode, App, Bounds, Context, Corner, CursorStyle, DispatchPhase, EventEmitter,
    FocusHandle, Focusable, FontWeight, HighlightStyle, Hsla, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render,
    ScrollWheelEvent, SharedString, Styled, StyledText, Window, anchored, canvas, deferred, div,
    prelude::*, px,
};
use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// A line's color runs: byte ranges and their styles.
type Runs = Vec<(std::ops::Range<usize>, HighlightStyle)>;

/// The pane's height until it's resized, and its width when docked left or right.
const DEFAULT_HEIGHT: f32 = 280.;
const DEFAULT_WIDTH: f32 = 560.;
const LINE: f32 = 18.;
const PAD: f32 = 10.;
const TAB_HEIGHT: f32 = 26.;
/// The grab area along the inner edge for dragging the pane bigger or smaller.
const DIVIDER: f32 = 6.;
/// The height of the ⋯ button that opens the dock menu.
const BUTTON: f32 = 18.;
/// How much ctrl-up/down (one line) and ctrl-shift-up/down resize the pane.
const SMALL_STEP: f32 = LINE;
const BIG_STEP: f32 = 8. * LINE;
/// The pane never gets shorter than four lines...
const MIN_HEIGHT: f32 = 4. * LINE + 2. * PAD + TAB_HEIGHT;
/// ...or so tall that it leaves less than this for the conversation and the prompt.
const KEEP_ABOVE: f32 = 200.;

/// Docked left or right, it's never narrower than this...
const MIN_WIDTH: f32 = 240.;
/// ...or so wide that it leaves less than this for the conversation.
const KEEP_BESIDE: f32 = 480.;

/// The height the pane may have in a window `viewport` tall.
fn clamp_height(height: f32, viewport: f32) -> f32 {
    height.clamp(MIN_HEIGHT, (viewport - KEEP_ABOVE).max(MIN_HEIGHT))
}

/// The width the pane may have beside the conversation, in a window `viewport` wide.
fn clamp_width(width: f32, viewport: f32) -> f32 {
    width.clamp(MIN_WIDTH, (viewport - KEEP_BESIDE).max(MIN_WIDTH))
}

/// Changes to the shared pane requested by the active shell.
pub enum TerminalEvent {
    Docked,
    Select(usize),
    Close,
}

#[derive(Clone)]
struct Listener(tokio::sync::mpsc::UnboundedSender<TermEvent>);

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let _ = self.0.send(event);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct TerminalPane {
    active: usize,
    count: usize,
    tab_scroll: gpui::ScrollHandle,
    term: Arc<FairMutex<Term<Listener>>>,
    /// `None` until the first layout (so the shell starts at its real size), or when
    /// it couldn't start (`failed` says why).
    pty: Option<EventLoopSender>,
    failed: Option<String>,
    /// What starting the shell needs, until it starts.
    pending: Option<(
        std::path::PathBuf,
        Listener,
        tokio::sync::mpsc::UnboundedReceiver<TermEvent>,
    )>,
    focus: FocusHandle,
    size: Size,
    pub title: String,
    pub exited: bool,
    /// Which side of the window it's on (kept between runs).
    pub dock: TerminalDock,
    /// Whether the dock menu is open.
    menu: bool,
    /// The pane's height docked top or bottom, and its width docked left or right, in
    /// logical pixels (kept between runs).
    height: f32,
    width: f32,
    /// The window's size at the last render, to keep the pane inside it.
    viewport: gpui::Size<f32>,
    /// A cell's width at the last render, and where and how big the pane was drawn: for
    /// turning mouse positions into cells, and for fitting the grid to its height beside
    /// the conversation.
    cell_width: f32,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Dragging the divider: the mouse's position and the pane's size when it began.
    resizing: Option<(gpui::Point<Pixels>, f32)>,
    /// The left button is down after a press in the text: moving extends the selection.
    selecting: bool,
}

impl TerminalPane {
    pub fn new(cwd: &std::path::Path, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let listener = Listener(tx);
        let state = crate::state::State::load();
        let size = Size {
            cols: 100,
            lines: 12,
        };
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &size,
            listener.clone(),
        )));
        Self {
            active: 0,
            count: 1,
            tab_scroll: gpui::ScrollHandle::new(),
            exited: false,
            term,
            pty: None,
            failed: None,
            pending: Some((cwd.to_owned(), listener, rx)),
            focus: cx.focus_handle(),
            size,
            title: String::new(),
            dock: state.terminal_dock.unwrap_or_default(),
            menu: false,
            height: state.terminal_height.unwrap_or(DEFAULT_HEIGHT),
            width: state.terminal_width.unwrap_or(DEFAULT_WIDTH),
            viewport: gpui::size(f32::MAX, f32::MAX),
            cell_width: 8.,
            bounds: Rc::default(),
            resizing: None,
            selecting: false,
        }
    }

    fn spawn(
        cwd: &std::path::Path,
        size: Size,
        cell_width: f32,
        term: Arc<FairMutex<Term<Listener>>>,
        listener: Listener,
        mut rx: tokio::sync::mpsc::UnboundedReceiver<TermEvent>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<EventLoopSender> {
        let options = tty::Options {
            working_directory: Some(cwd.to_owned()),
            env: [
                ("TERM".to_owned(), "xterm-256color".to_owned()),
                ("COLORTERM".to_owned(), "truecolor".to_owned()),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let pty = tty::new(&options, window_size(size, cell_width), 0)?;
        let event_loop = EventLoop::new(term, listener, pty, false, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();
        cx.spawn(async move |this, cx| {
            while let Some(event) = rx.recv().await {
                let gone = this
                    .update(cx, |pane, cx| {
                        match event {
                            TermEvent::Title(title) => pane.title = title,
                            TermEvent::ResetTitle => pane.title.clear(),
                            TermEvent::PtyWrite(text) => pane.write(text.into_bytes()),
                            TermEvent::ClipboardStore(_, text) => {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text))
                            }
                            TermEvent::ChildExit(_) | TermEvent::Exit => pane.exited = true,
                            _ => {}
                        }
                        cx.notify();
                    })
                    .is_err();
                if gone {
                    break;
                }
            }
        })
        .detach();
        Ok(sender)
    }

    fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if !bytes.is_empty()
            && let Some(pty) = &self.pty
        {
            let _ = pty.send(Msg::Input(bytes));
        }
    }

    /// Fits the grid to the space the pane has, starting the shell the first time.
    fn fit(&mut self, width: f32, height: f32, cell_width: f32, cx: &mut Context<Self>) {
        let size = Size {
            cols: (((width - 2. * PAD) / cell_width).floor() as usize).max(20),
            lines: (((height - 2. * PAD) / LINE).floor() as usize).max(4),
        };
        if let Some((cwd, listener, rx)) = self.pending.take() {
            self.size = size;
            self.term.lock().resize(size);
            match Self::spawn(&cwd, size, cell_width, self.term.clone(), listener, rx, cx) {
                Ok(pty) => self.pty = Some(pty),
                Err(error) => {
                    self.failed = Some(format!("{error:#}"));
                    self.exited = true;
                }
            }
            return;
        }
        if size != self.size {
            self.size = size;
            self.term.lock().resize(size);
            if let Some(pty) = &self.pty {
                let _ = pty.send(Msg::Resize(window_size(size, cell_width)));
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if let Some(command) = pane_key(&event.keystroke) {
            match command {
                PaneKey::Copy => self.copy(cx),
                PaneKey::Paste => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        self.paste(&text);
                    }
                }
                PaneKey::Resize(by) => self.resize_by(by),
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let app_cursor = self.term.lock().mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = key_bytes(&event.keystroke, app_cursor) {
            // Typing brings the view back to the bottom, and ends the selection.
            let mut term = self.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
            drop(term);
            self.write(bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Puts the selected text on the clipboard (nothing selected: nothing happens).
    fn copy(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    fn selected_text(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// Types `text` into the shell, marked as a paste when the program asked for that
    /// (so a shell doesn't run pasted lines as they arrive).
    fn paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.term.lock().scroll_display(Scroll::Bottom);
        self.write(paste_bytes(text, bracketed));
    }

    /// Makes the pane bigger (positive) or smaller, within the window, and remembers it:
    /// taller docked top or bottom, wider docked left or right.
    fn resize_by(&mut self, by: f32) {
        self.set_extent(self.extent() + by);
        self.remember_size();
    }

    /// The size that resizing changes: the height, or the width beside the conversation.
    fn extent(&self) -> f32 {
        if self.dock.beside() {
            self.width
        } else {
            self.height
        }
    }

    fn set_extent(&mut self, extent: f32) {
        if self.dock.beside() {
            self.width = clamp_width(extent, self.viewport.width);
        } else {
            self.height = clamp_height(extent, self.viewport.height);
        }
    }

    fn remember_size(&self) {
        let (dock, extent) = (self.dock, self.extent());
        crate::state::State::update(|s| {
            if dock.beside() {
                s.terminal_width = Some(extent);
            } else {
                s.terminal_height = Some(extent);
            }
        });
    }

    pub fn copy_layout(&mut self, previous: &Self) {
        self.dock = previous.dock;
        self.width = previous.width;
        self.height = previous.height;
    }

    pub fn activate(&mut self, active: usize, count: usize) {
        self.menu = false;
        self.active = active;
        self.count = count;
        self.tab_scroll.scroll_to_item(active);
    }

    /// Docks the pane to another side of the window, and remembers it.
    fn set_dock(&mut self, dock: TerminalDock, cx: &mut Context<Self>) {
        self.menu = false;
        if self.dock != dock {
            self.dock = dock;
            crate::state::State::update(|s| s.terminal_dock = Some(dock));
            cx.emit(TerminalEvent::Docked);
        }
        cx.notify();
    }

    /// The cell under a point in the window, and which half of it.
    fn cell_at(&self, position: gpui::Point<Pixels>) -> (Point, Side) {
        let origin = self.bounds.get().origin;
        let x = f32::from(position.x - origin.x) - PAD;
        let y = f32::from(position.y - origin.y) - PAD - TAB_HEIGHT;
        let column = (x / self.cell_width).max(0.);
        let side = if column.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        let column = (column as usize).min(self.size.cols.saturating_sub(1));
        let line = ((y / LINE).max(0.) as usize).min(self.size.lines.saturating_sub(1));
        let offset = self.term.lock().grid().display_offset();
        (
            viewport_to_point(offset, Point::new(line, Column(column))),
            side,
        )
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        match event.button {
            MouseButton::Left => {
                let (point, side) = self.cell_at(event.position);
                let mut term = self.term.lock();
                match (
                    &mut term.selection,
                    event.click_count,
                    event.modifiers.shift,
                ) {
                    // Shift-click extends what's selected.
                    (Some(selection), 1, true) => selection.update(point, side),
                    _ => {
                        let kind = match event.click_count {
                            1 => SelectionType::Simple,
                            2 => SelectionType::Semantic,
                            _ => SelectionType::Lines,
                        };
                        term.selection = Some(Selection::new(kind, point, side));
                    }
                }
                self.selecting = true;
            }
            // As in other terminals on X11 and Wayland, the middle button pastes what was
            // last selected anywhere.
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            MouseButton::Middle => {
                if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
                    self.paste(&text);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// The mouse moved anywhere in the window: a divider drag or a selection follows it.
    fn on_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some((start, extent)) = self.resizing {
            // Toward the conversation is bigger: the divider is the pane's inner edge.
            let at = event.position;
            let by = match self.dock {
                TerminalDock::Bottom => start.y - at.y,
                TerminalDock::Top => at.y - start.y,
                TerminalDock::Left => at.x - start.x,
                TerminalDock::Right => start.x - at.x,
            };
            self.set_extent(extent + f32::from(by));
            cx.notify();
        } else if self.selecting {
            let (point, side) = self.cell_at(event.position);
            if let Some(selection) = &mut self.term.lock().selection {
                selection.update(point, side);
            }
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        if self.resizing.take().is_some() {
            self.remember_size();
        }
        if std::mem::take(&mut self.selecting) {
            // Selecting also fills the middle-click clipboard, as other apps there do.
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            if let Some(text) = self.selected_text() {
                cx.write_to_primary(gpui::ClipboardItem::new_string(text));
            }
        }
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let lines = (event.delta.pixel_delta(px(LINE)).y / px(LINE)).round() as i32;
        if lines != 0 {
            self.term.lock().scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    /// The visible lines, each as text with its color runs.
    fn lines(&self) -> Vec<(SharedString, Runs)> {
        let term = self.term.lock();
        let content = term.renderable_content();
        let show_cursor =
            content.mode.contains(TermMode::SHOW_CURSOR) && content.display_offset == 0;
        let cursor = content.cursor.point;
        let colors = content.colors;
        let mut lines: Vec<(String, Runs)> = vec![(String::new(), Vec::new()); self.size.lines];
        for indexed in content.display_iter {
            let row = (indexed.point.line.0 + content.display_offset as i32) as usize;
            let Some((text, runs)) = lines.get_mut(row) else {
                continue;
            };
            let cell = &indexed.cell;
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let (mut fg, mut bg) = (cell.fg, cell.bg);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let mut fg = color(fg, colors, true);
            let mut bg =
                (bg != Color::Named(NamedColor::Background)).then(|| color(bg, colors, false));
            if cell.flags.contains(Flags::DIM) {
                fg.a *= 0.6;
            }
            if content
                .selection
                .is_some_and(|selection| selection.contains(indexed.point))
            {
                bg = Some(theme::selection());
            }
            let at_cursor = show_cursor && indexed.point == cursor;
            if at_cursor {
                bg = Some(theme::primary());
                fg = theme::bg();
            }
            let start = text.len();
            text.push(if cell.c == '\0' { ' ' } else { cell.c });
            let style = HighlightStyle {
                color: Some(fg),
                background_color: bg,
                font_weight: cell.flags.contains(Flags::BOLD).then_some(FontWeight::BOLD),
                ..Default::default()
            };
            match runs.last_mut() {
                Some((range, last)) if *last == style && range.end == start => {
                    range.end = text.len()
                }
                _ => runs.push((start..text.len(), style)),
            }
        }
        lines
            .into_iter()
            .map(|(text, runs)| (SharedString::from(text), runs))
            .collect()
    }
}

impl Drop for TerminalPane {
    fn drop(&mut self) {
        if let Some(pty) = &self.pty {
            let _ = pty.send(Msg::Shutdown);
        }
    }
}

fn window_size(size: Size, cell_width: f32) -> WindowSize {
    WindowSize {
        num_lines: size.lines as u16,
        num_cols: size.cols as u16,
        cell_width: cell_width as u16,
        cell_height: LINE as u16,
    }
}

/// A key the pane handles itself rather than send to the shell.
#[derive(Debug, PartialEq)]
enum PaneKey {
    Copy,
    Paste,
    /// Taller (positive) or shorter, in pixels.
    Resize(f32),
}

/// The pane's own keys. ctrl-c and ctrl-v stay the shell's (interrupt, and quoted
/// insert), so copy and paste take shift, as in other Linux terminals; on macOS cmd-c
/// and cmd-v work too.
fn pane_key(keystroke: &gpui::Keystroke) -> Option<PaneKey> {
    let m = &keystroke.modifiers;
    let key = keystroke.key.to_ascii_lowercase();
    match key.as_str() {
        "c" if (m.control && m.shift && !m.alt) || (m.platform && !m.shift) => Some(PaneKey::Copy),
        "v" if (m.control && m.shift && !m.alt) || (m.platform && !m.shift) => Some(PaneKey::Paste),
        "insert" if m.shift && !m.control => Some(PaneKey::Paste),
        "up" | "down" if m.control && !m.alt && !m.platform => {
            let step = if m.shift { BIG_STEP } else { SMALL_STEP };
            Some(PaneKey::Resize(if key == "up" { step } else { -step }))
        }
        _ => None,
    }
}

/// What pasting `text` sends: line breaks as the enter key, and wrapped in the
/// bracketed-paste markers when the program asked for them (with any markers inside
/// the text taken out, so it can't end the paste early).
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let text = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

/// What a key sends to the shell (`None`: not the shell's to take).
fn key_bytes(keystroke: &gpui::Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let m = &keystroke.modifiers;
    let arrow = |c: char| -> Vec<u8> {
        let lead = if app_cursor { 'O' } else { '[' };
        format!("\x1b{lead}{c}").into_bytes()
    };
    let named: Option<Vec<u8>> = match keystroke.key.as_str() {
        "enter" => Some(b"\r".to_vec()),
        "backspace" => Some(if m.control {
            b"\x08".to_vec()
        } else {
            b"\x7f".to_vec()
        }),
        "tab" if m.shift => Some(b"\x1b[Z".to_vec()),
        "tab" => Some(b"\t".to_vec()),
        "escape" => Some(b"\x1b".to_vec()),
        "up" => Some(arrow('A')),
        "down" => Some(arrow('B')),
        "right" => Some(arrow('C')),
        "left" => Some(arrow('D')),
        "home" => Some(b"\x1b[H".to_vec()),
        "end" => Some(b"\x1b[F".to_vec()),
        "pageup" => Some(b"\x1b[5~".to_vec()),
        "pagedown" => Some(b"\x1b[6~".to_vec()),
        "delete" => Some(b"\x1b[3~".to_vec()),
        "insert" => Some(b"\x1b[2~".to_vec()),
        "space" if m.control => Some(vec![0]),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    if m.platform || m.function {
        return None;
    }
    // ctrl-a … ctrl-z and the few punctuation controls.
    if m.control {
        let key = keystroke.key.as_str();
        let mut chars = key.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        let byte = match c.to_ascii_lowercase() {
            c @ 'a'..='z' => c as u8 - b'a' + 1,
            '[' => 0x1b,
            '\\' => 0x1c,
            ']' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '-' => 0x1f,
            _ => return None,
        };
        return Some(if m.alt { vec![0x1b, byte] } else { vec![byte] });
    }
    let text = keystroke.key_char.clone().or_else(|| {
        (keystroke.key.chars().count() == 1).then(|| {
            if m.shift {
                keystroke.key.to_uppercase()
            } else {
                keystroke.key.clone()
            }
        })
    })?;
    let mut bytes = Vec::new();
    if m.alt {
        bytes.push(0x1b);
    }
    bytes.extend(text.into_bytes());
    Some(bytes)
}

/// A cell color from the terminal's palette (what programs set), else mage's.
fn color(color: Color, colors: &alacritty_terminal::term::color::Colors, fg: bool) -> Hsla {
    let rgb = |c: Rgb| -> Hsla {
        gpui::rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32).into()
    };
    match color {
        Color::Spec(c) => rgb(c),
        Color::Named(NamedColor::Foreground | NamedColor::BrightForeground) => theme::text(),
        Color::Named(NamedColor::DimForeground) => theme::muted(),
        Color::Named(NamedColor::Background) => theme::bg(),
        Color::Named(name) => colors[name as usize]
            .map(rgb)
            .unwrap_or_else(|| indexed(name as usize, fg)),
        Color::Indexed(i) => colors[i as usize]
            .map(rgb)
            .unwrap_or_else(|| indexed(i as usize, fg)),
    }
}

/// The standard 256-color palette.
fn indexed(i: usize, fg: bool) -> Hsla {
    const ANSI: [u32; 16] = [
        0x2B243D, 0xFF6B6B, 0x3DDC84, 0xFFB74D, 0x9ED3FF, 0xC4A9FF, 0x7FE3E0, 0xD7CCF4, 0x6E6789,
        0xFF8E8E, 0x6BF0A6, 0xFFCF8E, 0xBFE3FF, 0xDCCBFF, 0xA6F2EF, 0xFFFFFF,
    ];
    let hex = match i {
        0..=15 => ANSI[i],
        16..=231 => {
            let n = i - 16;
            let level = |v: usize| if v == 0 { 0 } else { 55 + v as u32 * 40 };
            (level(n / 36) << 16) | (level((n / 6) % 6) << 8) | level(n % 6)
        }
        232..=255 => {
            let v = 8 + (i as u32 - 232) * 10;
            (v << 16) | (v << 8) | v
        }
        _ => return if fg { theme::text() } else { theme::bg() },
    };
    gpui::rgb(hex).into()
}

impl Focusable for TerminalPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = gpui::font(theme::font());
        let font_size = px(13.);
        // A run of glyphs as laid out, which a single glyph's advance can underestimate.
        let sample: SharedString = "m".repeat(100).into();
        let run = gpui::TextRun {
            len: sample.len(),
            font,
            color: theme::text(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let cell_width = f32::from(
            window
                .text_system()
                .shape_line(sample, font_size, &[run], None)
                .width,
        ) / 100.;
        let cell_width = if cell_width > 1. { cell_width } else { 8. };
        self.cell_width = cell_width;
        // A smaller window can leave the pane too big: it shrinks with it.
        let viewport = window.viewport_size();
        self.viewport = gpui::size(f32::from(viewport.width), f32::from(viewport.height));
        self.set_extent(self.extent());
        // Top or bottom, it's as wide as the window; beside the conversation, as tall as
        // it was last drawn (the window's height less the title bar, before the first).
        let (width, height) = if self.dock.beside() {
            let drawn = f32::from(self.bounds.get().size.height);
            let height = if drawn > 0. {
                drawn
            } else {
                self.viewport.height - 40.
            };
            (self.width, height)
        } else {
            (self.viewport.width, self.height)
        };
        self.fit(width, height - TAB_HEIGHT, cell_width, cx);
        let lines = self.lines();

        // Where the pane is drawn (for mouse positions), and the mouse anywhere in the
        // window while a drag that began here goes on.
        let (drawn, pane) = (self.bounds.clone(), cx.entity().downgrade());
        let tracker = canvas(
            move |bounds, window, _| {
                // Beside the conversation the grid's lines follow the drawn height, so a
                // change in it (the window resized) needs another layout.
                if drawn.replace(bounds).size.height != bounds.size.height {
                    window.refresh();
                }
            },
            move |_, _, window, _| {
                let moved = pane.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moved.update(cx, |pane, cx| pane.on_mouse_move(event, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = pane.update(cx, |pane, cx| pane.on_mouse_up(event, cx));
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        // The inner edge, toward the conversation: drag it to make the pane bigger or
        // smaller.
        let dock = self.dock;
        let divider = div()
            .id("terminal-divider")
            .absolute()
            .map(|d| match dock {
                TerminalDock::Bottom => d.top_0().left_0().right_0().h(px(DIVIDER)),
                TerminalDock::Top => d.bottom_0().left_0().right_0().h(px(DIVIDER)),
                TerminalDock::Left => d.right_0().top_0().bottom_0().w(px(DIVIDER)),
                TerminalDock::Right => d.left_0().top_0().bottom_0().w(px(DIVIDER)),
            })
            .cursor(if dock.beside() {
                CursorStyle::ResizeLeftRight
            } else {
                CursorStyle::ResizeUpDown
            })
            .hover(|d| d.bg(theme::border()))
            .when(self.resizing.is_some(), |d| d.bg(theme::primary()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    // Not the start of a selection in the text below.
                    cx.stop_propagation();
                    this.resizing = Some((event.position, this.extent()));
                    cx.notify();
                }),
            );
        let options = self.render_options(cx);

        let mut body = div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.on_key(event, cx)))
            .on_scroll_wheel(
                cx.listener(|this, event: &ScrollWheelEvent, _, cx| this.on_scroll(event, cx)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, window, cx| this.on_mouse_down(event, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event, window, cx| this.on_mouse_down(event, window, cx)),
            )
            .cursor(CursorStyle::IBeam)
            .relative()
            .map(|d| {
                if dock.beside() {
                    d.w(px(self.width)).h_full()
                } else {
                    d.h(px(self.height)).w_full()
                }
            })
            .flex_none()
            .p(px(PAD))
            .pt(px(PAD + TAB_HEIGHT))
            .overflow_hidden()
            .bg(theme::bg())
            .map(|d| match dock {
                TerminalDock::Bottom => d.border_t_1(),
                TerminalDock::Top => d.border_b_1(),
                TerminalDock::Left => d.border_r_1(),
                TerminalDock::Right => d.border_l_1(),
            })
            .border_color(if self.focus.is_focused(window) {
                theme::primary()
            } else {
                theme::border()
            })
            .font_family(theme::font())
            .text_size(font_size)
            .line_height(px(LINE))
            .text_color(theme::text());
        for (text, runs) in lines {
            body = body.child(
                div()
                    .h(px(LINE))
                    .whitespace_nowrap()
                    .child(StyledText::new(text).with_highlights(runs)),
            );
        }
        if let Some(error) = &self.failed {
            body = body.child(
                div()
                    .text_color(theme::error())
                    .child(format!("Couldn't start a shell: {error}")),
            );
        } else if self.exited {
            body = body.child(
                div()
                    .text_color(theme::muted())
                    .child("The shell exited. Press ctrl-shift-t for a new tab."),
            );
        }
        let tabs = div()
            .id("terminal-tabs")
            .absolute()
            .top(px(DIVIDER + 2.))
            .left(px(PAD))
            .right(px(DIVIDER + 8. + BUTTON))
            .h(px(BUTTON))
            .flex()
            .items_center()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children((0..self.count).map(|index| {
                let selected = index == self.active;
                div()
                    .id(("terminal-tab", index))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .rounded_sm()
                    .text_color(theme::muted())
                    .when(selected, |d| {
                        d.bg(theme::border()).text_color(theme::primary())
                    })
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::border()))
                    .child(format!("Shell {}", index + 1))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(TerminalEvent::Select(index))))
                    .when(selected, |d| {
                        d.child(
                            div()
                                .id("close-terminal-tab")
                                .px_1()
                                .child("×")
                                .hover(|d| d.text_color(theme::error()))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(TerminalEvent::Close);
                                })),
                        )
                    })
            }));
        body.child(tabs)
            .child(tracker)
            .child(divider)
            .child(options)
    }
}

impl EventEmitter<TerminalEvent> for TerminalPane {}

impl TerminalPane {
    /// The ⋯ button at the pane's top right, and the menu it opens for docking the pane
    /// to a side of the window.
    fn render_options(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = div()
            .id("terminal-options")
            .h(px(BUTTON))
            .flex()
            .items_center()
            .px(px(6.))
            .rounded_sm()
            .bg(theme::bg())
            .text_color(theme::muted())
            .cursor_pointer()
            .hover(|d| d.text_color(theme::text()).bg(theme::border()))
            .when(self.menu, |d| {
                d.text_color(theme::text()).bg(theme::border())
            })
            .child("⋯")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = !this.menu;
                cx.notify();
            }));
        // Just below the button's right end, where the pane was last drawn.
        let pane = self.bounds.get();
        let below = gpui::point(
            pane.right() - px(DIVIDER + 6.),
            pane.top() + px(DIVIDER + 2. + BUTTON),
        );
        let menu = self.menu.then(|| {
            let current = self.dock;
            let items = TerminalDock::ALL.into_iter().map(|dock| {
                div()
                    .id(dock.label())
                    .flex()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(3.))
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::border()))
                    .child(
                        div()
                            .w(px(10.))
                            .text_color(theme::primary())
                            .child(if dock == current { "✓" } else { "" }),
                    )
                    .child(dock.label())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.set_dock(dock, cx)))
            });
            deferred(
                anchored()
                    .position_mode(AnchoredPositionMode::Window)
                    .position(below)
                    .anchor(Corner::TopRight)
                    .snap_to_window()
                    .child(
                        div()
                            .id("terminal-dock-menu")
                            .occlude()
                            .mt(px(4.))
                            .p(px(4.))
                            .min_w(px(130.))
                            .flex()
                            .flex_col()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::bg())
                            .shadow_lg()
                            .font_family(theme::font())
                            .text_size(px(13.))
                            .text_color(theme::text())
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(3.))
                                    .text_color(theme::muted())
                                    .child("Dock terminal"),
                            )
                            .children(items)
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.menu = false;
                                cx.notify();
                            })),
                    ),
            )
            .with_priority(1)
        });
        div()
            .absolute()
            .top(px(DIVIDER + 2.))
            .right(px(DIVIDER + 6.))
            .child(button)
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Keystroke;

    fn keys(text: &str, app_cursor: bool) -> Vec<u8> {
        key_bytes(&Keystroke::parse(text).unwrap(), app_cursor).unwrap_or_default()
    }

    #[test]
    fn keys_become_what_a_terminal_sends() {
        assert_eq!(keys("ctrl-c", false), [3]);
        assert_eq!(keys("ctrl-d", false), [4]);
        assert_eq!(keys("enter", false), b"\r");
        assert_eq!(keys("backspace", false), [0x7f]);
        assert_eq!(keys("up", false), b"\x1b[A");
        assert_eq!(
            keys("up", true),
            b"\x1bOA",
            "application cursor mode (vim, less)"
        );
        assert_eq!(keys("shift-tab", false), b"\x1b[Z");
        assert_eq!(keys("alt-b", false), b"\x1bb");
        assert_eq!(keys("a", false), b"a");
        assert_eq!(keys("shift-a", false), b"A");
        assert_eq!(keys("ctrl-[", false), [0x1b]);
    }

    fn pane(text: &str) -> Option<PaneKey> {
        pane_key(&Keystroke::parse(text).unwrap())
    }

    #[test]
    fn the_pane_keeps_copy_paste_and_resize_keys_for_itself() {
        assert_eq!(pane("ctrl-shift-c"), Some(PaneKey::Copy));
        assert_eq!(pane("ctrl-shift-v"), Some(PaneKey::Paste));
        assert_eq!(pane("shift-insert"), Some(PaneKey::Paste));
        assert_eq!(pane("cmd-c"), Some(PaneKey::Copy));
        assert_eq!(pane("ctrl-up"), Some(PaneKey::Resize(SMALL_STEP)));
        assert_eq!(pane("ctrl-down"), Some(PaneKey::Resize(-SMALL_STEP)));
        assert_eq!(pane("ctrl-shift-up"), Some(PaneKey::Resize(BIG_STEP)));
        assert_eq!(pane("ctrl-shift-down"), Some(PaneKey::Resize(-BIG_STEP)));
        // Still the shell's: interrupt, quoted insert, plain arrows.
        assert_eq!(pane("ctrl-c"), None);
        assert_eq!(pane("ctrl-v"), None);
        assert_eq!(pane("up"), None);
        assert_eq!(pane("shift-up"), None);
    }

    #[test]
    fn pastes_send_line_breaks_as_enter_and_bracket_when_asked() {
        assert_eq!(paste_bytes("ls\npwd\r\n", false), b"ls\rpwd\r");
        assert_eq!(paste_bytes("ls\n", true), b"\x1b[200~ls\r\x1b[201~");
        // A pasted end marker can't end the paste early and run the rest.
        assert_eq!(
            paste_bytes("a\x1b[201~rm -rf x\n", true),
            b"\x1b[200~arm -rf x\r\x1b[201~"
        );
    }

    #[test]
    fn beside_the_conversation_it_keeps_room_for_it() {
        assert_eq!(clamp_width(10., 1200.), MIN_WIDTH);
        assert_eq!(clamp_width(5000., 1200.), 1200. - KEEP_BESIDE);
        assert_eq!(clamp_width(500., 1200.), 500.);
        assert_eq!(clamp_width(500., 300.), MIN_WIDTH);
    }

    #[test]
    fn the_pane_stays_between_four_lines_and_leaving_room_above() {
        assert_eq!(clamp_height(10., 1000.), MIN_HEIGHT);
        assert_eq!(clamp_height(5000., 1000.), 1000. - KEEP_ABOVE);
        assert_eq!(clamp_height(300., 1000.), 300.);
        // A window too small for both: the four lines win.
        assert_eq!(clamp_height(300., 150.), MIN_HEIGHT);
    }
}

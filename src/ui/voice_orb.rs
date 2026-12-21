//! The voice visualizer: a glowing ring that moves with the sound while MAGE listens
//! to you (the theme's primary colour) or speaks (its secondary colour). It pops out in
//! the bottom-right corner while the voice is in use, and expands to fill the window.

use gpui::{
    Bounds, Context, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels,
    Render, StatefulInteractiveElement, Styled, Window, canvas, div, point, px,
};
use std::time::{Duration, Instant};

use super::theme;
use crate::local_voice::audio::{self, Activity};

/// The popout's size.
const SMALL: f32 = 168.;
/// How long it stays after the voice goes quiet.
const LINGER: Duration = Duration::from_millis(1500);

pub struct VoiceOrb {
    /// Filling the window.
    pub expanded: bool,
    /// Closed by the user until the voice is next used.
    dismissed: bool,
    level: f32,
    activity: Activity,
    last_active: Option<Instant>,
    phase: f32,
    pending: bool,
}

impl VoiceOrb {
    pub fn new() -> VoiceOrb {
        VoiceOrb {
            expanded: false,
            dismissed: false,
            level: 0.0,
            activity: Activity::Idle,
            last_active: None,
            phase: 0.0,
            pending: false,
        }
    }

    /// Whether it shows now.
    fn visible(&self) -> bool {
        self.expanded || (!self.dismissed && self.last_active.is_some_and(|t| t.elapsed() < LINGER))
    }

    /// Reads the voice's level and moves the ring on.
    fn tick(&mut self) {
        let (level, activity) = audio::now();
        if activity != Activity::Idle {
            if self.last_active.is_none_or(|t| t.elapsed() >= LINGER) {
                // A new spell of voice: show again even if it was closed.
                self.dismissed = false;
            }
            self.last_active = Some(Instant::now());
            self.activity = activity;
        }
        // Quick to rise, slow to fall, so it breathes rather than flickers.
        let target = if activity == Activity::Idle {
            0.0
        } else {
            level
        };
        let rate = if target > self.level { 0.5 } else { 0.12 };
        self.level += (target - self.level) * rate;
        self.phase = (self.phase + 0.045 + self.level * 0.09) % std::f32::consts::TAU;
    }

    fn color(&self) -> Hsla {
        match self.activity {
            Activity::Speaking => theme::secondary(),
            _ => theme::primary(),
        }
    }
}

/// The ring's radius at an angle: a circle that ripples with the sound.
fn ripple(angle: f32, phase: f32, level: f32, band: f32) -> f32 {
    let wave = (angle * 3.0 + phase * 1.7).sin() * 0.5
        + (angle * 5.0 - phase * 2.3 + band).sin() * 0.3
        + (angle * 9.0 + phase * 3.1).sin() * 0.2;
    1.0 + level * 0.42 * wave + level * 0.14
}

fn paint(bounds: Bounds<Pixels>, level: f32, phase: f32, color: Hsla, window: &mut Window) {
    let size = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
    let center = point(
        bounds.origin.x + bounds.size.width / 2.,
        bounds.origin.y + bounds.size.height / 2.,
    );
    let radius = size * 0.28;
    // A soft glow behind: rings of fading colour.
    // Many thin, faint layers blend into a smooth glow.
    for i in (1..=16).rev() {
        let spread = i as f32 * size * 0.005 * (0.7 + level * 1.5);
        let mut glow = PathBuilder::stroke(px(spread * 2.0));
        ring(&mut glow, center, radius, phase, level, 0.0);
        if let Ok(path) = glow.build() {
            window.paint_path(path, color.opacity(0.025 + level * 0.03));
        }
    }
    // Three bright rings, each rippling a little differently.
    // The inner two are tinted a little apart in hue, for a neon look.
    for (band, width, alpha, hue) in [
        (0.0, 2.5, 0.95, 0.0),
        (2.1, 1.5, 0.65, 0.07),
        (4.2, 1.0, 0.45, -0.07),
    ] {
        let mut line = PathBuilder::stroke(px(width));
        ring(&mut line, center, radius, phase, level, band);
        if let Ok(path) = line.build() {
            let tint = Hsla {
                h: (color.h + hue).rem_euclid(1.0),
                ..color
            };
            window.paint_path(path, tint.opacity(alpha));
        }
    }
    // A faint core that swells with the sound.
    let core = radius * (0.35 + level * 0.25);
    let mut fill = PathBuilder::fill();
    ring(&mut fill, center, core, phase * 0.5, 0.0, 0.0);
    if let Ok(path) = fill.build() {
        window.paint_path(path, color.opacity(0.12 + level * 0.18));
    }
}

fn ring(
    path: &mut PathBuilder,
    center: gpui::Point<Pixels>,
    radius: f32,
    phase: f32,
    level: f32,
    band: f32,
) {
    const STEPS: usize = 120;
    for i in 0..=STEPS {
        let angle = i as f32 / STEPS as f32 * std::f32::consts::TAU;
        let r = radius * ripple(angle, phase, level, band);
        let at = point(
            center.x + px(r * angle.cos()),
            center.y + px(r * angle.sin()),
        );
        if i == 0 {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
    path.close();
}

impl Render for VoiceOrb {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Smooth while the voice is in use; an idle check a few times a second otherwise.
        if !self.pending {
            self.pending = true;
            let quick = self.visible() || self.level > 0.01;
            let wait = Duration::from_millis(if quick { 33 } else { 250 });
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |orb, cx| {
                    orb.pending = false;
                    orb.tick();
                    cx.notify();
                });
            })
            .detach();
        }
        if !self.visible() {
            return div().into_any_element();
        }
        let (level, phase, color) = (self.level, self.phase, self.color());
        let label = match self.activity {
            Activity::Speaking => "Speaking",
            Activity::Waiting => "Waiting for wake word",
            Activity::Listening => "Listening",
            Activity::Idle => "",
        };
        let button = |id: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(theme::muted())
                .hover(|s| s.text_color(theme::text()).bg(theme::raised_high()))
                .child(glyph)
        };
        let panel = div()
            .absolute()
            // The compact panel sits directly over clickable agent transcripts.
            .occlude()
            .bg(theme::bg().opacity(if self.expanded { 0.985 } else { 0.92 }))
            .border_1()
            .border_color(theme::border())
            .shadow_lg()
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| paint(bounds, level, phase, color, window),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(8.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(theme::text_soft())
                    .child(label),
            )
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .right(px(4.))
                    .flex()
                    .flex_row()
                    .gap(px(2.))
                    .child(
                        button("voice-orb-expand", if self.expanded { "⤡" } else { "⤢" }).on_click(
                            cx.listener(|orb, _, _, cx| {
                                cx.stop_propagation();
                                orb.expanded = !orb.expanded;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(button("voice-orb-close", "×").on_click(cx.listener(
                        |orb, _, _, cx| {
                            cx.stop_propagation();
                            orb.expanded = false;
                            orb.dismissed = true;
                            cx.notify();
                        },
                    ))),
            );
        let panel = if self.expanded {
            panel
                .top(px(super::titlebar::HEIGHT))
                .left_0()
                .right_0()
                .bottom_0()
        } else {
            panel
                .right(px(16.))
                .bottom(px(16.))
                .size(px(SMALL))
                .rounded(px(14.))
        };
        let _ = window;
        panel.into_any_element()
    }
}

//! The visualizer (ctrl-x g, /visualizer, or Settings): a strip of scenery under the
//! title bar that moves with this computer. A mage's tower stands under a night sky;
//! each moving part of the scene follows one measurement from `crate::vitals`, and
//! which follows which is the user's choice (Settings → Visualizer, or
//! `/visualizer orb=gpu`). Every colour comes from the theme in use, so the scene
//! matches the window, user themes included. There can be more scenes than the tower:
//! see `scene.rs`.
//!
//! The parts can also move freely instead (Settings → Visualizer → Animation, or
//! `/visualizer free`): each one drifts at a pace of its own that has nothing to do
//! with the computer, and the strip shows every reading as a plain figure.
//!
//! It is built to cost next to nothing: readings come once a second from a background
//! thread; the scene is a few hundred flat shapes, drawn again only a few times a
//! second (how many is the Motion setting; at most twice while the window isn't in
//! front) and reused as it is for every other draw of the window; and nothing runs
//! while it's hidden.

use super::picker::PickerItem;
use super::scene::{self, Colors, Landmark, Moon, Scene, themed};
use super::theme;
use super::view::MageView;
use crate::vitals::{Metric, Sampler};
use gpui::{
    AnyElement, AnyView, AppContext as _, Background, Bounds, ContentMask, Context, Hsla,
    InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels, Render, Rgba,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, canvas, div, fill,
    linear_color_stop, linear_gradient, point, px, size,
};
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How tall the strip is.
const HEIGHT: f32 = 112.;

/// A part of the scene that moves with a measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Anim {
    Orb,
    Cauldron,
    Aurora,
    Stream,
    Wisps,
    Comets,
}

impl Anim {
    pub(super) const ALL: [Anim; 6] = [
        Anim::Orb,
        Anim::Cauldron,
        Anim::Aurora,
        Anim::Stream,
        Anim::Wisps,
        Anim::Comets,
    ];

    /// The name in commands and saved settings.
    fn id(self) -> &'static str {
        match self {
            Anim::Orb => "orb",
            Anim::Cauldron => "cauldron",
            Anim::Aurora => "aurora",
            Anim::Stream => "stream",
            Anim::Wisps => "wisps",
            Anim::Comets => "comets",
        }
    }

    fn parse(text: &str) -> Option<Anim> {
        let text = text.trim().to_lowercase();
        Anim::ALL.into_iter().find(|a| a.id() == text)
    }

    /// Its key on the Settings page.
    pub(super) fn setting_key(self) -> &'static str {
        match self {
            Anim::Orb => "visualizer_orb",
            Anim::Cauldron => "visualizer_cauldron",
            Anim::Aurora => "visualizer_aurora",
            Anim::Stream => "visualizer_stream",
            Anim::Wisps => "visualizer_wisps",
            Anim::Comets => "visualizer_comets",
        }
    }

    pub(super) fn from_setting_key(key: &str) -> Option<Anim> {
        Anim::ALL.into_iter().find(|a| a.setting_key() == key)
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Anim::Orb => "The orb",
            Anim::Cauldron => "The cauldron",
            Anim::Aurora => "The aurora",
            Anim::Stream => "The stream",
            Anim::Wisps => "The wisps",
            Anim::Comets => "The comets",
        }
    }

    pub(super) fn help(self) -> &'static str {
        match self {
            Anim::Orb => {
                "The orb over the tower: it pulses faster and glows wider the higher the reading."
            }
            Anim::Cauldron => {
                "The cauldron beside the tower: it glows hotter and bubbles higher the higher the reading."
            }
            Anim::Aurora => {
                "The lights in the sky: taller, brighter and quicker the higher the reading."
            }
            Anim::Stream => {
                "The stream along the ground: its current runs faster and brighter the higher the reading."
            }
            Anim::Wisps => {
                "The lights drifting over the hills: more of them, moving faster, the higher the reading."
            }
            Anim::Comets => {
                "Shooting stars: none when the reading is at rest, a shower when it's high."
            }
        }
    }

    /// What it follows until the user chooses otherwise.
    fn default_metric(self) -> Metric {
        match self {
            Anim::Orb => Metric::Cpu,
            Anim::Cauldron => Metric::Ram,
            Anim::Aurora => Metric::Gpu,
            Anim::Stream => Metric::Nvme,
            Anim::Wisps => Metric::Ssd,
            Anim::Comets => Metric::Net,
        }
    }

    /// Its colour in `scene` and in the readings above it, from the theme in use.
    fn color(self, colors: &Colors) -> Hsla {
        themed(match self {
            Anim::Orb => &colors.orb,
            Anim::Cauldron => &colors.cauldron,
            Anim::Aurora => &colors.aurora,
            Anim::Stream => &colors.stream,
            Anim::Wisps => &colors.wisps,
            Anim::Comets => &colors.comets,
        })
    }
}

/// Which measurement each part of the scene follows (`None`: it stays still), in
/// [`Anim::ALL`]'s order.
type Map = [Option<Metric>; 6];

/// The user's choices, with the defaults for the parts they haven't set.
pub(super) fn saved_map() -> Map {
    let saved = crate::state::State::load().visualizer_map;
    Anim::ALL.map(|anim| match saved.get(anim.id()).map(String::as_str) {
        Some("off") => None,
        Some(name) => Metric::parse(name).or(Some(anim.default_metric())),
        None => Some(anim.default_metric()),
    })
}

/// The name of the scene chosen in Settings.
fn saved_scene_name() -> String {
    crate::state::State::load()
        .visualizer_scene
        .unwrap_or_else(|| scene::BUILT_IN.to_owned())
}

/// The chosen scene; when its file is gone or has a mistake in it, the built-in one
/// and what went wrong.
fn saved_scene() -> (Scene, Option<String>) {
    match Scene::load(&saved_scene_name()) {
        Ok(scene) => (scene, None),
        Err(error) => (Scene::default(), Some(format!("{error:#}"))),
    }
}

/// The scene, while it shows. It is a view of its own so that the window can keep
/// what it last drew: the prompt's blinking caret redraws the window many times a
/// second, and the scene is only drawn again when it has moved on (see
/// [`MageView::render_visualizer`]).
/// How often the scene moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Motion {
    Still,
    Calm,
    Smooth,
    /// As often as the screen shows a new picture.
    Fluid,
}

impl Motion {
    /// The choice saved in Settings (calm when there's none).
    pub(super) fn saved() -> Motion {
        match crate::state::State::load().visualizer_motion.as_deref() {
            Some("still") => Motion::Still,
            Some("smooth") => Motion::Smooth,
            Some("fluid") => Motion::Fluid,
            _ => Motion::Calm,
        }
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Motion::Still => "still",
            Motion::Calm => "calm",
            Motion::Smooth => "smooth",
            Motion::Fluid => "fluid",
        }
    }
}

/// What moves the scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Drive {
    /// Each part follows the reading chosen for it.
    Readings,
    /// Every part moves on its own; the readings are only shown.
    Free,
}

impl Drive {
    /// The choice saved in Settings (the readings when there's none).
    pub(super) fn saved() -> Drive {
        Drive::parse(
            crate::state::State::load()
                .visualizer_drive
                .as_deref()
                .unwrap_or(""),
        )
        .unwrap_or(Drive::Readings)
    }

    fn parse(text: &str) -> Option<Drive> {
        match text {
            "readings" => Some(Drive::Readings),
            "free" => Some(Drive::Free),
            _ => None,
        }
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Drive::Readings => "readings",
            Drive::Free => "free",
        }
    }
}

/// How lively part `i` is at `clock` seconds when the scene moves freely: two slow
/// waves of its own, so the parts rise and settle at different times and the scene
/// never repeats in step. It stays between about 0.1 and 0.9.
fn free_level(i: usize, clock: f32) -> f32 {
    let i = i as f32;
    let slow = (clock * (0.07 + 0.013 * i) + i * 1.7).sin();
    let quick = (clock * (0.23 + 0.031 * i) + i * 0.6).sin();
    (0.5 + 0.28 * slow + 0.12 * quick).clamp(0., 1.)
}

pub struct Visualizer {
    sampler: Sampler,
    motion: Motion,
    drive: Drive,
    scene: Rc<Scene>,
    /// While a scene made by chance is being tried (and not kept yet), the number it
    /// was made from.
    trial: Option<u64>,
    map: Map,
    /// How lively each part is, 0 to 1: the reading it follows, eased so it glides.
    level: [f32; 6],
    /// How far each part's motion has run. It advances faster the livelier the part,
    /// so a change of pace never makes anything jump.
    phase: [f32; 6],
    /// Seconds shown, for the parts that move on their own (the stars).
    clock: f32,
    last: Instant,
    /// The next frame is scheduled.
    pending: bool,
    /// What a frame usually costs: how long drawing one keeps the window busy.
    cost: Duration,
    /// How long a frame was still in the graphics card's queue when last probed.
    queued: Duration,
    /// The next frame is a probe (see [`Self::note_cost`]), and when the next is due.
    probing: bool,
    probe_at: Instant,
}

impl Visualizer {
    pub(super) fn new() -> Visualizer {
        Visualizer {
            sampler: Sampler::start(),
            motion: Motion::saved(),
            drive: Drive::saved(),
            scene: Rc::new(saved_scene().0),
            trial: None,
            map: saved_map(),
            level: [0.; 6],
            phase: [0.; 6],
            clock: 0.,
            last: Instant::now(),
            pending: false,
            cost: Duration::ZERO,
            queued: Duration::ZERO,
            probing: false,
            // Soon after it first shows, so a slow card is noticed at once.
            probe_at: Instant::now() + Duration::from_millis(500),
        }
    }

    /// Moves the scene on to now.
    fn advance(&mut self) {
        let now = Instant::now();
        // After a pause the scene carries on from where it was rather than leaping ahead.
        let dt = now.duration_since(self.last).as_secs_f32().min(0.25);
        self.last = now;
        self.clock += dt;
        let sample = self.sampler.latest();
        let ease = 1. - (-dt * 2.5).exp();
        for (i, metric) in self.map.iter().enumerate() {
            let target = match self.drive {
                Drive::Readings => metric.and_then(|m| sample.level(m)).unwrap_or(0.),
                Drive::Free => free_level(i, self.clock),
            };
            self.level[i] += (target - self.level[i]) * ease;
            self.phase[i] += dt * (0.12 + 1.9 * self.level[i]);
        }
    }

    /// How long until the next frame. Every frame redraws the window, so this is what
    /// the scene costs: calm is four frames a second when the computer is quiet and up
    /// to eight when something is flat out, smooth ten to twenty, still one, and fluid
    /// no wait at all, so a frame is drawn each time the screen shows a new picture
    /// (sixty times a second on most screens). While the window isn't the one in front
    /// it's never more than two.
    ///
    /// Whatever the setting, frames keep far enough apart that drawing them takes no
    /// more than a twentieth of the window's time, or a quarter at fluid, which asks
    /// for the motion over the cost (see [`Self::note_cost`]): where a frame is slow,
    /// say because the graphics card is busy with other work, the scene slows down
    /// rather than making the window sluggish.
    fn frame_interval(&mut self, window_active: bool) -> Duration {
        if self.probing {
            // Straight after the last frame, to see how long that one is still in the
            // graphics card's queue.
            return Duration::ZERO;
        }
        let liveliest = self.level.iter().copied().fold(0., f32::max);
        let millis = match self.motion {
            Motion::Still => 1000.,
            Motion::Calm => 250. - 125. * liveliest,
            Motion::Smooth => 100. - 50. * liveliest,
            Motion::Fluid => 0.,
        };
        let slowest = if window_active { 0. } else { 500. };
        let budget = if self.motion == Motion::Fluid {
            4.
        } else {
            20.
        };
        let cost = self.cost.max(self.queued).as_secs_f32() * 1000.;
        let millis = millis.max(slowest).max(cost * budget).min(5000.);
        Duration::from_millis(millis as u64)
    }

    /// Takes in what the frame just drawn cost. Two things are learned. The usual
    /// cost of a frame is kept as a running figure. And every several seconds one
    /// frame is drawn straight after another, a probe: a frame is handed to the
    /// graphics card and finishes later, and the next one drawn has to wait for it, so
    /// the probe's cost shows how long a frame of the scene holds up whatever the
    /// window draws next (a keystroke, say). On an idle card that is a few
    /// milliseconds; on one busy with other work it can be a large part of a second.
    fn note_cost(&mut self, cost: Duration) {
        if self.probing {
            self.probing = false;
            self.queued = cost;
            tracing::debug!(queued = ?cost, usual = ?self.cost, "visualizer frame probe");
            // The slower frames are, the rarer the probes, as they cost a frame too.
            self.probe_at = Instant::now() + Duration::from_secs(8) + cost * 40;
        } else {
            self.cost = (self.cost * 3 + cost) / 4;
            self.probing = Instant::now() >= self.probe_at;
        }
    }

    fn frame(&self) -> Frame {
        Frame {
            on: match self.drive {
                Drive::Readings => self.map.map(|m| m.is_some()),
                Drive::Free => [true; 6],
            },
            level: self.level,
            phase: self.phase,
            clock: self.clock,
        }
    }
}

impl Render for Visualizer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Each frame schedules the one after, so the animation ends with the view.
        if !self.pending {
            self.pending = true;
            let started = Instant::now();
            let window_active = window.is_window_active();
            cx.spawn(async move |this, cx| {
                // This carries on once the window has been drawn, so the time until
                // then is what this frame cost: how long nothing else in the window
                // (typing included) could happen.
                cx.background_executor()
                    .timer(Duration::from_millis(1))
                    .await;
                let cost = started.elapsed();
                let Ok(wait) = this.update(cx, |visualizer, _| {
                    visualizer.note_cost(cost);
                    visualizer.frame_interval(window_active)
                }) else {
                    return;
                };
                cx.background_executor()
                    .timer(wait.saturating_sub(cost))
                    .await;
                let _ = this.update(cx, |visualizer, cx| {
                    visualizer.pending = false;
                    visualizer.advance();
                    cx.notify();
                });
            })
            .detach();
        }
        let frame = self.frame();
        let scene = self.scene.clone();
        let sample = self.sampler.latest();
        // The readings, each with a dot in the colour of the part that follows it; when
        // the scene moves freely, every reading, with no dots, as nothing follows them.
        let mut readings = div()
            .absolute()
            .top(px(4.))
            .left(px(12.))
            .right(px(12.))
            .overflow_hidden()
            .flex()
            .flex_row()
            .gap(px(14.))
            .text_size(px(11.))
            .line_height(px(14.))
            .text_color(theme::text_soft());
        let shown: Vec<(Option<Hsla>, Metric)> = match self.drive {
            Drive::Readings => Anim::ALL
                .iter()
                .zip(self.map)
                .filter_map(|(anim, metric)| Some((Some(anim.color(&scene.colors)), metric?)))
                .collect(),
            Drive::Free => Metric::ALL.map(|metric| (None, metric)).to_vec(),
        };
        for (dot, metric) in shown {
            readings = readings.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.))
                    .children(dot.map(|color| div().size(px(6.)).rounded_full().bg(color)))
                    .child(sample.readout(metric)),
            );
        }
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| paint(bounds, &frame, &scene, window),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(readings)
    }
}

impl MageView {
    /// Shows or hides the visualizer, and remembers the choice.
    pub(super) fn set_visualizer(&mut self, on: bool, cx: &mut Context<Self>) {
        if on && !crate::vitals::SUPPORTED {
            self.show_toast(
                "The visualizer reads Linux's system counters; it isn't on this platform yet.",
                true,
                cx,
            );
            return;
        }
        if on != self.visualizer.is_some() {
            // Dropping it stops the sampler's thread.
            self.visualizer = on.then(|| cx.new(|_| Visualizer::new()));
            crate::state::State::update(|s| s.visualizer = Some(on));
        }
        cx.notify();
    }

    pub(super) fn toggle_visualizer(&mut self, cx: &mut Context<Self>) {
        self.set_visualizer(self.visualizer.is_none(), cx);
    }

    /// Has the scene follow the choices as they are now saved.
    fn reload_visualizer_map(&mut self, cx: &mut Context<Self>) {
        if let Some(visualizer) = &self.visualizer {
            visualizer.update(cx, |visualizer, cx| {
                visualizer.map = saved_map();
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Has `anim` follow `metric` (`None`: stay still), and remembers it.
    pub(super) fn set_visualizer_metric(
        &mut self,
        anim: Anim,
        metric: Option<Metric>,
        cx: &mut Context<Self>,
    ) {
        crate::state::State::update(|s| {
            s.visualizer_map.insert(
                anim.id().to_owned(),
                metric.map_or("off", Metric::id).to_owned(),
            );
        });
        self.reload_visualizer_map(cx);
    }

    /// Draws the chosen scene as its file now reads (after a choice, or an edit and
    /// /reload); a mistake in the file is shown, with the built-in scene in its place.
    pub(super) fn reload_visualizer_scene(&mut self, cx: &mut Context<Self>) {
        let Some(visualizer) = &self.visualizer else {
            return;
        };
        let (scene, error) = saved_scene();
        visualizer.update(cx, |visualizer, cx| {
            visualizer.scene = Rc::new(scene);
            visualizer.trial = None;
            cx.notify();
        });
        if let Some(error) = error {
            self.show_toast(format!("Scene: {error}"), true, cx);
        }
        cx.notify();
    }

    /// Switches to the scene called `name`, and remembers it.
    pub(super) fn set_visualizer_scene(&mut self, name: &str, cx: &mut Context<Self>) {
        if name != scene::BUILT_IN && !scene::user_scenes().iter().any(|n| n == name) {
            let known = scene::user_scenes().join(", ");
            self.show_toast(
                format!(
                    "No scene called {name}. There's {}{}{known}; /visualizer new makes one.",
                    scene::BUILT_IN,
                    if known.is_empty() { "" } else { ", " }
                ),
                true,
                cx,
            );
            return;
        }
        crate::state::State::update(|s| s.visualizer_scene = Some(name.to_owned()));
        self.reload_visualizer_scene(cx);
    }

    /// Makes a new scene by chance, saves it as a file under `name` (or a name of its
    /// own), and switches to it.
    pub(super) fn new_visualizer_scene(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        let dice = uuid::Uuid::new_v4().as_u128() as u64;
        match scene::save_new(&Scene::generate(dice), name, dice) {
            Ok((name, path)) => {
                self.set_visualizer_scene(&name, cx);
                self.set_visualizer(true, cx);
                self.show_toast(
                    format!(
                        "New scene: {name}. It's in Settings → Visualizer with the others; edit {} to change it.",
                        path.display()
                    ),
                    false,
                    cx,
                );
            }
            Err(error) => self.show_toast(format!("Couldn't make a scene: {error:#}"), true, cx),
        }
    }

    /// Shows a scene made by chance, without keeping it: another try replaces it,
    /// [`Self::keep_visualizer_trial`] keeps it, and choosing a scene goes back.
    pub(super) fn try_visualizer_scene(&mut self, cx: &mut Context<Self>) {
        self.set_visualizer(true, cx);
        let Some(visualizer) = &self.visualizer else {
            return;
        };
        let dice = uuid::Uuid::new_v4().as_u128() as u64;
        visualizer.update(cx, |visualizer, cx| {
            visualizer.scene = Rc::new(Scene::generate(dice));
            visualizer.trial = Some(dice);
            cx.notify();
        });
        cx.notify();
    }

    /// The scene made by chance that is showing and not kept yet, if there is one.
    pub(super) fn visualizer_trial_scene(&self, cx: &gpui::App) -> Option<Rc<Scene>> {
        let visualizer = self.visualizer.as_ref()?.read(cx);
        visualizer.trial.map(|_| visualizer.scene.clone())
    }

    /// Adds the scene being tried to the user's scenes (as `name`, or a name of its
    /// own) and switches to it.
    pub(super) fn keep_visualizer_trial(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        let Some(dice) = self.visualizer.as_ref().and_then(|v| v.read(cx).trial) else {
            self.show_toast(
                "There's no new scene to keep: Shuffle (or /visualizer try) shows one.",
                true,
                cx,
            );
            return;
        };
        match scene::save_new(&Scene::generate(dice), name, dice) {
            Ok((name, path)) => {
                self.set_visualizer_scene(&name, cx);
                self.show_toast(
                    format!(
                        "Kept as {name}, with your other scenes in Settings → Visualizer; edit {} to change it.",
                        path.display()
                    ),
                    false,
                    cx,
                );
            }
            Err(error) => self.show_toast(format!("Couldn't keep the scene: {error:#}"), true, cx),
        }
    }

    /// Stops trying a scene and goes back to the chosen one.
    pub(super) fn discard_visualizer_trial(&mut self, cx: &mut Context<Self>) {
        self.reload_visualizer_scene(cx);
    }

    /// The scene in use, when it's one of the user's (the built-in one can't be
    /// deleted).
    pub(super) fn visualizer_user_scene(&self) -> Option<String> {
        let name = saved_scene_name();
        (name != scene::BUILT_IN && scene::user_scenes().contains(&name)).then_some(name)
    }

    /// Deletes the user's scene `name` (the one in use when `None`): its file moves to
    /// the deleted folder among the scenes, to bring back by moving it back. When it
    /// was in use, the tower takes its place.
    pub(super) fn delete_visualizer_scene(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        let Some(name) = name
            .map(str::to_owned)
            .or_else(|| self.visualizer_user_scene())
        else {
            self.show_toast(
                "The tower is built in and can't be deleted; choose one of your scenes first.",
                true,
                cx,
            );
            return;
        };
        match scene::delete(&name) {
            Ok(moved) => {
                if saved_scene_name() == name {
                    crate::state::State::update(|s| s.visualizer_scene = None);
                    self.reload_visualizer_scene(cx);
                }
                self.show_toast(
                    format!(
                        "Deleted {name}. To bring it back, move {} back into the scenes folder.",
                        moved.display()
                    ),
                    false,
                    cx,
                );
            }
            Err(error) => self.show_toast(format!("Couldn't delete {name}: {error:#}"), true, cx),
        }
        cx.notify();
    }

    /// Sets how often the scene moves ("still", "calm", "smooth" or "fluid"), and
    /// remembers it.
    pub(super) fn set_visualizer_motion(&mut self, value: &str, cx: &mut Context<Self>) {
        crate::state::State::update(|s| s.visualizer_motion = Some(value.to_owned()));
        if let Some(visualizer) = &self.visualizer {
            visualizer.update(cx, |visualizer, cx| {
                visualizer.motion = Motion::saved();
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Sets what moves the scene ("readings" or "free"), and remembers it.
    pub(super) fn set_visualizer_drive(&mut self, value: &str, cx: &mut Context<Self>) {
        let Some(drive) = Drive::parse(value) else {
            return;
        };
        crate::state::State::update(|s| s.visualizer_drive = Some(drive.id().to_owned()));
        if let Some(visualizer) = &self.visualizer {
            visualizer.update(cx, |visualizer, cx| {
                visualizer.drive = drive;
                cx.notify();
            });
        }
        cx.notify();
    }

    /// What can move the scene, the current choice marked.
    pub(super) fn visualizer_drive_choices(&self) -> Vec<PickerItem> {
        let now = Drive::saved();
        [
            (
                Drive::Readings,
                "System resources: each part moves with the reading chosen for it below",
            ),
            (
                Drive::Free,
                "Free: every part moves on its own, and every reading is shown above the scene",
            ),
        ]
        .map(|(drive, title)| PickerItem {
            id: drive.id().into(),
            title: title.into(),
            current: drive == now,
            ..Default::default()
        })
        .to_vec()
    }

    /// How often the scene can move, the current choice marked.
    pub(super) fn visualizer_motion_choices(&self) -> Vec<PickerItem> {
        let now = Motion::saved();
        [
            (
                Motion::Still,
                "Still: the scene moves once a second, with each new reading",
            ),
            (
                Motion::Calm,
                "Calm: four to eight times a second, the more the busier the computer",
            ),
            (
                Motion::Smooth,
                "Smooth: ten to twenty times a second",
            ),
            (
                Motion::Fluid,
                "Fluid: with every picture the screen shows, sixty times a second on most; the most work, and best with a graphics card that isn't busy",
            ),
        ]
        .map(|(motion, title)| PickerItem {
            id: motion.id().into(),
            title: title.into(),
            current: motion == now,
            ..Default::default()
        })
        .to_vec()
    }

    /// The scenes there are, the one in use marked.
    pub(super) fn visualizer_scene_choices(&self) -> Vec<PickerItem> {
        let now = saved_scene_name();
        std::iter::once(scene::BUILT_IN.to_owned())
            .chain(scene::user_scenes())
            .map(|name| PickerItem {
                current: name == now,
                title: if name == scene::BUILT_IN {
                    "Tower: the mage's tower, built in".to_owned()
                } else {
                    name.clone()
                },
                id: name,
                ..Default::default()
            })
            .collect()
    }

    /// What `anim` can follow, the current choice marked.
    pub(super) fn visualizer_choices(&self, anim: Anim) -> Vec<PickerItem> {
        let index = Anim::ALL.iter().position(|a| *a == anim).unwrap_or(0);
        let now = saved_map()[index];
        let mut list = vec![PickerItem {
            id: "off".into(),
            title: "Off: this part of the scene stays still".into(),
            current: now.is_none(),
            ..Default::default()
        }];
        list.extend(Metric::ALL.map(|metric| PickerItem {
            id: metric.id().into(),
            title: format!("{}: {}", metric.title(), metric.meaning()),
            current: now == Some(metric),
            ..Default::default()
        }));
        list
    }

    /// `/visualizer`: no argument toggles it; `on` and `off`; `settings` opens its
    /// settings; `new [name]` makes a scene and keeps it; `try` shows one made by
    /// chance, `keep [name]` keeps it and `discard` goes back; `delete [name]` deletes
    /// one (the one in use without a name); `scene <name>` switches to one; `free`
    /// lets the parts move on their own and `readings` has them follow the readings
    /// again; `orb=gpu comets=off` assigns measurements (and has them followed);
    /// `reset` restores the defaults.
    pub(super) fn visualizer_command(
        &mut self,
        args: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let words: Vec<&str> = args.split_whitespace().collect();
        match words.as_slice() {
            [] => self.toggle_visualizer(cx),
            ["on"] => self.set_visualizer(true, cx),
            ["off"] => self.set_visualizer(false, cx),
            ["settings"] => self.open_visualizer_settings(window, cx),
            ["new"] => self.new_visualizer_scene(None, cx),
            ["new", name] => self.new_visualizer_scene(Some(name), cx),
            ["try" | "shuffle"] => self.try_visualizer_scene(cx),
            ["keep"] => self.keep_visualizer_trial(None, cx),
            ["keep", name] => self.keep_visualizer_trial(Some(name), cx),
            ["discard"] => self.discard_visualizer_trial(cx),
            ["delete" | "remove"] => self.delete_visualizer_scene(None, cx),
            ["delete" | "remove", name] => self.delete_visualizer_scene(Some(name), cx),
            ["scene", name] => {
                self.set_visualizer_scene(name, cx);
                self.set_visualizer(true, cx);
            }
            [drive @ ("free" | "readings")] => {
                self.set_visualizer_drive(drive, cx);
                self.set_visualizer(true, cx);
            }
            ["reset"] => {
                crate::state::State::update(|s| s.visualizer_map.clear());
                self.set_visualizer_drive(Drive::Readings.id(), cx);
                self.reload_visualizer_map(cx);
                self.show_toast("The visualizer is back to its defaults.", false, cx);
            }
            pairs => match parse_assignments(pairs) {
                Ok(changes) => {
                    for (anim, metric) in changes {
                        self.set_visualizer_metric(anim, metric, cx);
                    }
                    // Assigning a reading means wanting it followed.
                    self.set_visualizer_drive(Drive::Readings.id(), cx);
                    self.set_visualizer(true, cx);
                }
                Err(pair) => {
                    let anims = Anim::ALL.map(Anim::id).join(", ");
                    let metrics = Metric::ALL.map(Metric::id).join(", ");
                    self.show_toast(
                        format!(
                            "/visualizer {pair}? Write part=reading: the parts are {anims}; the readings are {metrics}, or off. /visualizer free lets the parts move on their own."
                        ),
                        true,
                        cx,
                    );
                }
            },
        }
    }

    fn open_visualizer_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_page(window, cx);
        self.show_settings_section("Visualizer", window, cx);
    }

    /// The strip under the title bar; a click opens its settings. The scene is kept
    /// from one draw of the window to the next and only drawn again when it moves on.
    pub(super) fn render_visualizer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let visualizer = self.visualizer.clone()?;
        Some(
            div()
                .id("visualizer")
                .flex_none()
                .w_full()
                .h(px(HEIGHT))
                .border_b_1()
                .border_color(theme::border())
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_visualizer_settings(window, cx);
                }))
                .child(AnyView::from(visualizer).cached(StyleRefinement::default().size_full()))
                .into_any_element(),
        )
    }
}

/// `orb=gpu comets=off` as changes to make, or the first word that isn't one. Every
/// word has to make sense before any change is made.
fn parse_assignments<'a>(pairs: &[&'a str]) -> Result<Vec<(Anim, Option<Metric>)>, &'a str> {
    pairs
        .iter()
        .map(|pair| {
            let (anim, metric) = pair.split_once('=').ok_or(*pair)?;
            let metric = match metric {
                "off" | "none" => None,
                name => Some(Metric::parse(name).ok_or(*pair)?),
            };
            Ok((Anim::parse(anim).ok_or(*pair)?, metric))
        })
        .collect()
}

/// A still picture of `scene`, every part shown half lively: the preview in Settings
/// of a scene being tried.
pub(super) fn scene_preview(scene: Rc<Scene>) -> impl IntoElement {
    let frame = Frame {
        on: [true; 6],
        level: [0.5; 6],
        phase: [0.3, 1.1, 2.0, 0.7, 1.6, 2.4],
        clock: 12.,
    };
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint(bounds, &frame, &scene, window),
    )
    .size_full()
}

/// What one frame draws from.
#[derive(Clone, Copy)]
struct Frame {
    on: [bool; 6],
    level: [f32; 6],
    phase: [f32; 6],
    clock: f32,
}

/// A fixed number in 0..1 for `(n, salt)`: where a star sits, how fast a wisp drifts.
pub(super) fn scatter(n: u32, salt: u32) -> f32 {
    let mut x = n
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(salt.wrapping_mul(0x85EB_CA77));
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

fn alpha(mut color: Hsla, a: f32) -> Hsla {
    color.a = a.clamp(0., 1.);
    color
}

/// `a` with `t` (0 to 1) of `b` mixed in.
fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let lerp = |from: f32, to: f32| from + (to - from) * t;
    Rgba {
        r: lerp(a.r, b.r),
        g: lerp(a.g, b.g),
        b: lerp(a.b, b.b),
        a: lerp(a.a, b.a),
    }
    .into()
}

fn rect(window: &mut Window, x: f32, y: f32, w: f32, h: f32, color: impl Into<Background>) {
    window.paint_quad(fill(
        Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
        color,
    ));
}

fn disc(window: &mut Window, x: f32, y: f32, radius: f32, color: Hsla) {
    window.paint_quad(
        fill(
            Bounds::new(
                point(px(x - radius), px(y - radius)),
                size(px(radius * 2.), px(radius * 2.)),
            ),
            color,
        )
        .corner_radii(px(radius)),
    );
}

fn polygon(window: &mut Window, points: &[gpui::Point<Pixels>], color: Hsla) {
    let mut path = PathBuilder::fill();
    path.add_polygon(points, true);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Draws `scene` into `bounds`.
fn paint(bounds: Bounds<Pixels>, frame: &Frame, scene: &Scene, window: &mut Window) {
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        let (left, top) = (f32::from(bounds.left()), f32::from(bounds.top()));
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        // Sizes follow the strip's height.
        let s = h / HEIGHT;
        let ground = top + h * 0.8;
        let part = |anim: Anim| {
            let i = Anim::ALL.iter().position(|a| *a == anim).unwrap_or(0);
            (frame.on[i], frame.level[i], frame.phase[i])
        };
        let colors = &scene.colors;
        // Each scene scatters its stars, trees and wisps its own way.
        let seed = scene.seed.wrapping_mul(7919);
        let scatter = |n: u32, salt: u32| scatter(n, salt.wrapping_add(seed));
        let turn = (scene.seed % 628) as f32 / 100.;
        // The sky lightens toward the horizon; the land takes a tint, the far ridge more
        // than the ground in front of it.
        let sky_top = theme::bg();
        let sky_low = mix(theme::raised(), themed(&colors.sky), 0.3);
        let far_land = mix(theme::bg(), themed(&colors.land), 0.17);
        let near_land = mix(theme::bg(), themed(&colors.land), 0.09);
        let bright = themed(&colors.landmark);
        let stone = mix(bright, theme::bg(), 0.45);

        // The sky.
        rect(
            window,
            left,
            top,
            w,
            h,
            linear_gradient(
                180.,
                linear_color_stop(sky_top, 0.),
                linear_color_stop(sky_low, 1.),
            ),
        );

        // Stars, twinkling on their own.
        let star = themed(&colors.stars);
        for k in 0..scene.stars {
            let x = left + scatter(k, 1) * w;
            // Below the readings, above the hills.
            let y = top + h * (0.18 + 0.4 * scatter(k, 2));
            let rate = 0.4 + 1.6 * scatter(k, 3);
            let glow = 0.5 + 0.5 * (frame.clock * rate + k as f32).sin();
            let side = if scatter(k, 4) > 0.7 { 2. } else { 1.5 };
            rect(window, x, y, side, side, alpha(star, 0.25 + 0.65 * glow));
        }

        // The aurora: a curtain of light, each fold fading upward.
        let (on, level, phase) = part(Anim::Aurora);
        if on {
            let folds = ((w / 10.) as usize).clamp(24, 96);
            let width = w / folds as f32;
            let from = Rgba::from(themed(&colors.aurora));
            let to = Rgba::from(themed(&colors.aurora_glow));
            for i in 0..folds {
                let f = i as f32 / folds as f32;
                let wave = (f * 7. + phase * 1.3).sin() + 0.5 * (f * 17. - phase * 0.9).sin();
                let bottom = top + h * (0.46 + 0.05 * wave);
                let height =
                    h * (0.14 + 0.30 * level) * (0.65 + 0.35 * (f * 31. + phase * 1.7).sin());
                let strength = (0.10 + 0.5 * level) * (0.6 + 0.4 * (f * 5. - phase * 0.6).sin());
                let t = 0.5 + 0.5 * (f * 4. + phase * 0.25).sin();
                let color: Hsla = Rgba {
                    r: from.r + (to.r - from.r) * t,
                    g: from.g + (to.g - from.g) * t,
                    b: from.b + (to.b - from.b) * t,
                    a: 1.,
                }
                .into();
                rect(
                    window,
                    left + f * w,
                    bottom - height,
                    width + 0.5,
                    height,
                    linear_gradient(
                        180.,
                        linear_color_stop(alpha(color, 0.), 0.),
                        linear_color_stop(alpha(color, strength), 1.),
                    ),
                );
            }
        }

        // The moon; a crescent is a disc with a bite of sky taken out.
        if scene.moon != Moon::None {
            let moon = themed(&colors.moon);
            let (moon_x, moon_y) = (left + w * scene.moon_at as f32, top + h * 0.26);
            disc(window, moon_x, moon_y, 15. * s, alpha(moon, 0.06));
            disc(window, moon_x, moon_y, 8. * s, alpha(moon, 0.9));
            if scene.moon == Moon::Crescent {
                disc(
                    window,
                    moon_x - 3.5 * s,
                    moon_y - 2. * s,
                    7. * s,
                    mix(sky_top, sky_low, 0.24),
                );
            }
        }

        // Comets: each streaks down the sky, then waits its turn again.
        let (on, level, phase) = part(Anim::Comets);
        if on && level > 0.02 {
            let head = themed(&colors.comets);
            let tail_color = mix(head, themed(&colors.stream), 0.6);
            let showing = 1 + (level * 3.5) as u32;
            for k in 0..showing {
                let turn = phase * 0.3 * (0.7 + 0.6 * scatter(k, 10)) + scatter(k, 11);
                let (pass, u) = (turn.floor() as u32, turn.fract());
                if u > 0.45 {
                    continue;
                }
                let along = u / 0.45;
                // A new place in the sky on every pass.
                let place = k * 97 + pass;
                let start_x = left + w * (0.25 + 0.8 * scatter(place, 12));
                let start_y = top + h * (0.02 + 0.26 * scatter(place, 13));
                let travel = (w * 0.2 + 60.) * along;
                let (dx, dy) = (-0.92, 0.39);
                let fade = (along * std::f32::consts::PI).sin();
                for tail in 0..8 {
                    let back = tail as f32 * 5. * s;
                    let side = (2.5 - tail as f32 * 0.2) * s;
                    rect(
                        window,
                        start_x + dx * (travel - back),
                        start_y + dy * (travel - back),
                        side,
                        side,
                        alpha(
                            if tail == 0 { head } else { tail_color },
                            fade * (1. - tail as f32 / 8.),
                        ),
                    );
                }
            }
        }

        // Hills: a far ridge, and the ground in front of it.
        let ridge = |window: &mut Window, color: Hsla, height: &dyn Fn(f32) -> f32| {
            let steps = 48;
            let mut points = Vec::with_capacity(steps + 3);
            points.push(point(px(left), px(top + h)));
            for i in 0..=steps {
                let f = i as f32 / steps as f32;
                points.push(point(px(left + f * w), px(height(f))));
            }
            points.push(point(px(left + w), px(top + h)));
            polygon(window, &points, color);
        };
        let (tall, ripples) = (scene.hills as f32 * 2., scene.ripples as f32);
        let near_ridge = |f: f32| ground + h * 0.025 * (f * 13. * ripples + 2. + turn).sin();
        ridge(window, far_land, &|f| {
            ground
                - h * tall
                    * (0.10
                        + 0.07 * (f * 9. * ripples + 1. + turn).sin()
                        + 0.035 * (f * 23. * ripples + turn * 2.).sin())
        });
        ridge(window, near_land, &near_ridge);

        // The landmark, with the orb's place over it. Pointed shapes (a roof, the pines
        // along the ground) are gathered and drawn in one go.
        let mark_x = left + w * scene.landmark_at as f32;
        let foot = ground + 2. * s;
        let mut shapes = PathBuilder::fill();
        let mut triangle = |x: f32, base: f32, half: f32, tall: f32| {
            shapes.add_polygon(
                &[
                    point(px(x - half), px(base)),
                    point(px(x), px(base - tall)),
                    point(px(x + half), px(base)),
                ],
                true,
            );
        };
        let lit = |window: &mut Window, n: usize, x: f32, y: f32| {
            let flicker = 0.5 + 0.5 * (frame.clock * (1.3 + n as f32 * 0.8) + n as f32 * 2.).sin();
            rect(
                window,
                x,
                y,
                3. * s,
                4.5 * s,
                alpha(themed(&colors.windows), 0.55 + 0.35 * flicker),
            );
        };
        // How far over the ground the orb floats.
        let orb_height = match scene.landmark {
            Landmark::Tower | Landmark::Spire => {
                let (body_w, body_h, roof_half, roof_tall, windows) =
                    if scene.landmark == Landmark::Tower {
                        (16., 34., 13., 17., [(-3.5, 8.), (1.5, 19.)])
                    } else {
                        (9., 40., 8., 16., [(-1.5, 9.), (-1.5, 24.)])
                    };
                let body_top = foot - body_h * s;
                rect(
                    window,
                    mark_x - body_w * s / 2.,
                    body_top,
                    body_w * s,
                    body_h * s,
                    stone,
                );
                triangle(mark_x, body_top + 1., roof_half * s, roof_tall * s);
                for (n, (dx, dy)) in windows.into_iter().enumerate() {
                    lit(window, n, mark_x + dx * s, body_top + dy * s);
                }
                body_h + roof_tall + 7.
            }
            Landmark::Henge => {
                // Two uprights under a lintel, and a stone standing off to each side.
                for (dx, wide, tall) in [
                    (-9., 5., 20.),
                    (5., 5., 20.),
                    (19., 5., 13.),
                    (-23., 4., 10.),
                ] {
                    rect(
                        window,
                        mark_x + dx * s,
                        foot - tall * s,
                        wide * s,
                        tall * s,
                        stone,
                    );
                }
                rect(
                    window,
                    mark_x - 12. * s,
                    foot - 23. * s,
                    25. * s,
                    4. * s,
                    bright,
                );
                34.
            }
            Landmark::Tree => {
                rect(
                    window,
                    mark_x - 2. * s,
                    foot - 18. * s,
                    4. * s,
                    18. * s,
                    stone,
                );
                for (dx, dy, radius) in [(-8., 19., 8.), (8., 19., 8.), (0., 26., 11.)] {
                    disc(window, mark_x + dx * s, foot - dy * s, radius * s, bright);
                }
                46.
            }
            Landmark::None => 30.,
        };
        for k in 0..scene.trees {
            let f = 0.02 + 0.96 * scatter(k, 50);
            let x = left + f * w;
            // Not where the landmark and the cauldron stand.
            if (x - mark_x).abs() < 62. * s {
                continue;
            }
            triangle(
                x,
                near_ridge(f) + 2. * s,
                (3.5 + 2. * scatter(k, 52)) * s,
                (9. + 9. * scatter(k, 51)) * s,
            );
        }
        if let Ok(shapes) = shapes.build() {
            window.paint_path(shapes, bright);
        }

        // The orb: it beats faster and glows wider the livelier it is.
        let (on, level, phase) = part(Anim::Orb);
        let (orb_x, orb_y) = (mark_x, ground - orb_height * s);
        let color = themed(&colors.orb);
        if on {
            let beat = 0.5 + 0.5 * (phase * TAU * 1.4).sin();
            let glow = 0.3 + 0.7 * level * (0.6 + 0.4 * beat);
            let radius = (3.5 + 1.5 * level + 1.2 * beat * (0.3 + level)) * s;
            disc(
                window,
                orb_x,
                orb_y,
                radius * 3.6,
                alpha(color, 0.10 * glow),
            );
            disc(
                window,
                orb_x,
                orb_y,
                radius * 2.2,
                alpha(color, 0.24 * glow),
            );
            disc(window, orb_x, orb_y, radius, color);
            // Three sparks circling it.
            for k in 0..3 {
                let angle = phase * 2.2 + k as f32 * TAU / 3.;
                rect(
                    window,
                    orb_x + angle.cos() * 11. * s - s,
                    orb_y + angle.sin() * 5. * s - s,
                    2. * s,
                    2. * s,
                    alpha(color, 0.35 + 0.6 * level),
                );
            }
        } else {
            disc(window, orb_x, orb_y, 3. * s, alpha(color, 0.35));
        }

        // The cauldron beside the landmark: a pot whose brew glows and bubbles.
        let (on, level, phase) = part(Anim::Cauldron);
        let side = if scene.landmark_at < 0.8 { 1. } else { -1. };
        let pot_x = mark_x + side * 44. * s;
        let rim = ground - 9. * s;
        let color = themed(&colors.cauldron);
        if on {
            disc(
                window,
                pot_x,
                rim,
                (9. + 9. * level) * s,
                alpha(color, 0.06 + 0.22 * level),
            );
            let bubbles = 1 + (level * 6.) as u32;
            for k in 0..bubbles {
                let u = (phase * 0.6 * (0.7 + 0.6 * scatter(k, 20)) + scatter(k, 21)).fract();
                let x = pot_x + (scatter(k, 22) - 0.5) * 15. * s + (u * 6. + k as f32).sin() * 2.;
                let y = rim - u * (9. + 26. * level) * s;
                disc(
                    window,
                    x,
                    y,
                    (1.2 + 1.3 * scatter(k, 23)) * s,
                    alpha(color, (1. - u) * 0.85),
                );
            }
        }
        window.paint_quad(
            fill(
                Bounds::new(
                    point(px(pot_x - 10. * s), px(rim)),
                    size(px(20. * s), px(12. * s)),
                ),
                stone,
            )
            .corner_radii(px(5. * s)),
        );
        rect(window, pot_x - 11.5 * s, rim - s, 23. * s, 2.5 * s, bright);
        if on {
            rect(
                window,
                pot_x - 9. * s,
                rim - s,
                18. * s,
                1.5 * s,
                alpha(color, 0.45 + 0.55 * level),
            );
        }

        // The stream along the ground, and the current running down it.
        let (on, level, phase) = part(Anim::Stream);
        let color = themed(&colors.stream);
        let water = top + h * 0.9;
        rect(window, left, water, w, 4. * s, mix(near_land, color, 0.3));
        if on {
            let ripples = ((w / 30.) as u32).clamp(8, 90);
            for k in 0..ripples {
                let f = (k as f32 / ripples as f32 + phase * 0.07 + scatter(k, 30) * 0.02).fract();
                let length = (5. + 16. * level) * s * (0.6 + 0.8 * scatter(k, 31));
                rect(
                    window,
                    left + f * w,
                    water + (0.5 + 2. * scatter(k, 32)) * s,
                    length,
                    1.5 * s,
                    alpha(color, 0.3 + 0.7 * level),
                );
            }
        }

        // Wisps drifting over the hills.
        let (on, level, phase) = part(Anim::Wisps);
        if on {
            let color = themed(&colors.wisps);
            let drifting = 2 + (level * 12.) as u32;
            for k in 0..drifting {
                let across = (scatter(k, 40) + phase * 0.02 * (0.4 + scatter(k, 41))).fract();
                let x = left + w * (0.04 + 0.92 * across);
                let bob = 0.5 + 0.5 * (phase * 0.9 * (0.6 + scatter(k, 42)) + k as f32).sin();
                let y = ground - (4. + bob * 24. * (0.4 + 0.6 * scatter(k, 43))) * s;
                let glow = 0.5 + 0.5 * (frame.clock * (1.5 + 2. * scatter(k, 44)) + k as f32).sin();
                disc(window, x, y, 4.5 * s, alpha(color, 0.12 * glow));
                disc(window, x, y, 1.4 * s, alpha(color, 0.4 + 0.6 * glow));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scattered_numbers_stay_in_range_and_spread_out() {
        let values: Vec<f32> = (0..200).map(|n| scatter(n, 7)).collect();
        assert!(values.iter().all(|v| (0. ..1.).contains(v)));
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        assert!((0.4..0.6).contains(&mean), "{mean}");
        assert_eq!(scatter(3, 7), scatter(3, 7));
        assert_ne!(scatter(3, 7), scatter(3, 8));
    }

    #[test]
    fn parts_and_their_settings_keys_go_both_ways() {
        for anim in Anim::ALL {
            assert_eq!(Anim::parse(anim.id()), Some(anim));
            assert_eq!(Anim::from_setting_key(anim.setting_key()), Some(anim));
        }
        assert_eq!(Anim::parse("Orb"), Some(Anim::Orb));
        assert_eq!(Anim::parse("moon"), None);
        // By default each part follows a different reading.
        let mut defaults: Vec<&str> = Anim::ALL.map(|a| a.default_metric().id()).to_vec();
        defaults.sort();
        defaults.dedup();
        assert_eq!(defaults.len(), Anim::ALL.len());
    }

    #[test]
    fn slow_frames_space_the_scene_out() {
        let mut scene = Visualizer::new();
        scene.motion = Motion::Smooth;
        scene.probe_at = Instant::now() + Duration::from_secs(60);
        // Quick frames: the setting's own pace.
        for _ in 0..8 {
            scene.note_cost(Duration::from_millis(1));
        }
        assert_eq!(scene.frame_interval(true), Duration::from_millis(100));
        // Slow ones: a twentieth of the time at most, up to five seconds apart.
        for _ in 0..40 {
            scene.note_cost(Duration::from_millis(30));
        }
        let wait = scene.frame_interval(true);
        assert!(wait >= Duration::from_millis(550) && wait <= Duration::from_millis(600));
        for _ in 0..40 {
            scene.note_cost(Duration::from_secs(1));
        }
        assert_eq!(scene.frame_interval(true), Duration::from_secs(5));
    }

    #[test]
    fn a_probe_frame_comes_at_once_and_its_cost_counts() {
        let mut scene = Visualizer::new();
        // The default pace, whatever is saved in Settings on this computer.
        scene.motion = Motion::Calm;
        scene.probe_at = Instant::now();
        scene.note_cost(Duration::from_millis(1));
        assert!(scene.probing);
        assert_eq!(scene.frame_interval(true), Duration::ZERO);
        // The probe waited 100 ms for the frame before it: frames are slow to finish.
        scene.note_cost(Duration::from_millis(100));
        assert!(!scene.probing && scene.probe_at > Instant::now());
        assert_eq!(scene.frame_interval(true), Duration::from_secs(2));
    }

    #[test]
    fn assignments_are_all_or_nothing() {
        assert_eq!(
            parse_assignments(&["orb=gpu", "comets=off", "stream=network"]),
            Ok(vec![
                (Anim::Orb, Some(Metric::Gpu)),
                (Anim::Comets, None),
                (Anim::Stream, Some(Metric::Net)),
            ])
        );
        assert_eq!(parse_assignments(&["orb=gpu", "moon=cpu"]), Err("moon=cpu"));
        assert_eq!(parse_assignments(&["orb=fan"]), Err("orb=fan"));
        assert_eq!(parse_assignments(&["orb"]), Err("orb"));
    }

    #[test]
    fn fluid_motion_draws_with_every_picture_unless_frames_are_slow() {
        let mut scene = Visualizer::new();
        scene.motion = Motion::Fluid;
        scene.probe_at = Instant::now() + Duration::from_secs(60);
        for _ in 0..8 {
            scene.note_cost(Duration::from_millis(1));
        }
        // A frame costs 1 ms: a quarter of the window's time allows one every 4 ms,
        // so the screen's own pace is what sets it.
        assert!(scene.frame_interval(true) <= Duration::from_millis(4));
        // Slow frames: a quarter of the time at most.
        for _ in 0..40 {
            scene.note_cost(Duration::from_millis(20));
        }
        let wait = scene.frame_interval(true);
        assert!(
            wait >= Duration::from_millis(75) && wait <= Duration::from_millis(80),
            "{wait:?}"
        );
        // Behind other windows, twice a second at most, as for every setting.
        scene.cost = Duration::ZERO;
        assert_eq!(scene.frame_interval(false), Duration::from_millis(500));
    }

    #[test]
    fn free_motion_stays_in_range_and_the_parts_move_apart() {
        let mut lowest = f32::MAX;
        let mut highest = f32::MIN;
        let mut apart = 0.;
        for step in 0..6000 {
            let clock = step as f32 * 0.1;
            let levels: Vec<f32> = (0..6).map(|i| free_level(i, clock)).collect();
            for level in &levels {
                lowest = lowest.min(*level);
                highest = highest.max(*level);
            }
            apart += (levels[0] - levels[3]).abs();
        }
        // It rises and settles over a wide range, but never stops nor runs flat out.
        assert!(lowest > 0.05 && lowest < 0.25, "{lowest}");
        assert!(highest > 0.75 && highest < 0.95, "{highest}");
        // And the parts aren't in step with one another.
        assert!(apart / 6000. > 0.1, "{apart}");
    }

    #[test]
    fn free_motion_ignores_the_computer_and_shows_every_part() {
        let mut scene = Visualizer::new();
        scene.drive = Drive::Free;
        scene.map = [None; 6];
        for _ in 0..40 {
            scene.last = Instant::now() - Duration::from_millis(250);
            scene.advance();
        }
        assert!(scene.frame().on.iter().all(|on| *on));
        assert!(
            scene.level.iter().all(|level| *level > 0.05),
            "{:?}",
            scene.level
        );
        assert_eq!(Drive::parse("free"), Some(Drive::Free));
        assert_eq!(Drive::parse("readings"), Some(Drive::Readings));
        assert_eq!(Drive::parse("loud"), None);
    }

    #[test]
    fn mixing_runs_from_one_colour_to_the_other() {
        let (a, b) = (theme::c(0x000000), theme::c(0xFFFFFF));
        let half = Rgba::from(mix(a, b, 0.5));
        assert!((half.r - 0.5).abs() < 0.01 && (half.b - 0.5).abs() < 0.01);
        assert_eq!(Rgba::from(mix(a, b, 0.)), Rgba::from(a));
    }
}

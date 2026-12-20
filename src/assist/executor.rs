use super::*;
use action::{Action, ValidatedBatch};
use frame::{DisplayEpoch, DisplayId, Frame, FrameId, Rect};
use platform::{Desktop, Snapshot};
use workflow::Step;

/// Only this module can mint a permit. The backend consumes it by value and
/// cannot substitute a different frame or action after review.
pub(super) struct Permit<'a> {
    snapshot: &'a Snapshot,
    action: &'a Action,
    issued: Instant,
}

impl<'a> Permit<'a> {
    pub(super) fn consume(self) -> Result<(&'a Snapshot, &'a Action), String> {
        check()?;
        if self.issued.elapsed() > Duration::from_secs(2) {
            return Err("Expired input approval.".into());
        }
        Ok((self.snapshot, self.action))
    }
}

pub(super) struct Run<'a> {
    pub handoff: bool,
    pub session: &'a mut Session,
    pub root: &'a std::path::Path,
    pub desktop: &'a Desktop,
    pub review: &'a dyn Fn(String) -> bool,
    pub progress: &'a dyn Fn(String) -> bool,
}

fn now() -> u64 {
    START.elapsed().as_millis() as u64
}

#[cfg(target_os = "linux")]
fn controls(s: &Snapshot) -> Result<targeting::Snapshot, String> {
    let bounds = Rect {
        x: s.origin.0,
        y: s.origin.1,
        width: s.image.width(),
        height: s.image.height(),
    };
    let frame = Frame::full(
        FrameId(now() + 1),
        DisplayId(s.display as u64 + 1),
        DisplayEpoch(1),
        now(),
        bounds,
        Some(s.window.into()),
    )?;
    let mut controls = access::controls(s.pid)?;
    if controls
        .iter()
        .any(|c| c.focused && c.rect.clip(bounds) != Some(c.rect))
    {
        return Err("The focused control is outside this display.".into());
    }
    controls.retain(|c| c.rect.clip(bounds) == Some(c.rect));
    Ok(targeting::Snapshot {
        frame,
        process: s.pid,
        window: s.window.into(),
        generation: s.window.into(),
        controls,
    })
}

#[cfg(not(target_os = "linux"))]
fn controls(_: &Snapshot) -> Result<targeting::Snapshot, String> {
    Err("No accessibility adapter for this platform.".into())
}

pub(super) fn pause(ms: u64) -> Result<(), String> {
    let end = Instant::now() + Duration::from_millis(ms);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        check()?;
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
    check()
}

fn grid(s: &Snapshot, rect: Rect) -> Result<(f64, f64), String> {
    let p = rect.center().ok_or("Empty target.")?;
    Ok((
        1000. * f64::from(p.x - s.origin.0) / f64::from(s.image.width()),
        1000. * f64::from(p.y - s.origin.1) / f64::from(s.image.height()),
    ))
}

fn require_user(name: &str) -> bool {
    let label = name.to_lowercase();
    [
        "password",
        "passcode",
        "security code",
        "credit card",
        "card number",
        "cvv",
        "one-time code",
        "authentication required",
        "authorize payment",
        "recovery phrase",
        "private key",
        "unlock keyring",
        "administrator privileges",
    ]
    .iter()
    .any(|s| label.contains(s))
}

fn check_input(a: &Action, map: &targeting::Snapshot, pointer: (i32, i32)) -> Result<(), String> {
    let focused = map
        .controls
        .iter()
        .filter(|c| c.focused)
        .collect::<Vec<_>>();
    if focused
        .iter()
        .any(|c| c.secure || !c.enabled || !c.visible || require_user(&c.name))
    {
        return Err("Unsafe focused control.".into());
    }
    match a {
        Action::Press { .. } | Action::Type { .. } => {
            if focused.len() != 1 || !focused[0].actionable {
                return Err("Need a single focused input control.".into());
            }
        }
        Action::Click { x, y }
        | Action::DoubleClick { x, y }
        | Action::RightClick { x, y }
        | Action::Scroll { x, y, .. } => {
            let point = match (x, y) {
                (Some(x), Some(y)) => map.frame.grid_xy(*x, *y).ok_or("Outside target.")?,
                (None, None) => frame::DesktopPx {
                    x: pointer.0,
                    y: pointer.1,
                },
                _ => return Err("Incomplete position.".into()),
            };
            if require_user(&map.hit(point)?.name) {
                return Err("This control requires the user.".into());
            }
        }
        _ => {}
    }
    Ok(())
}

fn describe(a: &Action) -> String {
    match a {
        Action::Type { text } => format!("Type {} characters (hidden)", text.chars().count()),
        Action::Label { .. } => "Draw a label".into(),
        Action::Record { seconds } => {
            format!("Record this display for {seconds}s to a private GIF in assist/recordings")
        }
        _ => format!("{a:?}"),
    }
}

impl Run<'_> {
    fn approve(&self, s: &Snapshot, message: String) -> Result<Snapshot, String> {
        check()?;
        publish(&s.image)?;
        let start = Instant::now();
        if !(self.review)(format!(
            "Display {}, window {}, PID {}: {message}{}",
            s.display,
            s.window,
            s.pid,
            if self.handoff {
                " · Switch back to the target within 3s after approval."
            } else {
                ""
            }
        )) || start.elapsed() > Duration::from_secs(30)
        {
            return Err("Review declined or expired.".into());
        }
        check()?;
        if self.handoff {
            pause(3000)?;
        }
        let fresh = self.desktop.observe(Some(s.display))?;
        if !s.same_target(&fresh, self.handoff) {
            return Err("The desktop changed during review. Request a fresh observation.".into());
        }
        Ok(fresh)
    }

    pub fn execute(
        &mut self,
        mut observed: Snapshot,
        text: &str,
        mut numbers: Option<targeting::Numbers>,
        steps: Option<Vec<Step>>,
        context: &commands::Context<'_>,
    ) -> Result<String, String> {
        check()?;
        if text == "observe" {
            publish(&observed.image)?;
            return Ok(format!(
                "Display {}: {}×{}, window {}, PID {}.",
                observed.display,
                observed.image.width(),
                observed.image.height(),
                observed.window,
                observed.pid
            ));
        }
        if matches!(text, "controls" | "show numbers") {
            let map = controls(&observed)?;
            let numbers = targeting::Numbers::new(&map, now());
            let mut list = Vec::new();
            for (i, c) in numbers.entries().iter().enumerate() {
                let p = c.rect.center().ok_or("Empty control.")?;
                marks::number(
                    &mut observed.image,
                    p.x - observed.origin.0,
                    p.y - observed.origin.1,
                    i + 1,
                );
                list.push(format!(
                    "{}: {} {}",
                    i + 1,
                    c.role.escape_debug(),
                    c.name.escape_debug()
                ));
            }
            publish(&observed.image)?;
            self.session.numbers = Some(numbers);
            return Ok(list.join("\n"));
        }
        #[cfg(feature = "assist-ocr")]
        if let Some(name) = text.strip_prefix("read ") {
            let labels = ocr::labels(&observed.image, observed.origin)?;
            let mut matches = labels.iter().filter(|l| l.text.eq_ignore_ascii_case(name));
            let label = matches.next().ok_or("No exact text match.")?;
            if matches.next().is_some() {
                return Err("Ambiguous text match.".into());
            }
            let (x, y) = grid(&observed, label.rect)?;
            marks::draw(
                &mut observed.image,
                &Action::Label {
                    text: name.into(),
                    x,
                    y,
                },
            )?;
            publish(&observed.image)?;
            return Ok(format!("Mark: read-only OCR at {x:.1}, {y:.1}"));
        }
        if let Some(name) = text.strip_prefix("point ") {
            let rect = controls(&observed)?.point(name, &[])?;
            let (x, y) = grid(&observed, rect)?;
            marks::draw(
                &mut observed.image,
                &Action::Label {
                    text: name.into(),
                    x,
                    y,
                },
            )?;
            publish(&observed.image)?;
            return Ok(format!("Mark: {x:.1}, {y:.1}"));
        }
        let steps = if let Some(steps) = steps {
            steps
        } else if let Some(prompt) = text
            .strip_prefix("ask ")
            .or_else(|| text.strip_prefix("follow "))
        {
            let mut client = if text.starts_with("follow ") {
                self.session
                    .planner
                    .take()
                    .ok_or("No active visual task. Start with ask.")?
            } else {
                planner::Planner::from_env()?
            };
            let origin = client.origin();
            let screen = controls(&observed)?;
            if screen
                .controls
                .iter()
                .any(|c| c.visible && (c.secure || require_user(&c.name)))
            {
                return Err("Cannot share a screen containing sensitive controls.".into());
            }
            observed = self.approve(
                &observed,
                format!("Share this screenshot and prompt with {origin}?"),
            )?;
            let decision = client.observe(prompt, &observed.image)?;
            self.session.planner = Some(client);
            match decision {
                planner::Decision::Answer(answer) => return Ok(answer),
                planner::Decision::Actions(batch) => {
                    batch.actions().iter().cloned().map(Step::Act).collect()
                }
            }
        } else if let Some(name) = text.strip_prefix("click ") {
            vec![Step::Click(name.into())]
        } else {
            vec![Step::Act(
                commands::parse_with_context(text, "en", context)?
                    .ok_or("Unknown command. Use help or ask PROMPT.")?,
            )]
        };
        // Check the entire plan before the first effect, including workflow steps.
        let actions = steps
            .iter()
            .filter_map(|s| match s {
                Step::Act(a) => Some(a.clone()),
                Step::Click(_) => Some(Action::Click { x: None, y: None }),
                _ => None,
            })
            .collect::<Vec<_>>();
        if !actions.is_empty() {
            ValidatedBatch::with_support(actions, |a| {
                matches!(
                    a,
                    Action::Wait { .. }
                        | Action::Label { .. }
                        | Action::Box { .. }
                        | Action::Line { .. }
                        | Action::Record { .. }
                        | Action::CopyRegion { .. }
                ) || self.desktop.supports(a)
                    || available(a)
            })?;
        }
        let mut result = "Completed.".to_string();
        let deadline = Instant::now() + Duration::from_secs(120);
        for (index, step) in steps.iter().enumerate() {
            check()?;
            if Instant::now() >= deadline {
                return Err("Task deadline reached.".into());
            }
            if index != 0 {
                let current = self.desktop.observe(Some(observed.display))?;
                if !observed.same_context(&current) {
                    return Err("Target or user activity changed.".into());
                }
                observed = current;
            }
            result = self
                .step(&mut observed, step, &mut numbers, (index + 1, steps.len()))
                .map_err(|e| format!("Step {}: {e}", index + 1))?;
        }
        if let [Step::Act(a)] = steps.as_slice() {
            self.session.scroll =
                commands::ScrollMemory::after_success(a, context.target, START.elapsed());
        }
        Ok(result)
    }

    fn step(
        &self,
        s: &mut Snapshot,
        step: &Step,
        numbers: &mut Option<targeting::Numbers>,
        position: (usize, usize),
    ) -> Result<String, String> {
        let mut named = None;
        let action = match step {
            Step::Expect(name) | Step::WaitFor(name) => {
                let start = Instant::now();
                loop {
                    if controls(s)?.named(name).is_ok() {
                        return Ok("Expectation met.".into());
                    }
                    if matches!(step, Step::Expect(_)) || start.elapsed() > Duration::from_secs(5) {
                        return Err("Expected control not found.".into());
                    }
                    pause(150)?;
                    let current = self.desktop.observe(Some(s.display))?;
                    if !s.same_context(&current) {
                        return Err("Target changed.".into());
                    }
                    *s = current;
                }
            }
            Step::Click(name) => {
                let map = controls(s)?;
                let control = if let Ok(n) = name.parse() {
                    numbers
                        .take()
                        .ok_or("Request show numbers first.")?
                        .take(n, &map, now())?
                } else {
                    map.named(name)?.clone()
                };
                let (x, y) = grid(s, control.rect)?;
                named = Some((map, control));
                Action::Click {
                    x: Some(x),
                    y: Some(y),
                }
            }
            Step::Act(a) => a.clone(),
        };
        match &action {
            #[cfg(target_os = "linux")]
            Action::Open { text } => {
                self.approve(s, describe(&action))?;
                launch::activate(text)?;
                return Ok("Application activation requested.".into());
            }
            Action::Wait { ms } => pause(*ms)?,
            Action::Label { .. } | Action::Box { .. } | Action::Line { .. } => {
                marks::draw(&mut s.image, &action)?;
                publish(&s.image)?;
                return Ok("Mark: annotated preview.".into());
            }
            Action::CopyRegion { .. } => {
                let image = marks::crop(&s.image, &action)?;
                #[cfg(target_os = "linux")]
                if !self.session.owner.starts_with("cli:") {
                    self.approve(s, "Replace clipboard with this region?".into())?;
                    clipboard::copy(image.clone())?;
                    publish(&image)?;
                    return Ok("Copied region to the clipboard.".into());
                }
                publish(&image)?;
                return Ok("Region preview only; clipboard unchanged.".into());
            }
            Action::Record { seconds } => {
                *s = self.approve(s, describe(&action))?;
                let start = Instant::now();
                let mut previous = None;
                return record::record(self.root, *seconds, || {
                    let remaining = u64::from(*seconds).saturating_sub(start.elapsed().as_secs());
                    if previous != Some(remaining) {
                        if !(self.progress)(format!(
                            "Recording display {} · {remaining}s left. Stop cancels.",
                            s.display
                        )) {
                            return Err("Recording client closed.".into());
                        }
                        previous = Some(remaining);
                    }
                    let next = self.desktop.observe(Some(s.display))?;
                    if !s.same_context(&next) {
                        return Err("Recording target changed.".into());
                    }
                    Ok(next.image)
                });
            }
            _ => {
                let map = controls(s)?;
                if s.pid == 0
                    || s.pid == std::process::id()
                    || map.controls.iter().any(|c| c.focused && c.secure)
                {
                    return Err("Unsafe or unknown input target.".into());
                }
                check_input(&action, &map, s.pointer)?;
                let description = match &action {
                    Action::Type { text }
                        if text.chars().count() > 160
                            || text.chars().any(char::is_control)
                            || require_user(text) =>
                    {
                        return Err("Enter sensitive, long or multiline text manually.".into());
                    }
                    Action::Type { text } => format!("Type “{}”", text.escape_debug()),
                    _ => describe(&action),
                };
                let summary = format!("Step {}/{}: {description}", position.0, position.1);
                let fresh = self.approve(s, summary)?;
                let current = controls(&fresh)?;
                check_input(&action, &current, fresh.pointer)?;
                if let Some((original, control)) = named {
                    original.verify(&control, &current)?
                }
                if map.controls != current.controls {
                    return Err("Controls changed.".into());
                }
                self.desktop.inject(
                    Permit {
                        snapshot: &fresh,
                        action: &action,
                        issued: Instant::now(),
                    },
                    &CANCEL,
                )?;
                let after = self.desktop.observe(Some(fresh.display))?;
                if position.0 < position.1
                    && (fresh.window != after.window || fresh.pid != after.pid)
                {
                    return Err("Target changed after input. Remaining steps cancelled.".into());
                }
                *s = after;
            }
        }
        Ok("Completed.".into())
    }
}

fn available(action: &Action) -> bool {
    #[cfg(target_os = "linux")]
    if let Action::Open { text } = action {
        return launch::available(text);
    }
    let _ = action;
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_hides_typed_content() {
        let summary = describe(&Action::Type {
            text: "private".into(),
        });
        assert!(!summary.contains("private"));
        assert!(summary.contains('7'));
    }

    #[test]
    fn sensitive_field_names_require_manual_interaction() {
        for name in [
            "Card Number",
            "One-time code",
            "Administrator privileges",
            "Password:",
        ] {
            assert!(require_user(name));
        }
        assert!(!require_user("Project title"));
    }
}

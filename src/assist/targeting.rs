//! Local matches are evidence for review, never permission to inject input.
use super::frame::{DesktopPx, Frame, Rect};
use std::collections::HashSet;

const MAX_NODES: usize = 4096;
const MAX_TEXT: usize = 4096;
const NUMBER_LIFETIME_MS: u64 = 20_000;
const MISSING: &str = "No matching visible target.";
const AMBIGUOUS: &str = "More than one target matches.";
const CHANGED: &str = "The desktop target changed. Request a new observation.";

/// The observer supplies clipped desktop rectangles and marks occluded controls invisible.
/// An unknown identity (zero) can be marked but cannot be used for input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Control {
    pub id: u64,
    pub name: String,
    pub role: String,
    pub rect: Rect,
    pub enabled: bool,
    pub visible: bool,
    pub secure: bool,
    pub actionable: bool,
    pub focused: bool,
}
impl Control {
    fn candidate(&self) -> bool {
        self.id != 0
            && self.visible
            && self.enabled
            && self.actionable
            && !self.secure
            && !self.role.trim().is_empty()
    }
}

/// Generation identifies the accessibility map, not a capture sequence number. Change it
/// on window replacement even when the OS reuses the window or process identifier.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub frame: Frame,
    pub process: u32,
    pub window: u64,
    pub generation: u64,
    pub controls: Vec<Control>,
}

/// Only pass labels from this exact capture. OCR has no control identity or action path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcrLabel {
    pub text: String,
    pub rect: Rect,
}

fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
fn query(text: &str) -> Result<String, &'static str> {
    if text.len() > MAX_TEXT || text.trim().is_empty() {
        return Err("Provide a short, nonempty label.");
    }
    Ok(normalized(text))
}
fn unique<T>(mut matches: impl Iterator<Item = T>) -> Result<Option<T>, &'static str> {
    let first = matches.next();
    if matches.next().is_some() {
        return Err(AMBIGUOUS);
    }
    Ok(first)
}

impl Snapshot {
    fn validate(&self) -> Result<(), &'static str> {
        let mut seen = HashSet::new();
        if !self.frame.valid()
            || self.frame.source_window.is_some_and(|w| w != self.window)
            || self.controls.len() > MAX_NODES
            || self.controls.iter().any(|c| {
                c.name.len() > MAX_TEXT
                    || c.role.len() > MAX_TEXT
                    || (c.id != 0 && !seen.insert(c.id))
                    || (c.visible && c.rect.clip(self.frame.crop) != Some(c.rect))
            })
        {
            return Err("Incomplete or inconsistent control map.");
        }
        Ok(())
    }
    fn identified(&self) -> Result<(), &'static str> {
        self.validate()?;
        if self.window == 0 || self.process == 0 || self.generation == 0 {
            return Err("Unknown foreground window.");
        }
        Ok(())
    }
    fn at(&self, p: DesktopPx) -> Result<&Control, &'static str> {
        // A disabled or secure control must not allow a click through to a control underneath.
        unique(
            self.controls
                .iter()
                .filter(|c| c.visible && (c.actionable || c.secure) && c.rect.contains(p)),
        )?
        .filter(|c| c.candidate())
        .ok_or(MISSING)
    }
    pub fn hit(&self, p: DesktopPx) -> Result<&Control, &'static str> {
        self.identified()?;
        self.at(p)
    }
    /// Reject even a one-pixel overlap with another target or a protected field.
    pub fn drag_target(&self, start: DesktopPx, end: DesktopPx) -> Result<&Control, &'static str> {
        let target = self.hit(start)?;
        let width = start.x.abs_diff(end.x);
        let height = start.y.abs_diff(end.y);
        if !(4..=2048).contains(&width.max(height)) || self.hit(end)? != target {
            return Err("Drag must stay inside one control and span 4–2048 pixels.");
        }
        let bounds = Rect {
            x: start.x.min(end.x),
            y: start.y.min(end.y),
            width: width + 1,
            height: height + 1,
        };
        if self.controls.iter().any(|c| {
            c.id != target.id
                && c.visible
                && (c.actionable || c.secure)
                && c.rect.clip(bounds).is_some()
        }) {
            return Err("Drag crosses another control.");
        }
        Ok(target)
    }
    fn at_center(&self, c: &Control) -> bool {
        c.rect.center().and_then(|p| self.at(p).ok()) == Some(c)
    }
    pub fn require_absent(&self, text: &str) -> Result<(), &'static str> {
        self.identified()?;
        let name = query(text)?;
        if self.controls.iter().any(|c| normalized(&c.name) == name) {
            return Err("The expected control is already present.");
        }
        Ok(())
    }
    pub fn named(&self, text: &str) -> Result<&Control, &'static str> {
        self.identified()?;
        let name = query(text)?;
        unique(
            self.controls
                .iter()
                .filter(|c| c.candidate() && normalized(&c.name) == name),
        )?
        .filter(|c| self.at_center(c))
        .ok_or(MISSING)
    }
    /// Re-resolve against a fresh observation after review. The caller checks frame age
    /// and content in addition to the semantic identity checked here.
    pub fn verify(&self, control: &Control, current: &Self) -> Result<(), &'static str> {
        self.identified()?;
        current.identified()?;
        if self.frame.id.0 >= current.frame.id.0
            || self.frame.captured_ms > current.frame.captured_ms
            || !self.frame.same_geometry(current.frame)
            || self.process != current.process
            || self.window != current.window
            || self.generation != current.generation
            || current.frame.captured_ms < self.frame.captured_ms
            || self.controls != current.controls
            || !self.at_center(control)
            || !current.at_center(control)
        {
            return Err(CHANGED);
        }
        Ok(())
    }
    /// Marks may identify static text. Ambiguous accessibility data is never silently
    /// replaced by OCR, and an OCR mark is returned only as a rectangle.
    pub fn point(&self, text: &str, ocr: &[OcrLabel]) -> Result<Rect, &'static str> {
        self.validate()?;
        let name = query(text)?;
        if let Some(c) = unique(
            self.controls
                .iter()
                .filter(|c| c.visible && !c.secure && normalized(&c.name) == name),
        )? {
            return self.markable(c.rect);
        }
        let (w, h) = self.frame.image_size();
        if !ocr.is_empty()
            && (u64::from(w) * u64::from(h) > 4_000_000
                || ocr.len() > MAX_NODES
                || ocr.iter().any(|l| {
                    l.text.len() > MAX_TEXT || l.rect.clip(self.frame.crop) != Some(l.rect)
                }))
        {
            return Err("Invalid or oversized OCR result.");
        }
        let label = unique(ocr.iter().filter(|l| normalized(&l.text) == name))?.ok_or(MISSING)?;
        self.markable(label.rect)
    }
    fn markable(&self, rect: Rect) -> Result<Rect, &'static str> {
        if self
            .controls
            .iter()
            .any(|c| c.visible && c.secure && c.rect.clip(rect).is_some())
        {
            return Err("Cannot mark a secure field.");
        }
        Ok(rect)
    }
}

/// One-based, single-use choices. Drop the map on Stop or an unrelated request.
pub struct Numbers {
    original: Option<Snapshot>,
    created_ms: u64,
    entries: Vec<Control>,
}
impl Numbers {
    pub fn new(snapshot: &Snapshot, now_ms: u64) -> Self {
        let mut entries = Vec::new();
        if snapshot.identified().is_ok() && snapshot.frame.fresh(now_ms, NUMBER_LIFETIME_MS) {
            let mut candidates: Vec<_> =
                snapshot.controls.iter().filter(|c| c.candidate()).collect();
            candidates.sort_unstable_by_key(|c| (c.rect.y, c.rect.x, c.id));
            entries.extend(
                candidates
                    .into_iter()
                    .filter(|c| snapshot.at_center(c))
                    .take(48)
                    .cloned(),
            );
        }
        Self {
            original: (!entries.is_empty()).then(|| snapshot.clone()),
            created_ms: now_ms,
            entries,
        }
    }
    pub fn entries(&self) -> &[Control] {
        &self.entries
    }
    /// Even a rejected choice invalidates this map. A successful choice still needs review.
    pub fn take(
        &mut self,
        n: usize,
        current: &Snapshot,
        now_ms: u64,
    ) -> Result<Control, &'static str> {
        let entries = std::mem::take(&mut self.entries);
        let original = self.original.take().ok_or("Unknown target number.")?;
        if !matches!(
            now_ms.checked_sub(self.created_ms),
            Some(0..NUMBER_LIFETIME_MS)
        ) || !original.frame.fresh(now_ms, NUMBER_LIFETIME_MS)
        {
            return Err("The numbered choices expired.");
        }
        let c = n
            .checked_sub(1)
            .and_then(|i| entries.get(i))
            .ok_or("Unknown target number.")?;
        if current.frame.captured_ms < self.created_ms
            || !current.frame.fresh(now_ms, NUMBER_LIFETIME_MS)
        {
            return Err(CHANGED);
        }
        original.verify(c, current)?;
        Ok(c.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::super::frame::{DisplayEpoch, DisplayId, FrameId};
    use super::*;
    #[test]
    fn an_ambiguous_or_disabled_control_is_not_absent() {
        let mut s = snapshot();
        assert!(s.require_absent("Continue").is_ok());
        s.controls[0].enabled = false;
        assert!(s.require_absent("send now").is_err());
        s.controls[0].enabled = true;
        s.controls[0].name = "Continue".into();
        assert!(s.named("Continue").is_ok());
        let mut duplicate = s.controls[0].clone();
        duplicate.id += 1;
        s.controls.push(duplicate);
        assert!(s.named("Continue").is_err());
        assert!(s.require_absent("Continue").is_err());
    }

    fn snapshot() -> Snapshot {
        let frame = Frame::full(
            FrameId(1),
            DisplayId(2),
            DisplayEpoch(3),
            10,
            Rect {
                x: -100,
                y: 0,
                width: 800,
                height: 600,
            },
            Some(4),
        )
        .unwrap();
        Snapshot {
            frame,
            process: 5,
            window: 4,
            generation: 6,
            controls: vec![Control {
                id: 7,
                name: "Send  now".into(),
                role: "button".into(),
                rect: Rect {
                    x: -80,
                    y: 30,
                    width: 20,
                    height: 10,
                },
                enabled: true,
                visible: true,
                secure: false,
                actionable: true,
                focused: false,
            }],
        }
    }
    #[test]
    fn drag_rejects_crossings_even_with_safe_endpoints() {
        let mut s = snapshot();
        let from = DesktopPx { x: -80, y: 31 };
        let to = DesktopPx { x: -61, y: 35 };
        assert_eq!(s.drag_target(from, to).unwrap().id, 7);
        assert!(s.drag_target(from, from).is_err());
        assert!(s.drag_target(from, DesktopPx { x: -60, y: 32 }).is_err());
        let mut secret = s.controls[0].clone();
        secret.id = 8;
        secret.secure = true;
        secret.actionable = false;
        secret.rect.x = -70;
        secret.rect.width = 1;
        s.controls.push(secret);
        assert!(s.hit(from).is_ok() && s.hit(to).is_ok());
        assert!(s.drag_target(from, to).is_err());
    }

    #[test]
    fn names_and_hit_testing_fail_closed() {
        let mut s = snapshot();
        assert_eq!(s.named(" SEND\tnow ").unwrap().id, 7);
        assert!(s.named("Send").is_err());
        assert!(s.named(" ").is_err());
        assert!(s.hit(DesktopPx { x: -60, y: 30 }).is_err());
        assert!(s.hit(DesktopPx { x: -80, y: 30 }).is_ok());
        let mut other = s.controls[0].clone();
        other.id = 8;
        other.rect.x = 50;
        s.controls.push(other);
        assert_eq!(s.named("send now"), Err(AMBIGUOUS));
        s.controls[1].visible = false;
        assert!(s.named("send now").is_ok());
        s.controls[1].visible = true;
        s.controls[1].rect.x = -80;
        s.controls[1].enabled = false;
        assert!(s.named("send now").is_err());
        assert!(Numbers::new(&s, 10).entries().is_empty());
    }
    #[test]
    fn invalid_or_unknown_identity_is_not_actionable() {
        for change in 0..10 {
            let mut s = snapshot();
            let c = &mut s.controls[0];
            match change {
                0 => c.secure = true,
                1 => c.visible = false,
                2 => c.actionable = false,
                3 => c.enabled = false,
                4 => c.id = 0,
                5 => s.process = 0,
                6 => s.window = 9,
                7 => c.rect.x = -101,
                8 => c.role.clear(),
                _ => s.controls.push(s.controls[0].clone()),
            }
            assert!(s.named("send now").is_err());
            assert!(s.hit(DesktopPx { x: -70, y: 35 }).is_err());
            assert!(Numbers::new(&s, 10).entries().is_empty());
        }
    }
    #[test]
    fn refetch_rejects_changed_evidence_including_reused_ids() {
        let s = snapshot();
        let c = &s.controls[0];
        let mut fresh = s.clone();
        fresh.frame.id = FrameId(8);
        fresh.frame.captured_ms = 11;
        assert!(s.verify(c, &fresh).is_ok());
        for change in 0..11 {
            let mut t = fresh.clone();
            match change {
                0 => t.generation += 1,
                1 => t.process += 1,
                2 => t.window += 1,
                3 => t.frame.epoch = DisplayEpoch(99),
                4 => t.controls[0].rect.x += 1,
                5 => t.controls[0].focused = true,
                6 => t.controls[0].id += 1,
                7 => t.controls[0].name.clear(),
                8 => t.controls[0].secure = true,
                9 => t.frame.display = DisplayId(99),
                _ => t.frame.captured_ms = 9,
            }
            assert!(s.verify(c, &t).is_err());
            assert!(Numbers::new(&s, 10).take(1, &t, 11).is_err());
        }
    }
    #[test]
    fn stable_numbering_expiry_and_consumption() {
        let mut s = snapshot();
        let c = s.controls.pop().unwrap();
        for i in (1..=50).rev() {
            let mut item = c.clone();
            item.id = i;
            item.rect.y = (i as i32) * 10;
            s.controls.push(item);
        }
        let mut numbers = Numbers::new(&s, 10);
        assert_eq!(numbers.entries().len(), 48);
        let mut fresh = s.clone();
        fresh.frame.id = FrameId(2);
        fresh.frame.captured_ms = 20009;
        assert_eq!(numbers.take(48, &fresh, 20009).unwrap().id, 48);
        assert!(numbers.take(1, &s, 20009).is_err());
        for (n, now) in [(1, 20010), (1, 9), (0, 10), (49, 10), (usize::MAX, 10)] {
            let mut numbers = Numbers::new(&s, 10);
            assert!(numbers.take(n, &s, now).is_err());
            assert!(numbers.entries().is_empty());
        }
    }
    #[test]
    fn replay_and_map_drift_consume_the_choice() {
        let s = snapshot();
        let mut fresh = s.clone();
        fresh.frame.id = FrameId(2);
        fresh.frame.captured_ms = 12;
        let mut changed = fresh.clone();
        let mut extra = s.controls[0].clone();
        extra.id += 1;
        extra.rect.y = 0;
        changed.controls.push(extra);
        assert_eq!(s.verify(&s.controls[0], &changed), Err(CHANGED));
        let mut older = fresh.clone();
        older.frame.id = FrameId(0);
        for stale in [&s, &changed, &older] {
            let mut numbers = Numbers::new(&s, 10);
            assert_eq!(numbers.take(1, stale, 12), Err(CHANGED));
            assert!(numbers.take(1, &fresh, 12).is_err());
        }
        assert!(Numbers::new(&s, 13).take(1, &fresh, 13).is_err());
        assert!(Numbers::new(&s, 11).take(1, &fresh, 20011).is_err());
    }
    #[test]
    fn static_labels_cannot_mark_over_password_fields() {
        let mut s = snapshot();
        let mut secure = s.controls[0].clone();
        secure.id += 1;
        secure.secure = true;
        secure.rect.x += 19;
        s.controls.push(secure);
        assert!(s.point("send now", &[]).is_err());
    }
    #[test]
    fn local_whole_label_precedes_ocr_and_ocr_never_resolves_input() {
        let mut s = snapshot();
        s.controls[0].actionable = false;
        let mut l = OcrLabel {
            text: "send now".into(),
            rect: Rect {
                x: 5,
                y: 10,
                width: 50,
                height: 10,
            },
        };
        assert_eq!(
            s.point("send now", &[l.clone(), l.clone()]),
            Ok(s.controls[0].rect)
        );
        l.text = "Öffnen   文件".into();
        assert_eq!(s.point("öffnen 文件", std::slice::from_ref(&l)), Ok(l.rect));
        assert!(s.named("öffnen 文件").is_err());
        assert!(s.point("文件", std::slice::from_ref(&l)).is_err());
        assert_eq!(s.point(&l.text, &[l.clone(), l.clone()]), Err(AMBIGUOUS));
        s.controls[0].secure = true;
        s.controls[0].rect = l.rect;
        assert!(s.point(&l.text, std::slice::from_ref(&l)).is_err());
        s.controls.clear();
        s.frame.bounds.width = 8000;
        s.frame.crop = s.frame.bounds;
        assert!(s.point(&l.text, std::slice::from_ref(&l)).is_err());
    }
}

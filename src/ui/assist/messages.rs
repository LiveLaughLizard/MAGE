//! Localize the executor's framing without translating command arguments or provider text.
use super::locale::{EN, Labels};

// Match the whole template. Interpolated values never become new templates.
fn render(template: &str, translated: &str, text: &str) -> Option<String> {
    let (before, rest) = template.split_once("{seconds}")?;
    let value = text.strip_prefix(before)?;
    let (middle, suffix) = rest.split_once("{destination}").unwrap_or((rest, ""));
    let (seconds, destination) = value.split_once(middle)?;
    if !(1..=30).contains(&seconds.parse::<u8>().ok()?) {
        return None;
    }
    let destination = destination.strip_suffix(suffix)?;
    if suffix.is_empty() && !destination.is_empty() {
        return None;
    }
    Some(
        translated
            .replace("{seconds}", seconds)
            .replace("{destination}", destination),
    )
}

impl Labels {
    pub(super) fn diagnostic(&self, message: String) -> String {
        if let Some((number, cause)) = message
            .strip_prefix("Step ")
            .and_then(|s| s.split_once(": "))
            && number.parse::<usize>().is_ok()
            && let Some(detail) = self.known_error(cause)
        {
            return format!("{} {number}: {detail}", self.step);
        }
        self.known_error(&message)
            .map(str::to_owned)
            .unwrap_or(message)
    }

    fn known_error(&self, message: &str) -> Option<&'static str> {
        Some(match message {
            "Stopped." => self.stopped,
            "Review expired." => self.review_expired,
            "Review declined." => self.denied,
            "Target changed." => self.target_changed,
            "Unknown local action." => self.unknown_action,
            "Workflow already exists." => self.workflow_exists,
            "Workflow changed. Reopen it before saving." => self.workflow_changed,
            "Workflow not found." => self.workflow_missing,
            "Invalid workflow command." => self.invalid_command,
            "Expected 1–8 workflow steps." => self.step_count,
            "Unsupported action." => self.unsupported,
            "Missing command argument." => self.missing_argument,
            "Unsafe or unknown input target." => self.unsafe_target,
            "Enter sensitive, long or multiline text manually." => self.sensitive_text,
            "Another Assist task is active." => self.busy,
            "Disabled or invalid Assist request." => self.invalid_request,
            "No such display." => self.no_display,
            "No microphone audio." => self.no_audio,
            "No frame received." | "No verified monitor frame." => self.no_frame,
            "Portal request timed out." => self.portal_timeout,
            "Review declined or expired."
            | "Microphone restart declined."
            | "Microphone declined."
            | "Speech declined."
            | "Live voice declined."
            | "Duplex voice declined."
            | "Recording declined."
            | "Text sharing declined."
            | "Text session declined." => self.declined,
            "Portal permission revoked or connection lost." => self.revoked,
            "Cannot confirm portal closure. Stop sharing in your desktop controls." => {
                self.close_failed
            }
            "Input blocked: no atomic surface binding." => self.no_binding,
            "Switch to a verified external window during handoff." => self.switch_target,
            "No exact text match." => self.no_match,
            "Unknown command. Use help or ask PROMPT." => self.unknown_command,
            _ => return None,
        })
    }

    pub(super) fn target_text(&self, text: String, review: bool) -> String {
        if review {
            for (template, translated) in [
                (EN.audio_retry, self.audio_retry),
                (EN.send_retry, self.send_retry),
                (EN.local_retry, self.local_retry),
                (EN.live_review, self.live_review),
                (EN.duplex_review, self.duplex_review),
                (EN.listen_review, self.listen_review),
                (EN.local_review, self.local_review),
            ] {
                if let Some(message) = render(template, translated, &text) {
                    return message;
                }
            }
            for (template, translated) in [
                (EN.stream_review, self.stream_review),
                (EN.probe_review, self.probe_review),
                (EN.bind_review, self.bind_review),
            ] {
                if text == template {
                    return translated.into();
                }
            }
            if let Some((prefix, _)) = text.split_once("-second ")
                && let Some(n) = prefix.split_whitespace().last()
                && let Ok(value @ 1..=60) = n.parse::<u8>()
                && text
                    == EN.stream_review.replace(
                        "a 10-second",
                        &format!(
                            "{} {value}-second",
                            if matches!(value, 8 | 11 | 18) {
                                "an"
                            } else {
                                "a"
                            }
                        ),
                    )
            {
                for ten in ["10", "१०", "১০", "૧૦", "۱۰"] {
                    if self.stream_review.contains(ten) {
                        return self.stream_review.replacen(ten, n, 1);
                    }
                }
            }
            if let Some((start, end)) = EN.check_review.split_once("{target}")
                && let Some(target) = text.strip_prefix(start).and_then(|s| s.strip_suffix(end))
            {
                return self.check_review.replace("{target}", target);
            }
        }
        let Some((display, rest)) = text
            .strip_prefix("Display ")
            .and_then(|s| s.split_once(", window "))
        else {
            return text;
        };
        let header = format!("{} {display}, {} ", self.display, self.window);
        if review && let Some((target, body)) = rest.split_once(": ") {
            const HANDOFF: &str = " · Switch back to the target within 3s after approval.";
            let (body, suffix) = match body.strip_suffix(HANDOFF) {
                Some(body) => (body, format!(" · {}", self.after_approval)),
                None => (body, String::new()),
            };
            return format!("{header}{target}: {}{suffix}", self.review_body(body));
        }
        format!("{header}{rest}")
    }

    fn review_body(&self, body: &str) -> String {
        if let Some(rows) = body.strip_prefix(EN.sequence_review) {
            return self.sequence(self.sequence_review, rows);
        }
        if let Some(origin) = body.strip_prefix(EN.share_screen) {
            if let Some(origin) = origin.strip_suffix(EN.mask_warning) {
                return format!("{}{origin}{}", self.share_screen, self.mask_warning);
            }
            return format!("{}{origin}", self.share_screen);
        }
        if body == EN.replace_clipboard {
            return self.replace_clipboard.into();
        }
        if let Some(target) = body.strip_prefix("Switch window to ") {
            return format!("{}: {target}", self.switch_window);
        }
        let Some((position, action)) = body.strip_prefix("Step ").and_then(|s| s.split_once(": "))
        else {
            return self.action(body);
        };
        let mut prefix = format!("{} {position}: ", self.step);
        // A literal can contain curly quotes and even a fake expected effect. Do not
        // search inside it for delimiters. Planner effects on these stay verbatim.
        if !action.starts_with("Type “") && !action.starts_with("Paste “") {
            for (source, change) in [
                (" Expect new control: “", self.new_control),
                (" Expect focus on: “", self.focus_on),
            ] {
                if let Some((description, name)) = action.split_once(source) {
                    return format!(
                        "{prefix}{} {} {change}: “{name}",
                        self.action(description),
                        self.expect
                    );
                }
            }
        }
        prefix.push_str(&self.action(action));
        prefix
    }

    fn action(&self, text: &str) -> String {
        for (source, verb) in [("Type ", self.type_text), ("Paste ", self.paste)] {
            if let Some(arg) = text.strip_prefix(source) {
                if let Some(count) = arg.strip_suffix(" characters (hidden)")
                    && count.parse::<usize>().is_ok()
                {
                    return format!("{verb} {count} {} ({})", self.characters, self.hidden);
                }
                if source == "Paste "
                    && let Some(value) = arg.strip_suffix(EN.paste_warning)
                {
                    return format!("{verb} {value}{}", self.paste_warning);
                }
                return format!("{verb} {arg}");
            }
        }
        if text == EN.label {
            return self.label.into();
        }
        let Some((name, args)) = text.split_once(' ') else {
            return text.into();
        };
        let verb = match name {
            "Click" => self.click,
            "DoubleClick" => self.double_click,
            "RightClick" => self.right_click,
            "Move" => self.move_pointer,
            "Drag" => self.drag,
            "Press" => self.press,
            "Scroll" => self.scroll,
            "Wait" => self.wait,
            "Box" => self.draw_box,
            "Line" => self.draw_line,
            "CopyRegion" => self.copy_region,
            "Show" => self.show,
            "Open" => self.open,
            "Activate" => self.activate,
            "Record" => self.record,
            _ => return text.into(),
        };
        format!("{verb} {args}")
    }

    pub(super) fn workflow_row(&self, row: &str) -> String {
        let Some((index, description)) = row.split_once(". ") else {
            return row.into();
        };
        if index.parse::<usize>().is_err() {
            return row.into();
        }
        let description = match description {
            "type [redacted]" => format!("{} [{}]", self.type_text, self.hidden),
            "click [redacted]" => format!("{} [{}]", self.click, self.hidden),
            "expect [redacted]" => format!("{} [{}]", self.expect, self.hidden),
            "wait for [redacted]" => format!("{} [{}]", self.wait_for, self.hidden),
            "switch window [redacted]" => format!("{} [{}]", self.switch_window, self.hidden),
            "click" => self.click.into(),
            "double_click" => self.double_click.into(),
            "right_click" => self.right_click.into(),
            "drag" => self.drag.into(),
            "move" => self.move_pointer.into(),
            "scroll" => self.scroll.into(),
            "press" => self.press.into(),
            wait if wait.starts_with("wait ") => format!("{} {}", self.wait, &wait[5..]),
            "Click (hidden)" => format!("{} ({})", self.click, self.hidden),
            "SwitchWindow (hidden)" => format!("{} ({})", self.switch_window, self.hidden),
            "Expect (hidden)" => format!("{} ({})", self.expect, self.hidden),
            "WaitFor (hidden)" => format!("{} ({})", self.wait_for, self.hidden),
            _ => self.action(description),
        };
        format!("{index}. {description}")
    }

    fn sequence(&self, heading: &str, rows: &str) -> String {
        let mut result = heading.to_owned();
        for row in rows.split_inclusive('\n') {
            let text = row.trim_end_matches('\n');
            result.push_str(&self.workflow_row(text));
            result.push_str(&row[text.len()..]);
        }
        result
    }

    pub(super) fn progress_text(&self, text: String) -> String {
        if text == EN.sharing {
            return self.sharing.into();
        }
        if text == EN.repeat_now {
            return self.repeat_now.into();
        }
        for (template, translated) in [
            (EN.mic_active, self.mic_active),
            (EN.duplex_active, self.duplex_active),
            (EN.live_active, self.live_active),
            (
                "Local transcription · microphone up to {seconds}s. Stop cancels.",
                self.mic_active,
            ),
        ] {
            if let Some(message) = render(template, translated, &text) {
                return message;
            }
        }
        text
    }

    pub(super) fn preview_text(&self, text: String) -> String {
        if let Some((duration, size)) = text
            .strip_prefix("Verified the portal video source for ")
            .and_then(|rest| rest.strip_suffix(" frame. Input remains disabled."))
            .and_then(|rest| rest.split_once(" and closed the session. Local preview from a "))
            && let Some(seconds) = duration
                .strip_suffix(" seconds")
                .or_else(|| (duration == "1 second").then_some("1"))
            && matches!(seconds.parse::<u8>(), Ok(1..=60))
            && let Some((width, height)) = size.split_once('×')
            && width.parse::<u32>().is_ok()
            && height.parse::<u32>().is_ok()
        {
            return format!("{seconds} s · {size} · {}", self.portal_closed);
        }
        if text == "Display and client verified. Input blocked: no atomic compositor delivery."
            || text
                == "Sway focus and seat activity were stable for one second. Input blocked: no atomic surface binding."
        {
            return self.no_binding.into();
        }
        if text
            == "The portal authorized one monitor and pointer control. Session closed. The probe sends no input."
        {
            return self.portal_closed.into();
        }
        if let Some(body) = text.strip_prefix(EN.dry_run) {
            return match body.strip_prefix(' ') {
                Some(action) => format!("{} {}", self.dry_run, self.action(action)),
                None => format!("{}{body}", self.dry_run),
            };
        }
        if let Some(rows) = text.strip_prefix(EN.workflow) {
            return self.sequence(self.workflow, rows);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::super::locale::labels;

    #[test]
    fn stream_times_preserve_the_review_and_completion_duration() {
        let review = labels("en")
            .stream_review
            .replace("a 10-second", "an 18-second");
        for language in ["de", "bn", "fa", "ne", "gu"] {
            let ui = labels(language);
            let translated = ui.target_text(review.clone(), true);
            assert_ne!(translated, review);
            assert!(translated.contains("18"));
            let warning = format!("{review} Additional restrictions apply.");
            assert_eq!(ui.target_text(warning.clone(), true), warning);
            assert!(ui.preview_text("Verified the portal video source for 1 second and closed the session. Local preview from a 8×4 frame. Input remains disabled.".into()).starts_with("1 s · 8×4"));
        }
    }

    #[test]
    fn backend_templates_keep_opaque_review_values_and_reject_extra_warnings() {
        let ui = labels("de");
        let peer = "ws://127.0.0.1:7777/{seconds}";
        let review = format!(
            "Stream up to 7s of live microphone audio to {peer}, then play a reply aloud? No actions will be performed."
        );
        let localized = ui.target_text(review.clone(), true);
        assert!(localized.contains(peer));
        assert!(localized.contains('7'));
        assert_ne!(localized, review);
        let warning = format!("{review} Additional restrictions apply.");
        assert_eq!(ui.target_text(warning.clone(), true), warning);
        assert_eq!(
            ui.progress_text("Recording again. Repeat the entire phrase now.".into()),
            ui.repeat_now
        );
        assert_eq!(
            ui.diagnostic("Portal request timed out.".into()),
            ui.portal_timeout
        );
        assert_eq!(ui.diagnostic("Live voice declined.".into()), ui.declined);
        assert_eq!(
            ui.diagnostic("No verified monitor frame.".into()),
            ui.no_frame
        );
        let result = "Verified the portal video source for 10 seconds and closed the session. \
                      Local preview from a 320×240 frame. Input remains disabled.";
        assert_eq!(
            ui.preview_text(result.into()),
            format!("10 s · 320×240 · {}", ui.portal_closed)
        );
    }

    #[test]
    #[cfg(feature = "assist-audio")]
    #[ignore = "Use tests/assist-ctc.sh --retake with a configured loopback endpoint."]
    fn actual_declined_voice_reviews_reach_every_locale_without_opening_devices() {
        for command in ["live 3", "duplex 3"] {
            let text = crate::assist::declined_voice_review(command);
            for tag in crate::assist::ACTIVITIES.keys().copied() {
                let translated = labels(tag).target_text(text.clone(), true);
                assert!(translated.contains("127.0.0.1:"), "{tag}");
                if tag != "en" && tag != "en-US" {
                    assert_ne!(translated, text, "{tag}");
                }
            }
        }
    }

    #[test]
    fn detailed_labels_preserve_real_previews_and_redaction_in_every_locale() {
        let source = crate::assist::preview_local("type hello").unwrap();
        assert_eq!(source, "Dry run only: Type 5 characters (hidden)");
        for tag in crate::assist::ACTIVITIES.keys().copied() {
            let ui = labels(tag);
            assert_eq!(
                ui.preview_text(source.clone()),
                format!(
                    "{} {} 5 {} ({})",
                    ui.dry_run, ui.type_text, ui.characters, ui.hidden
                ),
                "{tag}"
            );
            let steps = "\n1. type [redacted]\n2. wait 125 ms";
            let translated = format!(
                "\n1. {} [{}]\n2. {} 125 ms",
                ui.type_text, ui.hidden, ui.wait
            );
            assert_eq!(
                ui.preview_text(format!("Workflow dry run:{steps}")),
                format!("{}{translated}", ui.workflow)
            );
            assert_eq!(
                ui.diagnostic("Step 3: Target changed.".into()),
                format!("{} 3: {}", ui.step, ui.target_changed)
            );
            assert_eq!(
                ui.review_body("Step 2: Type “Click Expect focus on: ”"),
                format!("{} 2: {} “Click Expect focus on: ”", ui.step, ui.type_text)
            );
            assert!(ui.review_body("Step 2: Paste “Hello” via Ctrl+V using the empty X11 clipboard. Other X11 clients may read it. Never paste secrets.").ends_with(ui.paste_warning));
        }
    }
}

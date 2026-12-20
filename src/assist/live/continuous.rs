//! Local endpointing over a single reviewed socket. Never reconnect or replay audio.

use super::*;
use crate::assist::{speak::Playback, speech};
use std::time::Instant;

const MAX_TURNS: usize = 8;
const CANCEL_WAIT: Duration = Duration::from_secs(2);

/// Call only after review of continuous capture, forwarding and audible playback.
/// The result is display text, not a command, a draft to submit or an approval.
pub(super) fn duplex(
    seconds: u8,
    reviewed_destination: &str,
    device: cpal::DeviceId,
    output: &cpal::DeviceId,
    ready: impl FnOnce() -> Result<(), String>,
) -> Result<String, String> {
    if !(1..=30).contains(&seconds) {
        return Err("Choose between 1 and 30 seconds of live voice.".into());
    }
    let url = destination()?;
    if url != reviewed_destination {
        return Err("Live voice destination changed. Review it again.".into());
    }
    let _session = speech::SESSION
        .try_lock()
        .map_err(|_| "Voice capture is busy.")?;
    speech::check_idle()?;
    let duration = Duration::from_secs(u64::from(seconds));
    let playback = Playback::open(output)?;
    crate::runtime::block_on(async {
        let mut capture = None;
        let mut turns = Turns::default();
        let result = tokio::select! {
            biased;
            _ = async {
                while speech::check_idle().is_ok() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            } => Err("Live voice stopped.".to_owned()),
            // Check even during connection setup and blocked socket writes.
            result = async {
                loop {
                    if let Err(error) = playback.check_device() {
                        break error;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            } => Err(result),
            result = tokio::time::timeout(duration, async {
                let mut socket = open(&url).await?;
                playback.check_device()?;
                ready()?;
                let (tx, rx) = mpsc::channel(8);
                capture = Some(tokio::task::spawn_blocking(move || {
                    speech::stream_for(duration, tx, device)
                }));
                exchange(&mut socket, rx, &playback, &mut turns).await
            }) => result.unwrap_or(Ok(())),
        };
        // Drop the socket and receiver before joining, including during a blocked write.
        playback.interrupt();
        if let Some(task) = capture {
            let captured = task.await.map_err(|_| "Microphone task failed.")?;
            result?;
            captured?;
        } else {
            result?;
            return Err("Live voice connection timed out.".into());
        }
        speech::check_idle()?;
        Ok(turns
            .last
            .unwrap_or_else(|| "No completed live reply.".into()))
    })
}

// Three consecutive loud 20 ms blocks start a turn. Suppress quieter speaker
// leakage during playback and its tail. This is not acoustic echo cancellation.
#[derive(Default)]
struct Gate {
    pending: Vec<u8>,
    speaking: bool,
    quiet: usize,
    tail: usize,
}

enum Input {
    Wait,
    Start(Vec<u8>),
    Append(Vec<u8>),
    Commit,
}

impl Gate {
    fn frame(&mut self, bytes: Vec<u8>, playing: bool) -> Input {
        if playing {
            self.tail = 12;
        } else {
            self.tail = self.tail.saturating_sub(1);
        }
        let energy: i64 = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i64::from(i16::from_le_bytes(*b)).pow(2))
            .sum();
        let threshold: i64 = if self.tail > 0 { 3500 } else { 500 };
        let loud = energy >= 480 * threshold.pow(2);
        if !self.speaking {
            if !loud {
                self.pending.clear();
            } else {
                self.pending.extend(bytes);
                if self.pending.len() >= 3 * 960 {
                    self.speaking = true;
                    self.quiet = 0;
                    return Input::Start(std::mem::take(&mut self.pending));
                }
            }
            return Input::Wait;
        }
        self.quiet = if loud { 0 } else { self.quiet + 1 };
        if self.quiet >= 20 {
            self.speaking = false;
            return Input::Commit;
        }
        Input::Append(bytes)
    }
}

#[derive(Default)]
struct Turns {
    active: Option<Reply>,
    cancelling: Option<Instant>,
    ids: Vec<String>,
    requested: usize,
    last: Option<String>,
}

impl Turns {
    fn interrupt(&mut self) -> Option<Value> {
        if self.active.is_some() && self.cancelling.is_none() {
            self.cancelling = Some(Instant::now());
            return self.cancel_event();
        }
        None
    }

    fn cancel_event(&self) -> Option<Value> {
        let id = self.active.as_ref()?.id.as_ref()?;
        Some(json!({"type":"response.cancel", "response_id":id}))
    }

    fn event(&mut self, event: Value) -> Result<Effect, String> {
        let kind = event["type"].as_str().ok_or(INVALID)?;
        let Some(reply) = &mut self.active else {
            return match kind {
                "rate_limits.updated" => Ok(Effect::None),
                _ => Err(INVALID.into()),
            };
        };
        if self.cancelling.is_some() && kind == "response.done" {
            let response = &event["response"];
            if reply.id.is_none()
                || response["id"].as_str() != reply.id.as_deref()
                || !matches!(response["status"].as_str(), Some("cancelled" | "completed"))
            {
                return Err(INVALID.into());
            }
            self.active = None;
            self.cancelling = None;
            return Ok(Effect::None);
        }
        match reply.accept(&event)? {
            Update::Audio(samples) if self.cancelling.is_none() => {
                return Ok(Effect::Play(samples));
            }
            Update::Done(text) => {
                self.last = Some(text);
                self.active = None;
            }
            Update::Other if kind == "response.created" => {
                let id = reply.id.clone().ok_or(INVALID)?;
                if self.ids.contains(&id) {
                    return Err(INVALID.into());
                }
                self.ids.push(id);
                if self.cancelling.is_some() {
                    return Ok(Effect::Cancel(self.cancel_event().ok_or(INVALID)?));
                }
            }
            _ => {}
        }
        Ok(Effect::None)
    }
}

enum Effect {
    None,
    Play(Vec<i16>),
    Cancel(Value),
}

async fn exchange(
    socket: &mut Socket,
    mut rx: mpsc::Receiver<Vec<u8>>,
    playback: &Playback,
    turns: &mut Turns,
) -> Result<(), String> {
    let mut gate = Gate::default();
    let mut commit = false;
    let mut events = 0;
    loop {
        speech::check_idle()?;
        let playing = playback.playing()?;
        if turns.requested == MAX_TURNS && turns.active.is_none() && !playing {
            return Ok(());
        }
        if turns
            .cancelling
            .is_some_and(|start| start.elapsed() >= CANCEL_WAIT)
        {
            return Err("Live interruption was not acknowledged.".into());
        }
        if commit && turns.active.is_none() {
            send(socket, json!({"type":"input_audio_buffer.commit"})).await?;
            send(
                socket,
                json!({"type":"response.create", "response":{
                    "output_modalities":["audio"], "tools":[], "tool_choice":"none"
                }}),
            )
            .await?;
            turns.active = Some(Reply::default());
            turns.requested += 1;
            commit = false;
        }
        tokio::select! {
            frame = rx.recv() => {
                let Some(frame) = frame else { return Ok(()) };
                if commit {
                    continue;
                }
                let bytes = match gate.frame(frame, playing) {
                    Input::Start(bytes) => {
                        playback.interrupt();
                        if let Some(cancel) = turns.interrupt() {
                            send(socket, cancel).await?;
                        }
                        bytes
                    }
                    Input::Append(bytes) => bytes,
                    Input::Wait => continue,
                    Input::Commit => {
                        commit = turns.requested < MAX_TURNS;
                        continue;
                    }
                };
                if turns.requested < MAX_TURNS {
                    send(socket, json!({"type":"input_audio_buffer.append", "audio":STANDARD.encode(bytes)})).await?;
                }
            }
            event = receive(socket) => {
                events += 1;
                if events > 8192 {
                    return Err(INVALID.into());
                }
                match turns.event(event?)? {
                    Effect::Play(samples) => playback.push(samples)?,
                    Effect::Cancel(cancel) => send(socket, cancel).await?,
                    Effect::None => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_speech_but_not_quiet_echo_or_a_single_spike() {
        let mut gate = Gate::default();
        let frame = |sample: i16| sample.to_le_bytes().repeat(480);
        for _ in 0..30 {
            assert!(matches!(gate.frame(frame(800), true), Input::Wait));
        }
        assert!(matches!(gate.frame(frame(8000), true), Input::Wait));
        assert!(matches!(gate.frame(frame(0), true), Input::Wait));
        for _ in 0..2 {
            assert!(matches!(gate.frame(frame(5000), true), Input::Wait));
        }
        assert!(matches!(
            gate.frame(frame(5000), true),
            Input::Start(bytes) if bytes.len() == 2880
        ));
        for _ in 0..19 {
            assert!(matches!(gate.frame(frame(0), false), Input::Append(_)));
        }
        assert!(matches!(gate.frame(frame(0), false), Input::Commit));
        assert!(matches!(gate.frame(frame(0), false), Input::Wait));
    }

    fn created(id: &str) -> Value {
        json!({"type":"response.created","response":{"id":id}})
    }

    fn delta(id: &str) -> Value {
        json!({"type":"response.output_audio.delta","response_id":id,
            "output_index":0,"content_index":0,"delta":"AQI="})
    }

    #[test]
    fn interruption_drops_late_audio_and_requires_a_fresh_reply() {
        let mut turns = Turns {
            active: Some(Reply::default()),
            ..Turns::default()
        };
        turns.event(created("first")).unwrap();
        assert!(matches!(
            turns.event(delta("first")).unwrap(),
            Effect::Play(_)
        ));
        assert_eq!(
            turns.interrupt().unwrap(),
            json!({"type":"response.cancel","response_id":"first"})
        );
        assert!(turns.interrupt().is_none());
        assert!(matches!(turns.event(delta("first")).unwrap(), Effect::None));
        turns
            .event(json!({"type":"response.done","response":{"id":"first","status":"cancelled"}}))
            .unwrap();
        assert!(turns.active.is_none() && turns.last.is_none());
        assert!(turns.event(delta("first")).is_err());
        turns.active = Some(Reply::default());
        turns.event(created("second")).unwrap();
        assert!(turns.event(delta("first")).is_err());
        assert!(matches!(
            turns.event(delta("second")).unwrap(),
            Effect::Play(_)
        ));
        turns
            .event(json!({"type":"response.done","response":{
                "id":"second","status":"completed","output":[{"type":"message",
                    "role":"assistant","content":[{"type":"audio","transcript":"Hello"}]}]
            }}))
            .unwrap();
        assert_eq!(turns.last.as_deref(), Some("Hello"));
    }

    #[test]
    fn interruption_before_creation_defers_cancel_and_never_accepts_tools() {
        let mut turns = Turns {
            active: Some(Reply::default()),
            ..Turns::default()
        };
        assert!(turns.interrupt().is_none());
        assert!(matches!(
            turns.event(created("late")).unwrap(),
            Effect::Cancel(event) if event["response_id"] == "late"
        ));
        assert!(
            turns
                .event(json!({"type":"response.output_item.added","item":{"type":"function_call"}}))
                .is_err()
        );
        assert!(
            turns
                .event(
                    json!({"type":"response.done","response":{"id":"wrong","status":"cancelled"}})
                )
                .is_err()
        );
    }
}

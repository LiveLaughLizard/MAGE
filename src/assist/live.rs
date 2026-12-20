//! Reviewed microphone-only Realtime sessions. Nothing from the server is an action.

use base64::{Engine, engine::general_purpose::STANDARD};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{net::TcpStream, sync::mpsc};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

type Socket = WebSocketStream<TcpStream>;
const FAILED: &str = "Live voice connection failed.";
const INVALID: &str = "Unexpected live voice response.";
const MAX_FRAME: usize = 256 * 1024;
const MAX_SAMPLES: usize = 24_000 * 30;
mod continuous;
use super::speech;

const PLAYBACK_GAP: &str = "Live playback interrupted. Start a new session.";

pub(super) fn reviewed(
    seconds: u8,
    destination: &str,
    duplex: bool,
    review: impl Fn(String) -> bool,
    progress: impl Fn(String) -> bool,
) -> Result<String, String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("No default microphone is available.")?
        .id()
        .map_err(|_| "Cannot identify the microphone.")?;
    let output = cpal::default_host()
        .default_output_device()
        .ok_or("No default audio output.")?
        .id()
        .map_err(|_| "Cannot identify audio output.")?;
    fresh_session(seconds, destination, review, || {
        let host = cpal::default_host();
        let input_id = host.default_input_device().and_then(|d| d.id().ok());
        let output_id = host.default_output_device().and_then(|d| d.id().ok());
        if input_id.as_ref() != Some(&device) || output_id.as_ref() != Some(&output) {
            return Err("Audio device changed. Review it again.".into());
        }
        let message = if duplex {
            format!(
                "Duplex · microphone active for up to {seconds}s including playback. Stop cancels."
            )
        } else {
            format!("Live voice · up to {seconds}s on microphone, then playback. Stop cancels.")
        };
        let ready = || {
            speech::check_idle()?;
            progress(message)
                .then_some(())
                .ok_or_else(|| "Voice client closed.".to_owned())
        };
        if duplex {
            continuous::duplex(seconds, destination, device.clone(), &output, ready)
        } else {
            converse(seconds, destination, device.clone(), &output, ready)
        }
    })
}

// Each attempt owns its socket, microphone worker and playback. Do not ask for
// another take until all three have shut down. Never replay buffered frames.
fn fresh_session(
    seconds: u8,
    destination: &str,
    review: impl Fn(String) -> bool,
    mut attempt: impl FnMut() -> Result<String, String>,
) -> Result<String, String> {
    speech::check_idle()?;
    match attempt() {
        Err(error) if matches!(error.as_str(), speech::INTERRUPTED | PLAYBACK_GAP) => {
            speech::check_idle()?;
            if !review(format!(
                "Audio interrupted. Earlier audio may already have been sent or played. Stop speaking. Start a new session of up to {seconds}s with {destination}? Wait for the microphone prompt and repeat the whole request. The original sharing and playback terms still apply."
            )) {
                return Err("Microphone restart declined.".into());
            }
            speech::check_idle()?;
            attempt()
        }
        result => result,
    }
}

pub fn destination() -> Result<String, String> {
    endpoint(&std::env::var("MAGE_ASSIST_LIVE_PORT").unwrap_or_default())
}

fn endpoint(port: &str) -> Result<String, String> {
    let port = port
        .parse::<std::num::NonZeroU16>()
        .map_err(|_| "Set MAGE_ASSIST_LIVE_PORT to opt in to live voice on 127.0.0.1.")?;
    Ok(format!(
        "ws://127.0.0.1:{port}/v1/realtime?model=gpt-realtime"
    ))
}

fn converse(
    seconds: u8,
    reviewed: &str,
    device: cpal::DeviceId,
    output: &cpal::DeviceId,
    ready: impl FnOnce() -> Result<(), String>,
) -> Result<String, String> {
    if !(1..=10).contains(&seconds) {
        return Err("Listen for between 1 and 10 seconds.".into());
    }
    let url = destination()?;
    if url != reviewed {
        return Err("Live voice destination changed. Review it again.".into());
    }
    let (samples, transcript) = crate::runtime::block_on(async {
        let mut capture = None;
        let result = tokio::select! {
            biased;
            _ = async {
                while !super::cancelled() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            } => Err("Live voice stopped.".into()),
            result = tokio::time::timeout(Duration::from_secs(30 + u64::from(seconds)), async {
                let mut socket = open(&url).await?;
                ready()?;
                let (tx, rx) = mpsc::channel(8);
                let task = capture.insert(tokio::task::spawn_blocking(move || {
                    speech::stream(seconds, tx, device)
                }));
                let uploaded = upload(&mut socket, rx, seconds).await;
                let finished = task.await;
                capture = None;
                let captured = finished.map_err(|_| "Microphone task failed.")?;
                if let Err(error) = uploaded {
                    if error == "No microphone audio." {
                        captured?;
                    }
                    return Err(error);
                }
                captured?;
                reply(&mut socket).await
            }) => result.map_err(|_| "Live voice timed out.".to_string()).and_then(|r| r),
        };
        // Dropping the receiver also releases a blocked microphone sender on Stop.
        if let Some(task) = capture {
            let _ = task.await;
        }
        result
    })?;
    super::check()?;
    super::speak::play_reviewed(samples, output)?;
    Ok(transcript)
}

async fn send(socket: &mut Socket, event: Value) -> Result<(), String> {
    socket
        .send(Message::text(event.to_string()))
        .await
        .map_err(|_| FAILED.into())
}

async fn receive(socket: &mut Socket) -> Result<Value, String> {
    loop {
        match socket.next().await {
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Text(text))) => {
                return serde_json::from_str(&text).map_err(|_| INVALID.into());
            }
            _ => return Err(FAILED.into()),
        }
    }
}

async fn open(url: &str) -> Result<Socket, String> {
    // Connect directly, with no redirects, proxy, credentials or shared conversation.
    let port = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.port_or_known_default())
        .ok_or(FAILED)?;
    let stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|_| FAILED)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    let (mut socket, _) = client_async_with_config(url, stream, Some(config))
        .await
        .map_err(|_| FAILED)?;
    if receive(&mut socket).await?["type"] != "session.created" {
        return Err(INVALID.into());
    }
    let pcm = json!({"type":"audio/pcm", "rate":24000});
    send(
        &mut socket,
        json!({
            "type":"session.update",
            "session":{
                "type":"realtime", "output_modalities":["audio"],
                "tools":[], "tool_choice":"none",
                "audio":{
                    "input":{"format":pcm, "turn_detection":null},
                    "output":{"format":pcm}
                }
            }
        }),
    )
    .await?;
    let ack = receive(&mut socket).await?;
    if ack["type"] != "session.updated"
        || ack["session"]["type"] != "realtime"
        || ack["session"]["output_modalities"] != json!(["audio"])
        || ack["session"]["audio"]["input"]["format"] != pcm
        || ack["session"]["audio"]["output"]["format"] != pcm
        || ack.pointer("/session/audio/input/turn_detection") != Some(&Value::Null)
        || ack["session"]["tools"] != json!([])
        || ack["session"]["tool_choice"] != "none"
    {
        return Err(INVALID.into());
    }
    Ok(socket)
}

async fn upload(
    socket: &mut Socket,
    mut rx: mpsc::Receiver<Vec<u8>>,
    seconds: u8,
) -> Result<(), String> {
    let mut bytes = 0;
    while let Some(block) = rx.recv().await {
        bytes += block.len();
        if bytes > usize::from(seconds) * 48_000
            || block.is_empty()
            || !block.len().is_multiple_of(2)
        {
            return Err("Invalid microphone audio.".into());
        }
        send(
            socket,
            json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(block)}),
        )
        .await?;
    }
    if bytes == 0 {
        return Err("No microphone audio.".into());
    }
    Ok(())
}

async fn reply(socket: &mut Socket) -> Result<(Vec<i16>, String), String> {
    send(socket, json!({"type":"input_audio_buffer.commit"})).await?;
    send(
        socket,
        json!({"type":"response.create","response":{
            "output_modalities":["audio"], "tools":[], "tool_choice":"none"
        }}),
    )
    .await?;
    let mut samples = Vec::new();
    let mut reply = Reply::default();
    for _ in 0..4096 {
        let event = receive(socket).await?;
        match reply.accept(&event)? {
            Update::Audio(chunk) => samples.extend(chunk),
            Update::Done(text) => return Ok((samples, text)),
            Update::Other => {}
        }
    }
    Err(INVALID.into())
}

#[derive(Default)]
struct Reply {
    id: Option<String>,
    count: usize,
}

enum Update {
    Audio(Vec<i16>),
    Done(String),
    Other,
}

impl Reply {
    fn accept(&mut self, event: &Value) -> Result<Update, String> {
        let id = &mut self.id;
        match event["type"].as_str().ok_or(INVALID)? {
            "response.created" if id.is_none() => {
                *id = Some(
                    event["response"]["id"]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 256)
                        .ok_or(INVALID)?
                        .to_owned(),
                );
            }
            "response.output_audio.delta" => {
                if id.is_none()
                    || event["response_id"].as_str() != id.as_deref()
                    || event["output_index"] != 0
                    || event["content_index"] != 0
                {
                    return Err(INVALID.into());
                }
                let bytes = STANDARD
                    .decode(event["delta"].as_str().ok_or(INVALID)?)
                    .map_err(|_| INVALID)?;
                if bytes.is_empty()
                    || !bytes.len().is_multiple_of(2)
                    || self.count + bytes.len() / 2 > MAX_SAMPLES
                {
                    return Err(INVALID.into());
                }
                self.count += bytes.len() / 2;
                let samples = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes([b[0], b[1]]))
                    .collect();
                return Ok(Update::Audio(samples));
            }
            "response.done" => {
                let response = &event["response"];
                let [item] = response["output"].as_array().ok_or(INVALID)?.as_slice() else {
                    return Err(INVALID.into());
                };
                let [part] = item["content"].as_array().ok_or(INVALID)?.as_slice() else {
                    return Err(INVALID.into());
                };
                let text = part["transcript"].as_str().ok_or(INVALID)?.trim();
                if id.is_none()
                    || response["id"].as_str() != id.as_deref()
                    || response["status"] != "completed"
                    || item["type"] != "message"
                    || item["role"] != "assistant"
                    || part["type"] != "audio"
                    || self.count == 0
                    || text.is_empty()
                    || text.len() > 4096
                    || text.chars().any(char::is_control)
                {
                    return Err(INVALID.into());
                }
                return Ok(Update::Done(text.to_owned()));
            }
            "response.output_item.added"
            | "response.output_item.done"
            | "conversation.item.added"
            | "conversation.item.done"
                if event["item"]["type"] == "message" => {}
            "input_audio_buffer.committed"
            | "rate_limits.updated"
            | "response.content_part.added"
            | "response.content_part.done"
            | "response.output_audio.done"
            | "response.output_audio_transcript.delta"
            | "response.output_audio_transcript.done" => {}
            _ => return Err(INVALID.into()),
        }
        Ok(Update::Other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_port_is_configurable() {
        assert_eq!(
            endpoint("80").unwrap(),
            "ws://127.0.0.1:80/v1/realtime?model=gpt-realtime"
        );
        for bad in ["", "0", "65536", "80/other", "80@remote", "ws://remote"] {
            assert!(endpoint(bad).is_err());
        }
    }

    #[test]
    fn stream_recovery_is_reviewed_once_and_never_retries_transport_errors() {
        use std::cell::Cell;
        for (approve, error, count) in [
            (true, speech::INTERRUPTED, 2),
            (true, PLAYBACK_GAP, 2),
            (false, speech::INTERRUPTED, 1),
            (true, FAILED, 1),
        ] {
            let calls = Cell::new(0);
            let result = fresh_session(
                4,
                "peer",
                |prompt| {
                    assert_eq!(calls.get(), 1);
                    assert!(prompt.contains("4s with peer?"));
                    approve
                },
                || {
                    calls.set(calls.get() + 1);
                    Err(error.into())
                },
            );
            assert!(result.is_err());
            assert_eq!(calls.get(), count);
        }
    }

    #[test]
    #[ignore = "Use tests/assist-ctc.sh --retake with private audio and loopback."]
    fn private_live_retake() {
        assert_eq!(std::env::var("MAGE_TEST_RETAKE").as_deref(), Ok("1"));
        assert_eq!(
            std::env::var("PULSE_SOURCE").as_deref(),
            Ok("private.monitor")
        );
        let destination = destination().unwrap();
        let server = std::net::TcpListener::bind("127.0.0.1:18761").unwrap();
        server.set_nonblocking(true).unwrap();
        let worker = crate::runtime::spawn(async move {
            let listener = tokio::net::TcpListener::from_std(server).unwrap();
            for i in 0..4 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                send(&mut socket, json!({"type":"session.created"}))
                    .await
                    .unwrap();
                let update = receive(&mut socket).await.unwrap();
                assert_eq!(update["type"], "session.update");
                let ack = json!({"type":"session.updated","session":update["session"]});
                send(&mut socket, ack).await.unwrap();
                let mut bytes = 0;
                while let Ok(event) = receive(&mut socket).await {
                    match event["type"].as_str().unwrap() {
                        "input_audio_buffer.append" => {
                            let audio = event["audio"].as_str().unwrap();
                            bytes += STANDARD.decode(audio).unwrap().len();
                        }
                        "input_audio_buffer.commit" => {
                            assert_eq!(i, 1);
                            assert_eq!(bytes, 48_000);
                            let request = receive(&mut socket).await.unwrap();
                            assert_eq!(request["type"], "response.create");
                            for event in [
                                json!({"type":"response.created","response":{"id":"r"}}),
                                json!({"type":"response.output_audio.delta","response_id":"r","output_index":0,"content_index":0,"delta":"AQI="}),
                                completed_reply(),
                            ] {
                                send(&mut socket, event).await.unwrap();
                            }
                            break;
                        }
                        other => panic!("Unexpected {other}"),
                    }
                }
                if i == 0 {
                    assert!((1..48_000).contains(&bytes));
                }
            }
        });
        for duplex in [false, true] {
            speech::INTERRUPT_STREAM.store(true, std::sync::atomic::Ordering::SeqCst);
            let reviews = std::cell::Cell::new(0);
            let result = reviewed(
                1,
                &destination,
                duplex,
                |prompt| {
                    assert!(prompt.contains(&destination));
                    assert!(speech::SESSION.try_lock().is_ok());
                    reviews.set(reviews.get() + 1);
                    true
                },
                |_| true,
            );
            assert_eq!(reviews.get(), 1, "{result:?}");
            if duplex {
                assert_eq!(result.unwrap(), "No completed live reply.");
            } else {
                assert_eq!(result.unwrap(), "Hello");
            }
        }
        crate::runtime::block_on(worker).unwrap();
    }

    async fn exchange(last: Value) -> Result<(Vec<i16>, String), String> {
        exchange_with_ack(last, None).await
    }

    async fn exchange_with_ack(
        last: Value,
        change: Option<(&str, Value)>,
    ) -> Result<(Vec<i16>, String), String> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = endpoint(&listener.local_addr().unwrap().port().to_string()).unwrap();
        let server = async {
            let mut peer = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            send(&mut peer, json!({"type":"session.created"}))
                .await
                .unwrap();
            let update = receive(&mut peer).await.unwrap();
            let pcm = json!({"type":"audio/pcm","rate":24000});
            assert_eq!(
                update,
                json!({"type":"session.update","session":{
                    "type":"realtime","output_modalities":["audio"],"tools":[],"tool_choice":"none",
                    "audio":{"input":{"format":pcm,"turn_detection":null},"output":{"format":pcm}}
                }})
            );
            let mut ack = json!({"type":"session.updated","session":update["session"]});
            if let Some((path, value)) = change {
                *ack["session"].pointer_mut(path).unwrap() = value;
                send(&mut peer, ack).await.unwrap();
                assert!(!matches!(peer.next().await, Some(Ok(_))));
                return;
            }
            send(&mut peer, ack).await.unwrap();
            assert_eq!(
                receive(&mut peer).await.unwrap(),
                json!({"type":"input_audio_buffer.append","audio":"AQI="})
            );
            assert_eq!(
                receive(&mut peer).await.unwrap(),
                json!({"type":"input_audio_buffer.commit"})
            );
            assert_eq!(
                receive(&mut peer).await.unwrap(),
                json!({"type":"response.create",
                    "response":{"output_modalities":["audio"],"tools":[],"tool_choice":"none"}
                })
            );
            for event in [
                json!({"type":"response.created","response":{"id":"r"}}),
                json!({"type":"response.output_audio.delta","response_id":"r","output_index":0,"content_index":0,"delta":"AQI="}),
                last,
            ] {
                send(&mut peer, event).await.unwrap();
            }
            assert!(!matches!(peer.next().await, Some(Ok(_))));
        };
        let client = async {
            let mut socket = open(&url).await?;
            let (tx, rx) = mpsc::channel(1);
            tx.send(vec![1, 2]).await.unwrap();
            drop(tx);
            upload(&mut socket, rx, 1).await?;
            reply(&mut socket).await
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(server, client).1
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn incompatible_sessions_are_rejected_before_upload() {
        for change in [
            ("/type", json!("transcription")),
            ("/output_modalities", json!(["text"])),
            ("/audio/input/format/type", json!("audio/pcmu")),
            ("/audio/output/format/type", json!("audio/pcmu")),
            ("/audio/input/format/rate", json!(16000)),
            ("/audio/output/format/rate", json!(16000)),
            ("/audio/input/format", Value::Null),
            ("/audio/output/format", Value::Null),
        ] {
            let result = exchange_with_ack(Value::Null, Some(change)).await;
            assert_eq!(result.unwrap_err(), INVALID);
        }
    }

    fn completed_reply() -> Value {
        json!({"type":"response.done","response":{"id":"r","status":"completed","output":[
            {"type":"message","role":"assistant","content":[{"type":"audio","transcript":"Hello"}]}
        ]}})
    }

    #[tokio::test]
    async fn only_one_complete_spoken_message_is_playable() {
        let done = completed_reply();
        assert_eq!(
            exchange(done.clone()).await.unwrap(),
            (vec![513], "Hello".into())
        );
        let mut mixed = done;
        mixed["response"]["output"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"function_call"}));
        for bad in [
            mixed,
            json!({"type":"response.function_call_arguments.delta","delta":"{}"}),
            json!({"type":"response.output_audio.delta","response_id":"r","output_index":0,"content_index":0,"delta":"!"}),
            json!({"type":"response.done","response":{}}),
        ] {
            assert_eq!(exchange(bad).await.unwrap_err(), INVALID);
        }
    }
}

//! A small server-sent events reader over a reqwest byte stream.

use futures::StreamExt;

pub struct SseEvent {
    #[allow(dead_code)]
    pub event: Option<String>,
    pub data: String,
}

pub struct SseReader {
    stream: futures::stream::BoxStream<'static, reqwest::Result<bytes::Bytes>>,
    buffer: Vec<u8>,
    /// Give up when nothing arrives for this long.
    idle: Option<std::time::Duration>,
}

impl SseReader {
    pub fn new(response: reqwest::Response) -> Self {
        Self {
            stream: response.bytes_stream().boxed(),
            buffer: Vec::new(),
            idle: None,
        }
    }

    /// Fails the stream when the server sends nothing for `idle` (a stalled
    /// connection would otherwise hang the turn for good).
    pub fn with_idle(mut self, idle: std::time::Duration) -> Self {
        self.idle = Some(idle);
        self
    }

    /// The next event, or `None` at the end of the stream.
    pub async fn next(&mut self) -> anyhow::Result<Option<SseEvent>> {
        loop {
            if let Some(event) = self.take_event() {
                return Ok(Some(event));
            }
            let next = match self.idle {
                Some(idle) => tokio::time::timeout(idle, self.stream.next())
                    .await
                    .map_err(|_| {
                        anyhow::anyhow!(
                            "the model's response stalled: nothing arrived for {}s",
                            idle.as_secs()
                        )
                    })?,
                None => self.stream.next().await,
            };
            match next {
                Some(chunk) => self.buffer.extend_from_slice(&chunk?),
                None => {
                    // A final event without the trailing blank line.
                    if self.buffer.iter().any(|b| !b.is_ascii_whitespace()) {
                        self.buffer.extend_from_slice(b"\n\n");
                        return Ok(self.take_event());
                    }
                    return Ok(None);
                }
            }
        }
    }

    fn take_event(&mut self) -> Option<SseEvent> {
        loop {
            let (end, separator) = find_separator(&self.buffer)?;
            let raw: Vec<u8> = self.buffer.drain(..end + separator).collect();
            let text = String::from_utf8_lossy(&raw[..end]);
            let mut event = None;
            let mut data = Vec::new();
            for line in text.lines() {
                let line = line.trim_end_matches('\r');
                if let Some(value) = line.strip_prefix("data:") {
                    data.push(value.strip_prefix(' ').unwrap_or(value).to_owned());
                } else if let Some(value) = line.strip_prefix("event:") {
                    event = Some(value.trim().to_owned());
                }
            }
            if !data.is_empty() || event.is_some() {
                return Some(SseEvent {
                    event,
                    data: data.join("\n"),
                });
            }
        }
    }
}

fn find_separator(buffer: &[u8]) -> Option<(usize, usize)> {
    let lf = buffer.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2));
    let crlf = buffer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| (i, 4));
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod idle_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn a_stream_that_goes_quiet_fails_instead_of_hanging() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: one\n\n",
                )
                .await;
            // Then nothing, with the connection held open.
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        });
        let response = reqwest::get(format!("http://{addr}/")).await.unwrap();
        let mut reader = SseReader::new(response).with_idle(std::time::Duration::from_millis(300));
        assert_eq!(reader.next().await.unwrap().unwrap().data, "one");
        let error = reader.next().await.err().expect("a stall error");
        assert!(error.to_string().contains("stalled"), "{error}");
    }
}

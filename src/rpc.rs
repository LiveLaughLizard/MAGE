//! JSON-RPC 2.0 over a child process's stdin and stdout, one message per line: how
//! MAGE talks to the coding CLIs it runs turns in (ACP agents such as Antigravity and
//! Grok Build, and Muse Code's own protocol).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};

/// A message from the other side.
#[derive(Debug)]
pub enum Incoming {
    /// The answer to one of our requests.
    Response {
        id: u64,
        result: Result<Value, RpcError>,
    },
    /// A request we must answer.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
}

#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (code {})", self.message, self.code)
    }
}

impl std::error::Error for RpcError {}

/// What handles the messages that arrive while we wait for an answer.
pub trait Handler {
    async fn handle(&mut self, rpc: &mut Rpc, message: Incoming) -> anyhow::Result<()>;
}

/// A running program spoken to in JSON-RPC.
pub struct Rpc {
    /// Kept so the program is killed when the connection is dropped.
    _child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    stderr: Option<tokio::process::ChildStderr>,
    next_id: u64,
    /// The program's name, for messages.
    pub name: String,
}

impl Rpc {
    /// Starts `command` with piped stdio. It's killed when the connection is dropped.
    pub fn spawn(mut command: tokio::process::Command, name: &str) -> anyhow::Result<Rpc> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|e| anyhow::anyhow!("couldn't start {name}: {e}"))?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take();
        Ok(Rpc {
            _child: child,
            stdin,
            lines: BufReader::new(stdout).lines(),
            stderr,
            next_id: 1,
            name: name.to_owned(),
        })
    }

    async fn send(&mut self, value: &Value) -> anyhow::Result<()> {
        let mut line = value.to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    /// Sends a request; returns its id.
    pub async fn request(&mut self, method: &str, params: Value) -> anyhow::Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        Ok(id)
    }

    pub async fn notify(&mut self, method: &str, params: Value) -> anyhow::Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    pub async fn respond(&mut self, id: Value, result: Value) -> anyhow::Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
            .await
    }

    pub async fn respond_error(
        &mut self,
        id: Value,
        code: i64,
        message: &str,
    ) -> anyhow::Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))
            .await
    }

    /// The next message, or `None` when the program closed its output.
    pub async fn next(&mut self) -> anyhow::Result<Option<Incoming>> {
        loop {
            let Some(line) = self.lines.next_line().await? else {
                return Ok(None);
            };
            let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
                // Programs sometimes log to stdout; anything that isn't JSON is skipped.
                continue;
            };
            if let Some(message) = parse(value) {
                return Ok(Some(message));
            }
        }
    }

    /// Sends a request and waits for its answer, passing whatever else arrives to
    /// `handler`.
    pub async fn call<H: Handler>(
        &mut self,
        handler: &mut H,
        method: &str,
        params: Value,
    ) -> anyhow::Result<Value> {
        let id = self.request(method, params).await?;
        loop {
            match self.next().await? {
                None => {
                    let tail = self.stderr_tail().await;
                    anyhow::bail!("{} stopped while answering {method}{tail}", self.name)
                }
                Some(Incoming::Response { id: got, result }) if got == id => {
                    return result.map_err(anyhow::Error::from);
                }
                Some(message) => handler.handle(self, message).await?,
            }
        }
    }

    /// The end of the program's error output, for a message.
    pub async fn stderr_tail(&mut self) -> String {
        match self.stderr.take() {
            Some(stderr) => crate::claude_code::stderr_tail(stderr).await,
            None => String::new(),
        }
    }
}

fn parse(value: Value) -> Option<Incoming> {
    let method = value["method"].as_str().map(str::to_owned);
    let params = value.get("params").cloned().unwrap_or(Value::Null);
    match (method, value.get("id").filter(|id| !id.is_null())) {
        (Some(method), Some(id)) => Some(Incoming::Request {
            id: id.clone(),
            method,
            params,
        }),
        (Some(method), None) => Some(Incoming::Notification { method, params }),
        (None, Some(id)) => {
            let id = id.as_u64().or_else(|| id.as_str()?.parse().ok())?;
            let result = match value.get("error") {
                Some(error) => Err(RpcError {
                    code: error["code"].as_i64().unwrap_or(0),
                    message: error["message"].as_str().unwrap_or("error").to_owned(),
                }),
                None => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
            };
            Some(Incoming::Response { id, result })
        }
        (None, None) => None,
    }
}

/// A program on PATH, or in one of the places its installer puts it (`~/`-relative,
/// or under `%LOCALAPPDATA%` on Windows) that a desktop launcher's PATH may lack.
pub fn find_program(name: &str, home_paths: &[&str], local_app_data: &[&str]) -> Option<PathBuf> {
    if let Some(path) = crate::policy::which(name) {
        return Some(path);
    }
    let home = dirs::home_dir();
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    home_paths
        .iter()
        .filter_map(|p| home.as_deref().map(|h| h.join(p)))
        .chain(
            local_app_data
                .iter()
                .filter_map(|p| local.as_deref().map(|l: &Path| l.join(p))),
        )
        .find(|p| p.is_file())
}

/// A fresh time-ordered id (UUIDv7), for protocols that want one per command.
pub fn command_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_told_apart() {
        let response = parse(json!({"jsonrpc": "2.0", "id": 3, "result": {"ok": true}}));
        assert!(matches!(
            response,
            Some(Incoming::Response {
                id: 3,
                result: Ok(_)
            })
        ));
        let failed = parse(
            json!({"id": 4, "error": {"code": -32000, "message": "Authentication required"}}),
        );
        match failed {
            Some(Incoming::Response { result: Err(e), .. }) => assert_eq!(e.code, -32000),
            other => panic!("{other:?}"),
        }
        let request =
            parse(json!({"id": "a", "method": "session/request_permission", "params": {}}));
        assert!(matches!(request, Some(Incoming::Request { .. })));
        let note = parse(json!({"method": "session/update", "params": {"x": 1}}));
        assert!(matches!(note, Some(Incoming::Notification { .. })));
    }
}

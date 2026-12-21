# Embedding MAGE in a Rust application

The `mage-core` workspace member runs MAGE's agent loop in your process. It has
no default features and does not require GPUI. Use a recent stable Rust toolchain,
a C/C++ compiler and the complete checkout: the manifest shares `src/` and native
dependencies with the desktop application. It is not a crates.io package.

```toml
[dependencies]
mage-core = { path = "../mage/crates/mage-core" }
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
```

Run the [example host](../crates/mage-core/examples/embedded.rs) from this repository
against an OpenAI-compatible streaming endpoint:

```sh
MODEL_URL=http://127.0.0.1:8080/v1 MODEL_NAME=my-model \
  cargo run -p mage-core --example embedded
```

Set `MODEL_API_KEY` if needed. Add `--features cloud` for remote HTTPS
endpoints. `Provider::Anthropic` selects the Messages API instead of Chat
Completions. Supply a versioned base URL, not the full request URL. The SDK
does not select credentials or tools from a desktop profile.

## Connecting a GUI

1. Build `Mage` with an explicit workspace, endpoint, model, system prompt
   and any capabilities your host supplies. Clone the engine to reuse its
   connection pool. Create a `Session` per chat.
2. Call `session.send(prompt)?` on a Tokio worker with I/O and timers enabled.
   `turn.recv().await` yields an `Option<Event>`. Forward events to your UI
   thread. Append `Text` exactly as received; keep `Thinking` in a separate
   buffer. Handle errors and drain through `Done` before dropping the turn.
3. Each tool call needs a fresh `Approval::respond` within two minutes.
   Send the request to the GUI for a decision; never block the GUI on the
   model. The host must validate callback arguments, even with a JSON schema.
   The callback is trusted native code, not a sandbox.
4. Use `turn.cancel()` to request cancellation or drop the unfinished turn.
   Actions already performed are not reversible. A turn borrows one session;
   separate sessions can run concurrently.
5. After dropping the turn, store `session.snapshot()?` privately if needed.
   Use `mage.restore_session(&bytes)?` with trusted snapshots from the same
   version. These contain conversation text and tool results, not credentials
   from the builder. Do not load arbitrary snapshots from a model.

## Capabilities

No shell, editing, MCP, agent delegation, memory, desktop hooks or workspace
tools are granted by default. Use `register_tool(HostTool::new(...))` for
application callbacks or enable `WorkspaceTool::{Read,List,Glob,Grep}` individually.
Only use workspace tools on trusted projects. Directory checks are not OS
isolation. Tool results go to the configured model.

The optional `voice` feature exposes local capture, wake-word, transcription
and speech helpers. Run blocking microphone operations on a worker and stop
them when the host closes. The `assist` feature exposes command parsing,
action validation and the action schema, not unattended input or capture.
The host owns consent and execution. The `desktop` feature is for MAGE's own
CLI and GPUI frontend, not needed by another application.

Run `cargo test --test embedding` for the loopback integration tests, and
`cargo check -p mage-core --examples` to build without the desktop dependency.

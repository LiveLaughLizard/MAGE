# Porting OpenSky into MAGE in Rust

**Implementation status:** [Assist setup, checks and remaining gates](assist.md).
This is the target design, not a claim of feature parity.

**Decision proposed:** build one guarded desktop service inside MAGE. Give it a GPUI command bar, a
scoped model client and a CLI. Do not embed Electron, translate `main.js` line by line, or give a
voice transcript to the unrestricted coding agent. Ship local, typed control on one desktop first.

**Basis:** source review of `/home/zac/workspace/opensky`, package `opensky` 0.9.6 at
`dc0c17b3a07a`, and `/home/zac/workspace/mage` at `dd0b8a94e3db` **plus local edits**. OpenSky was
clean. References to `app/`, `bin/`, `test/` and `PRODUCT.md` below are in OpenSky; `src/`, `tests/`
and `Cargo.toml` are in MAGE. Line numbers describe these checkouts. This is a design and a test
plan, not a claim that either program was exercised on these platforms. All new names are proposals.

## 1. System inventory

The rows are responsibilities, not processes. The same numbers identify the deep dives below.

| ID | System | OpenSky entry points | MAGE disposition |
| --- | --- | --- | --- |
| 01 | Process, windows, tray, hotkeys, focus | `main.js`, `presence.js`, `hotkey.js` | Extend GPUI |
| 02 | Bar, menus, coaching, settings, localization | `bar.js`, `setup.js`, `settings.js` | New views |
| 03 | Request routing and task lifetime | `main.js:2327`, `conversation.js` | New controller |
| 04 | Built-ins, completion, application catalog | `commands.js`, `complete.js` | Rust parser |
| 05 | Actions, schema, batch executor | `commands.js:259`, `main.js:1616` | Extend desktop tool |
| 06 | Saved workflows and parameters | `workflows.js` | Local interpreter |
| 07 | Display selection, capture, geometry | `share.js`, `main.js` | Replace capture |
| 08 | Native drivers, launch, paste, permissions | `native.js`, `linux.js`, `paste.js` | Per-OS Rust |
| 09 | Accessibility, semantic maps, focus | `controls/platform.js`, `controls/map.js` | New readers |
| 10 | Numbers, pointing, OCR, marks | `controls/numbers.js`, `pointing.js` | Local + GPUI |
| 11 | Target guard, risk, review, takeover | `controls/guard.js`, `input-guard.js` | Mandatory gate |
| 12 | Screenshots, region copy, recording | `bar.js:543`, `main.js:1717` | Media service |
| 13 | Connections, credentials, capabilities | `providers.js`, `connections.js` | Extend providers |
| 14 | Model turns, streaming, history | `chat-completions.js`, `local-vision.js` | Scoped client |
| 15 | On-device models, downloads, local APIs | `on-device.js`, `local-services.js` | Replace runners |
| 16 | Microphone, speech, live sessions | `audio.js`, `speech.js`, `realtime.js` | Extend voice |
| 17 | Data boundaries, storage, diagnostics | `options.js`, `trouble.js`, `SECURITY.md` | Extend config |
| 18 | Headless mode and event protocol | `bin/`, `app/headless/` | New CLI route |
| 19 | Packaging, updates, tests, release | `updates.js`, `scripts/`, `packaging/`, `test/` | MAGE build |

These systems form three paths. A **local command** needs neither a key nor a model. A **visual
request** needs an explicitly selected screen and may need a model. A **conversation follow-up** can
use bounded text history without another screen or any input tools. Speech is an input transport,
not a fourth source of authority. CLI and UI must agree about what can run.

## 2. What “pure Rust” means here

Port all application logic, views, drivers and protocols to Rust in the existing crate. No Node,
Electron, JavaScript bridge, Python helper, shell scripting, downloaded executable, browser recorder
or external automation command in the new path. OS facilities such as AX, COM, D-Bus, GPU or audio
APIs are reached through narrow Rust bindings. Audit each unsafe boundary and dependency tree. A
Rust wrapper over a bundled C/C++ engine does **not** make that engine pure Rust.

This constrains the **port**. It does not mean that today's MAGE binary contains no native
code. GPUI depends on platform libraries, SQLite is bundled, and `local-voice` links ONNX Runtime
(`Cargo.toml`). Keep a test profile without `local-voice` for the new path. Do not enable existing
helper-based fallbacks just because a feature is compiled in. If even OS library bindings are out of
scope, native capture, accessibility and injection cannot be promised on all platforms.

| Existing MAGE seam | Reuse | Do not assume |
| --- | --- | --- |
| `src/config.rs:131`, `src/tools.rs:420` | User-only desktop opt-in and tool discovery | A workspace may grant hardware access |
| `src/desktop_control.rs:1,183,531` | Public tool contract and image sizing tests | Its shell helpers or resized coordinates are native drivers |
| `src/policy.rs:796`, `src/agent.rs:1796` | Policy decisions and typed results | An allow rule or YOLO proves target safety; image history is private |
| `src/providers/mod.rs`, `src/chatgpt.rs` | Auth, model selection, transport, budgets | Every provider accepts vision, tools or live audio |
| `src/ui/voice.rs`, `src/voice.rs:1`, `src/local_voice/` | UI, audio concepts and device handling | FFmpeg, `whisper-cli` or ONNX are Rust inference |
| `src/ui/`, `src/store.rs`, `src/headless.rs` | GPUI, session identity, cancellation and CLI patterns | Tab restoration may resume a live task |

Keep `src/desktop.rs` for desktop integration, not the control engine. Preserve the old tool's wire
format for callers. Place the new code in `src/assist/` and keep `src/desktop_control.rs` as the
compatibility adapter. Register the new backend behind an opt-in until its platform gates pass.
Specifically, replace the process-wide `SCALE` in `src/desktop_control.rs:38` with per-owner frame
metadata. Route the dispatch at `src/tools.rs:1292` through the same service. In strict mode an
unavailable backend must return an error, not invoke `xdotool`, `ydotool`, `cliclick` or PowerShell.

## 3. System details and port decisions

### 01. Process, windows, tray, hotkeys and focus

**Today.** `app/main.js:2423–2467,2475–2637` owns sandboxed windows, setup, activation, the
single-instance lock, stop forwarding, display changes and disposal. `preload.js` limits renderer
calls. `presence.js`, `login.js`, `hotkey.js`, `visibility.js` and `bar-bounds.js` handle presence,
quiet login, shortcut conflicts, visibility and placement. The bar can steal focus from the very app
that should receive a key. Launching at login must not start listening or sharing.

**Port.** Own `AssistService` at application level, not per chat view. One foreground task holds a
lease for the OS session; include a per-user interprocess lock for CLI/GUI races. Bind the
lease to a tab ID, workspace, target window and generation. A second MAGE process may still open a
workspace; only an authenticated same-user IPC endpoint may forward show/stop. Never pass arbitrary
commands through that endpoint. Keep Stop outside the model loop. On open, remember
the previous app. Hide the bar, wait for invocation keys to lift and verify focus before typing.
On tab close/switch, lock, sleep, permission loss, display changes or shutdown, revoke the lease and
release held buttons and keys. A restored chat starts idle. Report hotkey conflicts rather than
silently stealing MAGE's existing bindings. No global shortcut is required for the first release.

### 02. Bar, menus, onboarding and language

**Today.** `bar.js` ties together typed input, completion, progress, answers, sharing and recording.
`menu.js` and `menu-preload.js` expose context-dependent actions. `setup-window.js`, `setup.js`,
`setup-preload.js`, `coach.js`, `examples.js`, `helper.js` and `permissions.js` teach real tasks and
help with OS grants. `settings.js` uses checked, incremental changes in `options.js`. `ui.js`,
`sky.js`, `wave.js`, `controls/wave-view.js`, HTML and CSS are presentation, not execution logic.
`i18n.js`, `languages.js` and `phrases.json` separate UI language, commands, transcription and reply
language. The source UI covers English, Korean and both Chinese scripts; command coverage differs.

**Port.** Add `src/ui/assist/` views for bar, setup, device/connection settings, review, overlay and
status menu. Send typed intents to the service and render immutable snapshots on GPUI's main thread;
no embedded webview or IPC emulation. Show owner, screen, destination, listening/recording state,
Stop and the reason for a disabled action. Start with a keyboard-accessible in-window bar. Introduce
floating windows only after proving input transparency, focus return, screen-reader labels and
scale handling. Offer local practice against a disposable test form before asking for cloud keys or
microphone access. Keep localized strings and aliases separate from stable action IDs. Test RTL
labels, large fonts, IME composition, reduced motion and shortcut collisions. Recreate styling with
MAGE tokens; do not make decorative sky/wave animation a dependency of control.

### 03. Request routing and task lifetime

**Today.** `app/main.js:2327–2416` recognizes number commands, shortcuts, workflows and pointing
before `client.ask`. Epoch checks discard old callbacks. Some compositor modes have a narrower local
path. `conversation.js` recognizes references to previous dialogue rather than guessing that
an ambiguous instruction is a follow-up. Idle connections close after 90 seconds when not listening
(`main.js:2188`).

**Port.** `assist/controller.rs` owns a bounded command queue, cancellation token, monotonic epoch,
clock and lease. Model work, OS probes and audio run off the UI thread. No parallel desktop batches.
Use the following transitions; Stop is accepted from every state, even during review or playback.

```text
Idle -> Acquiring -> Routing -> Local | Conversing | Observing
Observing -> Planning -> Validating -> Reviewing? -> Rechecking -> Acting -> Verifying
Verifying -> Observing | Done | Paused       Paused -> fresh observation or Cancelled
Any -> Stopping -> Idle                      Any error -> release resources -> Idle
```

Handle stop/cancel and outstanding review first, then reserved local intents, then local pointing,
then conversation or visual model resolution. Invalid reserved commands fail locally. A transcript
from the OS microphone can request a task; a page label, model reply, pasted history or tool output
cannot become a user command. Check generation before **and after** every await and just before
OS input. Discard late frames and completions. Pause means discard outstanding approvals, not resume
from an old cursor position. Exactly one terminal result per request.

### 04. Built-ins, completion and app catalog

**Today.** `app/commands.js:4–43,211–257`, `shortcuts.js`, `complete.js` and `windows-apps.js` cover
aliases, app launches, navigation, typing, chords, scrolling and suggestions. A successful
scroll permits “a little more” for 15 seconds in that direction by 200 units. Completion is not
blanket permission to run. Matching is language-dependent.

**Port.** Build a pure `parse(text, locale, context) -> Local | InvalidLocal | Unmatched` with typed
arguments. Share it across text, final voice and CLI. Preserve literal typed content; normalize
only the command. Compile app aliases into platform identifiers and resolve against installed
apps, never shell text. Scope scroll memory to the same target and successful operation. Make the
clock injectable. Test 14.999 versus 15 seconds, punctuation, unsupported apps, multilingual near
matches, unsupported capabilities and empty values. Assert zero network calls for every local case.

### 05. Action protocol and execution

**Today.** `app/commands.js:259–369` defines one desktop tool. Validate **all** 1–8 actions before
executing the first. The wire vocabulary and checks are:

- `open`, `type`, `press`, `label`: nonempty text up to 5,000 JS UTF-16 code units. `open` uses a
  catalog and `press` a normalized chord grammar. Count UTF-16 units, not UTF-8 bytes.
- `move`, `click`, `double_click`, `right_click`, `scroll`: finite points on a 0–1000 grid. Require
  both coordinates if either is given. Freeze an omitted click location at review, not execution.
  Scroll delta is integral with magnitude at most 3,000.
- `box`, `line`, `copy_region`: positive extents fully inside that grid. `label` is also positioned.
  `record` is 1–15 whole seconds. `wait` must remain bounded and cancellable.

**Port.** `assist/action.rs` owns a tagged Serde enum, checked point/region types and a nonempty
`ValidatedBatch`. Reject unknown fields, unsupported capabilities and malformed actions before any
side effect. Derive the provider schema and CLI validation from this contract. Distinguish `User`,
`Workflow`, `Model` and `LegacyTool` origins internally; never trust an origin sent over model JSON.
`executor.rs` alone holds the input handle. Recheck each step after prior actions. If step 2 fails,
report step 1 as applied, stop and do not retry the whole batch. Prevalidation is not rollback.
Preserve legacy MAGE-only operations via explicit adapters, not an expanded model capability set.

### 06. Named workflows and inputs

**Today.** `app/workflows.js:29–90` and `docs/commands.md` define save/list/run/delete and short
JSON step arrays, including local commands, bounded waits, named clicks, `wait for` and `expect`.
`{{input}}` must occupy the whole type or target field. Typed values come from a separate input,
not inline workflow text. Substitution is literal, not a second command. A replay can have real
consequences even if its definition is local.

**Port.** Store versioned definitions under user-owned MAGE data, independent of project scripts,
skills and scheduled jobs. Parse once into an AST, validate names and all 1–8 steps on save and
again on load. Bind only declared literal fields after parsing; reject missing/extra inputs,
recursion, shell snippets, hidden model fallbacks and unbounded polling. Preview resolved actions
without exposing secrets. Require a fresh target for each named click. `expect` fails immediately;
`wait for` observes until a deadline. Report the failed step and do not advance. Writes are atomic.
Offer explicit validated import of definitions only, never automatic OpenSky preference import.

### 07. Display selection, capture and coordinate spaces

**Today.** `app/share.js:1` keeps screen choice in memory because display IDs can be reused.
`main.js:1756,2625–2637` maps points and reacts to display changes. MAGE's resized screenshot
coordinates are a different contract (`src/desktop_control.rs:183`). Confusing screen points, frame
pixels and OS coordinates can click a neighboring control.

**Port.** `assist/frame.rs` holds `DisplayId`, `DisplayEpoch`, `FrameId`, timestamp, global origin,
logical and physical extents, rotation, crop, scale and source window. Keep `GridPoint`, `ImagePx`,
`LogicalPoint` and `DesktopPx` distinct. Convert through one tested transform. For a full unrotated
frame, relative x is `min(width - 1, round(grid_x * width / 1000))`; apply the origin once. Handle
crop, rotation and per-display scale explicitly; round region edges outward and clip. Never map a
legacy pixel through grid normalization by accident.

Require explicit selection for ambiguous displays. Capture only that display; exclude MAGE bar,
review and overlays or hide and wait for a compositor repaint before sampling. Fail closed if the
choice changes, a portal revokes the stream or the frame is stale/blank. A bounded latest-frame slot
replaces a screenshot backlog. Test negative origins, fractional DPI, portrait, hotplug, corners,
window crossing, stale frames and round trips against labeled fixtures before enabling real input.

### 08. OS input, application launch, paste and permissions

OpenSky splits `app/native.js`, `linux.js`, `gnome.js`, `gnome-portal.py`, `wayland.js`, `paste.js`,
`windows-apps.js` and `controls/*`. A screenshot does not prove input works. Probe capture,
target identity, user activity, injection, accessibility, shortcuts, clipboard and overlay
separately. Return `Available`, `NeedsGrant`, `Unavailable(reason)` or `Revoked` per feature.
Candidate Rust APIs below are feasibility work, **not** verified crate support.

| Target | OpenSky behavior | Rust implementation and ship gate |
| --- | --- | --- |
| Linux X11 | Separate capture/input helpers and accessibility | `x11rb` RandR, GetImage, XTEST, XKB and focus; AT-SPI via D-Bus. Prove own versus user input. |
| GNOME Wayland | Python portal bridge for shared screen and remote input | `ashpd`/`zbus` ScreenCast + RemoteDesktop; negotiate PipeWire frames and authorized input. Stop on revocation. |
| Hyprland | Compositor-specific route, not X11 | Probe portal first; Rust socket/protocol clients only for native capabilities. No shell fallback. |
| niri / Sway | `wayland.js` reduced local path, one active display and focus checks | Use compositor IPC and allowed Wayland protocols; keep local-only restrictions until verified. |
| Other Wayland | No universal permission to observe or inject | Report exact missing grants. Never silently use XWayland or privileged input devices. |
| Windows | Native input and UI Automation, known application IDs | `windows` bindings for capture, per-monitor DPI, foreground HWND, SendInput, UIA/COM and app activation. Refuse secure desktops. |
| macOS | Quartz input, AX worker and OS privacy grants | Rust Objective-C/CoreGraphics bindings, ScreenCaptureKit, AX and NSWorkspace. Test signed app, revocation and secure fields. |

Keep `assist/platform/` adapters small. Use dedicated thread ownership where required by COM, AX or
an event loop. An OS library like PipeWire must be explicitly accounted for: prefer a Rust protocol
implementation; if the only workable client links another native runtime outside the accepted OS
boundary, keep that backend disabled in the strict profile. Do not replace helpers with a Rust
`Command` that invokes the same helpers. Launch only approved applications via platform activation.

For typing, prefer native Unicode events or an authorized text API. If paste is necessary, bound the
clipboard lifetime and restore only if the clipboard still contains MAGE's own write. Decline if
important formats cannot be preserved. Never overwrite a concurrent user copy. Release synthesized
modifiers on error, focus loss and cancellation. Test IMEs, non-US layouts and clipboard races.

### 09. Accessibility and semantic targeting

**Today.** `app/controls/platform.js:86–125` bounds reads and selects `mac.js` via `worker.js`,
`windows.js` or `linux.js`. `front.js` and `map.js` associate the foreground window with visible
controls, roles, names, focus, geometry and action hints. Missing accessibility information is not
proof of a safe target. Some Wayland paths lack this control map entirely.

**Port.** `assist/access.rs` maps AX, UIA and AT-SPI into bounded snapshots. Include process,
window, stable control identity where available, role, enabled/secure state, clipped rect, focus,
source frame and generation. Bound tree depth, node count, string length and time. The source uses
short deadlines (310 ms snapshot, 520 ms other operations); test rather than block GPUI. Isolate
hung OS calls; timeout invalidates the result even if an OS thread returns later. Do not read
password values. Local matching and hit testing use the full safe snapshot; the model gets no
control names by default. Resolve a named control only if visible, actionable and unique. Refetch
identity before actuation. Test duplicate names, occlusion, moved controls and reused window IDs.

### 10. Numbers, OCR and pointing overlays

**Today.** `app/controls/numbers.js` gives up to 48 targets for 20 seconds, single-use and bound
to the current window (`PRODUCT.md:691`). `pointing.js:1–9` prefers an
unambiguous whole label; `label-worker.js` supplies local OCR. Its limits are 4 million pixels,
700 ms to read and 120 seconds idle before teardown. `overlay.js`, `pointer.js` and `label.js` show
labels, boxes, lines and pointer hints. Marking something is different from clicking it.

**Port.** `assist/targets.rs` ties numbers to a map generation, window and display. On a requested
number, show its target, always ask, then re-resolve and verify. Never turn an unknown or stale
number into an AI prompt. A local
point request tries accessibility, then bounded OCR on the selected frame. Evaluate `ocrs` + `rten`
with Rust-only features and licensed weights against multilingual fixtures; disable OCR until it
passes. OCR is **mark-only**, not permission to click. Use a transparent, nonactivating GPUI overlay
with input passthrough, collision handling, clamped labels and expiry. If unavailable, report the
mark without pretending it was drawn. Clear on Stop, screen change or a new unrelated request.

### 11. Safety, review, takeover and verification

**Today.** `app/controls/cost.js:130–205` evaluates label, app, shortcut and consequences;
`guard.js:5–111,218` compares targets and handles uncertain results. `question.js`, `answer.js`,
`review.js`, `review-preload.js` and `input-guard.js` handle review, spoken answers and real user
activity. `providers.js:5–10` has `matters`, `all`, `never`. Unknown targets receive extra scrutiny.
A changed screen, a changed focused field and no change near a click are different outcomes. On
Linux even mouse movement may pause work; Windows and Mac distinguish some other-window activity.

**Port.** This is the security boundary. `assist/guard.rs` produces `Deny`, `HandOff`, `Ask`,
`AllowOnce` or `Pause`. Apply normal MAGE policy first, then this more restrictive policy across
**every** front end. Existing desktop rules can skip prompts in YOLO; they must not skip identity,
sharing consent or an explicit high-consequence review. Do not port `never` as a bypass.

1. Verify owner, current consent, selected display, foreground window and fresh frame. A model's
   assertion that the user approved something is data, not evidence.
2. Classify by action **and target**. A click on Send, a destructive button, form submission,
   publishing, purchases, uploads, clipboard replacement or recording needs explicit review. Unknown
   identity cannot authorize input. Secure fields, payment credentials and OS authorization prompts
   are for the user. Keep ordinary marking distinct from injection.
3. Show a trusted, local review card with app, action, destination, exact nonsecret payload, target
   preview and step count. Default to cancel on timeout, lost focus, ambiguous speech or disconnect.
   Do not accept model audio or background text as approval. Start with physical approval only.
4. Issue a short-lived, single-use permit bound to lease, epoch, step, payload, window, focused
   element, geometry and target evidence. Return focus and capture again. Compare the actual target,
   not merely the process name. If mismatched, discard and pause. Never serialize a permit.
5. Execute one step, sample the result and compare state/region. Distinguish confirmed effect,
   uncertain/no visible change and changed elsewhere. Do not repeat an uncertain click, submission
   or typed value. Require new evidence before continuing and show partial progress.
6. Real input, a display transition or an unobservable takeover invalidates queued steps. Escape,
   Stop, CLI interrupt and quit must interrupt waits, model streams, audio, capture and recording.
   An OS event already delivered cannot be undone. No new input may begin after revocation.

**Acceptance trace:** “click Send” targets window A. Review opens; the user moves to B, or A has a
different conversation when focus returns. The permit must fail, input count stays zero and the UI
says what changed. Repeat with the same window title, moved button, swapped monitor and expired
permit. A permitted send followed by a network timeout must never cause a second send.

### 12. Screenshot, region copy and recording

**Today.** `app/main.js:1616–1756` handles regions and local files; `bar.js:543` uses a browser
`MediaRecorder` for silent WebM. Screenshots go to the clipboard, recordings last 1–15 seconds with
a red indicator. A model proposal is not the same as an explicit local recording request.

**Port.** `assist/media.rs` crops the selected frame using the same transform, encodes PNG with
`image`, and writes through a clipboard interface. Local copy is not a model attachment. Recording
needs fresh local consent, visible countdown, no audio track, a bounded frame queue, disk-space and
byte limits, cancellation and atomic finalization. Test interrupted writes and cleanup. Prototype
Rust `rav1e` with native assembly disabled plus a compatible Rust WebM muxer. Check AV1 playback,
CPU load and frame timing on each target. If that fails, ship still images only until a verified
encoder exists; a PNG sequence is not WebM parity. Do not shell out to FFmpeg.

### 13. Provider catalog, credentials and connections

**Today.** `app/ai.js`, `providers.js:21–71,131–164`, `connections.js` and `gateway-url.js` separate
model choices, credential detection, endpoint validation and connection tests. Paths include OpenAI,
Gemini, OpenRouter, Vercel, DeepSeek, TrustedRouter, custom OpenAI-compatible URLs, ChatGPT via
Codex and local services. Secrets may come from environment or Electron safe storage. Custom keys
are endpoint-bound. `connector.js` can fetch Codex; `codex.js` drives a subprocess.

**Port.** Extend `src/providers/{catalog,models,registry}.rs` and `src/chatgpt.rs` rather than
installing Codex or duplicating account state. Represent `vision`, `native_tools`, `stream`,
`audio_in/out`, `locality` and `control_hints` explicitly per selected model. Test ChatGPT desktop
tool/image support separately from chat. Do not promise subscription equivalence or silently
switch to a billed API. Missing capability means disable that mode or offer a named alternative.

Use user credentials scoped to the selected origin. Key-shape detection is local and cannot justify
sending a credential to a guessed URL. Require TLS for remote services, reject userinfo and unsafe
redirects, pin custom credentials to origin, and keep local-only endpoints loopback-only. Route key
lookup through MAGE settings; `src/secrets.rs` supports external programs, so a strict port
needs in-process OS credential access or explicit environment input. No secrets in logs, child
environments, fixtures, projects or command history. Forget consent when destination changes.

### 14. Model protocols, context and observation loop

**Today.** `openai.js`, `gemini.js`, `gemini-wire.js`, `realtime.js` and `minicpm.js` cover native
or live protocols. `chat-completions.js`, `chat-stream.js`, `openrouter.js`, `vercel.js`,
`deepseek.js`, `trustedrouter.js`, `local-vision.js` and `codex.js` adapt other APIs. Providers
are not interchangeable. For example, `chat-completions.js:186–210` keeps the last eight text
messages, rejects multiple tool calls and warns when actions arrive as prose. `PRODUCT.md:141–152`
specifies a 20-round API/server bound and 90-second idle disconnect.

**Port.** `assist/planner.rs` uses MAGE's `ChatRequest`, `Part`, `ToolSpec`, transport, auth and
usage accounting, including budgets. Give it **only** a desktop tool, not bash, files, MCP or the
coding history. On visual turns, send only an authorized frame and optional sanitized hints.
On explicit conversation follow-ups, omit both frames and tools. Assemble streaming deltas before
validation. Do not execute a JSON-looking answer. Reject malformed, parallel or unsupported
tool calls. A result is a fresh observation plus outcome, not a claim that a click succeeded.

Cap all new adapters at 20 rounds, plus wall time, data and user budget limits. Keep eight recent
text entries per owner/provider in RAM; evict on Stop, switch or idle expiry. Bound live turns
separately. Never reuse an old frame on provider retry. A transport retry may retry a read, not a
side effect. Mock fragmented arguments, disconnect before/after dispatch, cancellation, no tools,
wrong media type, text-only replies and loops in `examples/mock_provider.rs` and `tests/e2e.rs`.

### 15. Local services, on-device inference and model delivery

**Today.** `local-services.js:3–48,63–120` probes Studio, Whisper, MiniCPM and Ollama separately.
An installed model may not have vision or may route to the cloud. `on-device.js:10–23` describes a
`llama-server` runtime, Qwen3-VL GGUF weights and a vision projector. `whisper.js` manages a speech
runtime and weights. `download.js` supplies download checks. Local API access is **not** embedded
inference.

**Port.** Ship local built-ins with no model files. Optionally support separately configured local
HTTP services via Rust clients, labeled **external service**, never required or started by MAGE.
Do not count these as the embedded pure-Rust implementation. Validate host, model ownership,
vision/tools, timeout, redirects and offline behavior. Never fall back to cloud automatically.

For embedded inference, spike Rust tensor backends such as Candle with native acceleration features
disabled. Verify tokenizer, image processor, projector, quantization, memory, latency, accuracy and
tool format before choosing weights. A GGUF loader may not support this model. If unsupported,
select a tested Rust-compatible vision model and document the difference, or leave the feature off.
Use licensed data-only artifacts with pinned size/digest, opt-in download, progress, cancellation,
atomic rename, cache versioning, free-space checks and removal. Reject executables and archives with
unsafe paths. Test corrupt, interrupted and offline installs. Benchmark CPU-only hardware before
advertising private vision.

### 16. Voice, playback and interruption

**Today.** `audio.js`, `speech.js`, `whisper.js`, `wave.js` and `main.js:2066–2188` split capture,
speech segmentation, transcription, live audio and feedback. In one path final transcripts take the
same local command route as typed requests. In another, OpenAI Realtime, Gemini Live or another live
service hears audio directly. A live service may receive audio before local recognition is possible.
`speech.js` uses 20 ms mono PCM16 blocks at the service rate. `controls/answer.js` recognizes
spoken review responses locally even during a live session. The upstream Linux download omits
speech (`PRODUCT.md:1105`).

**Port.** Start with push-to-talk. Use `cpal` callbacks and a bounded ring buffer; move resampling,
voice activity detection and inference off the callback thread. Separate listening, transcribing,
review and playback. Indicate the microphone destination before capture. Do not execute speculative
partial transcripts. Stop closes streams, drops unconsumed samples and cancels speech. Suppress
self-transcription; test echo, barge-in, missing devices, silence and sample-rate changes.

Reuse `src/ui/voice.rs` and `src/local_voice/audio.rs` concepts. `Cargo.toml:180` currently
couples `cpal` to `ort`. Extract a device-only feature, make `local-voice` depend on it and
keep `ort` out of the strict build. Prototype a Rust Whisper implementation and TTS graph with
licensed weights. Existing Moonshine/Kokoro under `src/local_voice/` rely on ONNX Runtime; existing
external voice helpers are not a strict fallback. If Rust speech synthesis lags, ship text replies
and mark the gap. Separately gate opt-in remote transcription and live WebSocket transports, with
explicit screen/audio consent, turn IDs, backpressure, cancel acknowledgments and reconnect without
replay. Never infer that a live voice provider has local-only privacy. Defer wake word and spoken
approval until replay and activation tests pass; require physical confirmation for risky steps.

### 17. Configuration, privacy, diagnostics and retention

**Today.** `app/main.js:775–809,2481` loads preferences and resets some sharing choices when the
provider changes. `options.js`, `providers.js`, `trouble.js` and `SECURITY.md` distinguish settings,
keys, data sent to a service and troubleshooting. `share.js` deliberately avoids a durable display
selection. In MAGE `src/agent.rs:1796–1801` puts tool images into conversation parts. A normal
attachment is therefore the wrong default for a private observation.

**Port.** Split durable user choices from ephemeral grants. Extend the user-owned `[desktop]` config
with versioned, default-off assistance, remote observation, voice and recording choices. A project,
restored tab, model, workflow or scheduled job cannot enable them. Use separate grants for screen
access, sending pixels, control labels, microphone and injection. Show recipient and data types;
revoke and clear buffers on any provider, user, owner or display change.

| Data | Default destination and lifetime |
| --- | --- |
| Session owner, display, focus, controls, evidence, permits | RAM only, one generation |
| Pixels, OCR, audio, provider turn context | Bounded RAM, only authorized outbound fields, no replay |
| User settings and workflow AST | User-only storage, schema checked and atomically replaced |
| Credentials and tokens | Existing scoped auth/OS secrets, never a workflow or project |
| Screenshot or clip | Explicit local clipboard/file action; never automatically attached |
| Operational diagnostics | Reason code, backend, latency, counts; no payloads or window titles |

Use a transient observation path. Audit `dump_request`, logs, `src/store.rs`, resumed chats,
exports, summaries, memory, usage traces, CLI output, crash diagnostics and test artifacts. Keep
ordinary coding attachments unchanged. A desktop result entering chat is a sanitized summary unless
the user attaches a file. Test with unique canaries in pixels, OCR, names, audio, text and
credentials; inspect mock requests, local files and restored sessions for leaks. Explain grant
denial, unavailable backend, changed target, expired permit and ambiguous outcome separately.

### 18. Headless CLI and event protocol

**Today.** `bin/opensky-cli.js` and `app/headless/` run without Electron, **not** without a
graphical session. `cli.js` and `runner.js` coordinate `capture.js`, `open.js`, `target.js`
and `approve.js`. Text via arguments or stdin, provider/model selection,
slow pointer and NDJSON are supported. CLI credentials differ from GUI settings. Review uses the
controlling terminal, not piped stdin. It snapshots geometry, click regions and focus, waits for
focus restoration and rechecks before injection. Voice, recording, region copy, numbered controls,
workflows and some providers are unsupported. Marks are reported rather than drawn.
Upstream rejects model typing on macOS and Windows without focus verification. Windows also
lacks the `/dev/tty` approval route (`docs/cli.md:83`). A Rust CLI must prove equivalent checks.

**Port.** Add `mage assist` alongside `src/headless.rs`, not an implicit change to `mage -p`.
Support one-shot and line mode. Separate input, trusted review and stdout; no approval channel
means reject before input. Coordinate with the GUI lease. Reject unsupported batches and malformed
reserved local commands before contacting a provider. Expose `status`, `action`, `mark`, `done`,
`error`, exactly one terminal event per request. Redact payloads by default even though upstream
prints typed text. Preserve exit classes 0 success, 1 failure/decline, 2 configuration/usage, 130
interrupt. Test a pipe containing `yes`, no TTY, stale focus, concurrent clients, Ctrl+C during each
phase and valid JSON with no progress noise. No desktop service is implicitly enabled on CI.

### 19. Packaging, updates, licenses and test infrastructure

**Today.** `app/updates.js` checks a manifest before installing a release. `download.js`,
`login.js`, `scripts/`, `packaging/`, CI workflows and `test/` cover distribution, platform
integration and JS tests. `PRODUCT.md:1105` and
`ROADMAP.md` list unfinished work; they are not proof of support. OpenSky's `LICENSE` is MIT,
copyright 2026 Saad Kamal and Opensky contributors.

**Port.** Keep MAGE's build, release and update path. Never introduce a second background updater,
external runtime installer or login auto-start by default. Audit the licenses of weights, speech
voices, OCR data, icons, fonts, translations and test vectors separately. Include the upstream MIT
notice in `THIRD-PARTY-NOTICES` when adapting substantial source or fixtures. Use independent
Rust tests based on behaviors. Gate dependencies by platform and feature. Verify installers, desktop
entries, privacy strings, entitlements, app identity, portal permissions, signed builds and quiet
login on real machines. Uninstall must not leave an active service or permission-dependent helper.

## 4. Implementation order and acceptance gates

Each item is a separately reviewable change. Do not start with streaming voice or autonomous input.

| Milestone | Depends on | Deliverable and exit test |
| --- | --- | --- |
| M0: contracts | None | Inventory fixtures; user-only flag; pure Rust action types, fake clock, fake desktop and mock planner. No real input. |
| M1: local bar | M0 | GPUI route, session owner, Stop, parser and dry-run workflow. Local and malformed reserved commands make zero requests. |
| M2: see only | M1 | X11 display selection, transforms, accessibility and local marks. Confirm correct display and no overlay feedback in a real window. |
| M3: controlled input | M2 | Guard, review, takeover, clipboard and executor. Type into a disposable test form; prove stale approval sends nothing. |
| M4: local parity | M3 | Numbers, guarded workflow replay, OCR-only pointing and region copy. No network and no automatic repeat on uncertainty. |
| M5: model turns | M3 | Restricted mock provider, transient frames, canaries, history and budgets. Demonstrate observe → approve → act → verify → stop. |
| M6: CLI | M3, M5 | Same service, TTY and NDJSON contract. Reject a simultaneous GUI or CLI owner and all unsupported side effects. |
| M7: other desktops | M2, M3 | Port each platform separately. Repeat the M2–M6 gates per capability; never set a blanket “Wayland supported” flag. |
| M8: speech and local AI | M4, M5 | Rust push-to-talk, local inference spikes and optional live providers. Pass privacy, CPU, interruption and device-loss tests. |
| M9: media and release | M4, M7 | Verified silent WebM if feasible, accessibility polish, setup, localization, signed builds, notices and documented limitations. |

**First usable slice:** M0–M3. On X11, invoke the bar from a MAGE tab, select a disposable editor,
request a literal phrase, inspect the destination and approve. Verify it appears exactly once.
Repeat while changing focus, pressing Escape, switching tabs and moving the pointer. No other window
receives input. Run with no API keys, no microphone, networking blocked and no automation utilities
on `PATH`. This proves the most important boundary before model, audio or video work starts.

### Concrete contracts for the first change

- `assist/mod.rs` exports only service commands, snapshots and safe outcomes. `controller.rs` owns
  the queue, one lease, cancellation, activity monitor and state transitions. No GPUI entities in
  the service; pass IDs and messages across threads.
- `action.rs`, `commands.rs`, `workflow.rs`, `frame.rs` and `guard.rs` are deterministic. Use a fake
  clock and versioned fixtures. Invalid batches cannot construct the executor's input type.
- `platform/mod.rs` separates `Observe`, `Input`, `Clipboard`, `Activation` and `UserActivity`.
  `Observe` returns frame and control IDs. `Input` is private to `executor.rs` and consumes
  a non-cloneable permit. The fake backend records every attempted event, even failed ones.
- `planner.rs`, `speech.rs`, `media.rs` and UI/CLI adapters can propose requests or render results;
  none can inject events or forge evidence. Start with no-op **unavailable** capabilities, not
  successful placeholders. Feature-off builds retain existing MAGE behavior.

### Verification and rollout

Use OpenSky's `test/*.test.js` as a behavior index. Do not add a Node dependency to MAGE CI.

- Parsing and targeting: `typed-command`, `workflows`, `numbers`, `pointing-pool`, `target-check`.
- Safety: `control-guard`, `costs`, `approval`, `keyboard-approval`, `input-guard`, `share`.
- Services: `connections`, `local-services`, `conversation`, `chat-stream`, `early-transcription`.
- Platforms: `gnome`, `wayland`, `linux-controls`, `mac-controls`, `windows-controls`.
- CLI: `headless-approve`, `headless-capture`, `headless-cli`, `headless-runner`.

1. **Unit and property tests:** fixture-driven parser, validators, focus/geometry, UTF-16 lengths,
   capability denial, timeouts, permit reuse, partial failure and cancellation at every await.
   Each safety test must also fail if its corresponding guard is removed.
2. **Integration:** deterministic mock provider and synthetic desktop. Check exact request fields,
   no hidden tools, zero traffic for local tasks, no sensitive persistence, independent tab
   ownership, reentrancy and one terminal outcome. Never inject into a developer's active desktop.
3. **Real windows:** isolated Xvfb with two disposable windows first. Then physical mixed-DPI X11,
   GNOME portal grants, Hyprland, niri/Sway, Windows UIA and signed macOS AX tests. Xvfb cannot
   prove compositor restrictions, hotkeys, physical takeover, audio or secure-field behavior.
4. **Builds:** from MAGE's Nix dev shell run `cargo fmt --check`, `cargo test --bin mage`,
   `cargo test --features yolo --test e2e` and `just check`. Exercise the new feature on/off,
   no-default-features and the strict dependency profile separately. Audit `cargo tree -e features`,
   native build scripts, runtime linkage, subprocess traces and network destinations. Rebuild the
   normal binary before live cloud testing. Isolate test config, data and credentials.
5. **Release:** document switches, consent, data destinations and per-platform limitations in
   `docs/window.md`, `docs/tools.md`, `docs/permissions.md` and `docs/providers.md` as they land.
   Track unverified hardware, provider and installer runs in `TESTING.md`; move them to Checked only
   with date and evidence. Live account checks require separate authorization. Keep the feature off
   by default until its designated platform passes. A user can disable it without losing chats.

The highest-risk unknowns are trustworthy Wayland target identity and takeover, nonactivating GPUI
overlays, Rust-only multimodal inference and real-time WebM encoding. Prototype those independently.
If a prototype fails, disable the affected capability and publish the gap; do not weaken the guard,
start an external helper or silently send private data to a cloud model.

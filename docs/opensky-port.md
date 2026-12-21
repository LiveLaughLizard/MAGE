# Porting OpenSky into MAGE in Rust

**Implementation status:** See the [Assist port ledger](assist.md#port-ledger) for current
coverage by system and the [milestone crosswalk](#milestone-crosswalk) for acceptance gaps.
Use [Assist setup](assist.md#enable-and-run) for actual commands and permissions.

**How to read this design:** “Today” describes the historical OpenSky source, not what MAGE
must reproduce. The MAGE design and example contracts are proposals. Evaluate the port against
the safety constraints and exit tests below, not the presence of a particular module, dependency
or OpenSky behavior. An unsupported operation must fail closed even if OpenSky had a fallback.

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

**Delivery decision:** full GNOME parity requires authorized input, not injection
on every compositor. `portal bind` retains a temporary RemoteDesktop grant
for reviewed frame and target comparisons only. Even a matching stream ID maps
pointer coordinates, not the receiving surface. Keyboard delivery follows seat
focus. Sway IPC and idle events cannot make a focus check and a portal send one
operation. A user can intervene between them. Do not add a send after the guard,
even with another confirmation. A safe backend must retain and invalidate the
reviewed stream, reject stale target/activity generations at delivery and release
held input on revocation. The implementation meets refusal, not control.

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

### Milestone crosswalk

The numbers refer to the [system inventory](#1-system-inventory) and matching ledger rows.
These are examples of what still blocks each exit test, not a second backlog. Later features
have landed out of order. None of the milestones has passed its **full** gate. In particular,
the [isolated X11 checks](assist.md#verification) demonstrate specific interactions, not
physical takeover protection or release readiness.

| Gate | Systems | Implementation compared with the exit test |
| --- | --- | --- |
| M0 | 03–06, 11, 19 | Versioned 40-phrase catalogue and negations for three platform contexts; compiled Linux comparisons with OpenSky for 495 previews and 44 refusals; scripted observations and clock for stale, stopped, late and declined reviews. Native platform and live protocol fixtures remain. |
| M1 | 01–04, 06, 17 | Independent tab-owned GPUI overlay, Linux above/all-workspace requests, tray re-registration, localized controls, literal typing, remote Stop, Pause, suspend detection, stale marker recovery and opt-in forwarding. After a model turn, 444 previews made no further POST. Xvfb checked shortcut conflicts and a private bus checked logind, browser and XDG dispatch. Real shell policy, physical lock transitions and broader app coverage remain. |
| M2 | 07, 09–10 | X11 capture, regions, ordered frame IDs, full numbered map recheck, secure overlaps and XRes bar exclusion. Display selections reject changed, zero-area and overflowing bounds. Verify mixed-scale mapping, compositor repaint and independent overlay exclusion. |
| M3 | 05, 08, 11 | GTK typing, Xvfb form events, US and German XKB groups, same-control drag, single-use XRes paste into an empty clipboard, modifier release, held-key and echo guards. The ordinary desktop tool supports profile status only. Reviewed tool effects, cross-control drag, occupied clipboard restoration, composed text and physical takeover stress remain. |
| M4 | 04, 06, 09–12 | Multi-step and per-effect review, bounded AT-SPI, redacted GPUI step editing, migration, multi-field binding and dry runs. GTK checked an OpenSky-saved form workflow and explicit X11 client switches with fresh review. Xvfb checked EWMH and ICCCM frames. Other platforms and automatic target resolution remain. |
| M5 | 03, 11, 13–14, 17 | Mock Chat Completions, Responses and Gemini, bounded filtered follow-ups, task UUID, argument-free proposal summaries, optional rates, fixed and accessibility-based pixel masks, token and upload limits and duplicate rejection. GTK verified a semantic transition and an ignored Enter. Answers remain unverified. Need broader semantics, richer sensitive-content detection, capability discovery and live validation. |
| M6 | 03, 11, 18 | Typed marks, coded errors, indexed bounds and legacy descriptions, Bash completion, PTY cancellation and timeout, guarded slow X11 input, provider/model selection and Linux RAM-only follow-ups. Separate clients retained text without pixels or tools in three protocol fixtures. Idle line clients release the lease and report SIGINT. Full exit matrix, non-Linux continuity and native Windows exclusion tests remain. |
| M7 | 07–11, 18 | Temporary grant checks, final-poll revocation and subscription-loss tests, display-addition invalidation, bounded ScreenCast preview and Sway target binding checks. Linked headless Sway delivered one fixture-authorized click. Continuous recording and production conditional input remain. Windows and Apple binding checks were not native builds. |
| M8 | 13, 15–16 | Trained Kokoro, Moonshine Base, Wav2Vec2, Whisper, RTen classification and OCR, virtual CPAL playback/capture, latched stalls, default-device checks, bounded same-device recovery and mock duplex rejection. Settings, physical echo, routing behind stable aliases, live interruption, quality evaluation and an embedded VLM remain. See [test evidence](../TESTING.md#checked). |
| M9 | 01–02, 12, 17, 19 | GIF recovery, exclusive writers, slow-source checks, optional silent AV1 WebM decoded with FFmpeg, in-window recording banner, reviewed deletion, local diagnostics, 67 bar locales and [Linux packaging](assist-packaging.md) with notices and dependency inventory. System-wide recording visibility, accessible setup, detailed messages, signing, platform packages and installation checks remain. |

**Crosswalk audit (2026-12-20).** `just check-assist` includes the isolated
screen CLI test and X11 form test. The run passed 163 Assist unit tests,
14 CLI tests and both isolated tests. The private PipeWire registry test passed
separately. The full Assist-feature binary passed 509 tests with eight opt-in
cases excluded from that run. The `yolo` E2E run passed 60 cases and two
separately enabled cases. The extracted Linux debug executable matched the
tested binary; strict CycloneDX 1.5 validation accepted 768 components and
rejected an invalid type. `MAGE_TEST_FFMPEG=1` also decodes the AV1
track and checks RGB values. The virtual microphone captured 80,000 samples
at 16 kHz with PulseAudio latency set to 140 ms. Three consecutive 150 ms
Kokoro playback and capture checks also passed. Forcing 40 ms led to
intermittent failure. This is not an acoustic echo or hardware takeover test.
The table distinguishes outstanding implementation from tests that still need
native systems, physical devices or authorized endpoints.

**Overlay and workflow comparisons (2026-12-20).** With `../opensky` passed as
the second argument, `tests/assist-window.sh` runs `app/visibility.js` against
a recording window object. It compares the Linux requests to actual X11
properties on the compiled GPUI overlay. The bar stays visible after the main
window is unmapped; Escape removes only the overlay and `--show` reopens it.
This checks EWMH requests, not whether a particular shell honors them.

`tests/assist-form.sh` uses OpenSky's workflow writer. Its native parser rejects
`switch window`; this is an intentional MAGE extension, not a claim that
OpenSky imports it. The compiled CLI reviewed each switch, typed only into
the second GTK window and switched back. Unmapping or moving the proposed
destination during review prevented the switch. Resolution binds an exact
title to one viewable client, PID, XRes owner and geometry; the server grab
covers final revalidation and focus, not human review or repaint. Each switch
invalidates old control numbers. The same fixture compares unconfigured
planner and workflow exits, including both orders of mixed failing lines,
with the real OpenSky CLI. This is not the entire exit matrix.

**Regression run for the independent window (2026-12-20).** `just check-assist`
passed 166 Assist unit tests and 14 CLI cases, plus the isolated screen and X11
form cases. The full feature binary passed 512 unit tests, with eight ignored.
All three ignored Assist cases passed separately: X11, private PipeWire
removal and virtual Kokoro playback. The mock E2E runs passed 60 default
and two gated cases. Ten upstream Node suites passed 224 tests with Electron
installed locally. `tests/assist-upstream.cjs` matched 495 previews and 44 refusals.

The compiled app registered again when the private tray watcher restarted.
The GTK handoff checked Escape during review and switching tabs, not just
closing an idle window. The provider fixture decoded a submitted PNG: both
text fields were black outside the fixed mask and background pixels remained.
Private Sway still refused injection. The unsigned Linux archive matched the
tested binary and its 768-component CycloneDX 1.5 file passed strict validation.
The unoptimized OCR run missed its deadline; building RTen and `ocrs` at
opt-level 3 passed classification and OCR. The pinned float speech model
produced a non-executing draft with transcription errors. A mismatched model
failed the fixture's checksum preflight. These are not device accuracy tests.

**Editor and desktop follow-up (2026-12-20).** OpenSky's `app/workflows.js`
accepts typed save, list, delete and run requests. The graphical editor is a
MAGE extension, not an upstream file format or an unattended executor.
`tests/assist-window.sh` clicked through invalid literal rejection, save,
reopen, replacement, CLI inspection and staging for preview. The store test
also checked input binding, reorder, rename, stale saves and deletion.
`tests/assist-handoff.bash` ran a parameterized workflow in a real GTK field
with Spanish approval controls and checked that refusal did not repeat input.
`tests/assist-reparent.sh` checked missing WM state, moved frames, ambiguous
titles and successful focus under synthetic frames. It did not test a real
window manager's activation policy or weaken overlay coverage checks.

The first pass had ten label sets, including German, Spanish, French, Japanese
and two Portuguese variants. The audio retry test checks one 50 ms retry for
a busy device before starting, never replaying audio after a stream error.

**Follow-up regressions (2026-12-20).** Formatting and `just check-assist`
passed, including both Clippy configurations, 175 Assist unit tests, 14 CLI
tests and isolated geometry and Xvfb tests. The full feature-enabled unit run
passed 521 tests with eight ignored. All three ignored Assist unit tests passed
separately: Xvfb, virtual narration and the private PipeWire daemon. GStreamer
advertised 320×240 RGB; the Rust client selected that format and detected source
removal with the daemon still running. This checks format discovery, not video
frames. Both E2E runs passed (60 normal and two isolated). OpenSky passed 224
tests; differential checks matched 495 previews and 44 refusals. The private
Sway checks still refused input without atomic surface binding.

### Desktop parity matrix (2026-12-20)

These results supersede the earlier format-only, EWMH-only, ten-language
and pre-start retry checks.

The 2026-12-20 rerun passed `just check-assist`, 546 unit tests (12 ignored
by default, including seven Assist cases run separately), 62 E2Es including
both GUI cases, and 224 tests from the ten upstream parity suites. Differential
checks matched 495 previews, 44 refusals, 67 phrase rows and 15 shared labels.
The trained RTen checks used a private display and a virtual microphone.
These results do not establish production compositor or hardware support.

| Area | Implemented and compared locally | Remaining implementation | External verification |
| --- | --- | --- | --- |
| Wayland capture | Local preview for 1–60 seconds (default 10), up to four frames per second. Private PipeWire covered 17 shared-memory formats, HLG linear NV12, PQ tiled NV12 with modifier fallback, DRM timelines, rotation and AMD tiled and DCC BGRx. GPU tests covered four YUV layouts, full and limited BT.601/709/2020 and simulated device failure. Unit tests covered eight orientations, bounded affine previews, eight packed 10-bit layouts and BT.2020 HDR to SDR conversion. | The preview grant does not authorize saving a recording. Affine settings are local, not negotiated target coordinates. Unknown layouts and hidden links fail closed. | Check GNOME and KDE consent, monitor identity, HDR reference content, cadence, revocation under GPU load, hotplug, scaling, physical multi-GPU import, packed tiled YUV and other drivers. |
| Wayland recording | `portal record [gif\|webm] SECONDS` requests a separate temporary monitor grant for 1–15 seconds. Saving requires successful closure. | No reuse of preview grants or system audio. | Verify consent, playback, Stop and revocation in live sessions. |
| Wayland input | `portal bind X Y` checks identity, geometry, orientation and repeat pixels. Linked Sway 1.12 received a private Rust proposal. With fixture approval an XDG client received a click, scroll and plain key pair. | **No end-to-end input from MAGE.** The portal must authenticate the application, issue the private channel and bind trusted approval to the frame, surface, action and seat. Stock RemoteDesktop has no such operation. Drag and text sequences are not implemented. | Keep stock Sway refusing input. Verify real consent, focus handoffs, revocation, lock, disconnect and display changes during review. |
| X11 | Xvfb compared EWMH and ICCCM clients. Missing client lists permit a bounded anonymous-frame search. Normal client state, ownership, unique title, geometry and review guards still apply. | No guessing through opaque frames, incomplete ownership or non-ASCII legacy titles. No raising override. | Exercise production reparenting and tiling managers, overlays and multiple monitors. |
| Audio | `listen` and `transcribe` discard partial audio and offer one same-route retake. `live` and `duplex` end the failed session before offering one freshly reviewed session with the same endpoint and device IDs. Nothing is replayed. A private PulseAudio monitor and WebSocket peer check separate sessions and the replacement turn. | No stitching, driver-queue reconstruction, route migration or recall of audio already transmitted. Playback-only narration does not record a turn. | Induce busy and invalidated callbacks on hardware. Check substitutions behind stable device aliases, gaps, echo, recognition accuracy and server-side handling of disconnected partial turns. |
| Localization | All 67 bar locales include action labels, redacted workflow steps, common diagnostics, microphone and portal reviews, restart warnings and live progress. Tests exercise template values, 67 upstream phrase rows and 15 shared labels. | The CLI, remaining device-specific and protocol diagnostics and free-form provider content are not automatically translated. | Native speakers should check meaning, text fit, font fallback, right-to-left layout and approval wording. |

**Capture boundary (2026-12-20).** The rerun passed 551 unit tests (13 ignored
by default), the ignored kernel import test and 44 private PipeWire cases.
Wrong-source and approved-source/removal checks ran for 17 shared-memory
formats and five DMA-BUF configurations: linear NV12 from `udmabuf` and AMD
GBM, delayed explicit NV12, tiled BGRx and two-plane DCC BGRx. The last two
used GLES writes and EGL image import, not CPU mapping. These were private
producers, not a live desktop. The timeline and modifier tests ran separately.

Tests cover independent I420, YV12, NV12 and NV21 plane bounds, padded rows,
chroma order, truncation, invalid descriptors and transport mismatches. The
receiver checks the negotiated modifier and dimensions again. Only linear
layouts enter CPU mapping, with readiness polling and `DMA_BUF_IOCTL_SYNC`.
The GPU path requires the exact GBM plane count and EGL modifier. Explicit
sync requires paired DRM descriptors, a bounded acquire wait and release after
readback. Timeout, malformed blocks, resize and modifier substitution were
tested. Portal closure was tested with synthetic events, not desktop consent.

**Input boundary.** Sway 1.12's `sway-ipc(7)` documents `SYNC` as unsupported.
Even an ordering barrier would not make a focus query and injection atomic.
The installed KDE and COSMIC portal manifests advertise both ScreenCast and
RemoteDesktop. This is not evidence of a working grant on Sway.
The standard RemoteDesktop XML exposes `NotifyPointerMotionAbsolute` and
`ConnectToEIS`, neither with a reviewed-surface precondition. Installing a
different backend alone cannot close the race.

In Sway 1.12, [`cursor.c`](https://github.com/swaywm/sway/blob/1.12/sway/input/cursor.c)
resolves scene hits, including lock surfaces. The
[`default seat operation`](https://github.com/swaywm/sway/blob/1.12/sway/input/seatop_default.c)
can change focus or enter a grab during button handling. Keyboard routing
is separate. A focused container ID alone cannot authorize either path.
The private Sway rerun refused input even with stable focus.

The [Sway portal](../contrib/assist-sway/README.md) consumes one approval
and rechecks the surface, focus, seat, pointer, activity and exact hit before
synchronous wlroots delivery. The linked Sway 1.12 fixture delivered click,
scroll, key, text and drag events to a native window. The opt-in terminal
path authenticates the peer executable and requires physical confirmation
in the compositor. It does not authorize input from an XDG screencast.
Hardware approval is unverified. Do not substitute a client-side check
followed by an unconditional portal call, or retry uncertain delivery.

OpenSky rejects `switch window` and does not expose equivalent Rust stream
or audio recovery APIs. Those comparisons use equivalent local paths or
known media, not upstream feature support. The Linux Assist build links
the OS PipeWire client through Rust bindings, not a capture subprocess.
Broader provider semantics, native adapters and release tooling still need
implementation. Live accounts, native desktops and signing credentials
require separate access.

**Additional Linux evidence (2026-12-20).** `tests/assist-window.sh` exercised
the compiled GPUI window, tray Stop and Pause on a private bus, stale approvals,
language selectors, second-process `--show`, Setup, Suggest and Preview. The
client could not forward an argument or show over a pending review. A simulated clip writer triggered
the recording banner with the bar closed. Xvfb tested conflicting Ctrl-Alt-Pause
grabs and the pause marker. `tests/assist-form.sh` tested an edited workflow with
`--slow`, decoded the mock provider's actual PNG with FFmpeg and checked every masked
pixel, rejected changed mask geometry and let a real 30-second approval expire.
`tests/assist-pipewire.sh` now checks actual synthetic frames, an absent node,
wrong links and removal. It does not capture a user's desktop.

The same private GTK fixture actually ignored the first planner-proposed Enter:
no retry and no follow-up POST. A separate task revealed a new `Continue` button
and allowed one freshly reviewed observation. With external desktop helpers
removed from the GUI's PATH, `tests/assist-handoff.bash` verified the first
slice: one approved input, refusal after failed focus return and pointer movement,
and cancellation on Escape and tab switch. This does not test a floating overlay.

`tests/assist-vision.sh` verified Samoyed on a real dog photograph and an OCR
mark at (500, 494.1) for a centered Continue label. `tests/assist-ctc.sh` captured
synthetic speech on a private PulseAudio monitor and produced a draft containing
“WHAT DOES THIS PROJECT DO” but misheard the wake phrase. Both used optimized
RTen kernels. The separate Whisper wake-word fixture passed. These checks do
not establish speech accuracy, command authorization or model distribution rights.

**M6 evidence (2026-12-20).** In private Linux network and mount namespaces with
an isolated 1024×768 Xvfb, `tests/assist.rs` ran the compiled Assist binary.
`screen_geometry_matches_legacy_descriptions` compared `displays`, `display 0`
and the JSON `screens` event, including origin `(0, 0)` and both dimensions.
`bash_uses_the_installed_binary_for_local_suggestions` sourced `completions/mage.bash`
in clean Bash and checked option and two-word suggestions plus a non-command
argument. The idle line regression ran two requests interleaved with a second
client and checked the `interrupted` event and exit 130 with stdin still open.
`just check-assist` starts the screen test's own X server; it needs no inherited display.
In a separate GTK/PTY run, a two-second review excluded another observer but
allowed completion. A loopback mock received `ask` and `follow text` under distinct
approvals. Only the first POST had an image; the second retained the prior text.
Remote Stop cancelled the third review before a POST and released the lease.
The expanded test used a named profile and model override with loopback Chat
Completions, Responses and Gemini servers. Each received one visual turn,
no further request for the 444 local previews, a tool-free `follow text` and
a separately approved `--follow` from another process. Stop prevented a
fourth request, and the owner removed the private socket. No live credentials
or remote inference were used.
These checks do not establish native Windows or macOS geometry or exclusion.

The GPUI settings lists include all 67 phrasebook locales plus Automatic.
The real GTK handoff test read `Listo` from MAGE after a successful reviewed
action with `MAGE_ASSIST_UI_LANGUAGE=es-MX`. Listening, working and completion
labels come from the upstream phrasebook. This does not translate the rest
of the bar, the approval text or the accessibility tree into 67 languages.

M5 requires one reviewed accessibility prediction for automatic input. For `expect_new`,
`src/assist/executor.rs` checks absence before and after review and requires a unique
actionable match after input. For `expect_focus`, the same previously unfocused control
must acquire exclusive focus without moving or changing identity. Neither transition
proves that the goal was met. The GTK ignored-Enter test above covers the no-retry case.

On 2026-12-20, 196 upstream headless, language, approval, shortcut, completion
and workflow tests passed at `dc0c17b3a07a682ae73b0eb2f984e7d8d613e21b`.
`node tests/assist-upstream.cjs /path/to/mage ../opensky` compares OpenSky's
actual `local()` with compiled MAGE previews. It matched 495 positive cases
(including 404 phrases from 67 locale rows) and 44 refusals. This checks parsing,
not input support. MAGE now accepts `--provider=ID`, `--model=ID` and a stream
of nonblank requests by default. Unlike upstream, a control stream still requires
explicit `--lines`; `-` keeps multiline text together as one request.

`bash tests/assist-form.sh /path/to/mage ../opensky` also exercised import of
a file saved by OpenSky's `workflow()` itself, duplicate refusal without modification,
and parameterized GTK replay without persisting the supplied value. The focus
test refused an already focused field before input and verified Shift+Tab against
the first named field. The compiled MAGE counterpart in
`tests/assist-provider.py` used local Chat Completions, Responses and Gemini endpoints.
Each checked 444 offline previews and estimates of $0.000050, $0.000100 and $0.000150
over three requests. The client waited for the owner socket to reach mode 0600 before
connecting. These are fixture rates, not an account balance or a billing check.

### Concrete contracts for the first change

This was the proposed starting layout, not a file checklist. For example, the running code
uses `src/assist/mod.rs` and `src/assist/executor.rs` for session and execution logic,
`src/assist/platform/` for desktop access and `tests/assist.rs` for CLI integration.
The feature check is `just check-assist`; it complements rather than replaces `just check`.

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

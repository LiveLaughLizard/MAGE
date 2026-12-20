# Desktop Assist

Assist is an opt-in Rust feature. It is not a drop-in replacement for OpenSky.
It does not run the JavaScript app or use command-line automation tools. Use a disposable
desktop without sensitive windows. A screen capture includes other visible applications,
not just the intended control. Do not dictate, paste or enter credentials here.

## Enable and run

Build inside the dev shell:

```sh
nix-shell --run 'cargo build --bin mage --features assist'
```

For speech and local OCR use `--features assist-audio,assist-ocr` instead. In the **user**
`config.toml` (not the project), set:

```toml
[desktop]
enabled = true
backend = "assist"
```

Restart MAGE. Press **Ctrl-X, J** to open the bar. `help`, `displays`, `display 0` and `observe`
are a starting point. **Escape** stops the task. Assist rejects the ordinary model-facing
desktop tool on this backend. It does not grant the general agent permission to inject input.
Switching the backend back to a legacy driver is a separate choice; those drivers use
external utilities. The legacy path now binds geometry to one owner and invalidates it
after use.

On native X11, start with `target controls`. Switch to the target in three seconds.
For `target type hello`, return to the bar to review, approve with **Ctrl-Shift-Y** and
switch back within three seconds. Check the window, PID, screenshot and literal action.
Leave the pointer still. If focus, pixels or input state differ, request a new observation.
Animated screens and blinking carets can cause a safe refusal. Use `target show numbers`
then `target click 1` for a numbered control. `point NAME` is read-only. AT-SPI needs
to be available on the session bus, and the active window must report a verifiable PID.

```sh
target/debug/mage assist --help
target/debug/mage assist --json displays
target/debug/mage assist --lines
target/debug/mage assist --control --lines
```

The CLI is a client in the same graphical session, not an unattended daemon.
It defaults to observation. Control requires a terminal and a fresh approval challenge
for effects. `--json` returns requested results on stdout; treat names, answers, paths
and transcripts as sensitive. Do not redirect them to shared logs. CLI review itself
can alter captured pixels; use a separate display or a covered terminal with `target`.
Ctrl-C cancels. A process lease serializes requests within one data profile on Unix.

Workflows can be managed from the bar or a control client:

```text
save workflow Greeting ["type {{name}}"]
list workflows
dry-run workflow Greeting with hello
target run workflow Greeting with hello
delete workflow Greeting
```

Steps are bounded, and substitutions are literal. Keep secrets out of workflow files.
Review is per action. A refusal stops the remaining steps; it does not undo earlier actions.
`record 3 seconds` requests a short GIF in `assist/recordings` under MAGE's data directory.
Record only with permission. X11 clipboard image ownership is temporary and requires the
running GUI; a CLI crop does not overwrite the system clipboard.

## Optional services

* `ask PROMPT` sends the prompt and a screenshot only after local review. `follow PROMPT`
  continues that task with a fresh observation. Other commands, Stop, errors or owner changes
  clear its context. Set `MAGE_ASSIST_ENDPOINT` to a full Chat Completions URL and
  `MAGE_ASSIST_MODEL` to a vision model. Use HTTPS for remote endpoints; non-cloud builds
  accept only loopback. `MAGE_ASSIST_MAX_TOKENS` bounds generated tokens. The optional
  `assist/key` in the data directory must be a private regular file, mode `0600` on Unix:
  first line the full endpoint, second line its bearer token. No ChatGPT sign-in is reused.
* `listen 4` asks to send up to four seconds from the default microphone to the explicitly
  configured loopback Whisper service (`MAGE_ASSIST_WHISPER_PORT`, `/inference`). A draft
  never executes. `say TEXT` sends reviewed text to `MAGE_ASSIST_TTS_PORT` on loopback
  (`/v1/audio/speech`) and plays PCM on the default output. Both require `assist-audio`.
  MAGE does not start either service. They are not embedded Rust speech models.
* `live 4` uses `assist-audio` and streams a reviewed four-second microphone turn to
  `ws://127.0.0.1:<MAGE_ASSIST_LIVE_PORT>/v1/realtime?model=gpt-realtime`. It requests
  one spoken response with tools disabled, validates the response, and plays it after
  capture stops. It never executes a transcript. This is not continuous duplex mode.
* `read TEXT` uses `assist-ocr` and local RTen models. Under `[desktop.ocr]` set absolute
  `detection_model` and `recognition_model` paths and their respective `detection_sha256`
  and `recognition_sha256` hex digests verified against a trusted manifest. No download is
  attempted. A match is a read-only mark, never a click authorization.

## Port ledger

The numbers correspond to [the system inventory](opensky-port.md#1-system-inventory).
Items below are remaining work, not implicit fallbacks.

| System | Delivered | Remaining acceptance work |
| --- | --- | --- |
| 01 Lifecycle | Local bar, per-owner state, cancellation, process lease | Independent overlay, global stop, second-launch handling, login and tray integration |
| 02 Surface | Prompt, status, preview and review | Setup and permission repair, menus, completion UI, full localization and magnifier |
| 03 Task lifetime | Owner-bound session and request gate | Durable identities, independent display leases, background event stream |
| 04 Commands | Local parser, scroll memory, fixed D-Bus activation list | Installed-app catalog, all aliases/locales and shortcut layouts |
| 05 Actions | Typed batches, bounds and support checks | Full fixture parity and execution of every shape on every target |
| 06 Workflows | Save, import, list, dry run, run, delete, wait and expect | Whole-run review, replay of focus-changing chains and migration fixtures |
| 07 Capture | X11 monitor geometry, read-only Wayland portal selection | Stream epochs across requests, continuous hotplug, mixed-DPI and rotated-display validation |
| 08 Input | XTEST, key map checks, XI2 and target checks | Portal input, native Windows and macOS, Unicode and layout coverage |
| 09 Targeting | Active-window AT-SPI and control matching | OS accessibility adapters, occlusion and stale-map stress tests |
| 10 Marks | Numbered targets, optional OCR and in-memory previews | Transparent click-through marks, font coverage and a real model corpus |
| 11 Safety | Per-step local review, single-use permits, protected-field checks, Stop | Global takeover, durable cross-process cancellation and broader sensitive-screen tests |
| 12 Media | Region cropping, clipboard owner, GIFs and client countdown | Desktop-wide recording light, clipboard integration, audio/video, backpressure and crash tests |
| 13 Providers | Isolated compatible endpoint with bound credential | Native provider families, capability discovery, OAuth and parity with MAGE transport/accounting |
| 14 Planner | Image and text requests, bounded task history and validated decisions | Automatic observe/verify/replan, stable task IDs, full cost and loop budgets |
| 15 Local inference | Loopback options, pure Rust OCR | Provisioning, embedded vision and speech inference, offline resource and license checks |
| 16 Speech | CPAL, drafts, playback and single-turn realtime streaming | Full duplex, device settings, VAD, interruption, reconnect and echo control |
| 17 Storage | User opt-in, separate data folder and in-memory previews | Redacted diagnostic export, retention controls, credential-store integration |
| 18 CLI | One-shot and line mode, NDJSON, terminal review | Full protocol/exit parity, continuity across invocations, richer diagnostics |
| 19 Delivery | Feature gates, source tests and staged checks | Fixture harness, distribution builds, permission manifests, SBOM and platform release checks |

Do not enable by default. Windows and macOS have no Assist desktop driver. On Wayland only
the interactive screenshot/preview and optional read-only OCR path are intended; no XWayland
input fallback. A portal may retain its own selection file. Stopping a request does not recall
data already transmitted or force an OS permission dialog to close. Accessibility labels and
heuristics cannot guarantee detection of sensitive content. Review the entire display.

## Verification

Use `nix-shell --run 'just check-assist'` for the feature combinations, CLI and
disposable X server test. Run `just check` as well for the normal MAGE matrix.
The Linux test creates its own server; do not point tests at your live session.

On December 20, 2026, an isolated GTK form on a private X server and session bus
received `hello` after terminal review. A reviewed two-second capture emitted countdown
events and one GIF, and saving, dry-running and deleting `Greeting` redacted its
input in the preview. In a separate run the GPUI bar accepted `target type hello`,
showed the screenshot and literal action, and reported completion after Ctrl-Shift-Y
and a return to the GTK window. The GTK entry emitted the expected text. The isolated
X11 regression test also rejects an extra round trip and unsolicited focus changes.

For outstanding hardware checks see [TESTING.md](../TESTING.md).

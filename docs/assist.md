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

For speech and local OCR use `--features assist-audio,assist-ocr` instead. Add
`local-voice` for offline Kokoro playback. Features do not install models. In the **user**
`config.toml` (not the project), set:

```toml
[desktop]
enabled = true
backend = "assist"
```

Restart MAGE. Press **Ctrl-X, J** to open a separate Assist window for the current tab.
Press it again to close the bar. On X11 it asks the window manager to stay above other
windows on all workspaces. Move it away from the target before starting: overlap
blocks capture and the bar area is masked. Try `help`, `displays`, `display 0` and
`observe`. **Escape** stops the task and closes the bar. With the Assist bar focused:

* **Ctrl-Shift-H** shows Setup and compiled features. This does not grant permissions.
* **Ctrl-Shift-L** suggests local commands. **Ctrl-Shift-J** previews the current text
  without clearing it, contacting a planner or executing it.
* **Ctrl-Shift-P** pauses the profile, including during review. **Ctrl-Shift-R** resumes
  after the previous task exits. Neither action approves anything. The bar also
  watches for external pause changes. While Assist is enabled, the MAGE window
  displays a recording banner even with the bar closed. It checks for a locked
  writer and a recognized partial clip. It is not an always-on-top system indicator.

On this backend the ordinary model-facing desktop tool accepts only `{"action":"status"}`
for pause and recording state. It cannot capture pixels or inject input.

**Settings → Assist** separates the interface and command languages. Restart after
changing them. Under `[desktop]`, `ui_language` selects one of 67 phrasebook locales
for the bar, editor, setup, approval controls, review headings and common errors.
Automatic uses the system locale with English fallback. Regional and script choices
include `pt-BR`, `sr-Latn`, `zh-CN` and `zh-TW`. Action descriptions, voice and
portal reviews, restart warnings and common progress messages are localized.
Literal commands, target evidence, provider replies and some device and protocol
diagnostics remain in their original language.
`language` filters local shortcut recognition; automatic checks the entire phrasebook.
`MAGE_ASSIST_UI_LANGUAGE` and `MAGE_ASSIST_LANGUAGE` override the user file.
Neither setting opts into Assist or changes permissions.
Switching the backend back to a legacy driver is a separate choice; those drivers use
external utilities. The legacy path now binds geometry to one owner and invalidates it
after use.

`mage assist stop` requests cancellation using the same data directory, including
during terminal or bar review. The owner checks a unique marker per request.
Cancellation is cooperative: it cannot interrupt a blocked OS call. Linux detects
suspend by comparing boot and monotonic clocks. Start over after a detected suspend;
approvals do not resume. The marker contains no command, approval or screenshot.

On Linux, start MAGE with `MAGE_ASSIST_REQUIRE_LOGIND=1` to require an active,
unlocked logind session. Assist samples `Active` and `LockedHint` about every
150 ms while working. An unavailable service, inactive session, lock hint or
stale sample cancels the task. This relies on the desktop publishing lock hints;
it cannot detect every brief switch or replace a compositor-level input guard.

Use `mage assist pause` to cancel active work and block new tasks across the profile,
even after restarting MAGE. `mage assist resume` refuses while another task still owns
the desktop. Once that task exits, resume allows fresh requests. It does not replay
input or restore approvals, numbered targets, display selections or planner history.
Pause is cooperative: it cannot undo input already sent.

On native Linux X11, keep `mage assist --global-stop` running in another terminal
for **Ctrl+Alt+Escape**. Wait for the ready message. It grabs only this shortcut,
not ordinary typing. Quit the listener to release it. Conflicts, a changed keyboard
map or a disconnected display can disable the shortcut; keep `mage assist stop`
available. It requests cancellation for this profile, not approval or resume.
This is not a Wayland shortcut or a physical emergency interlock.
Run `mage assist --global-pause` separately to register **Ctrl-Alt-Pause** with
the same restrictions. This pauses the profile and never toggles it back on.

Set `MAGE_ASSIST_TRAY=1` before starting the Linux GUI to request a session-bus
StatusNotifierItem when Assist is enabled. Primary activation requests Stop;
secondary activation requests Pause. The host controls which gestures map to
them. The icon reports recording and pause state without request text. A missing
watcher, unsupported shell or disconnected bus can leave it unavailable. MAGE
retries registration after watcher changes or bus failures. Keep a separate
Stop path available.

On Linux, start the GUI with `MAGE_ASSIST_SHOW=1` to accept `mage assist --show`
from a second terminal on the same profile. The fixed request asks the first
listening window to focus the bar; it carries no prompt or approval. Both ends
check the peer UID. Forwarding refuses a busy profile, pending review, settings
page or open picker. The window manager decides whether to grant focus.

The five standard folders use `org.freedesktop.FileManager1.ShowFolders` on Linux.
Only an existing, private user-owned location below home is eligible. No arbitrary
path or URI is accepted. Review the resolved destination. MAGE pins the folder
and checks it again after review, but cannot prevent changes after D-Bus dispatch.
Success reports a request, not proof that a particular window appeared.

`mage assist --json --diagnostics` reports build features, OS, architecture,
version, enabled/paused state and (on Unix) recording status, even while disabled.
It does not check devices,
permissions or credentials. See [Linux packaging](assist-packaging.md).

On native X11, start with `target controls`. Keep the GUI focused as you submit the
command, then switch to the target in three seconds. The GUI checks its own focused
window with XRes before the countdown. If it overlaps the selected display, the
capture path requires a directly stacked, unshaped, uncomposited target covering
the entire overlap. On a composited or reparenting desktop, move MAGE to another
display before capture. This check covers the requesting bar, not unrelated windows.
For `target type hello`, return to the bar to review, approve with **Ctrl-Shift-Y** and
switch back within three seconds. Check the window, PID, screenshot and literal action.
Leave the pointer still. If focus, pixels or input state differ, request a new observation.
Native X11 supports the navigation and selection chords in the
[offline catalogue](../src/assist/fixtures/opensky-shortcuts.txt). Release held keys
and turn off keyboard locks. Typing uses directly mapped characters in the active
XKB group, including supported Shift and Level3 combinations. It does not compose
dead keys, use an IME, remap keys or overwrite the clipboard. Use the primary group
for shortcuts. Check the active layout and the literal text
before approval. Review the redacted sequence first for multi-step runs, then each
effect separately. Handoff and recheck consume the same 30-second approval window.
Animated screens and blinking carets can cause a safe refusal. Use `target show numbers`
then `target click 1` for a numbered control. `point NAME` is read-only. AT-SPI needs
to be available on the session bus, and the active window must report a verifiable PID.

On native Linux X11, `drag 400 400 500 400` moves with the primary button held.
Coordinates use the 0–1000 display grid. Both endpoints must identify the same
enabled control. Assist rejects spans outside 4–2048 pixels and bounding boxes
that overlap other actionable or protected controls. It checks the focused client,
pointer, keys, buttons and input activity along the path. A failure after button
down requests release; it cannot undo a partial drag. Do not use this for moving
files between applications.

`paste TEXT` is a direct local command on native Linux X11 for a focused,
non-protected text entry. It uses Ctrl+V, the primary layout and a temporary
clipboard owner. The clipboard must be **empty**: Assist never copies or replaces
its previous contents. One UTF-8 transfer is allowed to the focused X client's
process, checked with XRes. Assist drops its own selection when the request ends.
Clipboard managers and applications that use other processes may prevent delivery.
Do not paste secrets. X11 does not provide confidentiality or prove who initiated
a request. A transfer is not proof of insertion. Check the result before trying
anything else. Saved workflows and planner tools cannot request this command.

Windows and macOS are experimental, not release-tested. Windows uses UI Automation,
GDI capture and SendInput. Elevation boundaries, protected fields and uncertain DPI
or focus can prevent use. On macOS 14+ the ScreenCaptureKit, Accessibility and Quartz
paths need Screen Recording, Accessibility, Input Monitoring and permission to post
events. Grant permissions only to a trusted build. Start with `displays` and `observe`
in a disposable session. Permission failures do not trigger an external control tool.

On Wayland, `observe`, `read TEXT` and `classify` use the interactive screenshot portal.
`portal stream` requests a monitor-only ScreenCast session. After review, Assist
shows live local previews at most four times per second. Identical frames
skip preview updates. After three repeats the sampling interval doubles,
and after six it reaches one second. The next sampled change restores the
normal rate. Brief changes between samples can be missed. Recording uses
a separate fixed cadence. Set
`MAGE_ASSIST_STREAM_SECONDS` to 1–60 (default 10). The review shows the duration. Assist
checks the granted PipeWire node, serial, negotiated format and actual
source link. The portal can hide links, so MAGE reads graph metadata over
a second connection to the same PipeWire socket. It checks the server process
and source serial and refuses capture if it cannot verify the link. Only the
portal connection carries video.

During a stream, Assist keeps the last sampled frame and up to eight distinct
128×72 or smaller thumbnails in memory for comparison. It drops this history
when the stream ends. No video is saved or sent to a provider.

With `assist-ocr` and a configured local RTen classifier, set
`MAGE_ASSIST_STREAM_VISION=1` to include classification in the review. After
the first frame, a new thumbnail and changes in at least four 32×32 tiles
trigger classification of their bounding rectangle before any preview
transform. This can include unchanged pixels between edits. Assist starts
at most one job every two seconds, skips work while busy, and reports
results on subsequent samples. This is image classification, not OCR.

It accepts RGB, BGR, RGBx, BGRx, xRGB, xBGR, RGBA, BGRA, ARGB,
ABGR and GRAY8. YUY2, UYVY, I420, YV12, NV12 and NV21 need even widths and
accept full or limited range with BT.601, BT.709 or BT.2020 matrices.
Missing YUV fields default to limited range and BT.601. Explicit PQ and HLG
with BT.2020 primaries are tone-mapped to an SDR sRGB preview. This is not
an HDR display output. Packed 10-bit RGB is supported on the linear path.
The four 4:2:0 formats also require even
height. In one contiguous CPU buffer with even positive luma stride, padded
Y rows precede half-height chroma: separate U/V (I420) or V/U (YV12) rows at
half stride, or interleaved UV (NV12) or VU (NV21) rows at full stride.
That chunk must match the layout exactly. Alternatively, each plane can have
its own block, offset and positive stride. Shared memory is preferred.
DMA-BUF capture checks the exact layout and waits for producer readiness.
Only linear buffers can be mapped for CPU reads. Builds with PipeWire 1.6,
libdrm, GBM, EGL and GLES2 also support paired acquire/release timelines and
GPU import of supported RGB and YUV modifiers. Assist checks the preferred
modifier first, then the producer's remaining options. It tries render nodes
for the exact layout without mapping the GPU source. It restores the eight
standard PipeWire rotations and reflections before preview and rejects
orientation changes during capture or between review frames. Unknown
modifiers, incomplete timelines and timed-out waits stop capture.
The CLI reports dimensions. Nothing is saved or uploaded. Stop,
revocation, source replacement, ambiguous links or unsupported buffers end
delivery. Frames already seen cannot be recalled. This is not a recording grant.

To save a local clip, request `portal record 3` (GIF) or `portal record webm 3`
(`assist-webm`). Choose 1–15 seconds. This requires interactive control, a
separate recording review and a fresh monitor selection. The preview transform
does not apply. The clip stays in memory until sharing closes successfully.
Wayland WebM samples up to four frames per second at up to 1920×1080
(1080×1920 in portrait). It buffers up to 178 MiB of pixel data and encodes
the frames after sharing ends.
When “Capture ended” appears, no more screen changes are recorded. Saving
may take longer than recording. During longer saves, WebM reports how many
frames it has encoded.
Stop, refusal, revocation during capture or an encoding failure discards it.
Successful recordings go in the local `recordings` directory.

For an additional **preview-only** transform, set
`MAGE_ASSIST_PREVIEW_AFFINE='a,b,c,d,tx,ty'` with numeric values. After
orientation correction, pixels map to `(a*x+c*y+tx, b*x+d*y+ty)`. The canvas
keeps its size, clips overflow and fills uncovered pixels with black. For
example, `1,0,0.25,1,0,0` shears horizontally. Singular or out-of-bounds
transforms are refused. This setting does not affect `portal bind`.

On Sway, `portal bind X Y` checks a point in logical coordinates relative to
the selected monitor. It requests temporary pointer and monitor permission
but **sends no input**. Focus the intended client within two seconds after
selection and again after review. Stay idle. Assist requires one matching
active output, a native client interior, unchanged identity and geometry,
the same source serial and identical pixels. Even a blinking cursor can
cause refusal. This check never unlocks a later action.

The experimental [Sway 1.12 portal](../contrib/assist-sway/README.md) is a
separate opt-in path. With both executable paths configured, use
`mage assist --control 'sway click'`, `sway scroll 2`, `sway key 30`,
`sway text hello 123` or `sway drag 40 -20`. These are direct terminal
commands, not agent tools. Scroll accepts 1–10 steps in either direction
(positive down). Plain evdev keys and text allow lowercase ASCII letters,
digits and space, up to 32 characters. A drag is relative to the pointer,
limited to 256 logical pixels per axis on the same surface, then returns
unpressed. No second action is authorized.

Approve the terminal challenge, focus the target and position the pointer
within three seconds. Press F11 on the physical keyboard to reveal the
compositor review. Inspect the target, both PIDs and action before pressing
F12. Movement or expiry cancels the review. This path reviews the live
display, not a saved screenshot. It needs a separate patched Sway session
and has not been verified on physical hardware. Never retry an uncertain
delivery without first checking the target.

Linux Assist builds need the PipeWire development headers (`libpipewire-0.3-dev`
on Ubuntu) and libclang; the Nix shell supplies both.
`portal probe` requests a temporary monitor and pointer grant after review, checks
the reported node and geometry, opens and drops the session's PipeWire descriptor,
then closes the session. It does not read frames, confirm node membership or send
input. On Sway, `mage assist --control 'portal guard'` checks one second
of focus and seat activity without opening a portal or sending input. Both sockets
must belong to the same compositor process. One seat, ext-idle-notify v2 and one
visible focused native window are required. Any resumed activity, even synthetic
motion, invalidates the sample. This does not identify the device or person.
Switching away and back also invalidates the sample.

**Wayland input stays blocked**, including after a clean sample. RemoteDesktop
cannot condition delivery on that window still owning focus and no intervening
activity. No sample is cached for later use. Sway, niri and Hyprland socket
indicators also block X11. Even without session variables the X11 client checks
the server's `XWAYLAND` extension before capture or control. This is a rejection
check, not proof of native X11 on servers that hide their identity.

```sh
target/debug/mage assist --help
target/debug/mage assist --json displays
target/debug/mage assist --dry-run 'type hello  '
target/debug/mage assist --lines
target/debug/mage assist --control --lines
```

Requests are limited to 64 KiB, including the line terminator on stdin. An oversized
line ends the client rather than interpreting a trailing fragment as a new request.
With no request argument, stdin is a stream of requests, one per nonblank line.
Use `-` for a single multiline request. With `--control`, stdin is always a single
request unless you explicitly pass `--lines`. The last failing line sets the
exit status even if a later request succeeds. Missing planner settings return 2
if the request reaches the planner. Earlier capture and control failures retain
their own status. Both `--provider=lab`
and `--provider lab` work, as do both forms of `--model`.
The JSON error codes `busy` and `paused` distinguish profile conflicts from other
request failures. Both exit with status 1. Do not retry an uncertain input effect.
On native X11 `--slow` uses checked intermediate pointer positions and a cancellable
quarter-second pause after input. It does not relax takeover or focus checks.

Use `inspect workflow NAME` for numbered, redacted steps and parameter roles.
To edit, use the bar or `--control`. Indices start at one. Insert goes before the
specified step; use one past the last step to append. For example:

```text
save workflow form ["press tab","wait"]
edit workflow form {"op":"replace","index":2,"step":"type {{body}}"}
edit workflow form {"op":"insert","index":2,"step":"wait"}
edit workflow form {"op":"remove","index":2}
inspect workflow form
```

`--dry-run` parses a local action or binds a saved `run workflow` request and
prints redacted steps, not typed values. It cannot be combined with `--control`.
Inside a session, `dry run ACTION` gives the same local preview without executing
the action, contacting a planner or spending the current approval on a new task.

On Linux, start `mage assist --lines --control`, complete an `ask` request and
enter `serve text lab` in that same terminal. Approve serving in the owner terminal.
Another process under the same user can run `mage assist --follow lab "Why?"`.
The owner sees the exact prompt and must approve **each** exchange. The client
receives the answer, which can reveal earlier private context. Labels are 1–32
ASCII letters, digits, `-` or `_`; prompts are 1–512 printable ASCII bytes.
The server consumes the current task, takes no more screenshots, offers no tools
and keeps the existing deadline and budgets. It holds the profile lease until
Stop, a failed exchange, timeout or exhaustion. No transcript or key is written
to the socket file. Restart with a fresh `ask` after the owner exits.
It neither checks a live target nor approves an action. `mage assist --complete PREFIX`
lists built-in suggestions without opening the desktop. With `--json`, errors include
`code` and `exit_code`. A local `mark` before `done` gives a display index and `x`, `y`
in `display_1000` coordinates relative to that display's top left. `screens` contains
the original `displays` descriptions and a parallel `bounds` array. `bounds[N]`
gives the signed desktop origin (`x`, `y`) and capture `width` and `height` for
`display N`. These are native desktop coordinates, not normalized mark coordinates.
Select the display again if its origin or size changes. An index is not a persistent
monitor ID. Wayland portal sources do not provide this inventory. Answer text never
creates a mark.

For Bash completion, put the Assist build of `mage` on `PATH` and run
`source completions/mage.bash` from the repository root. Try `mage assist --dr<Tab>`
or `mage assist list w<Tab>`. Completion calls only `mage assist --complete`.

The CLI is a client in the same graphical session, not an unattended daemon.
It defaults to observation. Control requires a terminal and a fresh approval challenge
for effects. `--json` returns requested results on stdout; treat names, answers, paths
and transcripts as sensitive. Do not redirect them to shared logs. CLI review itself
can alter captured pixels; use a separate display or a covered terminal with `target`.
Ctrl-C cancels. A process lease serializes requests within one data profile.
Unix uses a file lock. Windows opens the lease file without sharing; native
Windows contention and crash recovery still need verification.

### Workflows

Open **Workflows** in the Assist bar. Choose **New workflow** or a saved name.
Enter a local step in the command field. **Add step** appends it, **+** inserts
it before a row, and **Replace** uses it instead of that row. The arrows reorder
steps. Summaries hide arguments. Use placeholders such as `type {{body}}` rather
than literal text. **Save** persists the draft and can rename it. Existing names
cannot be overwritten by another draft. **Delete** requires a second click.
Back, Escape and switching drafts discard unsaved changes.

**Run →** stages the saved command in the bar, without executing it. Fill in any
empty input values, add `target ` for a handoff if needed, then preview or run
through the usual review. The editor never grants permission to execute a step.

Workflows can also be managed from the bar or a control client:

```text
save workflow Greeting ["type {{name}}"]
list workflows
dry-run workflow Greeting with hello
target run workflow Greeting with hello
delete workflow Greeting
```

Steps are bounded, and substitutions are literal. Keep secrets out of workflow files.
Review is per action. A refusal stops the remaining steps; it does not undo earlier actions.
`list workflow NAME` shows required input roles, not values. For multiple fields
use `with {"body":"Hello","box":"Draft"}`. A single field takes a literal value.
Existing v1 files are read in memory and upgraded to v2 on the next successful mutation.

On native X11 a saved workflow can include `switch window ReviewDestination`.
This MAGE extension takes a literal, exact window title, not a pattern or
placeholder. Only one visible top-level client may match. Review the title,
window ID and process ID before changing focus. MAGE checks both windows again,
clears old control numbers and observes the destination before the next review.
A focus change outside this step still stops replay. Without an EWMH client
list, Assist can search anonymous frames for a normal ICCCM client, up to
eight levels and 1,024 windows. Only a missing modern title permits a printable
ASCII `WM_NAME`. A verified PID is still required. Ambiguous titles, opaque
frames and targets on another display can prevent a switch. OpenSky
does not accept this step in its own workflow files.

`record 3 seconds` requests a short GIF in `assist/recordings` under MAGE's data directory.
With `--features assist-webm`, `record webm 3 seconds` requests silent AV1 video
instead. It fits the display to 640 pixels on the long edge, requires at least
64 pixels on both edges and targets four frames per second. Slow encoding can
drop frames. No external encoder is launched. Use the ID as listed, including
the `.webm` suffix for video.
On Unix, `list recordings` returns IDs and sizes. `delete recording ID` requires
confirmation and rechecks the selected file after review. There is no automatic expiry.
Record only with permission. X11 clipboard image ownership is temporary and requires the
running GUI; a CLI crop does not overwrite the system clipboard.

## Offline language matching

Assist recognizes the 404 scroll, calculator and browser phrases in OpenSky's
67 language and region entries. For example, `dry run Baja la página` and
`dry run 向下捲動` both preview scrolling down. Set `MAGE_ASSIST_LANGUAGE=es`
to limit the phrasebook to Spanish and English, or leave it unset for automatic
matching. This controls exact command recognition, not transcription, the rest
of the interface or action permissions. Existing English syntax remains available.
An unavailable app is not launched via shell or arbitrary URL as a fallback.
Linux activation uses fixed D-Bus destinations, not the system's default browser.
For example `browser` names GNOME Web (`org.gnome.Epiphany`). Review the actual
destination before approving. Some distributions require an already-running app.

## Optional services

* `auto GOAL` requests one click, key, text or scroll at a time. It reviews each upload and
  each input separately, rechecks controls, then observes again. The planner must name a
  new actionable control in `expect_new` or an existing control in `expect_focus`.
  Review shows the expected change. A new control must be absent before input and
  resolve uniquely afterward. A focus target must start unfocused, keep its identity,
  location and other properties, and become the only focused control. Value changes
  alone do not qualify. The loop also stops on unchanged
  pixels, unexpected activity, refusal, unsupported batches or exhausted budgets. Three
  captures allow at most two inputs and a final observation within 90 seconds. A planner
  answer is not proof of success. A blinking cursor alone can change pixels.
* `ask PROMPT` sends the prompt and a screenshot only after local review. `follow PROMPT`
  continues that task with a fresh observation. `follow text PROMPT` instead reviews
  sending task text without a new capture or tools. It accepts only an answer;
  planner answers are unverified. The task retains up to eight history entries
  beyond system instructions. Prior prompt and answer text is clipped to 2,048
  bytes per entry after best-effort secret filtering. Proposal summaries omit
  arguments. This does not redact new prompts or screenshots before sending.
  Set `MAGE_ASSIST_MAX_TOTAL_TOKENS` (1–65536) for a preflight estimate and
  completion cap. `MAGE_ASSIST_MAX_UPLOAD_BYTES` limits cumulative PNG data URL
  bytes per task, including base64 overhead; zero blocks visual uploads. Neither
  option grants permission or guarantees a billing limit.
  A task keeps a random ID and successful step
  counts, not a claim that the goal was reached. The cumulative 65,536-token
  check uses reported `total_tokens` after a response. Missing totals prevent
  continuation. This is not a billing cap. Other commands, Stop, errors or owner changes
  clear its context. Set `MAGE_ASSIST_ENDPOINT` to the full request URL and
  `MAGE_ASSIST_MODEL` to a vision model. Select the API with `MAGE_ASSIST_PROTOCOL`:
  `chat` (default, Chat Completions), `responses` (a URL ending in `/responses`,
  `store: false`) or `gemini` (ending in `/models/MODEL:generateContent`, with
  the exact configured model). There is no automatic protocol fallback.
  Use HTTPS for remote endpoints; non-cloud builds
  accept only loopback. `MAGE_ASSIST_MAX_TOKENS` bounds generated tokens. The optional
  `assist/key` in the data directory must be a private regular file, mode `0600` on Unix:
  first line the full endpoint, second line its key. Gemini uses `x-goog-api-key`,
  the others use bearer authorization. No ChatGPT sign-in is reused.
  `--model ID` overrides the model for one invocation, including all line requests.
  `--provider lab` selects `MAGE_ASSIST_LAB_ENDPOINT`, `MAGE_ASSIST_LAB_MODEL`,
  optional `MAGE_ASSIST_LAB_PROTOCOL` and `assist/key-lab` instead of the defaults.
  Profile IDs are 1–32 lowercase ASCII letters or digits. These are names you
  configure, not built-in cloud accounts. A named profile never borrows the
  default key. Keep API keys out of command lines and URLs.
* `listen 4` asks to send up to four seconds from the default microphone to the explicitly
  configured loopback Whisper service (`MAGE_ASSIST_WHISPER_PORT`, `/inference`). A draft
  never executes. `say TEXT` sends reviewed text to `MAGE_ASSIST_TTS_PORT` on loopback
  (`/v1/audio/speech`) and plays PCM on the default output. Both require `assist-audio`.
  MAGE does not start either service. They are not embedded Rust speech models.
* `live 4` uses `assist-audio` and streams a reviewed four-second microphone turn to
  `ws://127.0.0.1:<MAGE_ASSIST_LIVE_PORT>/v1/realtime?model=gpt-realtime`. It requests
  one spoken response with tools disabled, validates the response, and plays it after
  capture stops. It never executes a transcript. This is not continuous duplex mode.
* `duplex 30` uses the same reviewed socket for 1–30 seconds and up to eight replies.
  The mic stays on during streaming playback. Loud speech interrupts playback. Use
  headphones: this is not acoustic echo cancellation. Stop cancels the session. No tools
  or voice approvals are accepted. A loopback server can forward microphone data.
  The microphone and live output watch for callback stalls and changes to the
  default device ID. A stable alias such as ALSA `default` can hide a physical reroute.
  On a transient busy or invalidated stream, Assist can rebuild once on the
  original device and configuration. Playback continues with unconsumed frames;
  samples already submitted to the driver may be lost. If `listen` or
  `transcribe` loses a stream after samples arrive, stop speaking. Approve
  one fresh recording and wait for “Recording again” before repeating the
  entire phrase. Assist discards the interrupted clip. Declining, changing
  routes or losing the stream again ends the turn. Assist never joins fragments.
  If `live` or `duplex` loses a microphone stream mid-turn, or duplex playback
  is interrupted, Assist closes the old session before offering one new session.
  **Earlier audio may already have reached the server or played aloud.** Stop
  speaking before accepting. Wait for the microphone prompt and repeat the
  entire request. The new session has its own time limit, the same destination
  and the same input and output device IDs. Stop, a changed route, a protocol
  error or a second interruption ends the request. `narrate` is playback only.
* `transcribe 3` records 1–10 seconds after review, without a speech server, with
  `assist-audio,assist-ocr`. Set `MAGE_ASSIST_WAV2VEC_MODEL` to an absolute RTen model path,
  `MAGE_ASSIST_WAV2VEC_BYTES` to its exact size (up to 512 MiB) and `MAGE_ASSIST_WAV2VEC_SHA256`
  to its trusted hex digest. Use the English `facebook/wav2vec2-base-960h` vocabulary,
  float `[1,samples]` input at 16 kHz and float `[1,frames,32]` logits. Output is a draft.
* `narrate TEXT` uses `assist-audio,local-voice` and the existing local Kokoro assets.
  Review the exact text before playback. No download: install the pinned voice files
  first. Limits are 512 bytes and 30 seconds. Stop cannot interrupt a running model kernel.
* `classify` uses `assist-ocr` for an embedded classifier. Set `model` (absolute path),
  `model_bytes` (up to 128 MiB), `model_sha256` and `labels` (ordered strings) in global
  `[desktop.vision]`. Supply a trusted, licensed RTen model accepting ImageNet-normalized
  float RGB `[1,3,224,224]` and returning `[1,N]` logits. The label is display-only.
  This is classification, not a general-purpose vision-language model.
* `read TEXT` uses `assist-ocr` and local RTen models. Under `[desktop.ocr]` set absolute
  `detection_model` and `recognition_model` paths and their respective `detection_sha256`
  and `recognition_sha256` hex digests verified against a trusted manifest. No download is
  attempted. A match is a read-only mark, never a click authorization.

### Fixed planner privacy masks

Before starting MAGE, set `MAGE_ASSIST_MASKS` to JSON describing the selected
display index, desktop origin, exact pixel dimensions, and one to 32 rectangles.
For example, on a 1920×1080 display at (0,0), hide the leftmost 400 pixels:

```sh
export MAGE_ASSIST_MASKS='{"display":0,"origin":[0,0],"size":[1920,1080],"rectangles":[[0,0,400,1080]]}'
```

Each rectangle is `[left,top,width,height]` in display-local pixels. The `ask` and
`auto` screenshot review and upload use opaque black pixels there. A malformed mask,
out-of-bounds rectangle or mismatched display geometry blocks the upload. The original
local capture still checks for changes. MAGE also masks visible accessible text
fields and labels such as API keys and email addresses when exposed by the
accessibility tree. This cannot detect every secret. Fixed masks do not follow
windows or distinguish identical layouts. Neither mask redacts prompts or recordings.

### Optional planner cost estimates

Set `MAGE_ASSIST_PRICES` (or `MAGE_ASSIST_LAB_PRICES` for profile `lab`) to a JSON
map of exact model IDs to USD per million input and output tokens. For example,
`{"mock":{"input":1,"output":2}}` uses illustrative rates. Estimates use reported
usage, not preflight token counts. Missing rates or incomplete usage suppress the
estimate. This is neither a billing guarantee nor a spending cap.

## Port ledger

The numbers correspond to [the system inventory](opensky-port.md#1-system-inventory).
Items below are remaining work, not implicit fallbacks.

| System | Delivered | Remaining acceptance work |
| --- | --- | --- |
| 01 Lifecycle | Independent window, per-owner state, cancellation, process lease, Linux forwarding, tray reconnection and X11 Stop and Pause listeners | Login, compositor policy and real tray host checks |
| 02 Surface | Setup, local suggestions and preview, status, review, language settings, action labels and redacted steps in 67 bar variants | Permission repair, menus, unmapped backend messages, translation review and magnifier |
| 03 Task lifetime | Scoped previews and teardown, process lease, per-request stop marker, stale recovery, Linux suspend detection, cancellable review and profile pause with fresh-session resume | Durable identities, display leases, lock, native sleep elsewhere, global controls and progress |
| 04 Commands | Local parser, literal trailing spaces, scroll memory, fixed D-Bus activation list; automated 40-phrase and negation replay for three platforms | App discovery, generated corpus, all aliases/locales and shortcut layouts |
| 05 Actions | Typed batches, bounds, support checks and failed index with redacted completed prefix even on re-observation errors | Full fixture parity, origin/capability matrix and execution of every shape on every target |
| 06 Workflows | Graphical step editor, save, import, inspect, dry run, sequence and effect review, delete, wait, expect, v1 migration, input roles, multi-field binding, GTK traversal and explicit X11 switches | Automatic target resolution, broader window-manager and external compatibility fixtures |
| 07 Capture | Native X11, experimental GDI and ScreenCaptureKit, Wayland screenshot and bounded live PipeWire previews | Native OS testing, longer streams, hotplug, mixed-DPI and rotation |
| 08 Input | Reviewed XTEST chords, active XKB typing, same-control drag, empty-clipboard XRes paste, held-key and raw echo guards, pointer verification, experimental SendInput and Quartz, opt-in patched Sway input, XWayland rejection | No stock Wayland injection. Physical Sway verification, IMEs, occupied clipboard restoration and cross-control drag remain incomplete. |
| 09 Targeting | PID-scoped AT-SPI with traversal limits and active-frame recheck, UIA and AX inspection; ordered frames, full map and secure-overlap checks | Native OS fixtures, occlusion, stale-map stress tests and accessibility actions |
| 10 Marks | Numbered targets, optional OCR and in-memory previews | Transparent click-through marks, font coverage and a real model corpus |
| 11 Safety | Approval expiry after observation, single-use permits, protected fields, cross-process Stop and scripted no-delivery tests | Global takeover, uninterruptible calls and broader sensitive-screen tests |
| 12 Media | Region cropping, clipboard owner, GIFs, optional silent AV1 WebM, countdown, exclusive writers, stale partial cleanup, status, listing and reviewed deletion | Desktop-wide recording light, clipboard integration, audio muxing and long-run load |
| 13 Providers | Chat Completions, Responses and Gemini protocols with bound credentials, fixed and accessibility-based masks and optional rate estimates | Live provider validation, capability discovery, OAuth and parity with MAGE transport/accounting |
| 14 Planner | Reviewed visual turns, text follow-ups, in-memory task IDs, aggregate usage, duplicate rejection and GTK semantic postconditions | Broader semantic outcomes, richer failure history and account-aware cost limits |
| 15 Local inference | Trained RTen OCR, classifier and CTC tests, Kokoro and Moonshine Base round trip | Embedded general visual planning, provisioning, resource and license checks |
| 16 Speech | CPAL, drafts, playback, callback stall detection, one same-route rebuild, reviewed retakes and fresh live or duplex sessions, negotiated PCM checks | Settings, longer sessions and physical device and echo tests |
| 17 Storage | User opt-in, separate data folder and in-memory previews | Redacted diagnostic export, retention controls, credential-store integration |
| 18 CLI | One-shot and line mode, typed local marks and screen bounds, legacy descriptions, coded errors, Bash completion, previews, terminal review, provider/model selection, Linux RAM-only continuation, remote stop and recovery | Richer error taxonomy, attachment overrides, logs, exit parity and native Windows contention tests |
| 19 Delivery | Feature gates, literal offline fixtures, scripted review checks, disposable desktops, Linux archive, dependency inventory and notices | Full fixture harness, platform packages, permission manifests, signing and release checks |

### What is blocked, and what is not

**Unfinished software:** the gaps above are not a hardware waitlist. In particular
support for other Wayland compositors, local action and workflow coverage, provider adapters,
redaction, CLI protocol, setup, fixtures, platform packaging and audio muxing need engineering.
The diagnostic `portal guard` command never sends input.
See the [delivery decision](opensky-port.md#08-os-input-application-launch-paste-and-permissions).

**External validation:** native Windows and signed macOS hosts, a consenting
portal session, physical input, display and audio devices, trusted RTen classifier,
CTC and OCR assets, and authorized live endpoints are needed to test those
specific paths. They are not prerequisites for mock refusals or offline tests.
See [test results and exceptions](../TESTING.md#checked).

Do not enable by default. A portal may retain its own selection file. Stopping a request
does not recall data already transmitted or force an OS permission dialog to close. Labels and
heuristics cannot guarantee detection of sensitive content. Review the entire display.

## Verification

Use `nix-shell --run 'just check-assist'` for the feature combinations, CLI and
disposable X server test. Run `just check` as well for the normal MAGE matrix.
The Linux test creates its own server; do not point tests at your live session.

On 2026-12-20 an isolated Xvfb/GTK run of `auto type hello` made two calls to a
loopback mock with just one current image per call. Three separate terminal challenges
authorized the first image, the literal input and the second image. GTK emitted `hello`.
This verifies the round trip, not model reasoning. Windows backend and console code were
type-checked in an isolated Windows GNU harness. The Apple harness used an iOS target
with macOS bindings enabled and stubbed surrounding types. Neither builds the full
application for that OS. See [the outstanding checks](../TESTING.md).

On December 20, 2026, an isolated GTK form on a private X server and session bus
received `hello` after terminal review. A reviewed two-second capture emitted countdown
events and one GIF, and saving, dry-running and deleting `Greeting` redacted its
input in the preview. In a separate run the GPUI bar accepted `target type hello`,
showed the screenshot and literal action, and reported completion after Ctrl-Shift-Y
and a return to the GTK window. The GTK entry emitted the expected text. The isolated
X11 regression test also rejects an extra round trip and unsolicited focus changes.

For outstanding hardware checks see [TESTING.md](../TESTING.md).

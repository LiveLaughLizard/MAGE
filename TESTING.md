# What still needs testing

Features that shipped with unit tests and end-to-end runs against the mock provider
(or fake local servers), but haven't been checked against the real thing: a real
provider's API, real hardware, or a person using the window. The mock proves the
mechanics; only the real thing catches wrong field names, different error wording,
and how it feels to use.

**Keeping this file current:**
- When you ship something you couldn't fully check, add it under the right heading:
  what it is, why it's unchecked, and how to check it.
- When you check something, move it to **Checked** with the date and how. If it
  failed, fix it, or leave it here with what went wrong.
- Remove nothing silently: an item leaves the list only by being checked or by the
  feature being removed.

## Embedding

- `mage-core`: the loopback mock does not check a real host application's event loop
  or provider credentials. Run the embedded example against a local model and a
  cloud endpoint, then in a host window approve and decline a callback, cancel
  while streaming, and restore the conversation after restarting the host.

## Desktop Assist

The Linux checks below use disposable displays, buses, sockets and audio servers.
Run inside the dev shell with a binary built with `assist-audio,assist-ocr,assist-webm`.
For `assist-pipewire.sh`, pass the unit test executable from `cargo test --lib`
with those features and `--no-run`. The other scripts take the application binary.

```sh
bash tests/assist-window.sh target/debug/mage ../opensky
BIN="$PWD/target/debug/mage" bash tests/assist-reparent.sh
bash tests/assist-form.sh target/debug/mage ../opensky
bash tests/assist-sway.sh target/debug/mage "$unit_binary"
bash tests/assist-pipewire.sh "$unit_binary"
bash tests/assist-pipewire.sh "$unit_binary" --observe
bash tests/assist-ctc.sh --retake "$unit_binary"
node tests/assist-upstream.cjs target/debug/mage ../opensky
node tests/assist-localization.cjs ../opensky
```

The optional second argument runs comparisons against a trusted OpenSky checkout
using Node. On a real X11 desktop, check the overlay's stacking and workspace
visibility, restart the tray host, and repeat a reviewed window switch while
moving the destination. Xvfb alone cannot verify a window manager's policy.
Repeat on an ICCCM-only manager and check overlays and missing client lists.
Have native speakers check approval wording, RTL layout, glyphs and scrolling.
On GNOME and KDE compare the `portal stream` preview with the selected monitor.
Compare idle and typing CPU, resident memory and delivery intervals on a real
monitor with the `--observe` baseline. That benchmark needs Python 3 and Linux
`/proc`. It runs a static source and a blinking source for one minute each.
Both send 30 frames per second even when nothing changes. It measures the test
process only, not the compositor, PipeWire server, display UI, OCR or model.
Read latency starts when MAGE accepts a buffer, not when the screen changes.
On KDE, try `portal stream` with an idle monitor, then type and check
that preview updates resume. With a configured RTen model, repeat with
`MAGE_ASSIST_STREAM_VISION=1`. Check the review, change a large region,
and confirm local labels appear without blocking Stop.
Check real DMA-BUF streams under GPU load, including simultaneous explicit
sync and compression, revocation, hotplug and scaling. Confirm unsupported
modifiers and malformed timelines produce no preview. Check actual dual-GPU
systems with different importer capabilities, tiled packed YUV, rotated and
mirrored monitors and other drivers. Compare PQ and HLG previews against
known BT.2020 content on an HDR-capable desktop. Check the duration shown
for `MAGE_ASSIST_STREAM_SECONDS=60` and a sheared local preview with
`MAGE_ASSIST_PREVIEW_AFFINE=1,0,0.25,1,0,0`. Ensure binding stays untransformed.
Compare moving content throughout the grant. Check link visibility and repeat
with Stop, revocation and disconnection. No new frames should appear after
failure. Already displayed frames are not a revocation failure.
Include KDE Plasma with a KWin `Stream/Output/Video` monitor stream.
Try `portal record 3` and `portal record webm 3` with moving content on a real
desktop. Verify the separate recording review, playback and duration. Check
that typed text is readable in the higher-resolution KDE WebM. Time the
capture and save separately. Verify “Capture ended” precedes encoding and
that typing after that message is absent from the clip. Repeat
with Stop, refusal and mid-stream revocation and check that no file remains.
On a Sway portal supporting RemoteDesktop, exercise `portal bind X Y` with
a static test window. Change focus, geometry, pixels and outputs separately.
Require rejection on changes and no input even on success.
Follow `contrib/assist-sway/README.md` in a separate physical DRM session.
Check the F11 banner, target and requester PIDs and exact action before F12.
Verify click, both scroll directions, key, text and drag in a native event
viewer. Check wrong binaries, early F12, virtual keyboards, session lock,
surface commit, unplug, VT switch, timeout, disconnect and cancellation
just before consumption. Require no input on refusal and no stray releases.
On physical audio devices, try a busy default at startup, unplug during capture
and switch outputs during narration. Check that no audio is replayed or rerouted.
Induce an invalidated callback. Check for a single same-route restart and
verify that a partial utterance never becomes a new command. In `listen`
and `transcribe`, decline the retake, then repeat with approval and speak a
different phrase after the restart cue. Only the second phrase should appear.
For `live` and `duplex`, interrupt capture after the first packet and also
interrupt duplex playback. Decline, cancel and approve in separate runs. Check
that the first connection closes before review, the warning mentions audio
already sent or played, and the fresh connection has no old audio or transcript.
Change the endpoint or device before approval and verify refusal. Repeat the
fault on the second take: there must not be a third connection. Check physical
route substitutions behind stable device aliases separately.

Stock Sway IPC and the RemoteDesktop portal cannot implement atomic delivery.
An integration test for actual input requires an authorized compositor-side
operation checking the reviewed frame, surface, seat and activity at dispatch.
Do not enable input on the strength of the matching-snapshot test.

For the optional trained tests, prepare a fresh local directory with the ONNX Model
Zoo `squeezenet1.1-7.onnx` as `squeeze.onnx`, Xenova `wav2vec2-base-960h` full
`onnx/model.onnx` as `speech-float.onnx`, `text-detection.onnx` and
`text-recognition.onnx` from the OCRS example model bucket, and PyTorch Hub
`images/dog.jpg` and `imagenet_classes.txt` as `dog.jpg` and `labels`. Check
the licenses and hashes before use. The tests never fetch models. Prepare them with
ONNX 1.18.0 and rten-convert 0.22.0. The converter removes the inference-only
dropout and constant weight inputs from SqueezeNet. Use a build with RTen and OCRS
dependencies optimized to keep the production deadline unchanged.

```sh
python tests/assist-models.py "$assets"
bash tests/assist-vision.sh "$optimized_mage" "$assets"
bash tests/assist-ctc.sh "$optimized_mage" "$assets/speech-float.rten" "$spoken_wav"
```

Use a 16 kHz synthetic WAV saying “Hey Mage, what does this project do?”.
The CTC assertion checks draft-only output and the word “project”, not the wake word.

- Check `MAGE_ASSIST_TRAY=1` on real StatusNotifier hosts, including watcher restart
  and session-bus disconnect. Verify which gestures activate Stop and Pause and
  that hiding the icon never hides the only available Stop control. Try physical
  Ctrl-Alt-Pause and switch display layouts with planner masks configured.
- Exercise `portal stream` on the real desktop. Cancel the chooser, revoke and
  disconnect while held, then inspect the compositor for leaked capture sessions.

- [ ] On a physical X11 desktop, verify Ctrl+Alt+Escape with a shortcut conflict,
  lock/unlock with `MAGE_ASSIST_REQUIRE_LOGIND=1`, a second keyboard group,
  cancellation during same-control drag and clipboard-manager takeover during
  `paste`. Verify occupied selections are untouched and no retry occurs.
- [ ] Reproduce intermittent CPAL playback failure with the PulseAudio null sink
  at `PULSE_LATENCY_MSEC=40`. Compare with 140 ms, record server underruns,
  then switch the default microphone and output during a real session.
- [ ] Exercise named Assist profiles with authorized live Responses and Gemini
  endpoints. Check billed usage, image consent, account identity, revocation,
  and absence of tools and pixels from the text-only follow-up.
- [ ] Verify release-mode Linux packages on fresh targets. Check manifests and
  notices against the release dependency tree, repeat strict SBOM validation and
  check signing and installation
  on each supported platform. Debug archive smoke tests are not release evidence.

Use `nix-shell --run 'just check-assist'` and [the port ledger](docs/assist.md).
Use disposable accounts, test documents and fake credentials for input and review.

- [ ] Test a physical multi-monitor X11 session: change layout during review, move
  the pointer, switch focus mid-batch and unplug a monitor. Check that no further
  input reaches either window. Try rotated displays and non-US layouts.
- [ ] On Wayland, call `observe`, decline the selector, then choose a test image.
  Confirm the crop is correct and that XWayland input cannot be triggered.
  Deny, allow and revoke `portal probe`. Check that the grant closes without input.
  Repeat `portal guard` with physical keys, touch, hotplug and screen lock.
  A clean sample must not authorize a later send.
- [ ] Suspend during review and after the first step on Linux. After waking,
  verify that the request stops before further input. Repeat with lock/unlock
  once lock notification handling exists. The synthetic offset test is not
  evidence for actual sleep or lock delivery.
- [ ] Test an AT-SPI tree over the traversal limit and duplicate controls in
  overlapping windows. Verify no action after a stale or truncated map.
  Exercise the reviewed form through both clients on a disposable account.
- [ ] Build on Windows and signed macOS 14+ with a disposable form. Verify scaling,
  secure fields, stale controls, terminal and bar review, cross-process exclusion,
  permission denial and revocation. The isolated binding checks are not full builds.
- [ ] Test `auto` against unrelated pixel changes, decline each
  upload and Stop during review. Test `duplex 30` with headphones and speakers,
  interruption, device loss and a stalled socket. Run `classify`, `transcribe`
  and `narrate` offline with trusted weights; check accuracy, damaged assets,
  memory, latency and cancellation.
- [ ] Check OCR on scaled, occluded and rotated text and test microphone capture and playback against
  loopback services. Stop during capture, transport and playback; verify no draft
  is sent to the planner. Check the compatible endpoint against a live opt-in model.
- [ ] Test clipboard expiry, activation of installed apps, recording stop/disk full,
  setup, review timeouts and close/reopen in a real desktop session.

## Token efficiency

In the dev shell, run `cargo test --features yolo --test e2e chatgpt_input_efficiency -- --nocapture`.
The local mock reports request and tool bytes, and approximates tokens as bytes
divided by four. The test bounds a simple request and a three-read batch, verifies
on-demand tools, checks session and daily limits across processes, and exercises
a loopback learning review. Keep the scripted tasks fixed when comparing versions.

## Providers (needs an account or key)

- [ ] **`nova-code` interleaved reasoning (live service).** Ask for a long coding
  explanation with reasoning on. Watch for a thought between parts of a word or
  sentence. Check that the answer reads continuously, the thought expands, and
  copying the reply and reopening the chat preserve spaces and indentation.

- [ ] **Luna for Explore on live accounts.** The mock covers ChatGPT sign-in
  and OpenAI API routing. With each account, leave the explorer and local
  helper unset, delegate a file read to Explore and check that the subagent
  uses `gpt-6-luna` while the main conversation keeps its model. Repeat
  with an explicit explorer model to check the override.

- **Tripo Studio reference upload.** With credit approval, paste a PNG during
  a Tripo task. Check that the grant uses `attachment:1`, the signed upload
  succeeds, and image-to-model uses its object key once. Verify the exported
  GLB matches the pasted image. Repeat with “Use Tripo on my last attached image.”

- [ ] **Tripo concept to model with credits.** With an image provider configured,
  request a concept and textured model. Check the image, upload, image key,
  original model task and GLB. Repeat with xAI, OpenAI, a local image server
  and Tripo OpenAPI. Test expired grants and cancelled approvals. Check the
  object key is only returned after a successful upload and signed upload URLs
  stay out of the transcript.
- [ ] **Meshy and Tripo Studio with real accounts.** Both official MCP endpoints
  returned a sign-in challenge in an isolated MAGE configuration. With each account,
  open `/mcp`, sign in, list tasks, restart and verify the connection. With permission
  to use credits, generate a Meshy image and a model on each service. Request GLB,
  confirm the signed download works, reopen the session offline, check the texture
  and camera controls, and compare with the exported files. Check cancellation,
  expired links, quota errors and logout. Test the viewer on macOS and Windows.
- [ ] **Input limits across live providers.** The mock covers Chat Completions,
  Responses and Anthropic Messages. With a local server and a paid API, request a
  browser lookup, verify on-demand tool loading, and compare `/usage` with reported
  cache reads and writes. Set `turn_budget = 1` for just the paid provider and
  confirm it stops before sending while a local turn still works. Remove the override.

- [ ] **Qwen4 35B on vLLM.** Repeat the live `nova-code` check below with a native
  model ID and the `nova` alias. Try low, minimal and max effort; verify minimal
  disables thinking and max uses xhigh. Compare tokens and retries with a build
  from before the tuning.
- [ ] **Antigravity, Grok Build and Muse Code providers** (`antigravity/`, `grok-build/`,
  `muse/`). Built from the published protocols (ACP v1; Muse Code's MSP 1.4 docs) and
  checked only against scripted fakes in the e2e tests: installing the real programs
  here was blocked. With each program installed and signed in, check: a turn with a tool
  call shows its steps; a command that asks shows MAGE's approval card and the answer
  reaches the program; a second turn resumes its session (the program remembers the
  first); `default` and a named model; esc stops it; a signed-out program says how to
  sign in. Most likely to differ: how Antigravity names its model and reasoning options
  (`session/set_config_option`), whether Grok Build sends `session/request_permission`
  over ACP, and Muse Code's item and approval-choice fields, the `session/start` result's
  session id, and that `MUSE_CONTRIBUTOR_MODE=0` applies to `muse serve`.
- [ ] **Sign in with ChatGPT** (`chatgpt/*`). Checked with a fake sign-in server in the
  e2e tests, and on 2026-12-04 that OpenAI's real authorize endpoint takes MAGE's
  request (it goes on to the log-in page). Needs a ChatGPT account: Continue with
  ChatGPT in Settings → Providers finishes in the browser and lists the plan's models;
  a few turns with tool calls work (the streaming event names are the likeliest thing to
  differ); a request after an hour renews the token; Disconnect signs out; a usage-limit
  error shows the Manage usage link. On GPT-5.4, try minimal and max effort. In a
  session with over 1,024 input tokens, run several tool calls in quick succession and
  check the cached/input ratio within a turn and across turns. Compare on GPT-6.3
  Astra and an available Codex model. Mock HTTP tests check routing header and cache
  key lifetimes and that repeated large uncached requests trigger early compaction.
  The mock does not check real cache hits or subscription quota.
- [ ] **ChatGPT efficiency with a real helper and live account.** On a trusted local
  server, try `/local`, a learning review and an explore task. Check tool selection
  and answer quality with shortened descriptions and output previews. Compare
  `/usage` prefix changes with actual cache reads. Verify that a second window
  stops at a shared daily limit and check reset at midnight UTC.
- [ ] **ChatGPT weekly balance on a live account.** Send a prompt with a
  `chatgpt/*` model. Check whether the public Responses endpoint supplies
  weekly limit headers. If so, compare the percentage left with Codex. Otherwise
  confirm the sidebar links to ChatGPT usage settings without a percentage.
- [ ] **ChatGPT input limits on a live account.** Resume a long session and confirm
  the local excerpts retain enough context for a follow-up. With default settings,
  check that a large web research turn continues without a warning and
  inspect the actual cache reads in `/usage`. Set a small
  `chatgpt_turn_budget`, delegate a task, and compare the stop notice with the
  requests in `/usage`. Check how the estimate compares with provider counts
  for code, non-English prompts and screenshots.
- [ ] **Claude Code provider: the approval card** (`claude-code/*`). Checked headless
  against the real CLI on 2026-12-04 (reads, a refused command in normal mode, a
  command allowed in YOLO, resuming the session) and in a window (the transcript
  showing its tool calls). Still to check by hand in the window: a command that asks
  shows MAGE's approval card and its answer reaches Claude Code; "allow for this
  session" stops later asks; a note sent mid-turn (ctrl-enter) reaches it; esc stops
  it; switching from another model mid-session carries the conversation over.
- [ ] **OpenAI Responses API** (GPT-5, Codex on api.openai.com). Mock and e2e only.
  Check: a few turns with tool calls and an `apply_patch` edit. The second request
  should carry the first reply's `reasoning` item, `apply_patch` should arrive as a
  `custom_tool_call`, and usage should show cached tokens. The streaming event names
  are the most likely thing to differ from the mock.
- [ ] **GPT-5 over chat completions** (Azure, or `responses = false`): `developer`
  role, `verbosity: low`, `strict: false`, `prompt_cache_key`. Check that a turn works
  and nothing is refused.
- [ ] **DeepSeek**: `reasoning_content` on every assistant turn (a space when empty)
  in thinking mode with tool calls; images replaced by a note. Check: a tool-using
  turn with thinking on, then another turn.
- [ ] **Kimi**: on Moonshot's API, temperature 0.6 (1.0 for thinking models) and the
  schema rules; on the Kimi Code plan, no temperature. Check: an MCP tool with a
  complex schema, and a tool-using turn on each endpoint.
- [ ] **Mistral / Devstral**: nine-character tool call ids, and an assistant "Done."
  between tool results and the next user text. Check: two tool-using turns.
- [ ] **Gemini** (OpenAI-compatible API): its schema subset including inlined `$ref`,
  `max_tokens` 65,535, temperature 1.0 / top_p 0.95. Check: an MCP server whose schema
  uses `$ref`, and high effort on a long answer. Also note whether Gemini 3 needs its
  thought signatures sent back: MAGE doesn't send them yet.
- [ ] **OpenRouter**: cache markers for Claude, Kimi and Qwen. Check that `mage
  usage` shows cache reads on the second request.
- [ ] **Older Claude** (4.5 and earlier): the interleaved-thinking beta with budget
  thinking. Check: a tool-using turn at high effort.
- [ ] **Switching Claude models mid-session**: thinking signed by one model isn't
  sent to the other. Check: a few turns on Sonnet, switch to Opus, continue.
- [ ] **Claude web search** (`web_search = "anthropic"`), including a long search that
  pauses (`pause_turn`).
- [ ] **Learned refusals against real servers**: MAGE drops a field a server refuses
  and retries. The error wording is matched loosely; check with a server that
  refuses `temperature` or `reasoning_content` (some vLLM and LiteLLM setups do).
- [ ] **Quota and billing errors**: the message that retrying won't help. Check with
  an exhausted or unfunded key on OpenAI, Anthropic and Z.ai (codes 1113 and 1305).
- [ ] **Stalled streams**: the idle timeout and the resend when nothing had arrived.
  Hard to provoke; watch the log on a slow reasoning model.
- [ ] **Context overflow**: compact and retry when a provider says the prompt is too
  long. Check by setting a model's `context` higher than it really is and filling it.

- [ ] **`/review pr <number>`** with `gh` signed in, and `/review branch` on a repo whose
  default branch is `master` or only on the remote. `/review` of uncommitted changes
  was checked on GLM.

- [ ] **Formatters other than rustfmt** (gofmt, prettier, biome, ruff, black,
  clang-format, shfmt): each in a project that uses it. Only rustfmt is exercised in
  tests. Also a project-local `node_modules/.bin/prettier` inside the sandbox.

- [ ] **Reading images with a vision model** (Claude, GPT, Gemini): the image arrives
  and the model describes it. Delivery is checked against the mock in both API shapes.
- [ ] **Spreadsheets** (.xlsx, .xls, .ods) with real files; and PDFs from the wild (the
  test PDF is generated). Notebook plots arriving as images.

- [ ] **`/goal` with a real judge**: the verdicts (done, next instruction, blocked) on a
  real task, in the window. `/loop` over a real interval. Both checked with the mock.

- [ ] **`execute` with a real model**: whether models write useful scripts unprompted,
  and an approval asked from inside a script (the card should appear mid-script).

- [ ] **The browser on a real site and with a real model**: logins, single-page apps,
  `browser_attach` to the user's own Chrome, and Brave/Edge. Checked: a local form in
  headless Chromium (test).

- [ ] **Fallback across providers** with real ones (an outage or a bad key on the first),
  and **key rotation** with real rate limits. Both checked against the mock.

- [ ] **Scheduled jobs over real time**: a repeating job across hours, two windows open
  (only one should run each occurrence), the desktop notification, and jobs created by
  the model's `schedule` tool (the approval card). Checked: CLI add/list/run/remove,
  and a late one-off run when the window opened.

- [ ] **ctrl-x o with real editors**: vim/nvim in each terminal MAGE knows (kitty,
  alacritty, foot, konsole, gnome-terminal), and `code --wait`. Checked with a stand-in
  editor script.
- [ ] **keybindings.toml on macOS** (cmd- keys). Checked on Linux: a rebind and an unbind.

- [ ] **Importing real Codex logs** (only synthetic ones checked), and real Claude Code
  logs continued on a live model. Checked: a real Claude Code log imported, exported
  as JSON, re-imported and moved; a synthetic one continued on GLM; `/import` in the
  window.

- [ ] **Cache warming on Anthropic**: a turn, an idle wait past five minutes, and the
  next turn reading the cache (`cache_read_tokens` in `/usage`). Checked against the
  mock: the keep-alive goes out at 4½ minutes with the turn's exact prefix.

- [ ] **MCP tools on demand with a real many-tool server** (GitHub's, say) and a live
  model finding what it needs. Checked with the mock MCP server and mock model: only
  `mcp_search` at first, the matches in the next request.

- [ ] **Terminal pane with full-screen programs** (vim, htop, less: application
  cursor keys, the alternate screen), on macOS and Windows, and with a person typing.
  Checked in a window on Linux: bash, colors, ctrl-c, the width fit, hide and refocus.

- [ ] **Web UI by a person**: a phone on the same network over HTTPS (a real
  certificate), a long turn with a browser reconnecting midway, the question card with
  options, Stop, and the Settings switch. Checked: the e2e test (token, cookie,
  approval round trip), headless Chromium driven through send → approval card → allow
  → result, desktop and phone-width layouts, `/web` starting it from the window, and
  HTTPS with a self-signed certificate.

- [ ] **Image generation against each real service** (OpenAI, xAI, Google, fal,
  Replicate, Black Forest Labs, MiniMax): request shapes and replies are written from
  their docs. Checked against the mock (OpenAI's shape): files saved, shown inline in
  the window and the web UI, and sent to the model.

- [ ] **Video generation against each real service** (Sora, Veo, fal, Replicate,
  Luma, Runway, MiniMax, Wan), and **sound** while a clip plays (`ffplay`). Checked:
  the mock's Sora shape end to end; a clip playing in the window (frames advancing,
  pause label), its poster frame, and the frame sent to the model.

- [ ] **Password managers for real**: 1Password (`op`, with its desktop-app unlock),
  Bitwarden (`bw` with a session), `pass` with gpg-agent, `secret-tool`, the macOS
  keychain. Checked with a stand-in `pass` end to end.

- [ ] **The egress allow list with real traffic through a corporate proxy** (`proxy`
  plus `allow`), and with providers' streaming responses. Checked: example.com allowed
  and example.org refused for a sandboxed curl, with the mock provider on localhost.
- [ ] **Organisation policy on macOS and Windows paths**, and `require_sandbox` with
  someone toggling the sandbox off in the window. Checked on Linux via `MAGE_POLICY`
  (deny rules, disabled tools refused even when the model asks for them by name).

- [ ] **The SSH shell backend against a real host** (`remote_dir`, quoting, a
  dropped connection), and Podman. Checked: Docker with `ubuntu:22.04` (same path, the
  user's uid, the file made in the project), and a project's `[shell]` being ignored.
- [ ] **Outside memory services, live**: mem0, Zep and Honcho with real keys: a
  remembered fact reaches each, a later prompt gets it back in the reminder, and
  `recall` shows it. mem0 and Honcho requests are checked against mock servers built
  from their API references (Zep's only by reading its reference); none against the
  real services. Also whether a `mage run` that ends right after `remember` still
  sends it (it's sent in the background).
- [ ] **Modal shell backend**: with the `modal` CLI signed in, run a command in a fresh
  container (`image`, `gpu`, the project uploaded to /mnt) and in a running sandbox;
  check output, a failing command's exit code, and how long uploading a big project
  takes. The command lines are unit-tested; Modal itself isn't.

## Learning

- [ ] **Background review on Claude**: what it saves, and the share of the replay read
  from the prompt cache (checked on GLM only: about 95%).
- [ ] **Session titles from a small model**: Claude should pick Haiku and OpenAI a
  mini model. Checked on GLM, which has no smaller model configured.

## Notes (`[notes]` in the config; built for small local models)

Measured with the evals in `~/workspace/think` (111 personal-notes tasks; `evals/run.py
--agent MAGE --mage-profile core`), against Granite 4.1 8B on llama-server.

- [x] **`search_notes` with embeddings**: hybrid ranking against EmbeddingGemma on
  llama-server `--embeddings`, with dated updates linked under older sections. 111 tasks
  x 5 at T=0.3 (2026-11-30): 89.7 with MAGE's coding prompt and an AGENTS.md; **92.4 ±
  1.2 with `[notes] assistant = true`** (`--mage-profile core-lean`), against 91.4 for
  think's own Python harness, at 4.6 s a task.
- [x] **Embeddings server down**: `search_notes` falls back to keywords and says so
  (unit-tested against a closed port).
- [ ] **`[notes] assistant = true` in the window**: the short prompt replaces the coding
  prompt for every turn; AGENTS.md is still appended (unit-tested, not looked at in the UI).
- [ ] **`run_python` approvals in the window**: it asks like `bash` in normal mode (the
  policy check is unit-tested through `bash`, not clicked through).

## The window (needs a person clicking)

- **Native folder browser.** With fresh data, click **change…** and choose a
  folder. Reopen the list, click **Add directory…**, and choose another folder.
  Verify both choices persist after a restart. Xvfb had no desktop portal.
- **Empty image paste.** Paste a zero-byte PNG from the clipboard. Check that
  a warning appears, no attachment is added, and a text message still sends.

- **Mid-turn images on a live vision model.** Paste a screenshot with a correction
  during a slow tool call. Verify the next reply uses a detail visible only in
  that screenshot. Repeat with Ctrl+Enter and with an interrupt followed by Enter.

- [ ] **Prompt shortcuts and scrolling on other platforms.** On Windows, Wayland and
  macOS, select all and extend by words (Cmd-A and Option-Shift-arrows on macOS).
  With a long chat open, scroll to both ends of a dialog and check the chat stays
  put. Also try nested Settings choices, stats, diffs and a kanban card.
- [ ] **Spreading agents across servers on other setups.** Checked on two vLLM nodes
  (see Checked). Still to try: three or more servers; a server down when MAGE starts;
  ticking a hosted provider by hand; two tabs starting agents at once.
- [ ] **Docking the terminal on Wayland, macOS and Windows.** Checked on X11 (see
  Checked). Still to try: the ⋯ menu and each side in a Wayland window, on macOS and on
  Windows; dragging the divider of a left or right pane; ctrl-up/down widening it.
- [ ] **Talking to MAGE with Moonshine, and the visualizer.** Checked 2026-12-05: Kokoro
  speech fed to Moonshine comes back word for word (a unit test), and the visualizer
  shows in a window, small and expanded (a demo level). Not yet tried with a real
  microphone: ctrl-x v hears you and stops when you pause; /voice on wakes on "hey MAGE"
  and ignores other talk; the room's noise doesn't keep it listening forever; the first
  use downloads Moonshine; the ring moves with your voice and with Kokoro's; ⤢ and ×;
  macOS and Windows microphones.
- [ ] **Kokoro speech in the window.** Checked 2026-12-05: the real model speaks through
  MAGE's phonemizer (a unit test, with the files present) and five voices' samples
  rendered to WAV. Not yet heard through MAGE's own player: Settings → Voice → Spoken by
  Kokoro; picking a voice plays its sample; Play sample; Speak replies reads an answer,
  starting before the whole answer is made; esc stops it mid-sentence; the first use
  shows the download notice and downloads the files (move ~/.local/share/mage/voice
  away to see it); on macOS and Windows too. Also: the air-gapped archive and AppImage, and
  the voices archive unpacked into ~/.local, speak without downloading.
- [ ] **The profile in the Memory panel** (`/memory`). Unit and e2e tests cover saving,
  the size limit and sending it once per version; the panel itself hasn't been opened.
  Check: About you lists the facts first; Enter on one offers Remove and Open USER.md;
  Remove takes it out; Open USER.md opens the file (made if missing); old global
  memories have moved in and left the list. Also check a long session with real models:
  the profile reaches the model once and the review fills it only from what you said.
- [ ] **Interrupting a snapshot in the window**: unit tests cover stopping git, but
  pressing esc twice during a slow snapshot (before the first tool, and after the
  reply) hasn't been tried by a person. Check: in a project with a few gigabytes of
  unignored files, interrupt at both points; the prompt should come back at once.
- [ ] **Text selection**: drag-selecting while a reply is still streaming, dragging past
  the top or bottom of the transcript (it doesn't scroll by itself yet), selecting in a
  subagent's transcript, an input method (IME) alongside it, and middle-click paste on
  Wayland. Selecting, copying and pasting are checked on X11 (see Checked).
- [ ] **Resizing and selection on macOS, Windows and Wayland**: checked on X11 only.

- [ ] **Patch review, hunk by hunk**: review mode with a GPT model, untick some hunks
  in a multi-file patch, check only the kept ones are written. The partial write is
  unit-tested; the clicking isn't.
- [ ] **Answering the model's questions**: click options (single and multiple choice),
  type an answer in the prompt, enter and esc. The card is checked by screenshot and
  the headless paths by e2e; the clicking isn't.
- [ ] **Memory panel actions on learned skills**: Keep, Open SKILL.md, Open the session
  it came from, Archive, and ctrl-d. Rendering is checked by screenshot; the actions
  aren't.
- [ ] **Prompt history keeps your draft**: type, press up past several prompts, press
  down back to the draft. Unit-tested.
- [ ] **Prompt box**: dragging the scroll bar thumb, clicking the track, the mouse
  wheel, and typing with an input method (IME). Growth to three rows is checked by
  screenshot.
- [ ] **Language-server errors after `apply_patch`** with a real language server
  installed.
- [ ] **The kanban in the window**: turn it on in Settings, switch with the left bar,
  drag cards between columns and columns to reorder, open a card and change its
  labels, assignees, description and comments, add cards ("+ Add a card") and columns
  ("+ Add a column") and delete them, the ⋯ column menu, and "✦ Send to agent" on a
  column. The home, team, board and card pages, in the web pages' style, are checked
  by screenshot (weston, with the debug hook); the clicking and dragging aren't.
- [ ] **Kanban attachments**: "Attach files…" on a comment and on the description
  (the file picker, several files at once), clicking an image and a document to open
  them, and a large video. Previews are checked by screenshot and the upload and
  download by a unit test; the picker and opening aren't.
- [ ] **Kanban project, board settings and admin pages**: save each form (sign-in
  methods, roles and mappings, agent services, Jira, board sync) and check the server
  kept it. The JSON API behind them is tested (`crates/autokan/tests/api.rs`); the
  forms aren't.
- [ ] **An air-gapped kanban against real local services**: a build without `cloud`,
  with a Keycloak, an LDAP server, a Jira and a GitLab on the local network, works with
  each, and refuses a public address when saving it. The address rule is unit-tested
  and the refusal is tested against the HTTP client; real services aren't.
- [ ] **Signing in to a shared kanban server**: set `kanban_server`, sign in with a
  password, LDAP, and single sign-on through the browser (the localhost callback).

- [ ] **Talk on KDE Wayland**: In a long chat with a populated Agents sidebar,
  click `talk` several times, including after scrolling. Check that it starts
  dictation without opening an old agent transcript. Check that clicking an
  agent still opens its transcript. With `/voice on`, expand, shrink and close
  the ring over an agent row. The active tab should not change.

- [ ] **Voice with a real microphone and speakers**: `ctrl-x v` and the talk button
  (including pressing again to stop), `/voice on` with a person saying the wake word
  and a request, Speak replies, Esc stopping speech, and that the assistant doesn't
  hear itself. OpenAI transcription and speech with a real key; Piper, espeak-ng and
  `say` reading an answer; the default inputs on macOS (avfoundation) and Windows
  (dshow). Checked: recording, silence detection, the wake word and whisper.cpp
  transcription on a synthesized recording standing in for the microphone (the
  ignored test `voice::tests::records_hears_the_wake_word_and_transcribes`), and the
  talk control on the prompt line by screenshot.

- [ ] **Desktop control on a real desktop**: Wayland with `grim` and with `spectacle`
  (KDE) and `ydotool`, macOS with `cliclick` (a Retina screen: clicks land where the
  screenshot shows), Windows with PowerShell (and display scaling), and the approval
  card for each action. Checked: X11 on an Xvfb display of its own (screenshot scaled
  from 2560×1600, a click, typing and keys reaching an xterm; the ignored test
  `desktop_control::tests::screenshots_clicks_and_types_on_x11`).

- [ ] **Idle CPU on a real desktop, with the prompt and with a kanban board open**.
  In the test setup (weston nested in Xvfb, software rendering) the window redraws
  about 60 times a second while idle, for two reasons found so far: the prompt's
  blinking caret is an animation, and it redraws the whole window every frame; and on a
  board, the buttons with a hover style (the "+" under each column) get mouse-move
  events whose hover state keeps flipping, so they ask for a redraw each time. Without
  that hover style the board goes quiet. Check `top` with the window idle on KDE and
  on macOS; if it's busy there too, blink the caret on a timer and look into the hover
  flipping.

- [ ] **The Settings page by mouse**: click each section, every switch, choice and
  list (and that the change shows at once and is kept after a restart), every button
  (MCP servers, extensions, skills, AGENTS.md, reload, trust hooks, memory, export,
  usage), connecting a provider in the Providers section (and esc there going back to
  the list, then closing), type in the search, "Open config file", and close by esc,
  the Close link and a click outside. Each section, an open list and a search are
  checked by screenshot; the clicking isn't.

- [ ] **Long commands on the approval card**: more than 4 lines show the first 4 (each
  cut to one row) and "… N more lines, click to show all"; a click opens the whole
  command in a box up to 80% of the window that scrolls, and another click closes it.
  Check: in normal mode, have the model run a long multi-line command; the Allow and
  Deny buttons stay on screen collapsed, the open box scrolls with the wheel without
  closing, and the next approval starts collapsed.

- [ ] **Background commands in the sidebar**: each row is the id and a coloured state
  (yellow while running, green done, red failed), with no command text; clicking a row
  opens the whole command and the last 200 lines of output (esc or a click outside
  closes it), and "stop" stops it without opening it. Check with a few background
  commands, one long and multi-line, one that fails.

- [ ] **Goal turn limit in Settings → Agent**: 10, 25, 50 or 100 turns, saved to the
  config file; a value set by hand in the file shows as picked. Check: pick 25, start
  a `/goal`, and see "turn 1 of 25" above the prompt; restart and see it kept.

- [ ] **Changing the working directory by mouse**: the directory at the foot of the
  sidebar and on the start screen, with "change…", opens a folder picker; picking one
  moves there as `/cd` does (a new session, its config, models and MCP servers).
  Check on Linux (the XDG portal picker) and macOS: pick a folder, see the location,
  title and sidebar update; cancel the picker and see nothing change; try it during a
  turn and get "Wait for the turn to finish first."

- [ ] **The update button**: shows beside the window buttons when a newer release is
  out (seen by screenshot, with a faked check result). Not yet done for real: clicking
  it in a Linux binary and an AppImage (Updating…, then Restart to update, which
  reopens mage with the same arguments on the new version), a failed download (the
  error, and the button back), restarting with a turn running (refused), and a Nix or
  development build opening the release page. Needs a real release newer than the
  build: check at the next release.

- [ ] **Choosing the kanban server in Settings**: with Kanban on, Settings (Appearance)
  shows **Kanban boards** (This computer / A server); A server shows an address field
  with Connect (enter too). Check: run `mage kanban serve` (another computer, or here
  with `AUTOKAN_DATA_DIR` set to a spare folder and another `--bind` port), connect two
  mage windows to it, sign in on each kanban page, and see a card moved in one show in
  the other; have an agent in one use the `kanban` tool on that board; switch back to
  This computer and see the local boards, and `kanban_server` gone from the config
  file. The address tidying has a unit test.

- [ ] **Terminal pane copy and paste on macOS**: cmd-c and cmd-v (the rest of the
  pane's resizing and selecting is checked on Linux; see Checked).

- [ ] **Recovering an interrupted turn doesn't hold up the window**: the repair (which
  snapshots the project) runs in the background; the window opens at once, then tabs
  are restored and the Recover picker opens when it's done. Check: close mage mid-turn
  (kill it) in a big project, relaunch, see the window straight away and the picker a
  moment later, with "reopen_tabs" on and off.

- [ ] **Switching mode during a turn applies at once**: the running turn (and its
  subagents) uses the new mode from its next tool call, sandbox included, and an
  approval already waiting is allowed if the new mode would allow it (commits and
  scheduled jobs still ask). Check: start a turn in normal mode, wait for an approval
  card, type `/yolo`, and see the card go and the command run; then `/normal` and see
  the next risky command ask again.

- [ ] **YOLO mode skips the sandbox**: commands run unsandboxed in YOLO (not with a
  forced build or `require_sandbox`), so writes outside the project go through; the
  sidebar's Sandbox line says "off in YOLO mode". The e2e test covers `mage run`.
  Check in the window: in YOLO, have the model write a file outside the project, then
  switch back to normal and see the sandbox on again.

- [ ] **The visualizer on other graphics cards**: GPU readings were checked on NVIDIA
  only (through libnvidia-ml). AMD cards are read from the kernel's
  `gpu_busy_percent`, never tried on a real one; Intel cards have no reading, so the
  aurora should sit still and the reading show "gpu –". Check: turn it on (ctrl-x g)
  on each, load the card, and watch the aurora and the reading.
- [ ] **The visualizer under real load**: the scene was watched on a mostly idle
  machine. Check: run a build, a large file copy on an NVMe and on a SATA drive, and a
  download; the orb, stream, wisps and comets should each pick up and settle again.
- [ ] **Visualizer scenes by hand**: generating from Settings, switching scenes and a
  file with a mistake were checked (see Checked); `/visualizer new <name>`,
  `/visualizer scene <name>`, editing a scene's file then `/reload`, and the Scene row
  once there are more than four scenes (it becomes a list) were not tried in the
  window. Check each, and that deleting the scene in use falls back to the tower with
  a note saying so on the next `/reload`.
- [ ] **The visualizer while the graphics card is busy**: with every card at 95% from
  other work, the window stuttered and typing lagged (each frame waits its turn on the
  card). The scene now times its frames and spaces them out; the arithmetic has unit
  tests, but the load had ended before it could be tried again. Check: saturate the
  card mage draws on, turn the visualizer on, and type in the prompt; with
  `MAGE_LOG=debug` the log shows each probe's "visualizer frame probe" figures.
- [ ] **Fluid motion on a free graphics card**: not measured while the card MAGE draws
  on was free. Check that it looks smooth at the screen's rate and what it costs (it
  should be near the old caret's 25–30% of a core where a frame costs 5 ms).
- [ ] **What the visualizer costs on other machines**: measured on one machine only
  (see Checked). Check on a laptop with integrated graphics and on a machine without
  a graphics card (software rendering): compare mage's processor use over a minute
  with the visualizer on and off, with the prompt focused and with each Motion
  setting.

## Platforms (needs the hardware)

- [ ] **macOS**: CI builds only. The Seatbelt sandbox, the window, and the release
  archive on a real Mac.
- [ ] **Windows**: CI builds only. Git Bash and PowerShell, `taskkill` process cleanup,
  the window, and the release zip.
- [ ] **Windows without a console window** (unreleased): opening `mage.exe` shows only
  MAGE's window, and running commands, git, the terminal pane, voice and video flash no
  console windows. From a terminal, `mage --version` and `mage run "hi"` still print.
- [ ] **Self-update with a real signed release**: needs the release signing secret set
  in GitHub Actions.

## Checked

- 2026-12-21: **Interleaved reasoning** (Linux Xvfb, GPUI debug build).
  A loopback chat-completions server sent thoughts between `The runtime` and
  ` is actually well-built` and inside `gameplay-sdk`. Both sentences rendered
  together while streaming, on completion, and after reopening the saved chat.

- 2026-12-20: **Voice ring over the Agents sidebar** (Linux Xvfb, private
  PulseAudio monitor, release build). With a long synthetic chat, clicking ×
  opened the underlying agent transcript before the fix. The same click after
  the fix hid the ring and left the original tab active. Synthesized “Hey Mage”
  followed by “Tell me what project we are working on” reached the mock provider.

- 2026-12-20: The user approved `portal stream` with `MAGE_ASSIST_STREAM_SECONDS=60`
  on Wayland. The CLI reported a local preview from a 1920×1080 frame and
  session closure after 60 seconds. This does not verify updates after idle.

- 2026-12-20: Ran `--observe` twice with the debug test binary on private
  PipeWire. Each of four 60-second runs delivered 200 full-HD frames at
  3.33 fps using 6.8% of one core. Median read-to-delivery time was 26.8–26.9 ms.
  Peak RSS was 128.2–129.3 MiB, with equal first and last five-second medians
  within each run. The sampled pixel changed 199 times per blinking run and
  never on static black. No frames were encoded or saved.

- 2026-12-20: On KDE Plasma Wayland the user approved `mage assist --control
  'portal record 5'` and selected a monitor. The CLI reported progress and saved
  a GIF without panicking. `ffprobe` reported 14 frames at 960×540 over 4.92 s.
  A second run with `portal record webm 5` printed progress once. FFmpeg decoded
  the silent 640×360 AV1 file without errors, but `ffprobe` found only two frames
  at 0 and 4.672 s in five seconds despite continuous typing. After the capture
  changes below, a KDE retest yielded 18 distinct frames in five seconds,
  but the user reported that text was hard to read at 640×360.

- 2026-12-20: On private PipeWire, a 1920×1080 blinking source at 3 fps
  reproduced WebM frame loss. After deferring AV1 encoding and speeding up
  BGRx conversion, FFmpeg decoded five frames in two seconds with both black
  and white present. The GIF control also passed. The decoder used passthrough
  timestamps to avoid counting synthesized duplicates.

- 2026-12-20: `MAGE_TEST_PORTAL_BIN` and `MAGE_TEST_BRIDGE` in the private
  Sway 1.12 integration test exercised the real MAGE terminal challenge,
  compositor socket, banner presentation and key handler. With a simulated
  session and keyboard, missing hardware and premature F12 were refused;
  delayed F12 delivered one framed click. The native client also verified
  text and drag including the unpressed return. This is not a DRM or
  physical keyboard test.

- 2026-12-20: `bash tests/assist-pipewire.sh "$bin" --record` with an
  `assist-webm` unit binary decoded both GIF and WebM with FFmpeg and
  verified changing pixels from a private PipeWire monitor fixture. The
  capture client had no default permission to see new links. A second
  connection verified the link. This bypasses the desktop chooser and
  supplies successful session closure.

- 2026-12-20: A private linked Sway 1.12 test with `MAGE_TEST_BRIDGE` sent
  a Rust proposal over a socketpair. The native client received one click,
  vertical scroll and key pair. The fixture rejected malformed and stale
  packets, disconnect, duplicate submission, denial and replay. Approval
  was synthetic, not an installed portal.

- **2026-12-20 — HDR and preview settings.** The binary unit suite with
  `assist-audio,assist-ocr,assist-webm` passed 563 tests with 13 ignored.
  Tests covered packed 10-bit channel order, HDR reference levels, affine
  clipping, cancellation and duration checks. Private PipeWire passed 52
  cases, including linear HLG and tiled PQ with an unsupported preferred
  modifier. For HLG run `tests/assist-pipewire.sh TEST_BINARY --dmabuf`
  with `MAGE_TEST_HDR=HLG`. For PQ add `MAGE_TEST_HDR=PQ MAGE_TEST_MODIFIER_LIST=1`
  to the tiled NV12 settings below.
- **2026-12-20 — Tiled YUV and display orientation.** `tests/assist-gpu.c`
  read tiled NV12, NV21, I420 and YV12 on AMD with both ranges and all three
  matrices (24 cases). Linker wrappers simulated a failed first device and
  verified 33 retries on the same physical GPU. Private PipeWire passed tiled
  NV12 (`MAGE_TEST_TILED_YUV=1` and `MAGE_TEST_TILED=0x200000028a01b04`)
  and rotation (`MAGE_TEST_ROTATE=1`). Unit tests checked all eight orientations,
  malformed metadata and sticky failure after a same-size orientation change.
- **2026-12-20 — Conditional click.** `contrib/assist-sway/test.sh` passed
  with a real private wlroots pointer client and fixture authority, including
  cancellation, revocation, stale reviews, replay and a single press/release
  pair. `contrib/assist-sway/integration.sh` built and launched the linked
  Sway 1.12 patch in a private headless session. A separate test-only build
  rejected activity, revocation and replay. Its native XDG client received
  exactly one framed primary click. No real portal consent was exercised.
  `tests/assist-sway.sh` still refused stock delivery.
- **2026-12-20 — Explicit timelines and GPU import.** The extended run passed
  44 private PipeWire cases. With `MAGE_TEST_RENDER_NODE=/dev/dri/renderD128`
  exported, repeat the `--dmabuf` command below separately with
  `MAGE_TEST_EXPLICIT=1`, `MAGE_TEST_TILED=0x200000028a01f04` and
  `MAGE_TEST_TILED=0x200000028a6bf04` on compatible AMD hardware. Use PipeWire
  1.6, GBM, EGL, GLES2 and libdrm development files. The commands at the top of
  `tests/assist-timeline.c` and `tests/assist-gpu.c` check timeout, malformed
  descriptors, release ordering, exact colors and invalid layouts. The isolated
  gate in `contrib/assist-sway/README.md` passed with a recording sink only.
- **2026-12-20 — Independent planes and linear DMA-BUF.** Run the feature-enabled
  unit binary with `pixels::planes` and with `kernel_linear_dma_planes --ignored`
  (requires `/dev/udmabuf`). Run `bash tests/assist-pipewire.sh "$units" --dmabuf`
  with a C compiler, Linux headers and `libpipewire-0.3` in pkg-config. Repeat
  with `MAGE_TEST_RENDER_NODE=/dev/dri/renderD128` and `gbm` in pkg-config.
  Both the kernel and AMD GBM exporters passed wrong-source refusal, alternating
  NV12 frames and removal on a private daemon. The fixture uses CPU writes,
  not a production screen share. Private Sway still refused conditional input.
- **2026-12-20 — Contiguous 4:2:0 capture.** `tests/assist-pipewire.sh`
  passed 34 private cases across 17 formats including I420, YV12, NV12 and
  NV21. Each rejected the wrong source and checked alternating black/white
  frames and removal on the approved source. Run the feature-enabled unit
  binary with `planar_chroma_order_stride_and_plane_boundaries` for padded
  color blocks, short and oversized chunks, odd dimensions and invalid strides.
  This does not test DMA-BUF or a desktop portal picker.
- **2026-12-20 — Assist recovery, formats and localized prompts.**
  `just check-assist` passed. The full unit binary passed 546 tests with 12
  ignored. All seven ignored Assist cases ran separately in private environments.
  `tests/assist-ctc.sh --retake` invalidated a virtual microphone after partial
  capture. The loopback server saw separate live and duplex connections, a full
  replacement live commit and no replay of the original partial turn. The test
  also declined real voice reviews before device access in all 67 UI locales.
  The private PipeWire test passed all 13 packed formats. Private Sway verified
  refusal even on a matching target. The trained RTen vision and CTC checks,
  offline narration, X11, GPUI, 62 E2Es including both GUI cases, 224 upstream
  tests and the differential preview, refusal and locale checks passed.

- **2026-12-20 — Assist live capture, binding, retakes and localization.**
  `just check-assist` passed and the full Assist-feature unit binary passed
  541 tests with ten ignored. `tests/assist-pipewire.sh` checked alternating
  black and white pixels, wrong links and removal on a private daemon.
  `tests/assist-sway.sh BIN UNITS` exercised client and output matching,
  substituted points, changed frames and activity on private Sway. This
  tests neither a production portal grant nor actual input delivery.
  Injected microphone faults exercised discard, approval, cancellation and
  clean WAV equivalence. `tests/assist-ctc.sh --retake UNITS` injected an
  invalidation after real CPAL callbacks delivered a quarter second from a
  private PulseAudio monitor. The fresh recording matched a one-second
  silence reference byte for byte. A separate private narration test
  captured 80,000 samples. `tests/assist-localization.cjs` and Rust tests
  checked coverage, upstream overlap and redaction in all 67 bar locales.
  The isolated GPUI and GTK window run passed, including language settings.

- **2026-12-20 — Assist desktop parity.** `just check-assist` passed. A
  separate full unit run in the dev shell passed 533 tests with eight ignored.
  `tests/assist-pipewire.sh` ran the ignored frame test twice on a private
  daemon. It refused an identical wrong source, matched all 320×240 red pixels
  from the selected source and detected removal. This was not a portal picker
  test. It needs GStreamer with `videotestsrc` and `pipewiresink`, plus `pw-link`.
  `tests/assist-reparent.sh` compared EWMH and ICCCM targeting and refusal paths.
  Injected audio faults matched uninterrupted stereo across callback splits
  and stopped partial utterances without splicing. The separate PulseAudio
  monitor check captured 80,000 samples at 16 kHz. `tests/assist-localization.cjs`
  matched 67 phrase rows and 15 shared labels, not linguistic quality.

- 2026-12-20: The compiled Assist overlay on private Xvfb rejected a literal
  workflow step, saved and reopened a draft, replaced a step and staged it
  for preview (`tests/assist-window.sh`). `tests/assist-reparent.sh` checked
  an EWMH client inside a synthetic frame and refused moved, ambiguous and
  unmarked clients. `tests/assist-form.sh` ran a parameterized workflow through
  the Spanish review UI against a private GTK field. These checks use synthetic
  displays, not a real user's desktop or a production window manager.

- **2026-12-20 — Assist overlay and reviewed window switches.** On private
  Xvfb, `tests/assist-window.sh` compared the overlay's X11 properties with
  OpenSky's visibility helper, unmapped the main window, reopened the bar and
  restarted the tray watcher. `tests/assist-form.sh` checked a two-window GTK
  workflow, refused moved and unmapped destinations, decoded accessibility
  masks outside the fixed region and exercised Escape during a pending review.
  Both used the compiled binary and `../opensky` as the second argument.

- 2026-12-20: With RTen and OCR dependencies optimized, real OCR detection and
  recognition models found `Continue` on private Xvfb. `tests/assist-ctc.sh`
  captured a virtual 48 kHz PulseAudio monitor after PTY review and ran the
  float Xenova `wav2vec2-base-960h` model converted with rten-convert 0.22.
  The non-executed draft was `HA MANGE WHAT DOES THIS PROJECT DO`. The quantized
  model produced no usable text. Unoptimized OCR exceeded its deadline.

- 2026-12-20: `tests/assist-form.sh` and `tests/assist-handoff.bash` exercised
  `auto` with mock Enter and `expect_new`, both a real ignored Enter and a GTK
  button appearing, then the GPUI focus-return, pointer and tab refusal cases.
  Passing the OpenSky checkout as argument two exercised real upstream workflow
  serialization, collision refusal and GTK replay. Shift+Tab moved between two
  named fields under `expect_focus`; a prediction for the already focused field
  was refused before input. OCR read `Listo` with `MAGE_ASSIST_UI_LANGUAGE=es-MX`.
  `tests/assist-provider.py` checked three priced loopback protocols, approvals,
  continuation and Stop. `tests/assist-upstream.cjs` compared 495 previews and
  44 refusals against the pinned upstream parser with no planner.
  `tests/assist-window.sh` also verified `--show` and rejection during review.
- 2026-12-20: `tests/assist-vision.sh` classified the public PyTorch Hub `dog.jpg`
  on Xvfb using ONNX Model Zoo SqueezeNet 1.1 opset 7 converted to RTen.
  The actual top result was Samoyed (80.5%). This single image is not an
  accuracy benchmark. The optional Whisper wake-word test also ran with
  `ggml-tiny.en.bin` and a synthetic 16 kHz eSpeak NG fixture.

- 2026-12-20: `tests/assist-pipewire.sh` ran the compiled registry test on an
  isolated real PipeWire daemon. GStreamer's `videotestsrc` and `pipewiresink`
  provided a 320×240 RGB source. The client checked the serial, selected the
  expected raw format, rejected an absent node and reported removal while the
  daemon remained alive. This does not check pixel delivery. Run the script
  with the Assist unit-test binary and `gst-launch-1.0` on PATH; expose both
  plugins through `GST_PLUGIN_SYSTEM_PATH_1_0` if using separate Nix outputs.

- 2026-12-20: `tests/assist-window.sh` exercised a compiled audio-enabled GPUI
  window on private Xvfb. OCR checked Setup, local completion, preview, Pause
  during review, stale approval refusal, Resume, recording banner with a simulated
  writer and language settings. A private D-Bus watcher activated tray Stop and
  Pause. `tests/assist-sway.sh` checked steady focus, workspace switches and pointer
  motion on headless Sway. None of these checks used the host display.
- 2026-12-20: On isolated GTK, a reviewed edited workflow tabbed and typed in the
  second field, then one-shot Unicode paste reached that field. The real terminal
  review expired after 30 seconds, a competing client reported `busy`, and the
  lease recovered without typing the stale input. Detached CLI checks covered
  empty input, piped approval refusal, oversized lines and JSON terminal events.

- **2026-12-20 — Assist on isolated Linux.** Private D-Bus fixtures exercised
  logind active/locked/absent states and fixed browser activation. Xvfb covered
  shortcut conflict and Stop, XKB group changes, drag press/release and Unicode
  clipboard transfer, including refusal with an occupied selection. A GTK entry
  received `Riga-日本` after terminal review on an empty clipboard. This is
  neither a test of arbitrary clipboard managers nor a claim of X11 privacy.
- **2026-12-20 — Assist CLI and local planner fixtures.** `cmp` matched the
  multilingual data to `../opensky/app/phrases.json`. Under GTK, AT-SPI and a
  PTY, three mock protocols each handled a reviewed visual turn, 444 offline
  previews with no further POST, a text turn and a second client approved by
  the original owner. Stop prevented delivery of the next request. The checks
  used `--provider lab --model mock`, not an actual provider account.
- **2026-12-20 — Recording and packaging.** A private Xvfb form and compiled
  CLI exercised cancellation with no leftover partial, mode-0600 WebM output,
  listing and reviewed deletion. FFprobe counted frames and checked the duration;
  a separate FFmpeg decode verified pixel values. The opt-in Linux debug archive
  contained a byte-identical executable, notices, completion and a CycloneDX
  inventory. Diagnostics ran from the extracted binary. Nothing was published.
  Independent strict CycloneDX 1.5 validation with `cyclonedx-python-lib==11.14.0`
  accepted the extracted 768-component inventory and rejected an invalid type.

- 2026-12-20: `just check-assist` passed (107 unit tests). A loopback mock
  verified that only automatic proposals require `expect_new` and that a missing
  name fails. Synthetic accessibility snapshots covered disabled, duplicate
  and newly present names. All eight compiled CLI tests and the disposable form
  passed in isolated Xvfb. The form did not exercise automatic planning.
- 2026-12-20: Assist profile pause and resume. The Linux CLI test held a workflow
  contender out during a microphone review on a PTY, froze the review owner with
  SIGSTOP and paused from another process. Resume failed while the owner held the
  lease. After SIGCONT the review failed, another request stayed blocked, and a fresh save succeeded
  after explicit resume. The lifecycle test checked session rotation across pauses.

- **Assist CLI, 2026-12-20.** `just check-assist` starts a private 1024×768 Xvfb
  for the screen regression. The compiled CLI preserved
  display text, exposed matching JSON bounds and supplied local Bash completions.
  Two requests on one open pipe allowed another client between requests. SIGINT
  returned `interrupted` and exit 130 without waiting for stdin to close.
  Separately, in an isolated GTK session with a PTY and loopback mock, holding
  review for two seconds blocked another `displays` but not `--complete`.
  `ask` and `follow text` used different challenges. The second request retained
  the first question and answer but not the image. Remote Stop at the third
  challenge prevented a third POST and released the lease.

- **Desktop Assist, 2026-12-20.** The offline catalogue is pinned in
  `src/assist/fixtures/opensky-shortcuts.txt`. Unit tests compare every phrase
  and its negation for three platform contexts. The dry-run listener received
  no planner connections while processing the catalogue, a saved workflow and
  a rejected `ask`. This checks that endpoint, not arbitrary network egress.
  The production replay loop with scripted observations and effects stops at
  step two on failed expectation, changed focus, cancellation, expired budget
  or display disconnect; no retry or third effect occurs. The Xvfb test checks all Linux
  chord plans, sends a multi-modifier chord, checks release and refuses held
  input. This is not three native OS runs or delivery of every chord.
  `tests/assist.rs` suspends a reviewing CLI process, requests Stop from another
  process and resumes it. It also verifies redaction of bound workflow previews.
  The recording suite exercises abrupt exit, recovery and slow capture.
  The private Sway bar/CLI exclusion run and XWayland rejection passed again.
  A private PulseAudio monitor returned 80,000 samples and Kokoro/Moonshine
  tests ran with installed weights. `just check` passed; `just check-assist`
  passed 104 Assist unit and five CLI tests. Both ignored Assist cases passed
  separately, as did the two local voice diagnostics and legacy X11 control.
  The older wake-word test was run separately with `MAGE_VOICE_TEST`.
  The separate pasted-image GUI test missed
  its tool boundary under software rendering; after extending the wait before
  release, both ignored GUI cases passed. That wait is not deterministic
  synchronization. The unrelated Studio export test passed with `fmd.glb`;
  an uncompressed hammer file failed its Draco extension assertion.

- **2026-12-20, OpenSky fixture comparison:** at upstream
  `762d6e5af7a11ce9d7a58a555a32f6c4adbf35c6`, enumerated literal `keys` and
  `navigation` entries in `app/shortcuts.js`. Compared `app/commands.local`
  with `assist --json --dry-run` on Linux. All 40 press actions and chords
  matched. An isolated loopback planner listener accepted no connections
  across these and five rejected requests (`type `, `press ctrl`, `scroll
  down -1`, absent workflow preview and a text follow-up without a task).
  This does not cover generated phrases, layouts, execution or a prior turn.

- **2026-12-20, Assist review and refusal:** `just check-assist` ran 87 unit
  tests, four CLI cases and the opt-in X11 case. This includes incompatible
  duplex formats before upload, text-only planner requests without image or
  tools, redacted partial results, literal spaces and single-action dry run.
  On a private Xvfb GPUI window, held `listen 1` at review without approving
  audio. CLI `--json help` failed during review and succeeded after Escape.
  Repeated the Sway guard check. An isolated XWayland advertised both XTEST
  and XWAYLAND; with session indicators unset, `assist displays` still refused.
- **2026-12-20, tests outside the default run:** reran offline Kokoro,
  Moonshine and the opt-in virtual monitor check (3 passed, 80,000 samples,
  RMS 0.027816853), and ran the pronunciation diagnostic and five sample
  voices. The legacy X11 screenshot/type check passed in Xvfb with xterm.
  Both ignored GPUI input e2es passed together on retry; the pasted-image
  case first failed a tool-result ordering assertion. No reliability fix is
  claimed. The separate mesh test passed on `tests/data/gem.glb`, not proof
  of a Studio export: a local hammer file required unsupported
  `KHR_mesh_quantization`. The separate Whisper run above used its own
  `said.wav` and `ggml-tiny.en.bin` fixtures. Moonshine does not cover it.

- **2026-12-20, directory picker on Linux.** In an isolated Xvfb window, used
  `/cd` to visit another folder, clicked the previous folder to switch back,
  and verified **Add directory…** was last and survived a search with no matches.

- **2026-12-20, Sway 1.12.** Ran a private headless Pixman compositor with
  XWayland disabled and a native GTK demo. `portal guard` reported stable focus;
  `click foo` refused input even then. During separate one-second samples,
  `swaymsg 'workspace 2;workspace 1'` triggered the desktop-event refusal and
  `swaymsg 'seat seat0 cursor move 10 10'` triggered the activity refusal.
  Motion was synthetic, not a hardware test. No portal permission was requested.
- **2026-12-20, trained audio.** With networking isolated, Kokoro rendered 3.5 s
  and Assist captured 80,000 samples at 16 kHz (RMS 0.027816853) via a private
  PulseAudio null sink and monitor. The ignored test
  `offline_narration_reaches_virtual_microphone` requires both defaults isolated,
  `MAGE_TEST_VIRTUAL_AUDIO=1` and features `assist-audio,assist-ocr,local-voice`.
  Cold startup timed out; a silent `pacat --latency-msec=30` keepalive and
  `PULSE_LATENCY_MSEC=40` worked. Separately, Moonshine Base decoded Kokoro's
  “please run the tests and fix the build.” exactly. Neither uses RTen.
- **2026-12-20, binding checks only.** Rust 1.99.1 `cargo check --frozen --tests`
  passed for isolated Windows GNU sources with a stub permit and for Apple
  bindings with macOS cfg on an iOS target and stub action/control/permit types.
  Neither linked or ran on its target OS.

- **2026-12-20, Linux Assist planning.** In a network namespace with only loopback,
  `auto type hello` on Xvfb sent a screenshot to a mock, typed `hello` into a GTK
  entry via XTEST, then sent a fresh screenshot and returned the mock answer.
  Three terminal challenges were required. The mock asserted one image in each
  of two requests. No live service, user desktop or real model was involved.

- **2026-12-20 — Assist handoff.** In an isolated Xvfb session with AT-SPI, used
  GPUI to review `target type hello`, approved once with Ctrl-Shift-Y and returned
  to a disposable fullscreen GTK entry. Verified `hello` in the entry's change
  signal and the completed GPUI status. Separately verified the CLI's two-second
  GIF countdown and workflow dry-run redaction.

- **2026-12-19 — Assist, Linux X11.** Used an isolated network namespace, session
  bus, Xvfb and disposable GTK entry. The CLI listed the display and AT-SPI entry,
  required the TTY challenge, and the form emitted changes through `hello`. In a
  separate Xvfb GPUI window, checked Ctrl-X J, typing and submitting `help`,
  Escape, reopen and toggle using screenshots and OCR. This is not a physical
  takeover, hardware audio, real OCR model or live provider test.

- [x] **2026-12-19, Linux (Xvfb).** Opened two terminal tabs with
  **ctrl-shift-t**, ran different commands, switched shells and closed a tab.
  Docking to either side hid the sidebar. Hiding the terminal restored it.
  A mock ChatGPT response with 27% used in a seven-day window showed
  **ChatGPT weekly: 73% left**.

- **Inline patch paths (2026-12-19).** In the Linux GPUI window under Xvfb, the mock
  provider added `src/one.rs` and `tests/two.rs` in one patch. Each path appeared
  in bold above its own hunk.

- 2026-12-19: In a Linux Xvfb window, switched from a blank tab to a conversation
  in another folder. The directory and “change…” control updated just left of
  `tab agents` below the prompt, with no duplicate in the sidebar.

- 2026-12-19: In a Linux Xvfb window with the mock provider, opened four tabs
  across two folders using `/cd`, including three blank tabs. Sent the window
  manager close event and relaunched from the original folder. The workspace
  labels, order, conversation and selected blank tab matched. Switching tabs
  changed the working directory, and the strip scrolled to the active tab at 15 tabs.

- 2026-12-19 **Grouped tools and usage notices on Linux.** In a GPUI window
  under Xvfb, opened three grouped commands, dragged the scrollbar through 75
  lines of output and watched the running and queued commands finish. Back
  and Escape returned to the conversation. Reopened a mock session with the
  five reported notices between calls. They stayed hidden, the hard budget
  error remained visible and the sidebar link opened the usage report.

- 2026-12-19 **Shell commands in a batch on Linux.** In a GPUI window under
  Xvfb, the mock requested three commands together. While the second waited
  for a file, the first showed its output, the second had the only tool
  spinner and the status timer, and the third showed Queued. Creating the
  file let all three results appear in order.

- 2026-12-19 **Tripo reference selection on Linux.** Pasted a PNG during
  a blocked tool in a GPUI window under Xvfb. The next mock request included
  the image once and instructions to upload `attachment:1`. Started a new
  CLI process with a saved test conversation and verified “Use Tripo on my
  last attached image” selected the image for the mock request.

- 2026-12-19 **Mid-turn images on Linux.** In two isolated GPUI windows under
  Xvfb with the mock provider, verified that Enter delivered plain messages
  and a clipboard PNG with its caption and a second correction on the first
  request after a blocked tool finished. The image appeared once in history.

- 2026-12-19 **Tripo hammer preview on Linux.** Loaded a real textured meshopt
  export in the renderer and in a MAGE window under Xvfb. Verified the hammer
  appeared inline from the original GLB. Checked Studio tool discovery and
  upload grant headers. Selected Local in the desktop picker and confirmed
  the mock image appeared inline without a key. The mock also checked provider
  overrides, task resumption and refusal of a text-to-model fallback.

- 2026-12-18 **Inline MCP assets on Linux.** Ran the MAGE window under Xvfb with
  software Vulkan and the local server in `tests/data/media_mcp.py`. Checked both
  studio choices in `/mcp`, the PNG and textured GLB side by side, and a change in
  the projected model after dragging and scrolling. The headless test checks that
  the files save correctly and their base64 data stays out of the model prompt.
- 2026-12-18 **Research turns over the default warning threshold on Linux.**
  Used the MAGE window under Xvfb with software Vulkan and a mock ChatGPT
  endpoint. Loaded webfetch and fetched three loopback pages. The final request
  included all three 56,622-byte results and the turn completed. The headless
  test now checks that the advisory is absent and explicit budgets still block requests.

- 2026-12-18 **Local provider usage in the Linux window.** Ran MAGE with Xvfb
  and software Vulkan against a loopback Chat Completions server. After one
  list call, `/usage` showed both requests, session and daily totals, and an
  unchanged prefix. Opening the report sent no further request.

- 2026-12-18 **ChatGPT diagnostics and local questions on Linux.** Used Xvfb,
  software Vulkan and loopback providers in a GPUI window. A two-call turn showed
  an unchanged prefix, cache reads and shared budget totals in `/usage`. A
  `/local` question went to the mock helper once with no tools or ChatGPT request.
- 2026-12-18 **Concurrent ChatGPT reservations on Linux.** Started four headless
  processes sharing one data directory and a 5,800-token daily allowance. A delayed
  mock received exactly one request. The other three stopped while 3,819 tokens
  were reserved. The completed request settled at 2,864 uncached tokens.

- 2026-12-18 **Local usage report on Linux.** Opened the GPUI window under Xvfb
  with software Vulkan, sent a message to the local mock and opened `/usage`.
  The session total matched the two rows of request counts above the project report.

- 2026-12-18: **Automatic voice dictation** (Linux Xvfb, private PulseAudio
  monitor as the default ALSA input, local Moonshine Base). Played the same
  synthesized sentence at normal volume and attenuated by 40 dB. Without a
  second click the old build reported no speech for the quiet sample; the new
  build transcribed both into the prompt. Physical microphones remain unchecked.
- 2026-12-18: **Startup and larger repositories** (Linux debug CLI, before/after
  `a535eaa` plus the performance changes). With a local scripted endpoint, median
  launch to first POST fell from 150 to 103 ms for a fresh profile and 35 to 34 ms
  for an existing one (16 launches per build and profile type). The earlier
  14.86-second stall didn't recur; its cause is unknown. In a generated Git project
  with 5,000 Python files and 50,000 definitions, 16 file-scoped symbol calls went
  from 4.49 to 0.22 s; adding ten global lookups went from 5.87 to 1.81 s (four
  runs per build). For the live `nova-code` comparison, reset four booking modules
  before each run. Ask for outlines, definitions, a caller search, fixes to ID
  normalization, discounts, item pricing and grouped totals, tests and diff review.
  Both builds passed public and hidden checks in all four pairs. Median wall time
  went from 15.72 to 12.19 s, and time outside provider requests from 5.37 to 2.27 s.
  Mean wall time increased from 15.70 to 18.06 s, including one 37.31 s run with
  34.71 s in provider requests.
- 2026-12-18 **Sandbox recovery on Linux.** Ran the binary against the mock provider.
  Reading the warning in YOLO mode and printing a permission error on standard output
  both allowed another call. A denied write outside the project led to one reply
  without tools even when the shell returned success.

- 2026-12-18: **Shorter Qwen4 tool help and prompt** on live `nova-code`. Compared
  the pre-change and updated debug binaries with the same four Python fixes twice,
  reversing order after one warm-up pair. Both passed 8/8. The first request fell
  from 7,604 to 4,099 tokens with all 34 tools. Across the eight runs input fell
  from 334,519 to 178,267 tokens, uncached input from 4,343 to 3,291 and output
  from 4,276 to 2,639. Median wall time fell from 4.57 to 4.37 seconds; mean rose
  from 5.58 to 6.30 seconds, including one 14.86-second startup before the first
  request. Compared argument schemas and skill previews separately with the mock.
- 2026-12-18: **Live `nova-code` vs OpenCode 2.2.1.** After one warm-up pair, ran
  four Python fixes twice per CLI with fresh profiles, reversing order on the
  second pass. Both passed all eight public and hidden checks. At high effort,
  temperature 1, top_p 0.95 and top_k 20, mean CLI time was 4.13 s for MAGE and
  5.12 s for standalone OpenCode. Server-reported cached / total prompt tokens:
  308,672 / 315,845 (97.73%) and 228,928 / 234,026 (97.82%). Tool follow-ups alone
  hit 98.78% and 98.48%. The server accepted replayed reasoning. These are warm
  prefix results, not a cold-cache or pre-tuning comparison.
- 2026-12-18: **Live `nova-code` rerun after input savings.** Built the working
  tree at `68faf37` and reran the same prompts, provider settings, and checks
  against OpenCode 2.2.1 with fresh profiles. There were eight measured runs per
  CLI after one warm-up pair, with order balanced across runs but not identical
  to the original. MAGE sent 109,686 input tokens (4,918 uncached) in 43 requests
  and averaged 3.73 s; OpenCode sent 225,165 (3,789 uncached) in 37 requests and
  averaged 5.03 s. MAGE's initial request fell from 7,604 to 2,262 tokens.
  The original scorer gave MAGE 7/8 and OpenCode 8/8: renaming a private helper
  in the rejected MAGE solution was enough to pass all behavioral checks.
  These short, warm runs do not measure long sessions or cache-write costs.
- 2026-12-18: **Queued input** (Linux Xvfb and the scripted provider). Queued
  three messages during a foreground shell command, clicked the red × on the
  middle one and switched tabs. The next model request contained the tool result
  followed by the two remaining messages in order. The next tool call kept the
  same history without duplicating the messages.
- 2026-12-18: **Nova-code** (Linux Xvfb and local mock). The prompt showed high,
  none and low as effort cycled. Captured requests confirmed the thinking and
  non-thinking sampling settings, and the two-tool e2e test checked the stable
  request prefix and reasoning replay.
- 2026-12-18: **Chat controls** (Linux X11, Xvfb, isolated profile and mock provider).
  Scrolling Settings and the model picker changed the dialog without moving the chat.
  Ctrl-Left then Ctrl-Shift-Right selected a word for replacement; Ctrl-A selected
  the whole prompt. Two different model and effort pairs survived switching tabs and
  restarting with `reopen_tabs`. Hid and reopened the sidebar, hid it with the terminal
  open and checked the narrow layout. A six-line `nix-shell` command appeared above
  the separate `Bash(nix-shell *)` rule and could be denied.
- 2026-12-09: **Spreading agents across servers** (two 1Cat-vLLM nodes serving Qwen4-35B
  under two names each, a test profile): Settings → Agent showed the switch, Automatic
  and Chosen, and each node with its names ticked; unticking a name chose by hand and
  saved the rest as `members`; Automatic removed `members` and ticked every name again.
  A headless run started four explore agents at once that asked for node A, with the
  conversation on node B: three ran on A and one on B, as the rule says (the
  conversation counts as one), and all four answered. Rows of long choices (skill and
  memory review, goal turns, mode) sat under their text instead of squeezing it.
- 2026-12-07: **Docking the terminal** (X11 on a hidden Xvfb display, a test profile,
  scripted clicks): the ⋯ menu opened under its button with the side ticked; Left and
  Right put the pane beside the conversation at full height, with the conversation
  clipped to its column; Top put it under the title bar; the side came back after a
  restart; dragging the top pane's lower edge down made it taller and saved the height.
- 2026-12-06: **New scenes and deleting them** (X11, a test profile, scripted clicks):
  Shuffle under New scene showed a scene made by chance with its picture in the row,
  and Shuffle, Keep and Discard under it; Shuffle again gave another; Keep wrote
  `hollow-spire.toml`, listed it under Scene and selected it; Delete this scene then
  moved the file to `scenes/deleted/` and went back to the tower. Discard and the
  prompt commands (`try`, `keep <name>`, `discard`, `delete <name>`) were not tried in
  the window.
- 2026-12-06: **Fluid motion on a busy card** (X11, the first of eight NVIDIA cards at
  87% from other work): fluid drew about 5 frames a second against smooth's 1.2,
  because each frame waited behind the other work, and used about 35% of a core.
  Rendered on the processor instead (llvmpipe), fluid reached 12 frames a second at
  nearly four cores.
- 2026-12-05: **The visualizer moving freely** (X11, NVIDIA, a test profile): with
  Animation set to Free every part of the tower scene moves, and the strip shows all six
  readings (cpu, ram, gpu, nvme, ssd, net) without the coloured dots; the Animation row
  in Settings → Visualizer shows both choices with Free marked. The commands
  (`/visualizer free`, `/visualizer readings`, and an assignment switching back) were
  not typed in the window; unit tests cover the free motion's range and that it shows
  every part.
- 2026-12-05: **The icon on a GTK desktop** (Cinnamon on X11): with `mage.png` in
  `~/.local/share/icons/hicolor` but the folder's time older than the session, the
  taskbar showed a blank for MAGE's window; touching the folder made the running panel
  show the icon within seconds, with no restart. That the build does the touching
  itself is covered by `desktop::tests::a_new_icon_touches_the_theme_folder_so_desktops_notice`;
  it was not tried from a fresh login with no icon installed, nor on GNOME, MATE or Xfce.
- 2026-12-04: **The visualizer** in a real window (Linux, X11, eight NVIDIA cards, NVMe
  and SATA drives): ctrl-x g shows and hides it; the memory, clock and GPU readings
  match `free`, the kernel's files and `nvidia-smi`; the aurora grew with a card at
  97%, the wisps with a drive at 100 MB/s;
  clicking the scene opens Settings → Visualizer, and choosing GPU for the orb changed
  the scene and was remembered; the dark and light themes and a user theme each
  recoloured every part. The sampler's thread took about 0.5% of one core.
- 2026-12-04: **The caret blinking on a timer**: an idle window with the prompt focused
  went from about 27% of one core to about 2% on the same machine (a server whose
  screen is drawn by one card and shown by another, so each frame costs about 5 ms).
  With the visualizer on, the same window used about 3% at Motion still, 5% at calm
  and 11% at smooth.
- 2026-12-04: **Visualizer scenes** in the same window: Generate in Settings →
  Visualizer wrote `moonlit-henge.toml`, switched to it and listed it; hand-written
  spire and tree scenes drew as written, in the theme's colours; a scene file with a
  mistake drew the built-in tower instead.
- 2026-12-04: **Terminal pane resizing, selecting, copy and paste** (Linux, KDE on
  Wayland): the user dragged the divider, resized with ctrl-up/down and
  ctrl-shift-up/down, selected text with the mouse, and copied and pasted in and out of
  the pane in a debug build; all worked. Key handling, paste bytes and the height
  limits also have unit tests.

- 2026-11-28: **GLM on Z.ai** (`glm-5.4`): `clear_thinking: false`, `tool_stream`,
  temperature 1.0 and `reasoning_effort` together; `thinking: disabled` on GLM 5.2,
  5.3 and 5.4.
- 2026-11-28: **Learning review on GLM**: wrote a release skill and two memories from a
  real session; a later session loaded the skill and the review patched it.
- 2026-11-28: **`search_sessions` on real sessions** (GLM): found an earlier bug fix
  and a stated preference.
- 2026-11-28: **Prompt box grows with wrapped text** in an open session, capped at
  three rows with the scroll bar (screenshots in the isolated display).
- 2026-11-28: **Session title from the model** (GLM): "Rename most_common to mode".
- 2026-11-28: **`mage run --goal`** (GLM as worker and judge): one turn, judged met
  with the test run as evidence.
- 2026-11-28: **`/review`** of uncommitted changes (GLM): read-only tools only, findings
  with `path:line`, most serious first.
- 2026-12-01: **Resizing, and select/copy/paste** (X11, Xvfb 1024x768 with the Muffin
  window manager, scripted mouse and keys against a local mock provider): the window
  shrinks to 560x400 and grows again with the prompt still on screen; drag, double and
  triple click, wrapped lines, several messages and tool output copy as expected;
  ctrl-v, ctrl-shift-v, shift-insert and middle click paste.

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

## Desktop Assist

Use `nix-shell --run 'just check-assist'` and [the port ledger](docs/assist.md).
Use disposable accounts, test documents and fake credentials for input and review.

- [ ] Test a physical multi-monitor X11 session: change layout during review, move
  the pointer, switch focus mid-batch and unplug a monitor. Check that no further
  input reaches either window. Try rotated displays and non-US layouts.
- [ ] On Wayland, call `observe`, decline the selector, then choose a test image.
  Confirm the crop is correct and that XWayland input cannot be triggered.
- [ ] Run real pinned OCR models and test microphone capture and playback against
  loopback services. Stop during capture, transport and playback; verify no draft
  is sent to the planner. Check the compatible endpoint against a live opt-in model.
- [ ] Test clipboard expiry, activation of installed apps, recording stop/disk full,
  setup, review timeouts and close/reopen in a real desktop session. Native Windows
  and macOS control and realtime speech are not implemented; do not advertise them.

## Token efficiency

In the dev shell, run `cargo test --features yolo --test e2e chatgpt_input_efficiency -- --nocapture`.
The local mock reports request and tool bytes, and approximates tokens as bytes
divided by four. The test bounds a simple request and a three-read batch, verifies
on-demand tools, checks session and daily limits across processes, and exercises
a loopback learning review. Keep the scripted tasks fixed when comparing versions.

## Providers (needs an account or key)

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
- [ ] **ChatGPT input limits on a live account.** Resume a long session and confirm
  the local excerpts retain enough context for a follow-up. With default settings,
  check that a large web research turn continues after a warning and compare
  the estimate with the actual cache reads in `/usage`. Set a small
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
  test also checks the warning and that explicit budgets still block requests.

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

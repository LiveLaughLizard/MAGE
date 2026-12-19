# Changelog

Each release's notes. The release workflow publishes the section for a tag as that
release's description, so write it before tagging.

## Unreleased

### Meshy and Tripo Studio

- Connect either service through `/mcp` and ask the Build agent for an image or
  3D asset. The desktop transcript displays images and interactive GLB previews.
  Drag to rotate, scroll to zoom, or open the original file. See
  [setup and examples](docs/extending.md#meshy-and-tripo-studio).

## v0.5.0

### Input usage and budgets

- **Open `/usage`** to see recent requests, cache reads and how much input each
  provider has used or reserved. MAGE also shows when tool definitions,
  instructions or earlier messages changed between requests.
- **Hosted providers warn by default and let you keep working.** The thresholds
  are 50,000 input tokens per turn, 250,000 per session and 500,000 per UTC day.
  Only explicit positive budgets stop a request. Local models have no default
  limits. See [provider input limits](docs/sessions.md#provider-input-limits).
- MAGE loads specialized tools on demand, batches independent lookups and
  shortens repeated tool output. Long conversations carry forward recent
  excerpts and the full new request. The original transcript stays available.
- Automatic titles and background learning now default to off for turns MAGE
  runs itself. Enable them separately or configure a local helper. Use
  `/local <question>` for a single answer from that helper without switching
  the session’s model.

### Steering a running turn

- Each session remembers its model. Press Enter during a turn to send a note
  with the next tool results. For an urgent correction, use Ctrl-Enter
  (Cmd-Enter on macOS) or `/btw`.
- ChatGPT requests reuse the session’s cache key across turns. Qwen4 35B gets
  shorter instructions and keeps its reasoning across tool calls.

### Agents spread across your servers

- **Spread agents across servers** in Settings → Agent: with the same model on two or
  more servers (two vLLM nodes, say), each new agent starts on the one with the least
  work and stays there, keeping its cache. Your own conversation counts as one. The
  servers are found by themselves, or ticked by hand under **Servers in the pool
  (advanced)**. `[pool]` in the config. See
  [spreading agents](docs/memory-and-skills.md#spreading-agents-across-servers).
- Settings: rows of long choices (skill and memory review, goal turns, mode) go under
  their text instead of squeezing it into a thin column.

### Builds without the voice or the visualizer

- Two new Cargo features, both on by default: `voice` (talking to MAGE, reading answers
  aloud, Settings → Voice) and `visualizer` (the scenery under the title bar). Leave
  either off a build and its code, settings, commands and keys aren't in it.
  `local-voice` now includes `voice`. See [build types](docs/install.md#build-types).

### The terminal docks to any side

- The terminal pane's **⋯** button (top right) moves it to the top, bottom, left or
  right of the window. Left or right it stands beside the conversation, full height,
  and resizes by its width. MAGE remembers the side and both sizes. See
  [the window](docs/window.md#terminal-pane).

### Fluid motion, and easier scenes

- **Motion: fluid** in Settings → Visualizer moves the scene with every picture the
  screen shows, sixty times a second on most, so there are no steps in it. It is the
  most work, and slows down like the others when the graphics card is busy.
- **Trying scenes**: Shuffle under New scene shows a scene made by chance with a
  picture of it in Settings, without keeping it. Shuffle again for another, Keep it, or
  Discard it. `/visualizer try`, `/visualizer keep [name]` and `/visualizer discard`
  from the prompt.
- **Deleting scenes**: Delete this scene, shown while one of yours is in use, or
  `/visualizer delete [name]`. The file moves to `scenes/deleted/`, so it can be
  brought back.

### The visualizer can move freely

- **Settings → Visualizer → Animation**: *System resources* has each part of the scene
  follow its reading, as before; *Free* lets every part drift on its own whatever the
  computer is doing, and shows all the readings above the scene as plain figures.
  `/visualizer free` and `/visualizer readings` switch from the prompt.

### The icon in the taskbar and menu

- **MAGE's icon shows up without logging out first.** On desktops built on GTK
  (Cinnamon, GNOME, MATE, Xfce) the taskbar and the menu showed a blank for MAGE until
  the next login: the icon was installed, but the desktop only looks at an icon theme
  again when the time on the theme's folder changes. MAGE now sets it when it installs
  the icon, and once for an icon an earlier version installed.

### Use your ChatGPT plan

- **Continue with ChatGPT** in Settings → Providers (or `mage providers login chatgpt`)
  signs in with OpenAI's official Sign in with ChatGPT, and the `chatgpt/` models then
  use your ChatGPT plan instead of an API key. Usage-limit errors link to ChatGPT's usage
  settings; Disconnect (or `mage providers logout chatgpt`) signs out. See
  [Providers](docs/providers.md).

### Talk to MAGE, and hear it answer, built in

- MAGE detects quiet speech and boosts it before local transcription.
- **Moonshine hears you**, on this computer with nothing to install: `ctrl-x v` and the
  hands-free assistant (`/voice on`, "hey MAGE") work out of the box. MAGE records the
  microphone itself (no ffmpeg), notices when you pause, and runs Moonshine (MIT) in the
  same ONNX Runtime; its small model listens for the wake word. whisper.cpp and OpenAI
  stay as choices under Settings → Voice → Heard by.
- **A voice visualizer**: a glowing ring that moves with the sound pops out in the
  bottom-right while MAGE listens or speaks, and expands to fill the window.
- **Kokoro reads answers aloud**, made on this computer with nothing to install: 28
  American and British English voices, picked under Settings → Voice (picking one plays
  a sample). The model (92 MB) and an English pronunciation dictionary download once,
  from pinned versions checked against their checksums. MAGE runs the model in ONNX
  Runtime, turns text into its sounds with its own phonemizer, and plays the sound
  itself; espeak-ng, ffplay and Python aren't needed. It's the default speaker where it's
  built in (every release). See [the window](docs/window.md#voice).
- **The voice models ship alongside MAGE where it can't download them:** the air-gapped archives
  and AppImages and the Nix package include them, and every release has
  `mage-voices-<version>.tar.gz` to unpack beside `mage` or into `~/.local`. MAGE looks
  there before downloading.

### A profile of you

- **MAGE keeps a short profile of you** (`~/.config/mage/USER.md`): your role,
  preferences and how you like to work, sent to every session in every project. The
  model keeps it with the new `user_profile` tool, in a turn or in the background review,
  only from what you actually said, and keeps it under about 300 words. It's sent once
  per version, not with every message. See it under About you in the Memory panel, where
  you can remove a fact or open the file. Global memories move into it once. See
  [Memory and skills](docs/memory-and-skills.md).

### Your Google AI, X and Meta plans, through their coding CLIs

- **`antigravity`, `grok-build` and `muse` providers** run your own signed-in
  Antigravity CLI, Grok Build or Muse Code for each turn, the way `claude-code` runs
  Claude Code: their steps show in MAGE, their permission requests get MAGE's approval
  card, and sessions resume. Antigravity and Grok Build are spoken to over ACP, Muse Code
  over its session protocol. Muse Code's Contributor mode (Meta training on your code)
  is off unless you set `muse_contributor_mode = true`. See
  [Providers](docs/providers.md).

### Your Claude plan, through Claude Code

- **The `claude-code` provider** (`-m claude-code/opus`, `sonnet` or `haiku`) runs your
  own signed-in Claude Code for each turn, so the usage comes out of your Claude plan.
  Its tool calls show in MAGE like any other, and when it needs permission MAGE's rules
  and approval card answer. Each session resumes its Claude Code session, so only your
  new message is sent. See [Providers](docs/providers.md).

### The visualizer on a busy graphics card

- **It no longer makes the window stutter when the graphics card is busy.** With the
  card MAGE draws on flat out on other work (training, a benchmark, a game), each frame
  of the scene waited its turn there and typing lagged behind it. The scene now times
  its own frames and keeps them far enough apart to take no more than a twentieth of
  the window's time, slowing to as little as a frame every five seconds.

### Windows

- **No more console window beside MAGE.** It's a windowed program now, and the commands,
  git and other programs it starts don't open console windows either. Run from a
  terminal, `mage run` and the other commands still print there, but cmd and PowerShell
  don't wait for them; use `start /wait mage ...` in cmd, or
  `mage ... | Out-Default` in PowerShell, to wait.

## v0.4.0

### Updates from the title bar

- **MAGE checks for a newer release when it opens** and, if there is one, shows an
  **Update available** button with a download arrow beside the window buttons. Nothing
  is downloaded until you click it. A Linux binary or AppImage then updates itself
  (signature and checksum checked, as with `mage update`) and offers **Restart to
  update**. Nix, macOS, Windows and development builds open the release page instead.
- The check is on by default. Turn it off in Settings → Appearance or with
  `update_check = false`. Air-gapped builds never check.
- `mage update` no longer overwrites a development build in `target/`.

### The terminal pane

- **Resize it:** drag the divider at its top, or press `ctrl-up`/`ctrl-down` (one
  line) and `ctrl-shift-up`/`ctrl-shift-down` (eight lines).
- **Select, copy and paste:** drag to select, then copy, and paste into it.

### Permissions and background commands

- **YOLO mode runs commands outside the sandbox** (unless the build or your
  organisation requires the sandbox), so writes outside the project no longer stop to
  ask.
- **Switching permission mode applies at once,** to the running turn and its
  subagents. An approval that's waiting is let through when you switch to YOLO.
- **Long commands in an approval** show their first four lines; a click shows the rest
  in a scrolling box.
- **Background commands in the sidebar** show only their id and a coloured state
  (running, done, failed); a click opens the whole command and its output.
- **After the sandbox stops a write** outside the project, the turn ends and the model
  tells you the command to run yourself. `!command` from the prompt is your own command
  and runs outside the sandbox.
- A command still running at its timeout moves to the background instead of being
  killed, and a command ending in `&` starts as a background command.

### Working in the window

- **Change the project folder** with "change…" beside the location.
- **A queued message** has a larger, red button to remove it.
- **Ctrl-enter** while the model writes interrupts the reply and asks again with your
  note. On an empty prompt it sends queued messages to the running turn.
- **Compacting** shows "Compacting the conversation…" with its time, whether started by
  `/compact` or by a full context, and esc twice cancels `/compact`. Compaction also
  starts when a reply would have too little room left.
- **Goal turn limit** is a setting (Settings → Agent, `goal_max_turns`, default 10).
- **The model you picked last** is used for new tabs and the next start.
- **Kanban boards from a shared server:** Settings → Appearance → Kanban boards switches
  between this computer's boards and a `mage kanban serve` server, so several MAGE
  instances share one board.

### Notes for small local models

- **`[notes]`** in the config points MAGE at a folder of markdown notes. The
  `search_notes` tool searches them by keywords and, with `embed_url`, embeddings, and
  falls back to keywords when the embeddings server doesn't answer. `run_python` does
  arithmetic with a plan written first. `assistant = true` swaps the coding prompt for
  a short one for answering from notes.
- Local servers get a 64k reply cap by default.

### Fixes

- **The window no longer closes when a command's output pipe closes** (it exited with
  SIGPIPE while working on some projects).
- **Opening is fast again** after an interrupted turn: repairing it happens in the
  background, and undo snapshots leave out build output such as `target/` and
  `node_modules/`.
- **Recovery doesn't touch a turn another MAGE window is still running.**
- **The desktop entry** is no longer pointed at a development build, which can't start
  outside the dev shell, and the Nix package builds again.

### Project

- The README is a short overview, with the details on pages under `docs/`.
- A Code of Conduct (based on the Contributor Covenant 3.0, and welcoming AI-written
  contributions), a security policy and a contributing guide.

### A quieter window

- The prompt's blinking caret no longer redraws the whole window on every frame of the
  screen: it blinks on a timer, a few redraws a second. An idle window with the prompt
  focused used a quarter of a processor core on one machine before this.

### The visualizer

- **Scenery that moves with the computer** (`ctrl-x g`, `/visualizer`, or Settings →
  Visualizer): a strip under the title bar with a mage's tower at night. The orb
  follows the CPU, the cauldron memory, the aurora the GPU, the stream NVMe drives,
  the wisps other drives and the comets the network, with each reading shown above.
- **You choose what moves what:** Settings → Visualizer has a row per part of the
  scene (any reading, or off), and `/visualizer orb=gpu comets=off` sets them from the
  prompt.
- **More scenes:** Generate in Settings → Visualizer (or `/visualizer new`) makes a new
  scene by chance (a tower, spire, standing stones or great tree; a moon or none;
  different hills, stars and colours) and lists it under Scene to switch to. Each is a
  small file in `~/.config/mage/scenes/` to edit, share or delete.
- **It wears your theme:** every colour comes from the theme in use, your own themes
  included.
- **It stays cheap:** one reading a second, and the scene moves four to eight times a
  second (Motion in its settings: still, calm or smooth; at most twice while the window
  isn't in front, never while hidden). Linux only for now.

### Safer file snapshots

- The home folder, folders above it and private folders are no longer snapshotted, and
  files that look like secrets are never copied into a snapshot.
- Interrupting a turn now stops a snapshot in progress, including the one taken after
  the reply. Snapshots give up after two minutes or at more than 2 GB of new files.

### crack is now MAGE (Matrix AGEnt)

- **New name, new logo.** The binary is `mage`, the app is MAGE, and the icons are the
  new M. Full-size originals of the logo are kept in `assets/brand/`.
- **Folders:** `~/.config/mage`, `~/.local/share/mage` (the database is `mage.db`),
  `~/.local/state/mage` for logs, and `.mage/` in projects. MAGE doesn't read the old
  `crack` folders: copy them over to keep your settings, keys, sessions and memories
  (`cp -a ~/.config/crack ~/.config/mage`, and the same for the data folder, renaming
  `crack.db*` to `mage.db*`).
- **Environment variables** are `MAGE_*` (`MAGE_BASE_URL`, `MAGE_CONFIG_DIR`,
  `MAGE_API_KEY`, …); the `CRACK_*` names are no longer read.
- **Voice:** the wake word is "hey mage".
- Earlier entries below say MAGE where they were written for crack.

### Selecting and copying text, and smaller windows

- **Select and copy from the conversation.** Drag over messages, code blocks and tool
  output, including across several of them; double-click takes a word, triple-click a
  paragraph, and shift-click extends the selection. `ctrl-c` copies the selection (with
  nothing selected it still clears the prompt) and `ctrl-shift-c` always copies. On Linux,
  selecting also fills the middle-click selection.
- **Paste:** `ctrl-v`, `ctrl-shift-v` and `shift-insert` paste into the prompt, and a
  middle click in the prompt pastes the selection on Linux.
- **The window can be much smaller.** The minimum is 560x400 instead of 900x750, so it
  can share a small screen. New windows still open at 900x750 or larger. The start
  screen drops the logo in a short window and scrolls what is above the prompt, so the
  prompt always stays on screen.

### Opening the database from several processes at once

- **`mage batch` and other processes started together no longer lose their session.**
  Processes that opened a new or older database at the same moment could fail with
  "table message_text already exists", "duplicate column name" or "database is locked",
  and the one that failed fell back to an in-memory database. Opening it now takes the
  write lock before reading the schema version, so the others wait their turn.

## v0.3.0

### Kanban, built in

- **Autokan is part of MAGE.** Boards, cards, teams, projects and an admin page are
  drawn natively in the window (`/kanban`, or the icon bar, which you can turn on in
  Settings). They're styled like autokan's web pages: striped column panels, card
  tiles, label pills and avatars.
- **Cards:** labels, assignees, comments, and attached files with image previews.
  "Attach files…" uploads them, and clicking a file opens it.
- **Send to agent:** a column's "✦ Send to agent" starts a local session on the
  column's cards using the column's prompt.
- **The `kanban` tool** lets the model list, read, add, move, comment on and update
  cards. It replaces `/board` and the board tool (`/board` now opens the kanban).
- **`mage kanban serve`** shares boards with other people. It has a JSON API, an
  admin API, SSO (OIDC, LDAP, SAML with the `kanban-saml` feature), roles,
  GitHub/GitLab sync, Jira issues per card, and a server image. Locally, the window
  signs in with the break-glass account.
- **Compiling it out:** builds without `kanban` have no kanban. Builds without
  `cloud` keep it on the local network: non-local addresses are refused.

### Settings

- **A real Settings page (ctrl-,)** with sections for Providers, Agent, Appearance,
  Permissions, Sandbox, Extensions, Project, Voice, Access, Usage and Keyboard. It
  also has search and a button to open the config file.
- Providers, models, agents, effort and everything the old menu offered are now in
  Settings.
- **The command palette is gone,** along with ctrl-p and ctrl-x p. Commands such as
  `/goal` are typed in the chat. The hint under the prompt points to ctrl-,.

### New tools and modes

- **Goal mode and loops:** `/goal <objective>` keeps working until a judge says it's
  done or only you can unblock it. `/loop <interval> <prompt>` repeats a prompt.
  `mage run --goal` does the same without a window.
- **Questions:** the model can ask you multiple-choice questions, which show as a
  card.
- **`/review`:** a read-only code review of uncommitted changes, a branch, a commit
  or a pull request. The old review mode for edits is now `/review-edits`.
- **`execute`:** short JavaScript programs, run in an embedded sandboxed engine, that
  call MAGE's tools under the usual permission rules.
- **A browser tool** that drives Chrome, Chromium, Brave or Edge. It reads pages as
  text, clicks and types, and takes screenshots. Air-gapped builds keep it local.
- **`read`** shows images and reads PDFs, notebooks and Office files.
- **Image and video generation:** `generate_image` (OpenAI, xAI, Google, fal,
  Replicate, …) and `generate_video` (Sora, Veo, Luma, Runway, …). Videos play in the
  chat.
- **A mixture tool** asks several models the same question and weighs their answers
  into one.
- **Desktop control:** the `desktop` tool sees the screen and uses the mouse and
  keyboard. It's off unless enabled, and asks before each action.
- **Voice:** ctrl-x v (or "talk") turns speech into a prompt. `/voice on` listens for
  a wake word and reads answers aloud, and "Speak replies" reads every answer.
- **Learning from sessions:** a background review saves memories and creates or
  patches skills. `search_sessions` searches past conversations message by message.
- **Outside memory services:** mem0, Zep and Honcho, from your own config.

### Running commands elsewhere

- **The shell backend** runs commands in Docker or Podman, over SSH, or on Modal
  (with GPUs and volumes). Only your own config can set it, never a project's.
  Container and SSH paths use `/` on every host.
- **Egress allow list:** `[network] allow` passes only the listed hosts, for MAGE and
  everything it starts.
- **Organisation policy:** a machine-wide `policy.toml` limits providers, turns off
  tools and features, and can require the sandbox.

### The window

- **A terminal pane** (ctrl-`).
- **A web UI** that runs MAGE in a browser (`mage serve`, or Settings).
- **`/stats`:** a usage dashboard by day, model and project.
- **User themes** in `~/.config/mage/themes/`.
- **Prompt conveniences:**
  - `!command` runs a shell command and sends its output with your next message.
  - `@agent` hands a task to that subagent.
  - ctrl-x o edits the prompt in `$EDITOR`, and ctrl-x s stashes it.
  - `keybindings.toml` rebinds keys.
- **The prompt** grows to three wrapped rows, then scrolls. Prompt history keeps what
  you were typing.
- **Session titles** are written by a model.

### Providers and models

- **The Responses API** for GPT-5 and Codex, with freeform `apply_patch` and kept
  reasoning.
- **Model tuning:**
  - Fields and schema features a provider refuses are learned and dropped.
  - Prompts are tuned per model family.
  - Retries are clearer.
  - Images are kept from text-only models.
- **Fallback models** (`fallback = [...]`), and rotation across several API keys.
- **Keys from password managers:** `op://`, `bw://`, `pass://` and `keyring://`.
- **Coding Plan presets** for Kimi and Alibaba, and the right MiniMax China address.
- **Keeping the prompt cache warm** while idle (`cache_warm_minutes`, opt-in).
- **MCP tools on demand,** for servers with many tools.

### Projects and sessions

- **Profiles:** `--profile <name>`.
- **Batch runs:** `mage batch`, optionally in git worktrees.
- **Scheduled jobs:** `mage schedule` and a schedule tool.
- **Moving sessions:** JSON export and import (also from Claude Code and Codex), and
  `mage move`.
- **Mercurial repositories** get hg tools, a sidebar section and project roots.
- **Formatting:** files are formatted after edits with the project's own formatter.

### Builds

- **New `intl` feature** for services based outside the USA and China, and a US-only
  build (`us`).
- **The kanban is in every release build.** The air-gapped build keeps it on the
  local network.
- **The US-only build has downloads,** which v0.2.0 left out.

### Fixes

- **Subagent approvals:** the wait has a time limit, and the parent is told when a
  subagent is blocked. Thanks to @swgsais (#1).
- **Long-running scripts:** `execute` says when a script ran out of memory.
- **Windows:** the web UI builds, and container paths are right.

# Using the window

With [Desktop Assist](assist.md) enabled, **Ctrl-X, J** opens the tab's
command bar. Escape stops the task. Closing an idle bar does not stop another bar.

## The interface

| Key | Action |
|---|---|
| `enter` / `shift-enter`, `ctrl-j` | Send / new line |
| `ctrl-enter` (`cmd-enter` on macOS) | Tell the running turn now, same as `/btw` |
| `tab`, `shift-tab` | Cycle agent: Build (all tools) and Plan (read-only) |
| `ctrl-,` | Settings: providers, models and everything else |
| `ctrl-x m`, `f2` | Model picker, cycle recent models |
| `ctrl-t`, `ctrl-x e` | Cycle effort, effort picker |
| `ctrl-x n`, `ctrl-x l` | New session in this tab, sessions |
| `ctrl-x t`, `ctrl-x w` | New tab (up to 15; they shrink then scroll), close tab |
| `ctrl-tab`, `ctrl-shift-tab`, `ctrl-x 1`–`9` | Next / previous tab, go to tab N |
| `ctrl-x k` | Skills |
| `ctrl-x b` | Toggle sidebar |
| `ctrl-x g` | Toggle the visualizer |
| `ctrl-x y` | Copy last response |
| `esc esc` | Interrupt the running turn |
| `up` / `down` | Prompt history |
| `ctrl-c` | Copy the selected text; with none, clear the prompt (it never quits; `ctrl-x q` does) |
| `ctrl-shift-c` | Copy the selected text |
| `ctrl-a` (`cmd-a` on macOS) | Select the whole prompt |
| `ctrl-left/right` | Move by word; hold Shift to select |
| `ctrl-home/end` | Move to the beginning or end of the prompt; hold Shift to select |
| `ctrl-backspace`, `ctrl-delete` | Delete the previous or next word |
| `ctrl-shift-x` | Cut the selection (`ctrl-x` starts a shortcut) |
| `ctrl-v`, `ctrl-shift-v`, `shift-insert` | Paste into the prompt |
| `ctrl-d` `ctrl-d` | Close this tab |

Slash commands: `/connect`, `/new`, `/sessions`, `/models`, `/effort [level]`, `/agents`,
`/skills`, `/init` (write AGENTS.md), `/reload`, `/copy`, `/rename <title>`,
`/cd <dir>`, `/sidebar`, `/visualizer`, `/tab`, `/close`, `/mcp`, `/help`, `/exit`, `/btw <note>`,
`/learn [what to keep]`, and `/<skill-name> [request]`. To change folders by mouse, click
the workspace directory just left of `tab agents` below the prompt ("change…").
Type to filter recent folders, or click **Add directory…** at the bottom to browse
for another folder. If there are no other recent folders, the browser opens directly.

**Tool calls.** Two or more consecutive calls appear together as a count,
such as **3 tool calls**. While the turn runs, the count shows which calls
are running, queued or waiting for approval. Failures stay marked. Click
the count to see each command, its arguments, status and available output.
Scroll through the list or drag the scrollbar. **Back** or **Esc** returns
to the conversation. Single calls still appear inline. Each file in an inline
patch has its path above its changes. Click the patch to expand a long preview.

The window hides routine notices about background updates, request estimates
and trimming old results, including when you reopen a session. Open `/usage`
to check token totals. Errors and hard budget stops stay visible.

On a ChatGPT plan, the sidebar links to ChatGPT usage settings. If a response
reports a seven-day limit, the link shows the last reported percentage left
for the week. This is separate from the conversation's context percentage.

**When the model has a question** (its `question` tool, for choices that are yours to
make), a card shows each question with options to click. Enter sends; anything typed
in the prompt goes with the answer, and esc skips (the model decides and says what it
assumed). Headless runs answer for themselves, or a host program answers over
`--permission-prompt stdio` with `{"type":"permission_response","id":…,"answer":"…"}`.

**Selecting text.** Drag over the conversation to select it, including across
messages, code blocks and tool output; double-click takes a word and triple-click a
paragraph, and shift-click extends. On Linux, selecting also fills the middle-click
selection, and a middle click in the prompt pastes it. A plain click on your own
message still opens the rewind menu; a drag doesn't.

**While a turn runs**, you can keep typing:

- `enter` queues text and attached images for the **next model request**. MAGE lets the current
  reply and its tool calls finish, then sends your messages in order with the results,
  even if you switch tabs. Click × to remove a message before it goes out.
- `ctrl-enter` (or `/btw <note>`) is for urgent corrections. It can restart a streaming
  reply but won't stop a running tool. With an empty prompt, `ctrl-enter` promotes
  messages waiting for the next step. Delivered notes appear as **You · mid-turn**.
- **Queued for the next turn** means the message needs fresh setup, for example
  mentions, shell output, a different model or a prompt submission hook. Providers
  that run their own agent loop also use this queue. If you interrupt a turn, unread
  messages wait; press `enter` on an empty prompt to send the next one.

Sessions are saved in a SQLite database, `~/.local/share/mage/mage.db` (or
`$MAGE_DATA_DIR`), as they happen, so a crash loses at most the last few events.
They're listed per project. In the Sessions picker (`ctrl-x l`):

- typing searches the conversations themselves, not just titles;
- `ctrl-d` pressed twice deletes a session (in the main window it closes the tab).
- `ctrl-p` pins or unpins a session (pinned ones list first, here and on the start
  screen); `ctrl-r` opens it with `/rename <title>` ready in the prompt.

`/rename <title>` renames the current session and `/pin` pins it. To try something
different without losing what you have, click **branch** under any answer (or run
`/branch` for the whole conversation): MAGE copies the conversation up to that point
into a new session in a new tab, and the original stays as it was. Branched turns can
still be undone.

A new tab's start screen lists the project's five most recent sessions (pinned ones
first) above the prompt; click one, or press `alt-1` to `alt-5`, to pick it up where you
left off.

Each tab shows its workspace folder above the conversation title. New tabs
inherit the current folder; `/cd` changes only the current tab. A plain launch
restores this project's tabs in order, including blank tabs, and selects the
tab you were using. Set `reopen_tabs = false` to start with your five most
recent sessions to click (or alt-1…5) instead. Passing `-s` or a prompt skips
restoration. `mage -s last` reopens the latest session.

Sessions saved as JSON by older versions are imported on
first start; the old files are kept in `sessions.imported/`.

**First run.** The start screen shows a short welcome: connect a provider, try a sample
prompt (click one to put it in the prompt), and the keys worth knowing. It goes away
with **Got it** or your first prompt; `/welcome` shows it again.

**Title bar.** MAGE draws its own: the icon, the tabs, the project name (drag it to move
the window, double-click to maximize, right-click for the window menu) and the window
buttons. On Linux the window edges resize it; macOS keeps its traffic lights.

**Icon on Linux.** Desktops find a window's icon through its desktop entry, which a
downloaded or self-built binary doesn't have, so MAGE installs its icon (and, unless
a package already provides one, a `mage.desktop`) under `~/.local/share` at startup.
Set `desktop_integration = false` to stop it.

**Tabs.** Each tab is a session. A turn keeps running when you switch to another tab:
running tabs show a spinner, and a note appears when a background tab finishes. Click a
tab to switch to it. Close it with its ×, a middle-click or `ctrl-x w`; closing a
running tab stops its turn. Opening a session that's already in a tab switches to that
tab. A new tab starts with the current model and reasoning effort. Changing either
affects only that session, and reopening it restores both choices.

**Sidebar.** Click **Hide ›** beside the session title to give the conversation more room,
or **‹ Sidebar** above the prompt to bring back token usage and tasks. `ctrl-x b` toggles
the same panel. Scrolling a dialog such as Settings leaves the conversation in place.

## Prompt conveniences

- `!command` runs a shell command right away (sandboxed, no approval: you typed it)
  and shows it; its output goes with your next message.
- `@explore where is auth handled?` hands the task to that subagent (any agent in
  `/agents`).
- **ctrl-x o** (`/editor`) writes the prompt in `$MAGE_EDITOR`, `$VISUAL` or `$EDITOR`;
  terminal editors open in a terminal window, and GUI editors are waited for.
- **ctrl-x s** (`/stash`) puts the prompt aside; on an empty prompt (or `/stash pop`) it
  comes back. `/stash list` shows what's stashed.

### Terminal pane

**`` ctrl-` ``** opens a terminal in the window (at the bottom, at first): your shell, in the project
directory, with colors, full-screen programs and scrollback (the mouse wheel). While it
has focus every key goes to the shell (ctrl-c, esc, tab, ctrl-d) except MAGE's ctrl-x
chords and the pane's own keys below; `` ctrl-` `` again hides it (the shell keeps
running) and goes back to the prompt.

- **ctrl-shift-t** opens a new terminal tab in the current workspace. Click a
  shell tab to switch to it or **×** to close it. Hiding the pane keeps all
  the shells running.
- **Move it** to the top, bottom, left or right of the window with the **⋯** button at
  its top right. Left or right, it stands beside the conversation, the whole height of
  the window. The sidebar defaults to hidden in this layout. Toggle it with
  **ctrl-x b**. Hiding the pane or moving it above or below the conversation
  restores the normal sidebar setting. The terminal's side is remembered.
- **Resize** by dragging the divider on its inner edge (the one facing the
  conversation), or with **ctrl-up/down** (a line at a time) and **ctrl-shift-up/down**
  (eight lines); up makes it bigger, taller or wider. Its height (top or bottom) and
  width (left or right) are remembered.
- **Select** text with the mouse (double-click for a word, triple-click for a line,
  shift-click to extend). **ctrl-shift-c** copies it; **ctrl-shift-v** or
  **shift-insert** pastes (cmd-c and cmd-v on macOS). On Linux, selecting also fills
  the middle-click clipboard, and the middle button pastes it.

### Keybindings

`~/.config/mage/keybindings.toml` rebinds or unbinds any key, by action name (as in
the help list's actions: `CommandPalette`, `CopyLast`, `OpenEditor`, …):

```toml
"ctrl-y" = "CopyLast"
"ctrl-x h" = "none"                                    # unbind
"space" = { action = "ApproveOnce", context = "Approval" }
```

## Settings

Settings (`ctrl-,` or `/settings`) is where everything about MAGE is set up. Each
setting says what it does and has a control to change it: a switch, a row of choices,
a list for long ones like fonts and models, or a button for things that open or run.
The search box at the top finds a setting by name; esc closes the page.

- **Providers:** connect providers with API keys, cloud sign-in or local servers.
- **Agent:** the model, Build or Plan, reasoning effort, mode, the explorer model,
  spreading agents across servers that run the same model (and, under advanced, which
  servers), and Claude's server-side compaction and clearing of old tool results.
- **Appearance:** theme, font, the sidebar and the kanban bar.
- **Visualizer:** the scenery under the title bar, how often it moves, its scenes, and
  which reading moves which part.
- **Permissions:** file edits, shell commands not on the safe list, web fetches.
- **Sandbox:** the sandbox, and whether commands in it can reach the network.
- **Extensions:** MCP servers, extensions and plugins, skills.
- **Project:** AGENTS.md, reloading the config, trusting project hooks, memory.
- **Voice:** reading answers aloud, and the voice assistant.
- **Access:** the web UI.
- **Usage:** the spending dashboard.
- **Keyboard:** every shortcut.

Things you do in a conversation are slash commands typed in the prompt (`/` lists them
as you type): `/goal`, `/loop`, `/btw`, `/review`, `/commit`, `/compact`, `/export`,
`/branch`, `/undo` and the rest.

Changes apply at once. Theme and font are remembered; the rest is saved to your own
`~/.config/mage/config.toml` ("Open config file" on the page opens it).

A theme of your own is a file in `~/.config/mage/themes/<name>.toml`: a base and the
colors you want different (an unknown name gets the list of colors back). It shows up
in Settings with the built-ins.

```toml
base = "dark"          # or "light"
bg = "#0F1A14"
prompt_bg = "#1E3328"
primary = "#7CE0A3"
```

## Mentions

**Images.** Paste a screenshot (ctrl-v) or drop image files on the window to attach them to
your next message, for models that read images: Claude, GPT, Gemini and others. Dropping
any other file adds an `@path` mention. Headless: `mage run --image shot.png "what's
wrong here?"`.

Type `@` in the prompt for fuzzy suggestions of the project's files. An `@path` attaches
that file, or a folder's listing, to your message, up to 2,000 lines. Secrets like `.env`
are never attached. MCP resources work the same way, as `@server:uri`.

## Voice

Talk to MAGE instead of typing, and have it answer aloud, with nothing to install: it
hears you with **Moonshine** and speaks with **Kokoro**, both built in and running on
this computer, so nothing you say or hear is sent anywhere.

- **`ctrl-x v`** (or **talk** on the prompt line) listens until you pause and puts what
  you said in the prompt, to check and send. Press it again to stop early. The answer to
  something you said is read aloud. The built-in recorder boosts quiet speech before
  transcription. If the meter moves but MAGE reports no speech, check the default
  microphone and input level. If it reports no words recognized, MAGE captured
  audio but couldn't transcribe it.
- **`/voice on`** is the hands-free assistant. When the ring says "Waiting for wake word",
  say "hey MAGE" and pause until it changes to "Listening". Then ask your question.
  MAGE sends what it heard, reads the answer aloud and waits
  for the wake word again. `/voice off` (or **voice on** on the prompt line) stops it.
- **Speak replies** in Settings reads every answer aloud. Esc stops the speech.
- **The voice visualizer**, a glowing ring that moves with the sound, pops out in the
  bottom-right corner while MAGE listens (in the theme's main colour) or speaks (its
  second colour). **⤢** fills the window with it, and **×** closes it until the voice is
  next used. Closing the ring does not turn off the microphone. Use `/voice off`
  to stop hands-free listening.

Builds made without the `voice` feature have none of this (see
[build types](install.md#build-types)).

**Choosing voices.** Settings → Voice has **Heard by** (Moonshine, or whisper.cpp or
OpenAI), **Spoken by** (Kokoro, or OpenAI, Piper, espeak-ng or macOS's `say`), and
Kokoro's **Voice**: 28 American and British English voices, listed best first with their
makers' grade (`af_heart` is the default). Picking one plays a sample; **Play sample**
plays it again.

**The models.** The first time MAGE speaks or listens, it downloads what it needs into
its data folder, from pinned versions checked against their checksums: Kokoro's model
(92 MB), a voice and an English pronunciation dictionary (about 5 MB), and Moonshine
(about 65 MB to hear you, 28 MB for the wake word). To skip that, each release has
`mage-voices-<version>.tar.gz` with all of them: unpack it into `~/.local` or beside
`mage`, and MAGE uses it. The air-gapped downloads and the Nix package include them, and
builds without `cloud` never download.

**How it works.** [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M) (Apache-2.0)
and [Moonshine](https://github.com/moonshine-ai/moonshine) (MIT) run in ONNX Runtime
inside MAGE, and sound goes in and out through your system's audio. MAGE turns text into
Kokoro's sounds itself, with the pronunciation dictionary from
[misaki](https://github.com/hexgrad/misaki) (Apache-2.0): it reads numbers, years,
percentages, file paths (`src/main.rs` as "src slash main dot rs"), initials (API) and
`camelCase` names. It knows you've finished talking from the pause, and it learns the
room's own noise as it listens. Both are English only for now. Code in an answer isn't
read out.

The alternatives each need their own program or key: [whisper.cpp](https://github.com/ggml-org/whisper.cpp)
or OpenAI's transcription to hear you, and OpenAI's speech, [Piper](https://github.com/rhasspy/piper),
espeak-ng or macOS's `say` to speak. MAGE records the microphone itself unless you name
one for ffmpeg with `input`.

```toml
[voice]                                   # your own config only
listen = "moonshine"                      # or "whisper", "openai"
speak = "kokoro"                          # or "piper", "openai", "espeak", "say", "off"
voice = "af_heart"                        # a Kokoro voice (or a Piper model, OpenAI or espeak voice)
speed = 1.0                               # Kokoro's speed, 0.5 to 2
# wake_word = "hey mage"; language = "en"
# whisper_model = "~/models/ggml-base.en.bin"  # for listen = "whisper"
# wake_model = "~/models/ggml-tiny.en.bin"     # whisper.cpp for the wake word instead
# input = "pulse:default"                 # record through ffmpeg (Windows: "dshow:audio=Microphone")
```

## Session titles

When MAGE runs the turn, it uses the beginning of the first prompt unless you enable titles
or [configure a local helper](providers.md#use-your-chatgpt-plan). With automatic titles enabled,
a new session is named by a model when you send the first prompt, using the provider's
small model when it has one (the `explorer_model` if you set it), otherwise the
session's own. Until then the title is the start of the prompt. `/rename <title>` sets
your own, which is never replaced. `auto_title = false` turns it off; headless runs
don't name sessions.

## Ask a local question

With `local_helper_model` configured, use `/local <question>` while idle to send
one question and the conversation to that helper. It answers without tools or
fallback models. Your model selection stays the same for the next turn. The local
exchange becomes part of the session and may be included in subsequent requests.

## Cost, logs and troubleshooting

- **Cost.** Every model request is logged with its tokens and, when the model's price is
  known, its cost. Subagents count toward their session. The sidebar shows what the
  session has spent.
  - `mage usage` (or `/usage`) totals the last 30 days by model and by day;
    `mage usage 7` and `mage usage all` change the range and include every project.
    In the window, `/usage` also shows the current session totals and its ten most
    recent logged requests, with uncached input, cached input and output shown
    separately. It reads the local log without asking a model.
    It shows session and daily input used or reserved for each provider. Each recent
    estimate appears beside actual cache reads and a comparison with the previous
    request on that transcript in this process. The comparison flags changes in
    settings, tool definitions, instructions or input items. An unchanged prefix
    doesn't guarantee a cache hit. Only the comparison result is stored in the log.
  - `mage run --max-cost 0.50` stops a headless run once it has cost 50 cents.
  - Prices come from the built-in table or `[models."provider/model"] input_price = …`.
- **Logs** go to `~/.local/state/mage/mage.<date>.log`, kept for a week.
  - `MAGE_LOG=debug` gives more detail.
  - `mage run --log info` also prints the log to stderr.
  - Language servers log to `lsp-<name>.log` in the data folder.
- **`mage doctor`** checks the data folders, providers (with a live test of the default
  model), the sandbox, git, ripgrep, the font, language servers, MCP servers and untrusted
  hooks, and says how to fix what's wrong.
- **Crash recovery.** If MAGE is killed mid-turn, the session is kept. The next time you
  open the project, MAGE repairs the unfinished turn: tool calls that never finished are
  marked, and undo can restore the files it changed. It then offers to continue.
  Headless runs repair a session automatically when you continue it with `-s`.

## The visualizer

It's left out of builds made without the `visualizer` feature (see
[build types](install.md#build-types)).

`ctrl-x g` (or `/visualizer`, or Settings → Visualizer) shows a strip of scenery under
the title bar that moves with the computer: a mage's tower at night. Each moving part
follows one reading, shown above the scene with a dot in that part's colour:

| Part | Follows by default | What it does |
|------|--------------------|--------------|
| The orb over the tower | CPU (load, with its clock speed) | Pulses faster and glows wider |
| The cauldron | RAM in use | Glows hotter and bubbles higher |
| The aurora | GPU (the busiest card, with its clock speed) | Grows taller, brighter and quicker |
| The stream | NVMe drives (bytes read and written a second) | Its current runs faster |
| The wisps | Other drives: SATA SSDs and disks | More of them, moving faster |
| The comets | Network (bytes received and sent a second) | None at rest, a shower when busy |

Which part follows which reading is yours to choose: Settings → Visualizer has a row
per part (any reading, or off), and `/visualizer orb=gpu comets=off` does the same from
the prompt (`/visualizer reset` restores the defaults; clicking the scene opens its
settings). The readings are `cpu`, `ram`, `gpu`, `nvme`, `ssd` and `net`.

**Or let it move freely.** Settings → Visualizer → **Animation** chooses what moves the
scene: **System resources** (the parts follow the readings, as above) or **Free**: every
part drifts on its own, at a pace that has nothing to do with the computer, and the strip
shows every reading as a plain figure instead. `/visualizer free` and
`/visualizer readings` switch from the prompt; assigning a reading
(`/visualizer orb=gpu`) or `/visualizer reset` goes back to following the readings.

The colours all come from the theme in use, your own themes included, so the scene
always matches the window.

**More scenes.** The tower is built in. **Shuffle** under **New scene** in Settings →
Visualizer shows a scene made by chance, with a picture of it right there: a tower, a
spire, standing stones or a great tree somewhere along the ground, a moon or none,
taller or flatter hills, more or fewer stars and pines. Shuffle again for another;
**Keep** adds the one you like to your scenes and switches to it, and **Discard** goes
back to the one you had. Every scene is listed under **Scene** to switch between, and
the readings and what follows what stay as you set them. **Delete this scene** (shown
while one of yours is in use) takes it off the list and goes back to the tower; its
file moves to `scenes/deleted/`, so moving it back brings it back.

From the prompt: `/visualizer try` shows a new scene, `/visualizer keep [name]` keeps
it, `/visualizer discard` goes back, `/visualizer scene <name>` switches,
`/visualizer delete [name]` deletes (the one in use without a name), and
`/visualizer new [name]` makes a scene and keeps it in one go.

A scene is a small file in `~/.config/mage/scenes/<name>.toml`, so you can edit one,
write your own, ask the model to write one, share it, or delete it; `/reload` shows an
edit. Everything is optional:

```toml
seed = 7              # where the stars, pines and wisps fall
landmark = "henge"    # tower, spire, henge, tree or none
landmark_at = 0.3     # how far across, 0 (left) to 1 (right)
moon = "full"         # crescent, full or none
moon_at = 0.8
stars = 60            # up to 120
trees = 6             # up to 40
hills = 0.8           # how tall the far ridge is, 0 to 1
ripples = 1.5         # how often the hills rise and fall

[colors]              # each a colour of the theme, by name
sky = "chip"          # also: land, landmark, stars, moon, windows,
orb = "secondary"     # cauldron, aurora, aurora_glow, stream, wisps, comets
```

Colours are the theme's names (`primary`, `secondary`, `success`, `warning`, `error`,
`chip`, `text`, `muted`, and the rest of a theme file's colours), never fixed colours,
so a scene follows whatever theme is in use.

It is made to cost little. Readings come once a second from the kernel's own counters
(and NVIDIA's library for its cards; no `nvidia-smi` is run), on a thread that ends
when the visualizer is hidden. **Motion** in Settings → Visualizer is how often the
scene moves: calm (four to eight times a second, the default), smooth (ten to twenty),
still (once a second), or fluid, with every picture the screen shows (sixty times a
second on most screens), for motion with no steps in it. It's at most twice a second
while the window isn't the one in front. Each move redraws the window, which costs
next to nothing on most computers and more where drawing a window is slow; fluid is
the most work, about a quarter of a processor core where a frame costs 5 ms.

The scene times its own frames, and keeps them far enough apart that they take no more
than a twentieth of the window's time (a quarter at fluid): when the graphics card MAGE
draws on is busy with other work (training, a benchmark, a game), the scene slows down,
to as little as a frame every five seconds, rather than making typing sluggish. So on
a computer with several cards, fluid motion needs the one MAGE draws on (the first) to
be free: put long-running work on the others. Linux only for now.

## Usage analytics

`/stats` opens a dashboard of what MAGE has spent: totals (cost, requests, tokens,
how much came from the cache), a bar per day, and breakdowns by model and, with
"everywhere" (or `/stats all`), by project, over 7, 30 or 90 days. Bars count dollars
when prices are known, tokens otherwise. `mage usage` prints the same as text.

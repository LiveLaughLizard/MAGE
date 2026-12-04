# Using the window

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
| `ctrl-x t`, `ctrl-x w` | New tab (up to 15; they shrink to fit), close tab |
| `ctrl-tab`, `ctrl-shift-tab`, `ctrl-x 1`–`9` | Next / previous tab, go to tab N |
| `ctrl-x k` | Skills |
| `ctrl-x b` | Toggle sidebar |
| `ctrl-x y` | Copy last response |
| `esc esc` | Interrupt the running turn |
| `up` / `down` | Prompt history |
| `ctrl-c` | Copy the selected text; with none, clear the prompt (it never quits; `ctrl-x q` does) |
| `ctrl-shift-c` | Copy the selected text |
| `ctrl-v`, `ctrl-shift-v`, `shift-insert` | Paste into the prompt |
| `ctrl-d` `ctrl-d` | Close this tab |

Slash commands: `/connect`, `/new`, `/sessions`, `/models`, `/effort [level]`, `/agents`,
`/skills`, `/init` (write AGENTS.md), `/reload`, `/copy`, `/rename <title>`,
`/cd <dir>`, `/sidebar`, `/tab`, `/close`, `/mcp`, `/help`, `/exit`, `/btw <note>`,
`/learn [what to keep]`, and `/<skill-name> [request]`. To change folders by mouse, click
the directory at the foot of the sidebar or the start screen ("change…").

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

- `enter` queues the message. Queued messages show above the prompt (click × to drop
  one) and are sent in order when the turn ends. After an interrupt they wait; press
  `enter` on an empty prompt to send the next one.
- `ctrl-enter` (or `/btw <note>`) tells the running turn now, without stopping it. The
  model sees the note before its next step, and it shows in the transcript as "btw".
  If the turn finishes before reading it, it is sent as the next message.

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

`mage -s last` reopens the latest session. A plain launch opens the start screen,
which lists your five most recent sessions to click (or alt-1…5); set
`reopen_tabs = true` to reopen the tabs that were open when you last quit instead. Sessions saved as JSON by older versions are imported on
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
tab.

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

**`` ctrl-` ``** opens a terminal at the bottom of the window: your shell, in the project
directory, with colors, full-screen programs and scrollback (the mouse wheel). While it
has focus every key goes to the shell (ctrl-c, esc, tab, ctrl-d) except MAGE's ctrl-x
chords and the pane's own keys below; `` ctrl-` `` again hides it (the shell keeps
running) and goes back to the prompt.

- **Resize** by dragging the divider along its top edge, or with **ctrl-up/down** (a
  line at a time) and **ctrl-shift-up/down** (eight lines). The height is remembered.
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
- **Agent:** the model, Build or Plan, reasoning effort, mode, the explorer model, and
  Claude's server-side compaction and clearing of old tool results.
- **Appearance:** theme, font, the sidebar and the kanban bar.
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

Talk to MAGE instead of typing, and have it answer aloud:

- **`ctrl-x v`** (or **talk** on the prompt line) listens until you pause and puts what
  you said in the prompt, to check and send. Press it again to stop early.
- **`/voice on`** is the hands-free assistant: say the wake word ("hey MAGE"), pause
  for "Listening…", then ask. It sends what it heard, reads the answer aloud and waits
  for the wake word again. `/voice off` (or **voice on** on the prompt line) stops it.
- **Speak replies** in Settings reads every answer aloud. Esc stops the speech.

Sound goes through ffmpeg (the microphone) and ffplay. Speech becomes text with
OpenAI's transcription (your OpenAI key) or [whisper.cpp](https://github.com/ggml-org/whisper.cpp)
on this machine; answers are read by OpenAI's speech, [Piper](https://github.com/rhasspy/piper),
espeak-ng or macOS's `say`. The wake word only listens locally, with whisper.cpp, so
nothing leaves the machine until it's heard. Code in an answer isn't read out.

```toml
[voice]                                   # your own config only
whisper_model = "~/models/ggml-base.en.bin"  # local speech to text (listen = "whisper")
wake_model = "~/models/ggml-tiny.en.bin"  # small and quick, for the wake word
speak = "piper"                           # or "openai", "espeak", "say", "off"
voice = "~/voices/en_US-amy-medium.onnx"  # the Piper model, or an OpenAI or espeak voice
# wake_word = "hey mage"; language = "en"
# input = "pulse:default"                 # ffmpeg's format:device (Windows: "dshow:audio=Microphone")
```

Builds without `cloud` use only the local programs.

## Session titles

A new session is named by a model as soon as you send the first prompt: the provider's
small model when it has one (the `explorer_model` if you set it), otherwise the
session's own. Until then the title is the start of the prompt. `/rename <title>` sets
your own, which is never replaced. `auto_title = false` turns it off; headless runs
don't name sessions.

## Cost, logs and troubleshooting

- **Cost.** Every model request is logged with its tokens and, when the model's price is
  known, its cost. Subagents count toward their session. The sidebar shows what the
  session has spent.
  - `mage usage` (or `/usage`) totals the last 30 days by model and by day;
    `mage usage 7` and `mage usage all` change the range and include every project.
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

## Usage analytics

`/stats` opens a dashboard of what MAGE has spent: totals (cost, requests, tokens,
how much came from the cache), a bar per day, and breakdowns by model and, with
"everywhere" (or `/stats all`), by project, over 7, 30 or 90 days. Bars count dollars
when prices are known, tokens otherwise. `mage usage` prints the same as text.

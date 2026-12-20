# Tools

The [Assist bar and CLI](assist.md) are not model tools. Selecting the Assist
desktop backend disables the ordinary agent's desktop control path.

## Tools

`bash`, `read`, `write`, `edit` (plus `apply_patch` for GPT-5 and Codex), `glob`, `grep`,
`list`, `webfetch`, `todowrite`, `skill`, `skill_manage`, `search_sessions`, `kanban`
(the boards in the window: list, read, add, move, comment on and update cards), and the
memory tools. The Plan agent gets the read-only ones.

## Input savings

Every model that uses MAGE’s tools receives short descriptions. It can request specialized tools such as
the browser, session search or skill editing with `load_tools`. It can request
several names at once. The definitions join the next request for the rest of the
turn. Normal permissions still apply. MAGE runs up to four adjacent independent
lookups together and returns their results in call order. With learning enabled,
review tools load up front so the review can reuse the same prompt prefix. If the
model promises another step and ends the reply without a tool call, MAGE shows a
notice and skips the automatic retry.

With `trim_output` enabled, identical recent results can be replaced by a short
notice. MAGE still runs the command or reads the file to check for changes. For
large file reads, the result includes the next line offset. Long command results
and patches can include selected diagnostics, patch headers and a path to the saved
output. Use `read` with an offset and limit for the rest. Treat files in the
`tool-output` data folder as potentially sensitive.

## Reading more than text

`read` also reads:
- **images** (png, jpg, gif, webp): shown to the model, scaled down to 1568 pixels on
  the longest side; models that can't read images get a note instead;
- **PDFs**: text page by page, with `pages` to pick a range ("3-5"); scanned pages
  without a text layer say so;
- **Jupyter notebooks**: every cell with its outputs, plots shown as images;
- **Word, Excel and PowerPoint** (.docx, .xlsx/.xls/.ods, .pptx): paragraphs, sheets
  as tab-separated tables, and slide text.

## Formatting

After the model edits, writes or patches a file, MAGE runs the formatter the project
already uses: rustfmt (with the crate's edition), gofmt, prettier or biome (when the
project configures them), ruff or black (when `pyproject.toml` does), clang-format
(with a `.clang-format`), or shfmt. A file is formatted only if it was formatted before
the change, or is new, so a project that doesn't format a file never gets a whole-file
rewrite in a one-line edit. The model is told when its change was reformatted.
Formatters run in the sandbox with a short timeout; one that fails leaves the file as
written. Turn it off, or set your own commands by file extension:

```toml
formatter = false
# or
formatter = { rs = "cargo fmt -- {file}", py = "ruff format {file}" }
```

## Git

In a git repository the model gets read-only tools, offered to Plan as well, that need no
approval:
- `git_status`: branch, upstream, ahead/behind, staged, unstaged, untracked and
  conflicted files;
- `git_diff`: unstaged, staged or against a ref, per path, or a `stat` summary;
- `git_log`: with path and ref filters;
- `git_show`.

They run in the sandbox with the repository's command-running settings switched off
(fsmonitor, hooks, external diff), so reading an untrusted repository can't run its code.
The sidebar shows the branch, commits ahead and behind, and the number of changed files.

**Mercurial.** In an `hg` repository the model gets `hg_status`, `hg_diff`, `hg_log`
and `hg_show` instead (read-only, Plan too), and `hg_commit`, which always asks; they
run in the sandbox with `HGPLAIN` set. The sidebar shows the branch and changes, and
the project root is where `.hg` is.

**`/review`** asks for a code review, read-only (it runs as the Plan agent): the
uncommitted changes by default, or `/review branch [base]`, `/review commit <ref>`,
`/review pr <number>` (needs `gh`). Findings come most serious first, with `path:line`,
what goes wrong and how to fix it.

**`/goal <objective>`** keeps MAGE working until the objective is met. After each turn
a judge (the provider's small model, as for titles) reads the goal and the turn: if it's
done, the goal ends; if not, its instruction starts the next turn; if only you can
unblock it, the goal pauses. It stops after 10 turns (`goal_max_turns`, also in Settings), and an interrupt pauses it. The
goal shows above the prompt; `/goal pause`, `/goal resume`, `/goal clear`. Headless:
`mage run --goal "<objective>"`.

**`/loop <interval> <prompt>`** sends a prompt now and again every interval (`10m`,
`1h30m`) while MAGE is open and the tab is idle; `/loop stop` ends it.

**`/commit`** asks the model to read the diff and the repository's log, then draft a
message in the same style. The commit itself always waits for you on the approval card,
even in YOLO mode, and it never happens in headless runs.

## Code intelligence

**Symbols (tree-sitter).** MAGE indexes the functions, types, methods and modules in
Rust, TypeScript, JavaScript, Python, Go, C, C++ and Java, and keeps the index current as
files change. The model gets:
- `symbols`: a file's outline with line ranges;
- `find_symbol`: where something is defined;
- `read_symbol`: one definition's source, instead of the whole file.

`symbols` and `read_symbol` with a path refresh only that file. This avoids a
project-wide scan when you already know where to look. `find_symbol` and
`read_symbol` without a path refresh the project index, parsing only new or
changed files. Both paths respect `.gitignore`.

Each language is a Cargo feature (`lang-rust`, …), all on by default.

**Language servers.** When a project uses Rust, TypeScript or JavaScript, Python, Go, or
C/C++, MAGE starts the matching server if it's installed:
- `rust-analyzer`;
- `typescript-language-server`;
- `pyright`;
- `gopls`;
- `clangd`.

The server runs in the sandbox, since servers execute build scripts.

After every `edit` or `write`, the server's errors for that file go straight to the model
(for example "1 error: mismatched types at src/main.rs:6"), so it notices mistakes without
running the build. The model also gets `definition`, `references`, `hover` and
`rename_symbol`. Renames ask first, unless you're in accept-edits mode, and undo covers
them.

The sidebar shows each server's status. Missing ones get an **install** link that shows
the exact command and runs it only after you confirm. Set `lsp = false` to turn language
servers off, or `lsp_wait_ms` to change how long MAGE waits for diagnostics after an edit
(3000 by default). Each server's log is `lsp-<name>.log` in the data folder.

## Web search

The model can search the web with `websearch`, then read results with `webfetch`. It
works with no setup:

- **Z.ai search** when you have a Z.ai key (GLM Coding Plan subscriptions include it).
- **SearXNG**, if you run one: `searxng_url = "http://localhost:8888"` (with JSON output
  enabled on the server).
- **DuckDuckGo** otherwise, with no key.

`auto` tries them in that order and falls back when one fails. Pick one with
`web_search = "zai"`, `"searxng"` or `"duckduckgo"`, or turn it off with
`web_search = "off"`. With `web_search = "anthropic"`, Claude (on Anthropic's own API) uses
Anthropic's web search tool instead, which runs on Anthropic's servers and is billed
per search; other models fall back to `auto`. This has not been tried against the live
API yet. Air-gapped builds don't include it.

## Browser

The `browser` tool drives a real browser: Chrome, Chromium, Brave or Edge, headless,
started on first use with a profile of its own in MAGE's data folder. The model opens
a page (your localhost dev server too), reads it as text with its buttons, links and
fields labelled `e1`, `e2`…, clicks, types and selects by label, takes screenshots
(shown to it as images), reads the console and network log, and runs JavaScript in the
page. Opening a page follows the same permission rules as `webfetch`.

```toml
browser_path = "/usr/bin/chromium"          # when it isn't found on its own
browser_attach = "http://127.0.0.1:9222"    # use one you started with --remote-debugging-port
```

Every build has the browser tool. One built without cloud services (air-gapped) opens
only localhost, private-network and `file://` addresses, so it can test the sites you
build without ever reaching the internet.

## Scripts

The `execute` tool runs a short JavaScript program that calls MAGE's other tools, so
the model can do in one step what would take many (search, read every match, count,
summarize). The program runs in an embedded engine (QuickJS), with a memory limit and
a five-minute limit, and with no file, network or process access except through
`tools`. Every call it makes goes through the permission rules like the model's own
(and asks when they say so); a refused call throws in the script. What it prints and
returns comes back to the model, with a count of the calls it made.

## Background commands

When a reply includes several shell commands, MAGE starts them in order. Click
the [tool count](window.md#the-interface) to see queued commands, the active
command and the output of commands that have already finished. A command
that reaches its foreground timeout (120 seconds by default) moves to the
background so the next command can start.

The model can start long-running commands (dev servers, watchers, long builds) with
`run_in_background`. It reads their new output with `bash_output` (optionally filtered
by a regex) and stops them with `kill_shell`. An output read is immediate by default.
Use `wait_seconds` (0–30) to wait for new output matching the filter, if any, for the
command to finish, or for the time limit. This avoids repeated polling while waiting
for a quiet command. Before each turn the model is told what's still running and
what finished. The sidebar's Background section lists them with a stop button. They
run in the sandbox like other commands, stop when their tab closes or MAGE exits,
and are cleaned up on the next start if MAGE was killed.

## Built-in ripgrep

The `grep` tool uses ripgrep's own search engine, so searches respect `.gitignore`,
skip binary files, and are fast on large repos. Shell commands get `rg` even on
machines without ripgrep: MAGE provides a ripgrep-compatible `rg` covering the common
flags (`-i -w -F -l -c -o -g -t -A/-B/-C --hidden --files`, …), with the same output and
exit codes. If ripgrep is installed, that one is used. `mage rg …` runs it directly.
Plain `grep` is left alone, because scripts and build files rely on its exact behavior;
the model is told to prefer `rg` instead.

## Generating images

The model can make pictures (a logo, an icon, an illustration, a mockup) with its
`generate_image` tool. Each one is saved under MAGE's data directory, shown in the
transcript (click for full size) and in the web UI, and shown to the model so it can
check its work; it asks you first, since it costs money (`allow = ["generate_image"]`
to stop asking).

```toml
image_model = "openai/gpt-image-2.6-flare"   # or leave it out: the first service with a key
```

| Service | Key | Default model | Build |
|---|---|---|---|
| Local OpenAI-compatible server | Optional | `local` | `cloud` |
| Tripo OpenAPI | `TRIPO_API_KEY` | `seedream_v4` | `cloud` |
| OpenAI | `OPENAI_API_KEY` | `gpt-image-2.6-flare` | `cloud` |
| xAI | `XAI_API_KEY` | `grok-imagine-image-2.0` | `cloud` |
| Google | `GEMINI_API_KEY` | `imagen-4.0-generate-001` | `cloud` |
| fal | `FAL_KEY` | `fal-ai/flux/dev` | `cloud` |
| Replicate | `REPLICATE_API_TOKEN` | `black-forest-labs/flux-schnell` | `cloud` |
| Black Forest Labs | `BFL_API_KEY` | `flux-pro-1.1` | `intl` |
| MiniMax | `MINIMAX_API_KEY` | `image-01` | `china` |

Keys set in a provider's config (`[provider.openai] api_key`) count too; fal, Replicate
and Black Forest Labs take `[provider.fal] api_key` and so on.

To override the default once, name the service in the prompt or pass
`image_model` to `generate_image`. For example, use `xai` or `local/flux`.
The [ChatGPT plan sign-in](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations)
excludes hosted image generation. OpenAI Images requires an API key.
[Tripo OpenAPI](https://developers.tripo3d.ai/en/docs/generation-text-to-image)
uses a developer key separate from Studio. Resume a pending image with
`image_model = "tripo"` and its `tripo_task_id` in the tool call.

For a local server that implements `POST /v1/images/generations`, replace
`flux` and the port with the model and address your server accepts.

```toml
image_model = "local/flux"

[provider.local]
base_url = "http://127.0.0.1:8080/v1"
```

### Videos

`generate_video` makes a short clip the same way (`video_model = "<service>/<model>"`, or
the first service with a key). It takes a minute or more; the clip plays in the chat
(click it, or ▶ play), with sound, and in the web UI; the model sees its first frame.
Playing needs ffmpeg (the Nix package brings it).

| Service | Key | Default model | Build |
|---|---|---|---|
| OpenAI (Sora) | `OPENAI_API_KEY` | `sora-2` | `cloud` |
| Google (Veo) | `GEMINI_API_KEY` | `veo-3.0-generate-001` | `cloud` |
| fal | `FAL_KEY` | `fal-ai/veo3/fast` | `cloud` |
| Replicate | `REPLICATE_API_TOKEN` | `google/veo-3-fast` | `cloud` |
| Luma | `LUMAAI_API_KEY` | `ray-2` | `cloud` |
| Runway | `RUNWAYML_API_SECRET` | `veo3` | `cloud` |
| MiniMax (Hailuo) | `MINIMAX_API_KEY` | `MiniMax-Hailuo-02` | `china` |
| Alibaba (Wan) | `DASHSCOPE_API_KEY` | `wan2.2-t2v-plus` | `china` |

## Desktop control

With desktop control on, the model can look at your screen and use the mouse and
keyboard, for apps and dialogs no other tool reaches. It's off unless your own config
turns it on, and every screenshot, click and keypress asks first (unless a rule
allows `desktop`, or in YOLO mode):

```toml
[desktop]
enabled = true
# backend = "x11"   # or "wayland", "macos", "windows" (default: this session's)
```

It uses each platform's programs: on X11 `xdotool` (with `maim` or ImageMagick's
`import`), on Wayland `grim` or KDE's `spectacle` with `ydotool` (and `ydotoold`
running), on macOS `screencapture` and `cliclick`, and PowerShell on Windows.
Screenshots reach the model scaled to fit 1280×800, and the positions it gives are
scaled back.

# Sessions

## Long conversations

At 60% of the model's context window, MAGE trims old tool output: all but the six most
recent results become a one-line note, while the calls themselves stay, so the model
knows what it ran and can run it again. Trimming happens in batches, so the prompt cache
is rewritten once per batch rather than on every turn. At 80%, MAGE summarizes the
conversation and carries on from the summary; `/compact` does that by hand.

These are the defaults:

```toml
trim_at = 0.6
trim_keep = 6
compact_at = 0.8
```

`trim_keep` is how many recent tool results stay whole. To turn trimming off, set
`trim_at` to the same value as `compact_at` or higher.

For a model MAGE doesn't know, set its context window size so these limits work:

```toml
[models."provider/model"]
context = 131072
```

On Claude through Anthropic's own API, two beta features can help (both off by
default; turn them on in Settings or the config):

```toml
server_compaction = true
clear_tool_results = true
```

- `server_compaction`: Claude writes the summary itself, as a signed block it reads back
  exactly.
- `clear_tool_results`: Claude drops old tool results once the prompt passes half the
  window, keeping the six most recent. Each clear costs one prompt-cache rewrite.

If server compaction fails, MAGE falls back to its own summary.

If a request is refused because the prompt no longer fits (each provider says it its own
way), MAGE compacts and tries again once.

Long shell output is trimmed before the model sees it: progress bars and repeated lines
collapse, build chatter (`Compiling ...`, passing tests) goes, and every error,
warning and failure stays with a few lines of context, plus the summary at the end. The
full output is saved and the note says where, so the model can read it if it needs to.
Turn it off with `trim_output = false`.

## Undo, redo and rewinding

Before a turn first changes anything, MAGE snapshots the project's files, and it
snapshots them again when the turn ends. Changes made by `edit`, `write`, shell commands
and MCP tools are all covered. Snapshots live in a private git store under MAGE's data
folder, separate from your repository: they respect `.gitignore`, store each version
once, and never touch your `.git`.

- **`/undo`** (`ctrl-x u`) takes back the last turn. You choose conversation and files,
  conversation only, or files only, and see which files will be restored. Your prompt
  goes back in the input box.
- **`/redo`** (`ctrl-x r`) puts it back.
- **Click any message of yours** to rewind to just before it, with the same choices.
- **`/diff`** (`ctrl-x d`) shows everything this session changed, as a colored diff.

Restoring never overwrites your own work. If you changed a file after MAGE did,
MAGE leaves it alone and shows you the diff. Snapshots need `git` on PATH; set
`checkpoints = false` to turn them off.

The home folder, any folder above it and private folders such as `~/.ssh` or
`~/.config` are never snapshotted, so there is no undo there. Files that look like
secrets (`.env`, keys, certificates, credential files) are left out everywhere. A
snapshot stops when you interrupt the turn, and gives up after two minutes or at more
than 2 GB of new files. `mage run --format json` reports a
`files_changed` event per turn.

## Sharing a session

`/export` copies the session as Markdown and saves it; `/export html` saves a
self-contained page (MAGE's colors, highlighted code, images inlined, a light/dark
switch) and opens it. From the command line: `mage export [last|<session id>] [html]
[<file>]` (Markdown to stdout by default). Tool calls fold into collapsible sections and
subagents' transcripts are nested. Text that looks like a secret (API keys, private
keys, `password=` values, bearer tokens) is redacted, and output from reading secret
files is left out.

## Moving sessions

```
mage export last json backup.json     # a full copy (nothing redacted)
mage import backup.json               # into this project, as a new session
mage import claude-code               # this project's newest Claude Code log
mage import codex                     # this project's newest Codex log
mage import ~/.claude/projects/…/<id>.jsonl
mage move last ../other-project       # list and resume it there from now on
```

In the window: `/export json`, `/import <file|claude-code|codex>` (opens it) and
`/move <dir>`. Imported tool calls show with their results; reasoning shows but isn't
sent back, since signatures don't carry over.

## Profiles

A profile is a set of settings with its own sessions, memory and usage, for keeping
work and personal use (or two clients) apart:

```
mage --profile work                  # or MAGE_PROFILE=work
mage --profile work run "…"
```

`~/.config/mage/profiles/work.toml` holds any `config.toml` settings (a model,
providers and keys, permissions, MCP servers); they apply over your main config and
under a project's. Its data lives in `profiles/work` inside MAGE's data directory,
unless the file says `shared_data = true`. The window title shows the profile, and
whatever MAGE starts (scheduled jobs, web UI turns) runs in it too.

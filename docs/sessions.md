# Sessions

## Long conversations

MAGE trims old tool output at 60% of the smaller of the model's context window
and 40,000 tokens. All but the six most recent results become a one-line note.
The calls themselves stay, so the model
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

### Provider input limits

MAGE tracks uncached input separately for each provider ID. Models on the same
provider share its counters. Hosted providers warn at 50,000 tokens per turn,
250,000 per session and 500,000 per UTC day. **These warnings let the request
continue.** Each appears at most once per provider per turn. Local providers
and loopback servers have no default warnings unless you use ChatGPT sign-in.

To stop a request before it could exceed a budget, set an explicit limit in
`config.toml`. For example, this enforces a daily limit on Anthropic while
keeping the default turn and session warnings.

```toml
[provider.anthropic]
daily_budget = 500000
```

Use `turn_budget`, `session_budget` and `daily_budget` under any provider, including
`[provider.chatgpt]`. A positive value sets a hard limit even if it equals the
warning threshold. Set a value to `0` to disable both the warning and the limit
for that scope. Remove the setting to restore the default.

Existing top-level `chatgpt_turn_budget`, `chatgpt_session_budget`,
`chatgpt_daily_budget` and `chatgpt_uncached_compact_at` still work. Provider
settings take precedence. Existing ChatGPT reservations carry over.

For a proxy on localhost that forwards to a paid API, set `local = false` or
set explicit limits. Claude Code, ACP agents and Muse Code run their own turns
outside these controls. Connection tests also run outside session budgets.

A new prompt starts a new turn. Subagents, goal continuations, titles, summaries,
prompt hooks and learning reviews share the turn allowance for each provider they
use. A new session resets the session allowance. The daily limit resets at midnight
UTC. Windows and headless processes sharing a MAGE data directory share counters.
Separate data directories have independent limits.

The window keeps advisory warnings in a single **View usage** link in the
sidebar. Open it or use `/usage` to check reservations, actual cache reads and
recent prefix changes. Headless runs still report estimates before sending
requests of 12,000 input tokens or more.

Before each send, MAGE reserves an estimate for the full request, including tools
and instructions, assuming no cache hit. If the estimate exceeds an explicit
limit’s remaining allowance, MAGE stops the request before sending it.
After a reply, reported uncached input and cache writes count. Cache reads are
excluded. Interrupted requests and replies without usage keep their reservation.
Estimates can be high or low, so MAGE can stop early or a response can put it
over the limit. This setting doesn't measure
your remaining weekly quota or limit output tokens.

When earlier turns reach about 12,000 tokens, MAGE keeps excerpts of recent dialogue
and the full new request. It omits old tool activity, reasoning and attachments
without asking a model for a summary. Histories containing a provider’s signed
compaction block keep that block and skip this local step. The transcript stays
visible, but you may need to repeat older details. During a turn, the default trimming threshold is
at most 24,000 tokens. The budget and these context settings work independently.

With a higher budget, MAGE can also compact early if three consecutive requests in the
same turn each report at least 96,000 uncached input tokens. One cold request doesn't
trigger it. Set the provider’s `uncached_compact_at` to change the threshold, or to `0` to
disable this extra trigger.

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

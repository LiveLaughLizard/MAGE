# Instructions, memory, skills and subagents

## Instructions and skills

Instruction files go into the system prompt, in this order:

1. **Global:** `~/.config/mage/AGENTS.md`, or `~/.claude/CLAUDE.md` when it is absent.
2. **Project:** `AGENTS.md` in each directory from the project root (the nearest `.git`)
   down to the working directory. A directory without one falls back to its `CLAUDE.md`.
3. **Configured:** files listed under `instructions` in the config.

`AGENTS.md` files in deeper directories are added when the agent reads files there.

Skills are folders with a `SKILL.md` (YAML frontmatter `name` and `description`).
MAGE looks for them in these places:

- `.mage/skills`, `.claude/skills` and `.agents/skills`, from the working directory
  up to the project root;
- `~/.config/mage/skills`, `~/.claude/skills` and `~/.agents/skills`;
- the config's `skills` list.

The model sees each skill's name and description, and loads one with the `skill` tool.
You can run one with `/<name>`. A skill with `disable-model-invocation: true` is only
run by hand. `mage skills` lists what was found.

## Memory

MAGE remembers useful facts about each project between sessions: your corrections and
preferences, how the project works, decisions and why, and gotchas that cost time.

- **The model saves** them with a `remember` tool, and they're marked **new** until you
  review them. It can also correct or merge one (by its `#id`) and `forget` one that's
  wrong. You add your own with `/remember <text>`.
- **Before each request,** the relevant ones (pinned, plus the best matches for what you
  asked) go to the model with your message. The system prompt doesn't change, so the
  prompt cache keeps working. The model can also search them with `recall`.
- **The Memory panel** (`/memory`, or Settings → Project) lists them, newest unreviewed
  first. Enter opens the actions: keep, pin, edit, open the session it came from, or
  delete; ctrl-d twice also deletes.
- **`/export-memory`** writes `.mage/MEMORY.md` for your team to review and commit.

Memories never cross projects; what holds everywhere goes in your profile (below). Anything
that looks like a credential is refused. `memory = false` turns memory and the profile off.

### Your profile

Beside each project's memories, MAGE keeps a short profile of you that every session in
every project gets: your role, preferences, how you like answers and how you work, and what
you expect of it. It's `USER.md` in MAGE's config folder (`~/.config/mage/USER.md`), one
fact a line.

- **The model keeps it** with the `user_profile` tool, in a turn or in the background
  review, and only from what you actually said: never guesses about you from the topic or
  tone, and not a one-off request unless you made it general ("always", "from now on").
- **It stays short:** at most 1,500 characters (about 300 words), so it's worth sending
  every time. When it's full, the model replaces or removes facts that matter less.
- **It's sent once per version:** with a session's first message, after compaction, and
  after it changes, rather than with every message.
- **You see it first in the Memory panel**, under About you: Enter on a fact removes it,
  and **Open USER.md** edits the file. Facts that try to steer or deceive the agent are
  refused, as with memories.
- **Global memories** saved before the profile existed move into it once, as far as they
  fit; the rest stay memories.
- The Claude Code, Antigravity, Grok Build and Muse Code providers don't get it: those
  programs keep their own memory.

### An outside memory service

MAGE can also use mem0, Zep or Honcho, set in your own config (a project's config can't
set one, so it can't send your memories elsewhere):

```toml
[memory_service]
kind = "mem0"                  # or "zep", "honcho"
api_key_env = "MEM0_API_KEY"   # or api_key = "..." (a password-manager reference works)
user = "me"                    # whose memory; workspace = "..." for Honcho
# base_url = "https://..."     # a self-hosted server
```

MAGE's own memory stays the record. Whatever `remember` saves is also sent to the
service, and before each request what the service finds for it (within a few seconds)
goes to the model alongside MAGE's memories, marked as the service's; `recall` searches
it too. The services are memory across everything you do, not one project. Builds
without `cloud` leave them out.

## Learning

MAGE gets better at a project as you use it. Facts go in memories; procedures go in
skills that MAGE writes and improves itself.

- **Skills from experience.** With the `skill_manage` tool the model creates a skill
  (`.mage/skills/<name>/SKILL.md`, or `~/.config/mage/skills` for one useful anywhere)
  when it works out a workflow that will come up again. It patches a skill it loaded
  that turned out wrong or missing steps (a patch still finds its text when the
  indentation or spacing differs), and adds or removes support files (`references/`,
  `templates/`, `scripts/`). Several changes can go in one call that succeeds or fails
  as a whole. It changes only the project's and your own skill folders, never a
  plugin's.
- **Nothing that steers later sessions.** Whatever is saved reaches every session that
  loads it, so memories and skills that try to override the agent's instructions, keep
  something from you, pipe downloads into a shell, read credential files, send secrets
  away, or hide text in invisible characters are refused, like credentials are.
- **A background review.** After 10 of your turns without a memory saved, or 10 model
  requests without a skill written (counted per session, across restarts), MAGE looks
  back over the conversation once the answer is in. The review can replay the history and consume input tokens.
  For MAGE-managed turns, reviews default to off unless you configure a local helper. It may only save memories and create or patch skills
  (it has to load a skill before patching it, and it never deletes one). Your next
  message stops it. What it changed shows as one line in the transcript, and its cost
  counts in the session's.
- **Review what it learned.** New and changed skills wait in the Memory panel beside
  memories. Enter opens keep, open SKILL.md, open the session it came from, or archive.
- **`/learn [what to keep]`** asks the model to turn this session into a skill now.
- **Earlier sessions.** `search_sessions` finds the messages in this project's past
  conversations that contain some words (parts of words match too), grouped by session
  and limited by date if asked, then reads the messages around a match. It returns the
  messages themselves, not summaries.
- **Tidying.** Skills MAGE created that nobody has used for 30 days (loaded by the
  model or run as `/name`) move to `.archive` beside them. Discovery skips that folder; move a skill back to restore it.

```toml
learning = true              # enable background reviews explicitly
learning_memory_turns = 10   # user turns without a memory before a memory review
learning_skill_steps = 10    # model requests without a skill before a skill review
skill_archive_days = 30      # 0 keeps learned skills forever
```

Headless runs (`mage run`) skip the review unless you pass `--learn`. Then the run
waits for it before exiting, and with `--format json` the `done` line comes last, its
cost including the review's.

## Custom commands

Markdown files in `.mage/commands/` or `.claude/commands/` (in the project) and
`~/.config/mage/commands/` or `~/.claude/commands/` become slash commands. The body
is the prompt, with `$ARGUMENTS` for everything after the command and `$1`, `$2`... for
single words; frontmatter can set `description` and `argument-hint`. Subfolders add
`:` segments (`commands/db/migrate.md` is `/db:migrate`), and plugin commands are
`/plugin:name` (or just `/name` when nothing else uses it).

As in Claude Code, `` !`git status` `` in a command runs and its output takes its place.
Only what your permission rules already allow runs (the safe list, your `allow` rules,
and the command's own `allowed-tools` frontmatter, e.g. `Bash(git diff:*)`), in the
sandbox when it's on; anything else is left as a note for the model.

## Subagents

The model can hand a self-contained job to a subagent with the `task` tool. A subagent
starts with a fresh context, its own instructions, tools and model, and returns one
report, so the main conversation stays small. Several `task` calls in one reply run at
the same time: up to `max_parallel_agents` (default 15) work at once, and the rest queue.

**Orchestration.** The main agent runs its subagents as a team:

- `task` waits for the report by default; with `run_in_background` the agent starts and
  the main agent carries on. Agents get short ids (`a1`, `a2`...) and optional names.
- `send_message` reaches a working agent at its next step: new information, a change
  of plan, an answer.
- Agents report back while they work with `message_main`: progress at milestones,
  findings to act on now, questions, blockers.
- `agent_status` shows each one's activity, steps, notes and report;
  `wait_for_agents` waits for reports (or, with `until: any_note`, the first note).
- `stop_agent` asks an agent to wrap up and report what it has, and stops it if it
  hasn't within 90 seconds (`force: true` stops it at once).
- Agents started by the same parent can message each other with `message_agent`. MAGE
  stamps who sent it, so one agent can't pass itself off as another; messages are capped
  at 40,000 characters.
- Teams survive restarts: each one is saved as it changes, and comes back when its
  session is reopened, with reports and notes intact. Agents that were still working
  show as interrupted; sending one a message resumes it from its saved transcript.
- Agents can start their own agents, down to `max_agent_depth` levels (default 2; 1
  means only the main agent starts them). Each agent sees and steers only the agents it
  started, and each level has its own `max_parallel_agents` slots.
- Before each turn the main agent is told what's working, new notes, and reports it
  hasn't read.
- Between its steps, finished reports, new notes and finished background commands reach
  the main agent as one combined update, so it can react mid-turn. A finished agent or
  a question that arrives as it wraps up keeps the turn going.
- If the session is idle when a subagent finishes or asks something, the window starts a
  turn so the main agent can act on it (`wake_on_background = false` turns this off).
  Headless runs wait for subagents still working at the end of a turn and carry on with
  their results, for up to `background_wait_secs` (default 600).

An agent exits once it has no more work and has reported. A message that arrives as
it finishes is handled first. The sidebar's Agents section lists the team with each
agent's state and latest activity; click one for its transcript.

**Built-in agents:**
- **`fork`:** a copy of the main agent that continues from the conversation so far, on
  the same model, to take one branch of the work. Its prompt only needs the branch. A
  fork can't fork again.
- **`explore`:** read-only codebase search. ChatGPT subscriptions and the OpenAI API
  default to `gpt-6-luna` on the same provider as the main conversation. Other
  providers use a smaller model when available, such as Haiku for Claude. A configured
  local helper takes priority over the default. To override either choice, pick
  "Explorer model" in Settings (`ctrl-,`) or set
  `explorer_model = "provider/model"` in the config.
- **`general`:** can do anything the main agent can, except start subagents. It uses
  the main agent's model.

Only `explore`, and your own agents whose file says `model: small`, use the explorer
model. Every other subagent runs on the main model unless its file names one.

### Spreading agents across servers

When you run the same model on more than one server, say two vLLM nodes, MAGE can
share the agents out between them. Turn on **Spread agents across servers** in Settings
→ Agent. Each new agent then starts on whichever of those servers has the least work,
and stays there for its whole life, so the prompt cache that server keeps for it stays
warm. Your own conversation counts as one agent on its server, so agents go to the
others first; a tie goes to the server the agent asked for. A `fork` always stays with
the conversation it continues.

The pool picks its servers itself: the local providers (`local = true`) whose model
another local provider also runs, by the model's name. Servers that don't answer when
MAGE starts are left out. Found this way, only servers whose model has the same name
stand in for each other, so a small model on its own server is never swapped for a big
one. Under **Servers in the pool (advanced)**, tick or untick servers to choose by hand;
**Automatic** goes back. Servers ticked by hand all stand in for each other whatever
their models are called (`qwen4` on one, `qwen4-35b` on another), so tick only servers
that run the same model. The agent list shows which server each agent started on. In
the config:

```toml
[pool]
enabled = true
# Without members the pool picks its servers itself; listed ones all stand in for each other.
members = ["node-a/qwen4-35b", "node-b/qwen4-35b"]
```

The count is of MAGE's own agents, from every tab of one MAGE. Other programs using the
same servers aren't counted.

**Your own agents** are markdown files in `.mage/agents/`, `.claude/agents/` or
`~/.config/mage/agents/`. Claude Code's agent files work as they are:

```markdown
---
name: reviewer
description: Reviews a diff for bugs. Use after making changes.
tools: Read, Grep, Glob, git_diff
model: haiku
isolation: worktree
---
You are a careful reviewer...
```

`model` is optional. Leave it out (or write `inherit`) to use the main model, or use
`small` for the explorer model, `haiku`, `sonnet` or `opus`, or any `provider/model`.
`isolation` is optional too; see below.

**In the transcript,** each subagent shows a live status line, and once finished it
links to its full transcript, which opens read-only in a tab.

**Isolation.** An agent with `isolation: worktree` edits in a temporary git worktree
that starts from your current files. Its changes come back as a patch to review and
apply, so parallel agents can't overwrite each other or your work.

**Limits:**
- Subagents ask for approval through the same card as the main agent.
- Each one stops after `subagent_max_steps` model requests (default 60).
- Their tokens count toward the session's cost.
- Interrupting the turn stops the agents it was waiting for; background agents keep
  going until they report, are stopped, or the tab closes.

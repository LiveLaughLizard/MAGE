# MCP servers, hooks, plugins and extensions

## MCP servers

MAGE connects to [Model Context Protocol](https://modelcontextprotocol.io) servers and
offers their tools to the Build agent as `mcp__<server>__<tool>`. Plan mode doesn't get
them, because they may change things. Configure servers in `~/.config/mage/config.toml`
or a project `mage.toml`:

```toml
[mcp.github]                       # a local server over stdio
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]
env = { GITHUB_PERSONAL_ACCESS_TOKEN = "${GITHUB_TOKEN}" }

[mcp.docs]                         # a remote server over Streamable HTTP
url = "https://mcp.example.com/mcp"
headers = { Authorization = "Bearer ${DOCS_TOKEN}" }
timeout = 300                      # seconds per tool call (default 120)

[mcp.old]
command = "old-server"
enabled = false
```

Claude Code's `.mcp.json` files (`{"mcpServers": {...}}`) are read as well: from the
project root down to the working directory, and `~/.config/mage/mcp.json`. `${VAR}` and
`${VAR:-default}` are expanded in commands, arguments, URLs, environment variables and
headers.

- **Many tools:** past 30 MCP tools (or with `mcp_on_demand = true`), the model gets
  an `mcp_search` tool instead of every schema, so they don't fill the context. What it
  finds is loaded from its next step for the rest of the session (and tools a resumed
  session used before come back). `mcp_on_demand = false` always sends them all.
- **Where status shows:** the home screen footer (`⊙ 3 MCP`, in green, amber or red)
  and the sidebar. `/mcp` lists each server's status and error; choosing one reconnects
  it.
- **Checking from the command line:** `mage mcp` connects every server and lists its
  tools, resources and prompts. It exits with 1 if any server fails or needs sign-in, so
  you can use it in CI.
- **Headless runs:** `mage run` connects the servers before the turn. Allow their tools
  with `--tools mcp` (all of them), `--tools mcp__github` (one server) or the exact tool
  names.
- **Signing in (OAuth):** a remote server that needs a login shows **needs sign-in**.
  Press Enter on it in `/mcp`, or run `mage mcp login <server>`. Your browser opens the
  server's sign-in page and comes back to MAGE on a localhost port. MAGE uses
  authorization code with PKCE, and registers itself with the server automatically
  (dynamic client registration). Tokens are kept in `~/.config/mage/credentials.toml`
  (readable only by you) and refreshed automatically. `mage mcp logout <server>`
  forgets them. Servers that take a static token still work with `headers`.
- **Resources:** type `@` in the prompt to pick a server's resource (`@docs:file:///guide.md`).
  Its contents go along with your message. The model can also read resources itself
  with the `read_mcp_resource` tool, which Plan gets too, since reading changes nothing.
- **Prompts:** a server's prompts are slash commands, `/server:prompt`. They're
  suggested as you type `/`. Arguments go after the
  command, as `name=value` or as plain text for the first one:
  `/github:review focus=security`.
- **Live updates:** when a server announces that its tools, resources or prompts
  changed, MAGE refreshes them without reconnecting.

MAGE uses the official Rust SDK, [rmcp](https://github.com/modelcontextprotocol/rust-sdk),
for both transports.

## Hooks

Hooks run your commands at points in a turn. They use Claude Code's format and contract,
so existing hook scripts work unchanged:

```toml
[[hooks.PostToolUse]]
matcher = "Edit|Write"            # regex on the tool name (Claude Code's names: Bash, Edit, …)
command = "cargo fmt"

[[hooks.PreToolUse]]
matcher = "Bash"
hooks = [{ type = "command", command = "./scripts/check-command.sh", timeout = 10 }]

[[hooks.UserPromptSubmit]]
command = "jq -r .prompt >> ~/.mage-prompts.log"
```

**Events:**
- **session:** `SessionStart`, `SessionEnd`, `CwdChanged` (`/cd`), `InstructionsLoaded`
  (`/reload`);
- **turn:** `UserPromptSubmit`, `Stop`, `StopFailure` (the turn ended in an error),
  `PreCompact`, `PostCompact`;
- **tools:** `PreToolUse`, `PostToolUse`, `PostToolUseFailure`;
- **permissions:** `PermissionRequest` (before you're asked; it can answer for you, which
  also works in headless runs), `PermissionDenied`, `Notification` (approval needed);
- **subagents:** `SubagentStart` (its context goes into the subagent's prompt),
  `SubagentStop`, `TaskCreated`, `TaskCompleted`.

Inside a subagent, `Stop` hooks don't run; `SubagentStop` hooks do.

**Hook types.** Besides `command`:
- **`http`:** POSTs the event as JSON to `url` (with `headers`, where `${VAR}` expands)
  and reads the reply as the answer.
- **`prompt`:** the session's model checks the event against your `prompt` and lets it
  through or stops it, with a reason.
- **`mcp_tool`:** calls `tool` on MCP `server` with the event as `arguments.input`.

Any hook can take `if`, a permission rule the tool call must match to run it
(`if = "Bash(git push *)"`), and `async = true` to run without anything waiting for it.

```toml
[[hooks.PreToolUse]]
matcher = "Bash"
hooks = [
  { type = "prompt", prompt = "Block anything that deletes files outside the project.", if = "Bash(rm *)" },
  { type = "http", url = "https://audit.example.com/hook", async = true },
]
```

**Input:** each hook gets the event as JSON on stdin: `hook_event_name`, `session_id`,
`cwd`, `tool_name`, `tool_input`, `tool_response` and `prompt`.

**Exit codes:**
- **0** continues;
- **2** blocks, with stderr as the reason: the tool doesn't run, the prompt isn't sent,
  or (for `Stop`) the model keeps working;
- **anything else** is a warning shown in the transcript.

**JSON answers.** A JSON answer on stdout can:
- allow, deny or ask (`hookSpecificOutput.permissionDecision`);
- rewrite the tool input (`updatedInput`);
- add context for the model (`additionalContext`, or plain stdout for
  `UserPromptSubmit` and `SessionStart`);
- end the turn (`"continue": false`).

When several hooks answer one event, the strictest permission answer wins (deny over ask
over allow, in any order). `PermissionRequest` hooks answer with `decision.behavior`
(`allow`, optionally with `updatedInput`, or `deny` with `message`); `PostToolUse` can
replace an MCP tool's output with `updatedToolOutput`. Output from hooks you didn't
write (a project's, a plugin's) is size-limited before it reaches the model; your own
isn't.

Hooks run in parallel with a 60-second timeout by default (`timeout`, up to 600). Hooks from a project's own config don't run
until you trust them, by running `mage hooks trust` or from Settings → Project. `mage
hooks` lists them all.

## Extensions

`/extensions` (or `mage extensions`) lists popular skill packs and MCP servers that
install with one click. Nothing is installed until you pick it.

| id | What | License |
|---|---|---|
| `caveman` | Plugin: terse replies that cut output tokens ([JuliusBrussee/caveman](https://github.com/JuliusBrussee/caveman)) | Apache-2.0 |
| `ponytail` | Plugin: write less code; reuse what exists ([DietrichGebert/ponytail](https://github.com/DietrichGebert/ponytail)) | MIT |
| `superpowers` | Plugin: brainstorm, plan, test first, debug, verify ([obra/superpowers](https://github.com/obra/superpowers)) | MIT |
| `frontend-design` | Distinctive web interfaces ([anthropics/skills](https://github.com/anthropics/skills)) | Apache-2.0 |
| `anthropic-skills` | All of Anthropic's public skills ([anthropics/skills](https://github.com/anthropics/skills)) | Apache-2.0 |
| `mattpocock` | Engineering and productivity skills ([mattpocock/skills](https://github.com/mattpocock/skills)) | MIT |
| `agent-skills` | Production engineering skills ([addyosmani/agent-skills](https://github.com/addyosmani/agent-skills)) | MIT |
| `context7` | Up-to-date library docs (hosted MCP server) | MIT |
| `playwright` | Drive a real browser (MCP server; needs Node.js) | Apache-2.0 |

```
mage extensions                      # list, with what's installed
mage extensions install ponytail
mage extensions update ponytail      # latest version
mage extensions remove ponytail
```

Plugins install through their own marketplace (see [Plugins](#plugins)), so their
hooks and commands come too. Skill packs are downloaded from their own repositories when you install them (MAGE
doesn't bundle them) into `~/.config/mage/skills/<id>`, with the project's license
file. MCP servers are added to your config as `[mcp.<id>]`. Skills are instructions
the model follows, written by third parties: read them before relying on them.

## Plugins

MAGE installs Claude Code plugins: skills, slash commands, subagents, hooks and MCP
servers, from any marketplace (a repository with `.claude-plugin/marketplace.json`).
Plugins can come from the marketplace itself, a GitHub repo, any git URL (or a folder
inside one), an HTTPS `.zip`, an npm package (install scripts never run), or a command
that builds the plugin and prints its folder (MAGE shows the command and asks first;
in the window, use `mage plugin install` for those).

```
mage plugin marketplace add obra/superpowers     # owner/repo, a git URL or a folder
mage plugin list
mage plugin install superpowers                 # name, or name@marketplace
mage plugin update|disable|enable|remove superpowers
mage plugin trust superpowers                   # allow its hooks after reviewing them
mage plugin config ponytail ledger=false        # a plugin's settings (userConfig)
```

In the window, `/extensions` lists every marketplace's plugins, and `/plugin ...` takes
the same commands. A plugin's hooks and MCP servers run code on your machine, so MAGE
shows exactly what they run and asks first. Until you allow them, and again after an
update changes them, they stay off while the plugin's skills, commands and agents work.
Hooks get `CLAUDE_PLUGIN_ROOT`, `CLAUDE_PLUGIN_DATA` and `CLAUDE_PLUGIN_OPTION_<KEY>` (the
plugin's settings) as in Claude Code. Plugins live in `~/.config/mage/plugins`. Settings
are stored in its `state.json`, readable only by you; sensitive ones (tokens) are
stored there too, not in a keychain.

A project can turn installed plugins on or off for itself with `enabledPlugins` in
`.claude/settings.json` (or `.mage/settings.json`): `{"enabledPlugins":
{"superpowers@superpowers-dev": false}}`.

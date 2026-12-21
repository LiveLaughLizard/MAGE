<p align="center">
  <img src="assets/brand/mage-logo.png" alt="MAGE: Matrix AGEnt" width="420">
</p>

<h3 align="center">Magic is just advanced engineering.</h3>

<p align="center">
  A fast, native coding agent with a GPU-rendered interface that works like a terminal agent.<br>
  Point it at a project and it reads, searches, edits, builds and tests: with any model, in a window or in CI.
</p>

---

**MAGE** is written in Rust on [GPUI](https://www.gpui.rs), the UI framework behind
the Zed editor. Launch it from a project directory (or pass `-C <dir>`) and it works
there, like `claude` or `opencode` do in a terminal:

- **Knows your project.** Reads `AGENTS.md` (and `CLAUDE.md`), loads skills, and keeps
  memories between sessions.
- **Does the work.** Runs shell commands in a sandbox, edits files, searches code,
  browses the web, and hands jobs to subagents. Build mode has full tools; Plan mode
  only reads.
- **Any model.** Anthropic, OpenAI, Gemini, Bedrock, Vertex AI, Azure, OpenRouter,
  Groq, xAI, Mistral, Qwen, Kimi, Z.ai, DeepSeek, Ollama, LM Studio and any
  OpenAI-compatible server.
- **Safe by default.** Every tool call is checked against permission rules, and
  shell commands run in a sandbox that can only write inside the project.
- **Extensible.** MCP servers, Claude Code hooks and plugins, custom commands and
  one-click extensions.
- **In a window, a browser or CI.** Tabs, a terminal pane, voice and a kanban in the
  window; `mage serve` for a browser or phone; `mage run "<prompt>"` for scripts.

## Install

Download the archive or AppImage for your system from the
[releases](https://github.com/LiveLaughLizard/mage/releases) and put `mage` on your
PATH, or with Nix:

```sh
nix run github:LiveLaughLizard/mage            # try it
nix profile install github:LiveLaughLizard/mage
```

`mage update` installs new releases. Other platforms, build types and building from
source: [Installing and building](docs/install.md).

## Getting started

1. Run `mage` in a project directory (or `mage -C ~/code/app`).
2. Click **Connect a provider**, pick one and paste its key. Environment variables such
   as `ANTHROPIC_API_KEY` or `OPENAI_API_KEY` work too.
3. Type what you want done and press enter.

`ctrl-,` opens Settings, `ctrl-x h` lists the keys, and `mage run "fix the failing
tests"` does a turn without a window.

## Documentation

| Page | What's in it |
|---|---|
| [Installing and building](docs/install.md) | Downloads, Nix, updating, building from source, and the build types (no Chinese services, US only, air-gapped). |
| [Providers and models](docs/providers.md) | Connecting providers, reasoning effort, fallback models and keys, password managers, asking several models at once, model tuning, the prompt cache. |
| [Using the window](docs/window.md) | Keys, the prompt, the terminal pane, keybindings, Settings, images and mentions, voice, the visualizer, cost and logs, usage. |
| [Sessions](docs/sessions.md) | Long conversations and compaction, undo and rewinding, exporting and moving sessions, profiles. |
| [Tools](docs/tools.md) | What the model can use: files, git, code intelligence, web search, the browser, scripts, background commands, images and video, desktop control. |
| [Instructions, memory, skills and subagents](docs/memory-and-skills.md) | `AGENTS.md`, skills, memories, learning from sessions, custom commands, subagents and teams. |
| [Permissions, the sandbox and policy](docs/permissions.md) | Permission modes and rules, the sandbox, running commands elsewhere, the network allow list, organisation policy. |
| [MCP servers, hooks, plugins and extensions](docs/extending.md) | Connecting MCP servers, hooks, Claude Code plugins, one-click extensions. |
| [Headless, batch, scheduled and remote use](docs/automation.md) | `mage run` and CI, answering approvals from a program, batch runs, scheduled jobs, the web UI. |
| [Embedding MAGE in Rust](docs/embedding.md) | Use the agent loop without GPUI, stream events and approve host tools. |
| [Kanban](docs/kanban.md) | The built-in kanban, sharing boards through a server, and running one. |
| [Development](docs/development.md) | Working on MAGE itself, the mock provider, and evals. |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for setting up, testing and sending changes.
Security problems go through the [security policy](SECURITY.md), not public issues.

## Code of Conduct

Taking part in MAGE's issues, pull requests and discussions means following the
[Code of Conduct](CODE_OF_CONDUCT.md). It's based on the Contributor Covenant 3.0,
with one notable change: most of MAGE is written by AI, and AI-generated contributions
are welcome.

## License

[MIT](LICENSE). Release binaries also carry the licenses of the libraries they include.

# Providers and models

[Desktop Assist](assist.md) uses a separate, explicitly configured visual
planner. A chat provider selection does not authorize sharing a screenshot.

## Providers

The easiest way to connect one is in the app. Click **Connect a provider** on the home
screen, or open Settings (`ctrl-,`) and its **Providers** section (also `/connect`, or a
"Connect…" row in the model picker). It lists every provider with its status.
Pick one to see:

- links to its key or console page, which open in your browser;
- the fields it needs: API key (masked), endpoint, region, project or AWS profile;
- **Test connection** and **Save** buttons;
- for Vertex AI and AWS SSO, a **Sign in** button that runs `gcloud auth login` or
  `aws sso login --profile …`, which finish in your browser.

Keys are saved to `~/.config/mage/credentials.toml` (mode 600) and other settings to
`~/.config/mage/config.toml`. **Disconnect** removes them. The dialog works with the
mouse or the keyboard: ↑↓ to choose, Enter or Tab to edit, Enter to save, `ctrl-t` to
test, Esc to go back.

Environment variables work too, which suits CI. The model is `provider/model`:
`-m anthropic/claude-opus-5-5`, `-m ollama/qwen3-coder`, `-m openrouter/x-ai/grok-4`.

| Provider | id | Credentials |
|---|---|---|
| Anthropic | `anthropic` | `ANTHROPIC_API_KEY` (or `ANTHROPIC_AUTH_TOKEN`), optional `ANTHROPIC_BASE_URL` |
| Amazon Bedrock (Claude, Messages API) | `bedrock` | `AWS_BEARER_TOKEN_BEDROCK`, an AWS profile (`AWS_PROFILE`; static keys or SSO), or `AWS_ACCESS_KEY_ID`/`AWS_SECRET_ACCESS_KEY`(/`AWS_SESSION_TOKEN`); `AWS_REGION` |
| Google Vertex AI (Claude) | `vertex` | `GOOGLE_CLOUD_PROJECT` (or `ANTHROPIC_VERTEX_PROJECT_ID`), `CLOUD_ML_REGION` (default `global`); token from `GOOGLE_OAUTH_ACCESS_TOKEN` or `gcloud auth print-access-token` |
| Microsoft Foundry (Claude) | `foundry` | `ANTHROPIC_FOUNDRY_API_KEY`, `ANTHROPIC_FOUNDRY_RESOURCE` (or `ANTHROPIC_FOUNDRY_BASE_URL`) |
| OpenAI | `openai` | `OPENAI_API_KEY`, optional `OPENAI_BASE_URL` |
| Azure OpenAI | `azure` | `AZURE_OPENAI_API_KEY`, `AZURE_OPENAI_ENDPOINT`, `AZURE_OPENAI_DEPLOYMENTS` (comma-separated) |
| Google Gemini | `google` | `GEMINI_API_KEY` or `GOOGLE_API_KEY` |
| OpenRouter, Groq, xAI, Mistral, Together, Fireworks | `openrouter`, `groq`, `xai`, `mistral`, `together`, `fireworks` | `<NAME>_API_KEY` |
| Qwen (Alibaba Cloud Model Studio) | `qwen` | `DASHSCOPE_API_KEY`; China region: `DASHSCOPE_BASE_URL=https://dashscope.aliyuncs.com/compatible-mode/v1` |
| Kimi (Moonshot AI) | `kimi` | `MOONSHOT_API_KEY`; China: `MOONSHOT_BASE_URL=https://api.moonshot.cn/v1` |
| Z.ai / Zhipu (GLM) | `zai` | `ZAI_API_KEY` (or `ZHIPUAI_API_KEY`); China: `ZAI_BASE_URL=https://open.bigmodel.cn/api/paas/v4` |
| MiniMax | `minimax` | `MINIMAX_API_KEY`; China: `MINIMAX_BASE_URL=https://api.minimaxi.com/v1` |
| DeepSeek | `deepseek` | `DEEPSEEK_API_KEY` |
| Ollama, LM Studio | `ollama`, `lmstudio` | none; used when the server answers on its default port (`OLLAMA_HOST` to change) |
| Any OpenAI-compatible server (vLLM, llama.cpp, LiteLLM, TGI…) | `custom` | `MAGE_BASE_URL` (e.g. `http://gpu-box:8000/v1`), optional `MAGE_API_KEY` |

**Coding plans.** Subscription coding plans work with the plan's own key and endpoint.
In the connect dialog, pick the plan's Region button:

| Plan | Provider | Base URL |
|---|---|---|
| Z.ai GLM Coding Plan | `zai` | `https://api.z.ai/api/coding/paas/v4` |
| Kimi Code | `kimi` | `https://api.kimi.ai/coding/v1` (China: `https://api.kimi.com/coding/v1`), model `kimi-for-coding` |
| Alibaba Model Studio Coding Plan | `qwen` | `https://coding-intl.dashscope.aliyuncs.com/v1` (China: `https://coding.dashscope.aliyuncs.com/v1`), `sk-sp-` key |
| MiniMax Coding Plan | `minimax` | the normal MiniMax URL with the plan's key |

Without the dialog, set the provider's `*_BASE_URL` variable to the plan URL. ChatGPT, Claude,
Google AI, X and Muse plans have their own ways in (below); Copilot subscriptions can't be used.

### Use your ChatGPT plan

In Settings → Providers, choose **ChatGPT** and **Continue with ChatGPT** (or run `mage
providers login chatgpt`). ChatGPT opens in your browser; once you approve, eligible
requests in MAGE use your ChatGPT plan or credits balance instead of an API key. This is
OpenAI's official Sign in with ChatGPT for open-source apps. Pick a model under
`chatgpt/` in the model picker; the provider shows "Using ChatGPT plan" and your account.

For GPT reasoning models, MAGE sends skill descriptions once and puts the date and Git
branch after the reusable instructions. ChatGPT plan requests use the same session ID and
cache key across turns. When ChatGPT returns a routing token, MAGE reuses it for follow-ups
within that turn only. Each subagent uses its own transcript ID for routing and
shares the [input budget](sessions.md#provider-input-limits) with its parent.
Other Responses API endpoints keep a cache key based on the model,
instructions and tool names. OpenAI still decides which matching tokens to reuse.
MAGE uses the known GPT-6 model context windows for [automatic trimming and
compaction](sessions.md#long-conversations).

For all providers where MAGE runs the turn, automatic titles and background
learning are off by default. You can
opt in separately with `auto_title = true` and `learning = true`. To use a local
OpenAI-compatible model instead, start the server and set a top-level option,
for example `local_helper_model = "ollama/qwen3-coder"`. The provider must point
to localhost, 127.0.0.1 or ::1. This enables local titles, goal judging, learning
reviews and the small model for exploration. An explicit `explorer_model` takes
precedence for exploration. Explicitly disabled titles or learning stay off.
The helper can see session content, including tool results. Choose a server you
trust. A helper that cannot be reached may leave these tasks unfinished.

The original GPT-5, mini, nano and GPT-5 Codex use low effort by default. Newer models
keep their server default. Explicit effort settings map to the model's supported range;
for example, GPT-5.4 uses low for minimal and xhigh for max.

- **Manage usage** at [chatgpt.com/settings/usage](https://chatgpt.com/settings/usage). On
  Plus, the five-hour limit is shared with ChatGPT and your other apps. When you reach it,
  MAGE says so with that link.
- MAGE keeps the sign-in in `~/.config/mage/credentials.toml` (readable only by you) and
  renews it as it runs out. If OpenAI ends it, MAGE asks you to sign in again.
- **Disconnect** in the dialog (or `mage providers logout chatgpt`) signs out and asks
  OpenAI to revoke the sign-in.
- If your account can't use its plan in other apps, signing in says so; an OpenAI API
  key still works.

### Your Claude plan, through Claude Code

If [Claude Code](https://claude.com/claude-code) is installed and you've signed in to it
(run `claude` once), the `claude-code` provider uses it: `-m claude-code/opus`,
`claude-code/sonnet` or `claude-code/haiku`, or pick one in the model picker. MAGE
never switches to it on its own. MAGE runs your own, unmodified `claude`
program for each turn (`claude -p`), so usage comes out of your Claude plan under
Anthropic's terms for Claude Code, and MAGE never sees your Claude sign-in. An
`ANTHROPIC_API_KEY` in MAGE's environment isn't passed on, so the CLI uses your plan.

How it differs from the other providers:

- **Claude Code does the work.** Its own tools read, edit and run commands, and its
  steps show in MAGE as usual. MAGE's tools, skills, MCP servers and memory aren't
  used; Claude Code reads `CLAUDE.md` and its own settings.
- **Permissions are MAGE's.** When Claude Code needs permission for something, MAGE
  answers with its rules and approval card, in the permission mode of the moment. MAGE's
  sandbox doesn't apply to Claude Code's commands, so in normal mode anything not
  allowed by a rule asks. The Plan agent runs Claude Code in its plan mode.
- **Context stays in Claude Code.** Each MAGE session keeps its Claude Code session and
  resumes it (`claude --resume`), so a turn sends only your new message. When there's
  nothing to resume (the first turn, after switching from another model, after
  `/compact`), the conversation so far is sent once as context.
- Costs show as included in the plan; usage limits are Claude Code's.

### Your Google AI, X or Meta plan, through their coding CLIs

The same way, MAGE can run three other vendors' own coding programs on your plan. Install
the program and sign in to it once; then pick its provider in the model picker. None of
them becomes the default model on its own.

| Provider | Program | Your plan | How MAGE talks to it |
|---|---|---|---|
| `antigravity` | Antigravity CLI (`agy`), [install](https://antigravity.google/docs/getting-started) | Google AI Pro or Ultra | ACP (`agy acp`) |
| `grok-build` | Grok Build (`grok`), [install](https://docs.grok.com/build/overview) | The X Subscription | ACP (`grok agent stdio`) |
| `muse` | Muse Code (`muse`), [install](https://dev.meta.ai/docs/muse-code) | A Muse Code subscription | its session protocol (`muse serve`) |

They work like the Claude Code provider: the program does the work with its own tools,
its steps show in MAGE, its permission requests get MAGE's rules and approval card (MAGE's
sandbox doesn't cover them, so in normal mode anything not allowed by a rule asks), and
each MAGE session resumes the program's session. The model is `default` (the one set in
the program); MAGE asks for another name or reasoning level where the program offers the
choice, and says so when it doesn't. API keys in MAGE's environment (`GEMINI_API_KEY`,
`XAI_API_KEY`, `META_API_KEY`) aren't passed on, so the programs use your plan.

What each vendor's terms say:

- **Antigravity:** its [terms](https://antigravity.google/terms) list running the
  unmodified program in headless mode or behind another interface over ACP as supported
  use. (Gemini CLI no longer serves Google AI Pro, Ultra or free accounts; Antigravity CLI
  replaced it on June 18, 2026.)
- **Muse Code:** a subscription "works only through the Muse Code CLI while signed in",
  which is how MAGE uses it. Subscriptions start in **Contributor mode**, where Meta trains
  on what you send in return for more usage. MAGE turns it off for its sessions; set
  `muse_contributor_mode = true` to opt in. Don't send confidential code in Contributor
  mode.
- **Grok Build:** xAI documents its ACP server for tool integration, and its consumer
  terms don't restrict it. Those terms give xAI a broad licence to everything you send,
  your code included, so check the training setting in your Grok account.

OpenAI-compatible servers are asked for their model list (`GET /models`). `mage
providers` shows what's configured and `mage models` lists every usable model.

Self-hosted or extra providers go in the config file:

```toml
# ~/.config/mage/config.toml   (project overrides: .mage/config.toml or mage.toml)
model = "anthropic/claude-opus-5-5"
effort = "high"            # default, minimal, low, medium, high, xhigh, max
agent = "build"            # build or plan
theme = "dark"             # dark, light, or a theme in ~/.config/mage/themes
instructions = ["~/notes/house-style.md"]
skills = ["~/shared-skills"]

[provider.gpu]
kind = "openai"            # openai, anthropic, azure, bedrock, vertex
name = "GPU box (vLLM)"
base_url = "http://10.0.0.5:8000/v1"
api_key_env = ["GPU_BOX_KEY"]
models = ["Qwen/Qwen3-Coder-480B"]
reasoning = "none"         # effort (reasoning_effort), nested (reasoning.effort), none

[provider.bedrock]
region = "eu-west-1"
```

### Effort

Effort is sent the way each provider takes it:

- **Claude 4.6 and later:** adaptive thinking plus `output_config.effort`.
- **Older Claude models:** a thinking budget.
- **OpenAI-style APIs:** `reasoning_effort`.
- **OpenRouter:** `reasoning.effort`.

Choose it with `-e`, `ctrl-t`, `ctrl-x e` or `/effort`.

On the first-party Anthropic API, Claude Opus 5.5, Opus 5, Fable 5.1 and Sonnet 5.5
requests ask for the server-side refusal fallback (`fallbacks: "default"`).

## Fallback models and several keys

When a request fails for good (after its retries: an outage, overload, a quota, a bad
key), the turn carries on with the next model in `fallback`, with a note in the
transcript; the next turn starts with your chosen model again. A request refused for
what it said (HTTP 400 or 422) doesn't switch, since another model wouldn't fare
better.

```toml
fallback = ["anthropic/claude-sonnet-5-5", "zai/glm-5.4"]

[provider.openai]
api_keys = ["sk-…first", "sk-…second"]   # used in turn
```

A provider with several keys (`api_key`, `api_keys`, and every `api_key_env` variable
that's set) moves a request to the next key as soon as one hits its rate limit or
quota, instead of waiting.

## Keys in a password manager

Anywhere MAGE takes a key (a provider's `api_key` or `api_keys`, a key variable, an MCP
server's `env` and `headers`, the image and video services), you can name where the
secret lives instead of writing it down:

```toml
[provider.anthropic]
api_key = "op://Work/Anthropic/credential"      # 1Password (op read)

[provider.openai]
api_key = "bw://OpenAI"                          # Bitwarden: the password, or bw://Item/field

[mcp.github]
env = { GITHUB_PERSONAL_ACCESS_TOKEN = "pass://dev/github" }   # pass: the first line

[provider.zai]
api_key = "keyring://zai/me"                     # secret-tool, or the macOS keychain
```

Each is fetched the first time it's needed (the manager may ask you to unlock it) and
kept in memory for the rest of the run; nothing is written to disk.

## Asking several models at once

```toml
[mixture]
models = ["anthropic/claude-opus-5-5", "openai/gpt-5.2", "google/gemini-3-pro"]
aggregator = "anthropic/claude-opus-5-5"     # default: the session's model
```

With two or more models set, the model gets a `mixture` tool: it asks them all the same
question at once and has the aggregator weigh their answers into one, with each answer
under it. Good for hard design choices, a tricky bug's cause, or a second opinion on a
plan. The other models can't see the project or use tools, so the question carries
what they need. Each request is logged under its own model in `/stats`.

## Model tuning

MAGE adjusts to the model on the other end, read from its name (`openrouter/moonshotai/kimi-k2`
is Kimi), because models differ in what they're trained on and what their APIs accept.

- **Prompts.** Models other than Claude get a short block on acting rather than
  describing ("make the tool call in the same response; never end a turn on a
  promise"). GPT, GLM, Qwen, DeepSeek, Kimi, MiniMax, Mistral and Grok also get one on
  verifying (facts come from tools; done means every part is checked). Gemini gets its
  own working style, GPT-5 "lead with the outcome", Claude a note on comment density.
- **Edits.** GPT-5 and Codex edit with `apply_patch`, the patch format they're trained
  on (several files per patch, nothing written unless every hunk applies), instead of
  `edit`. Everyone else uses `edit`. Both find text whose quotes, dashes, indentation
  or spacing differ from the file, and a miss names the closest line. Review mode
  shows a patch file by file, hunk by hunk, and writes only the hunks you keep;
  language-server errors come back for every file it changed.
- **OpenAI's Responses API.** GPT-5 and Codex on api.openai.com talk to `/responses`:
  their encrypted reasoning comes back each turn (MAGE keeps the conversation, OpenAI
  doesn't store it), and `apply_patch` is a grammar-checked freeform tool. Set
  `responses = false` under `[provider.openai]` to use chat completions, or
  `responses = true` for another server that speaks it.
- **Qwen4 35B.** MAGE recognizes the generation and size in model IDs such as
  `qwen4-35b`, `qwen4:35b`, `Qwen4-Coder-35B` and `Qwen/Qwen4-35B-A3B-INT8`.
  `Nova` and `Nova-code` are aliases for the same profile. MAGE sends the original
  model ID to the server.
  On [vLLM](https://recipes.vllm.ai/Qwen/Qwen4-35B-A3B), use `low` for quick work,
  `high` for normal coding (also `default` and `medium`), and `xhigh` or `max` for
  harder tasks. `minimal` disables thinking (`reasoning_effort: "none"`).
  [Qwen's sampling settings](https://huggingface.co/Qwen/Qwen4-35B-A3B) are temperature
  1.0, top_p 0.95 and top_k 20. With thinking off they are 0.7, 0.8 and 20, with
  presence_penalty 1.5. The per-model overrides below still apply.

  This profile uses a shorter coding prompt and built-in tool descriptions without
  removing tools or changing their arguments. Project instructions and MCP tool help
  stay intact. The skill list shows up to 240 characters per description; put the
  trigger first. Loading a skill includes its full description if shortened.

  MAGE puts changing environment details last and replays this model's reasoning
  on tool follow-ups so the server can reuse the prefix. Set
  `replay_reasoning = false` under the provider to opt out. Actual cache hits depend
  on the server's prefix cache and routing.
- **Sampling.** For other models, recommended settings include Qwen 0.55
  and top_p 1, Gemini 1.0 and 0.95, Kimi 0.6 (1.0 when thinking), MiniMax 1.0 and 0.95,
  GLM 1.0. Claude and OpenAI's reasoning models get none, and never get them (even
  your own) where they refuse them: Claude from Opus 4.7 on, gpt-5 and the
  o-series. Set your own per model:

  ```toml
  [models."zai/glm-5.4"]
  temperature = 0.7
  top_p = 0.9
  top_k = 40     # where the API takes it
  ```

- **Reasoning.** GLM on Z.ai keeps its earlier reasoning (`clear_thinking: false`) and
  streams tool arguments. DeepSeek and Kimi get their reasoning back on every assistant
  turn, which they require. Gemini's output limit leaves room for its thinking. Older
  Claude thinks between tool calls (the interleaved-thinking beta). GPT-5 on OpenAI's
  API gets its instructions in the developer role and terser prose between calls.
- **Tool schemas.** Each provider gets schemas it accepts: Gemini's subset of JSON
  Schema, Moonshot's typed properties, plain property names for Anthropic (mapped back
  in the calls), `properties` on every object for llama.cpp. MCP tools work everywhere.
- **Tool call ids.** Rewritten to each provider's rules (Mistral's nine characters,
  Anthropic's character set, OpenAI's 40-character limit), and reused ids made unique.
  The rewrite is deterministic, so the prompt cache still matches.
- **Caching.** Claude, Kimi and Qwen through OpenRouter get cache markers, which they
  need to cache at all.
- **Repairs.** A tool called by another agent's name (`Bash`, `str_replace`, `read_file`)
  runs as MAGE's, and the model is told the right name. Arguments sent as a JSON
  string, in a code fence or with a trailing comma, numbers and yes/no as text, and
  `null` for optional values are fixed when the schema leaves no doubt.
- **Keeping the turn going.** A reply cut off by the output limit is continued (twice
  at most, without a recap). A reply other than Claude's that ends on "I'll now run the
  tests." without the call is asked for the call. The same call made three times in a
  row gets a warning with its result; the fifth isn't run.
- **Stalled streams.** A response that goes quiet fails after four minutes instead of
  hanging; reasoning models that think for a long time get five or ten. One that
  broke before anything arrived is sent again.
- **Learning from refusals.** When a provider refuses part of a request (a field it
  doesn't take, like `temperature` or `reasoning_content`; schema features its grammar
  compiler can't handle; images on a model that can't read them; thinking signed by
  another model), MAGE drops that part, sends the request again, and remembers it
  for that provider and model. Claude's signed thinking is never sent to a different
  Claude model in the first place.
- **Retries.** Rate limits, overload and server errors are retried with backoff,
  honouring `retry-after` and `x-should-retry`; a provider that stays overloaded gets
  longer waits, and network failures have their own budget. Quota and billing errors
  stop at once with a note that waiting won't help.
- **Output room.** The output limit asked for shrinks when the prompt leaves less
  room than that in the context window.

## Keeping the prompt cache warm

Providers keep a conversation's prompt cached for about five minutes; after a longer
pause the next message pays full price for the whole history. With

```toml
cache_warm_minutes = 30
```

a session that sits idle after a turn sends a tiny keep-alive request (the same
prompt, tools and history, asking for a one-word reply) every 4½ minutes, for up to
that many minutes. Each costs a cached read of the history plus a few tokens, and shows
in `/usage`. Off by default.

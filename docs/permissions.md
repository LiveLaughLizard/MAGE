# Permissions, the sandbox and policy

[Desktop Assist](assist.md) requires its own local review. A tool permission
or portal grant is not approval to send input to the currently focused window.

## Permissions and the sandbox

Every tool call is checked before it runs. The runtime decides, not the model.

| What | Default |
|---|---|
| Reading and searching the project | runs |
| Editing files in the project | runs (`edits = "ask"` to change it) |
| Anything outside the project | asks |
| Secrets (`.env`, keys, `~/.ssh`, `~/.aws`, MAGE's credentials) | refused for the file tools; shell commands that mention them ask |
| Shell commands | each part of a pipeline or `&&` chain is checked: known-safe ones (`ls`, `rg`, `git status`, `cargo test`, …) run; dangerous ones (`rm -rf`, `git push`, `sudo`, `curl`, …) ask; others ask, unless the sandbox is on |
| MCP tools | ask, once per server with "allow for this session" |

**Answering.** When something asks, a card appears above the prompt with the command
or diff:
- `y` allows it once;
- `a` allows it for the rest of the session, using the rule shown (e.g.
  `Bash(cargo test *)`);
- `A` always allows it, saving the rule to the project's `.mage/config.toml`;
- `n` or Esc denies it.

For shell commands, the preview shows the command itself. Scroll inside it to inspect
long scripts. The separate rule can match more than this command: choose **Allow once**
if you don't want to approve other matches.

A tab waiting for you shows `!`, and a desktop notification fires if MAGE isn't in
front.

**Rules** use Claude Code's syntax. Deny always wins, even in YOLO mode:

```toml
[permissions]
allow = ["Bash(npm run *)", "Edit(src/**)", "mcp__github", "WebFetch(domain:docs.rs)"]
ask   = ["Bash(git commit *)"]
deny  = ["Bash(git push --force*)", "Read(~/private/**)"]
edits = "allow"           # or "ask"
bash  = "ask"             # or "allow" for commands on neither list
```

**Modes** are in Settings → Agent (`ctrl-,`) and are slash commands too:
- **Normal**
- **Accept edits:** file edits in the project never ask.
- **Review edits** (`/review-edits`): every file change asks first, and the card shows it hunk
  by hunk. Untick the parts you don't want and press `p` (Apply selected); the model
  is told exactly which changes landed and which were rejected. When the model changes
  several files in one step, they come as one card, file by file.
- **YOLO:** everything runs without asking, except deny rules. The mode shows in red
  in the prompt bar.

**The sandbox** is on by default. Shell commands can write only to the project, `/tmp`
and package caches (`~/.cargo/registry`, `~/.cache`, `~/.npm`, …). The rest of the
system is read-only, and `~/.ssh`, `~/.aws`, `~/.gnupg`, cloud credentials and MAGE's
own keys can't be read. MAGE uses its **built-in sandbox** (Linux Landlock, so there's
nothing to install, on kernel 5.13 or later). On older kernels it uses
[bubblewrap](https://github.com/containers/bubblewrap) if installed, and otherwise asks
before commands.

On Windows, commands run as you but at **low integrity**, with your privileges
dropped. Windows doesn't let a low-integrity program change anything labelled higher,
and everything is by default, so commands can write only to the project, the package
caches and a shared `mage-sandbox` temporary folder, which MAGE labels low the first
time (that label stays on those folders). It's weaker than on Linux and macOS:
- Commands can still *read* everything you can, keys and credentials included.
- Windows can't cut a program off the network without administrator rights, so with
  sandbox network blocked, MAGE doesn't sandbox commands on Windows and asks before
  them instead.
- Git Bash keeps some state in memory shared by every Git Bash you run. When you have
  one open, MAGE lowers that state's label so the sandboxed one can start, which
  means sandboxed commands share it with your Git Bash windows (it includes Git
  Bash's list of mounted folders). It also means `/tmp` may be your Git Bash's, which
  sandboxed commands can't write; `TMPDIR`, `TEMP` and `TMP` point to the sandbox's
  own temporary folder, and `mktemp` uses it.

MAGE checks once at startup that the sandbox works; if it doesn't, it asks before
commands outside the safe list.

When a sandboxed command reports a denied write to your home directory outside the
project on standard error, MAGE gives the model one reply without tools to explain
what you can run yourself. Reading a file that mentions a sandbox block leaves
tools available.

Because the sandbox confines them, unknown commands don't need to ask. Settings →
Sandbox has:
- **Sandbox: on / off**
- **Sandbox: allow / block network access.** Network is allowed by default so builds
  can fetch dependencies.

Both choices are remembered. The sidebar's Safety section shows the current mode and
sandbox.

**Headless.** `mage run` can't ask anyone, so anything that would need approval is
refused, and the model is told why. Flags:
- `--permission-mode accept-edits` lets edits through without asking.
- `--permission-mode auto` is YOLO, for throwaway CI containers.
- `--sandbox off` turns the sandbox off, for containers without user namespaces.

**Builds for strict environments.** `just build-strict` builds without the `yolo`
feature, so there's no YOLO mode and no `--permission-mode auto`, and with
`force-sandbox`, so the sandbox can't be turned off and shell commands are refused if
no sandbox is available. A human stays in the loop for every risky action.

## Running commands elsewhere

Shell commands can run in a container or on another machine instead of this one (in
your own config; a project's config can't change it):

```toml
[shell]
backend = "docker"       # a fresh container per command, the project mounted at the same path
image = "rust:1.100"
network = false          # no network inside

# backend = "docker"; container = "dev"            # or run in a container that's up
# backend = "podman"                               # the same, with Podman
# backend = "ssh"; host = "me@build-box"; remote_dir = "/srv/app"
# backend = "modal"; image = "python:3.13"; gpu = "a10g"  # a fresh Modal container per command
# backend = "modal"; sandbox = "sb-abc123"; remote_dir = "/work"  # or a running sandbox
```

Containers run as you, so the files commands make are yours, and the file tools see
the same files the commands do. Over SSH, commands run in the remote copy of the
project (keep it in step with a shared filesystem or a sync tool); the file tools work
on this machine's. Modal uses its `modal` command (install it and sign in first): a
fresh container gets a copy of the project uploaded to `/mnt/<folder>` with each
command, and what the command changes there is thrown away, which suits tests and GPU
jobs. Large build folders are uploaded too; set `upload = false` (and `volumes`, or a
`remote_dir`) to work from a Modal volume instead, or use a running `sandbox`, where
changes stay. Builds without `cloud` have no Modal backend. The model is told where its commands run, the sidebar shows it, and
permission rules apply as before; the container (or the other machine) takes the place
of the sandbox.

## Network: a proxy and an allow list

In your own config (a project's config can't change these):

```toml
[network]
proxy = "http://proxy.corp:3128"                 # send mage's traffic through a proxy
allow = ["api.anthropic.com", "*.github.com"]    # and let it reach only these hosts
```

With `allow`, MAGE runs a small filtering proxy on localhost that passes only the
listed hosts (`*.example.com` covers the domain and its subdomains) and refuses the
rest, with a note saying which host was blocked. MAGE's own requests go through it, and
so do the commands it runs, MCP servers and git, through `HTTPS_PROXY` and
`HTTP_PROXY`. Programs that ignore those variables aren't held back by them: for those,
keep the sandbox's network off. Local addresses never go through a proxy.

## Organisation policy

An administrator can put a policy in `/etc/mage/policy.toml` (`/Library/Application
Support/mage/policy.toml` on macOS, `%ProgramData%\MAGE\policy.toml` on Windows). It
applies over every other setting: its settings win, its `[permissions] deny` rules can't
be undone, its `[network]` section limits traffic, and `[policy]` turns things off:

```toml
[policy]
providers = ["anthropic", "bedrock"]          # the only model providers
disable = ["yolo", "web_ui", "browser", "plugins", "mcp", "media", "schedule", "web", "execute"]
require_sandbox = true                        # shell commands always sandboxed
message = "Ask #it-help to change these."     # shown when something is refused

[permissions]
deny = ["bash:curl *", "edit:/etc/**"]
```

`disable` takes tool names and the groups shown: `web` is fetching and searching the
web, `media` image and video generation, `plugins` installing plugins and extensions.
What's off isn't offered to the model, and is refused with the policy's message if it's
asked for anyway. A policy that doesn't parse turns everything it could limit off.

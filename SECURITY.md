# Security Policy

MAGE is a coding agent: it runs shell commands, edits files and talks to model
providers on your behalf. We take bugs that weaken its safety controls seriously,
and we're grateful for reports.

## Supported Versions

Only the latest release, and `main`, get security fixes. If you're on an older
version, please update before reporting, in case it's already fixed.

| Version         | Supported |
| --------------- | --------- |
| Latest release  | Yes       |
| `main`          | Yes       |
| Older releases  | No        |

## Reporting a Vulnerability

**Please don't report security problems in public issues, pull requests or
discussions.**

Report them privately through GitHub instead: go to this repository's
**Security** tab and choose **Report a vulnerability**
(https://github.com/LiveLaughLizard/MAGE/security/advisories/new). Only you and the
maintainers can see the report.

Useful things to include:

- What the problem is, and what an attacker could do with it.
- The MAGE version (`mage --version`), your OS, and the build type, if not the
  default.
- Steps to reproduce: a config, a prompt, a repository layout, or the tool calls
  involved. The scripted mock provider (`examples/mock_provider.rs`) is a good way
  to make a reproduction that doesn't depend on a particular model.
- Whether the permission mode, sandbox or organisation policy affect it.

You can use AI to find, write up or reproduce an issue; that's welcome here, as in
the rest of the project. Please check the report yourself before sending it, though,
because unverified reports take a long time to triage.

## What to Expect

- An acknowledgement within **2 weeks**.
- An initial assessment (accepted, need more information, or not a vulnerability)
  within **4 weeks**.
- For an accepted report, a fix released as soon as we can, and a GitHub security
  advisory crediting you, unless you'd rather not be named.

Please give us a reasonable chance to release a fix before you disclose anything
publicly. We aim for 90 days at most, and we'll keep you updated along the way.

## Scope

**In scope:** problems in MAGE itself, for example:

- **Escaping the sandbox:** a command run in the sandbox writing outside the project
  and the allowed folders, or reaching the network when the network is blocked.
- **Getting around permissions:** a tool call that should ask, or be denied by a
  rule or by organisation policy, running without asking. Examples are a shell
  command split or quoted so its parts aren't checked, or an edit outside the
  project that doesn't ask.
- **Leaking secrets:** API keys, `.env` files, SSH keys or other files MAGE treats
  as secret being read without asking, sent to a model, written to logs, or kept
  in undo snapshots.
- **Prompt injection that skips approval:** content in a repository, web page, tool
  output or MCP server leading MAGE to take an action that should have needed your
  approval, without asking.
- **The web UI, the kanban server, `mage serve`, the update check and hooks:**
  authentication, cross-origin or remote-access problems, hooks from an untrusted
  project running, and updates that could be tampered with.

**Out of scope:**

- What happens in **YOLO mode**, or after you allowed an action (once, for the
  session, or always). Those modes run without asking by design.
- What a model chooses to do with the permissions you gave it, unless MAGE's own
  checks failed.
- Vulnerabilities in model providers, MCP servers, language servers or other
  third-party software. Report those to their maintainers. If MAGE uses one
  unsafely, though, that's in scope.
- Problems that need an attacker to already control your account, your config
  files or your machine.
- Denial of service against your own local MAGE, such as a huge repository making
  it slow.

Not sure whether something counts? Report it privately anyway, and we'll sort it
out.

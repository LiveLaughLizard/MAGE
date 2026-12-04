# Contributing to MAGE

Thanks for helping out. Bug reports, fixes, features, docs and tests are all welcome.

Most of MAGE is written by AI, and contributions written with AI are welcome too:
use whatever tools you like, MAGE included. What matters is that the change works,
is tested, and that you understand it well enough to answer questions about it.

Taking part means following the [Code of Conduct](CODE_OF_CONDUCT.md). **Security
problems** don't go in public issues: see the [security policy](SECURITY.md).

## Reporting bugs and asking for features

[Open an issue](https://github.com/LiveLaughLizard/MAGE/issues/new). For a bug,
include:

- what you did, what you expected, and what happened instead;
- the MAGE version (`mage --version`), your OS, and the provider and model;
- anything from the log (`~/.local/state/mage/`, one file a day). `MAGE_LOG=debug`
  gives more detail. Check it for keys and private paths before you paste it.

For a large feature, open an issue to talk it over before you write much code.

## Getting set up

MAGE is one Rust crate built on [GPUI](https://www.gpui.rs). The easy way to get
everything it needs is the Nix dev shell:

```sh
nix-shell          # or: nix develop
cargo build
just dev           # open the window from a debug build
```

Without Nix, see [Build](docs/install.md#build) for the packages to install.
Run every command below inside the dev shell.

[`AGENTS.md`](AGENTS.md) is the short version of this guide, written for coding agents
(MAGE reads it automatically). If you work with an agent, point it there.

### Where things are

- `src/agent.rs`: the agent loop (one turn, tool calls, approvals).
- `src/providers/`: model providers.
- `src/tools.rs`, and the modules it calls: the tools the model uses.
- `src/policy.rs`, `src/sandbox.rs`: permissions and the sandbox.
- `src/ui/`: the window.
- `examples/mock_provider.rs`: a scripted provider for tests and for trying things
  without an API key.
- `tests/e2e.rs`: end-to-end runs of the real binary against the mock.

### Trying changes without an API key

The mock provider follows a script in the prompt, so you can drive MAGE with no real
model:

```sh
just mock                      # start the mock server, in one terminal
just dev-mock                  # the window against it, in another
just headless-mock "run: ls"   # or one headless turn
```

## Making a change

1. Fork the repository and create a branch from `main`.
2. Make your change. Keep it focused: one fix or feature per pull request, matching
   the code around it.
3. Add tests (see below), and update the docs your change affects: the page in
   [`docs/`](docs/) that covers it (the README only links to them), `TESTING.md` and
   `CHANGELOG.md`.
4. Run the checks and make sure they pass:

   ```sh
   just check                                # format, clippy on every build type, unit tests
   cargo test --features yolo --test e2e     # end-to-end tests against the mock
   ```

   `just check` is what CI runs, and it has to pass before anything is merged. It
   finishes with a build without default features, so run `cargo build` again
   before running `target/debug/mage` with a real provider.
5. Open a pull request against `main`. Say what it changes and why, how you tested
   it, and anything you couldn't test.

## Tests

- **New behaviour gets unit tests.** Put them next to the code, in the file's `tests`
  module.
- **Changes to the agent loop or a provider also get an end-to-end test** in
  `tests/e2e.rs`, against the mock provider. If the mock can't do what your test
  needs yet, teach it.
- **Check that a test catches the bug.** If you're fixing a bug, make sure the new
  test fails without your fix.
- **Window changes need a look in a real window,** not only tests. A screenshot in
  the pull request helps.
- **Keep `TESTING.md` current.** If something you add can't be fully checked here (a
  provider's live API, another platform, clicking through the window), add it to the
  list in [`TESTING.md`](TESTING.md) with how to check it. If you do check an item,
  move it to **Checked** with the date and how.

## Style

- Run `cargo fmt` (`just check` does it for you), and fix clippy's warnings rather
  than silencing them.
- Write comments and messages in plain, complete sentences, and say what something
  is for, not only what it does.
- Follow the patterns already in the code before reaching for a new one.

## Commits

- One finished piece of work per commit, with a message that explains it. The first
  line is a short summary; below it, say what changed and why.
- If AI wrote or helped write a commit, a `Co-Authored-By:` line is appreciated (many
  commits here have one), but it's up to you.

## The changelog

Notable changes go under **Unreleased** at the top of
[`CHANGELOG.md`](CHANGELOG.md), in the same style as the entries already there: what
changed, from a user's point of view. Internal refactors and test-only changes don't
need an entry.

## Releases

Releases are made by the maintainers: set the version in `Cargo.toml`, write its
section in `CHANGELOG.md`, and push a `v*` tag. The release workflow builds every
build type and publishes that section as the release notes.

## License

MAGE is under the [MIT license](LICENSE). By contributing, you agree that your
contribution is licensed under it too.

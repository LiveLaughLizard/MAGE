# Development

## Development

`just` lists the tasks: `just dev`, `just headless "<prompt>"`, `just check` (fmt, clippy,
tests), `just install` (to ~/.local/bin), `just mock` with `just dev-mock` to try it
without an API key.

`cargo test` runs the unit tests. `cargo run --example mock_provider` starts a scripted
model server (OpenAI and Anthropic protocols) for trying MAGE without an API key:

```sh
MAGE_BASE_URL=http://127.0.0.1:8765/v1 cargo run -- run -m custom/mock "run: ls"
```

## Evals

`just eval` runs scripted coding tasks against small fixture repositories:
- fix a failing test;
- rename a function across files;
- add a feature, checked by hidden tests.

Each task runs in a temporary copy, and the repository's own tests judge the result. By
default the tasks run against the built-in mock, which checks MAGE's whole pipeline for
free. `just eval-model provider/model 2` runs them against a real model and stops once $2
is spent.

Every run appends pass, time, tokens and cost to `evals/results/<date>.jsonl`, so model or
MAGE regressions show up. See [evals/README.md](../evals/README.md).

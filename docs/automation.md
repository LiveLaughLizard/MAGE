# Headless, batch, scheduled and remote use

## Headless and CI

```sh
mage run "fix the failing tests"                       # streams the answer; tools on stderr
mage run --format json "update CHANGELOG.md" > events.jsonl
git diff origin/main | mage run -a plan "review this change"
mage run --tools read,grep,glob -m openai/gpt-5 "where is auth handled?"
mage run --max-steps 40 -e high -s last "continue"
```

The exit code is 0 on success, 1 on an error and 130 when interrupted. JSON mode prints
one event per line: `text`, `thinking`, `tool_call`, `tool_result`, `usage`,
`notice`, `error`, and a final `done` with the session id, usage and the result text.
Piped stdin is added to the prompt when it arrives within a second; put `-` among the
arguments to wait for it however long it takes (`slow-cmd | mage run - "summarize"`).

When subagents are still working at the end of a turn, the run waits for them and carries
on with their results (up to `background_wait_secs`, default 600) instead of exiting
with work in flight.

### Answering permission prompts from another program

By default a headless run refuses anything that would need your approval. With
`--permission-prompt stdio` (and `--format json`), the program running MAGE answers
instead. Each approval appears on stdout as a JSON line among the other events:

```json
{"type":"permission_request","id":"p1","tool":"bash","input":{"command":"make deploy"},"reason":"…","suggestion":"Bash(make deploy)"}
```

Reply with a line on MAGE's stdin, in any order:

```json
{"type":"permission_response","id":"p1","decision":"allow"}
```

`decision` is `allow` (this call), `allow_session` (calls matching `suggestion` for
the rest of the run) or `deny`, with an optional `message` the model sees. The prompt
must come from the arguments, since stdin carries the answers. If stdin closes, every
request still waiting, and any asked afterwards, is denied.

```yaml
# GitHub Actions
- run: mage run --format json "Update the docs for the API changes in this PR" | tee mage.jsonl
  env:
    ANTHROPIC_API_KEY: ${{ secrets.ANTHROPIC_API_KEY }}
```

Shell completion (with live `--model` completion): `source <(mage completion bash)`
(also `zsh` and `fish`).

## Batch runs

```
mage batch prompts.txt --parallel 4 --out results
mage batch tasks.jsonl -j 8 --worktrees --permission-mode accept-edits -m anthropic/claude-sonnet-5-5
```

Each prompt (one a line, or JSON lines `{"id": "…", "prompt": "…"}`) runs as `mage
run` would. The output folder gets, for each, the session as MAGE JSON (`mage import`
reads it back) and as a ShareGPT conversation (`human`/`gpt`/`tool` turns, for
fine-tuning tools and evaluations), and `results.jsonl` with each one's outcome,
model, time, cost and answer. With `--worktrees` each runs in a git worktree of its own,
so parallel edits don't collide, and its changes are saved as `<id>.patch` (`git apply`
takes it); the project itself is left alone. It exits with 1 if any prompt failed.

## Scheduled jobs

A prompt can run on a schedule, or once later, **while MAGE is open**:

```
mage schedule add "weekdays at 09:00" "summarize yesterday's commits and open PRs"
mage schedule add "every 2h" "check the nightly build log for failures"
mage schedule add "in 30m" "re-run the flaky test suite"
mage schedule list | remove <id> | run <id>
```

Schedules are cron syntax (`0 9 * * 1-5`) or `every 30m`, `daily at 09:00`, `weekdays
at 9:00`, `mondays at 14:30`, `in 2h`, `at 2026-12-01 09:00`. Each run is a headless turn
in its own session in the job's project (titled with ⏱), with a desktop notification
when it's done; the model can also schedule a job with its `schedule` tool, which
always asks you first. Nothing runs while MAGE is closed: a run that came due then
happens once when MAGE next opens (it's told it's late).

## Web UI

MAGE can serve itself to a browser, for using it from another room or a phone:

```
mage serve                     # prints a link: http://127.0.0.1:7420/?token=…
mage serve --port 8000
mage serve --host 0.0.0.0 --tls-cert cert.pem --tls-key key.pem
```

or turn on **Web UI** in Settings (ctrl-,), which serves it while the window is open;
`/web` copies the link. It's off until you turn it on. The page lists this project's
sessions (the same ones the window has), shows their transcripts, and runs turns:
answers stream in, and approvals and the model's questions come up as cards to answer.
Each turn runs as `mage run` would, with the project's settings.

Only the link opens it: it carries a random token (new each start), which becomes a
cookie (HttpOnly, SameSite=Strict), and every request needs it. It listens on this
machine only, unless it has a certificate to serve HTTPS with; to reach it from
elsewhere without one, use an SSH tunnel (`ssh -L 7420:localhost:7420 host`). Builds
without the `web-ui` feature leave it out.

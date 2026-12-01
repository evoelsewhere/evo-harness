# Code mode benchmark

Measures what code mode changes ([spec](../../../docs/features/code-mode/spec.md),
SC-1): model turns, input tokens and cost for 12 multi-step tasks, each run
once with code mode off and once on, and whether each task was done.

| File | What it does |
| --- | --- |
| `tasks.ts` | The sample project (written into a temporary folder per run) and the 12 tasks, each with a check on the files or the final answer. |
| `tasks-b.ts` | Set B (`--set b`): 12 multi-step tasks (change, run a check, fix, write a report) on the same project plus check scripts. The target is measured here. |
| `run.ts` | Starts the real `evo-engine` in RPC mode for each task (`--approval-mode auto`, `--no-session`, and `--code-mode` for the on arm), sends the prompt, reads the turn's tokens and charged cost from `agent_settled` and counts assistant messages. |

## Run

It uses your configured model and credentials (`~/.evo/agent`) and spends
real tokens, so run it on purpose and with one fixed model:

```sh
cargo build -p evo-engine
bun scripts/bench/code-mode/run.ts --set b --provider <provider> --model <model> --out bench.json
bun scripts/bench/code-mode/run.ts --only rename-option,broken-links   # set A
bun scripts/bench/code-mode/run.ts --set b --arms on --runs 3          # one arm, e.g. to compare engine builds
```

`EVO_ENGINE_BIN` points it at another engine build. `--runs` repeats every
task and arm (3 by default); `--arms off` or `--arms on` runs one arm only.

## Targets

On set B, run at least three times per task and arm, code mode on should
cost no more as charged (fresh input, cache reads, cache writes and output
at their prices: the engine's `costUsd`) than off, need at least 10% fewer
model turns, and pass at least as many tasks. The report also gives each
arm's cache hit rate: cache reads over the whole prompt
([prompt cache](../../../docs/features/prompt-cache/spec.md) FR-12).
Set A mostly takes one shell command per task, so with code mode off it is
already near the floor of two turns per task (one call, one answer); it
shows whether code mode costs extra on such work.
Record the result, with the model and date, in the feature's
[tasks.md](../../../docs/features/code-mode/tasks.md) verification table.

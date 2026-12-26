# Architecture decisions (ADR)

An ADR records one architecture decision: the context, the decision, its
consequences and the alternatives rejected. The
[ADD](../README.md) describes the system as it is; ADRs explain why.

## Index

| # | Decision | Status | Date |
| --- | --- | --- | --- |
| [0001](0001-desktop-app-is-the-only-front-end.md) | The desktop app is the only front end | Accepted | 2026-11-05 |
| [0002](0002-models-dev-is-the-model-database.md) | models.dev is the model database | Accepted | 2026-11-05 |
| [0003](0003-engine-runs-as-a-child-process-per-chat.md) | The engine runs as a child process, one per open chat | Accepted | 2026-11-06 |
| [0004](0004-bun-for-desktop-javascript.md) | bun is the only JavaScript package manager for the desktop | Accepted | 2026-11-06 |
| [0005](0005-real-engine-and-live-reload.md) | The app always runs the real engine; configuration reloads live | Accepted | 2026-11-06 |
| [0006](0006-documentation-follows-add-and-sdd.md) | Design documentation follows ADD, SDD and ADR | Superseded by [0011](0011-features-follow-spec-driven-development.md) | 2026-11-06 |
| [0007](0007-one-transcript-file-per-chat.md) | Each chat's transcript is a SQLite file of its own, written only by that chat's engine | Accepted | 2026-11-06 |
| [0008](0008-optional-libreoffice-runtime.md) | Office documents use an optional, pinned LibreOffice runtime downloaded on demand | Accepted | 2026-11-07 |
| [0009](0009-native-office-preview-renderer.md) | Office files render natively in the engine; LibreOffice gives exact pages | Accepted | 2026-11-07 |
| [0010](0010-engine-enforces-approval-mode.md) | The engine enforces the approval mode on every tool call | Accepted | 2026-11-07 |
| [0011](0011-features-follow-spec-driven-development.md) | Features follow Spec-Driven Development: spec, plan, tasks | Accepted | 2026-11-07 |
| [0012](0012-native-messaging-bridge-to-the-persons-browser.md) | A native messaging bridge to the person's own browser | Accepted | 2026-11-18 |
| [0013](0013-app-side-agent-tools-run-in-the-rust-shell.md) | App-side agent tools run in the Rust shell | Accepted | 2026-11-08 |
| [0014](0014-agent-tools-by-layer.md) | Where each agent tool lives: engine or shell, never the webview | Accepted | 2026-11-08 |
| [0015](0015-agent-drives-desktop-apps-in-the-background-only.md) | The shell drives other desktop apps in the background only, never with the person's input | Accepted | 2026-11-09 |
| [0016](0016-memory-indexing-runs-in-a-short-lived-engine-process.md) | Memory indexing runs in a short-lived engine process the shell starts for idle chats | Accepted | 2026-11-10 |
| [0017](0017-app-updates-from-signed-github-releases.md) | The app updates itself from signed GitHub releases | Accepted | 2026-11-10 |
| [0018](0018-the-shell-hosts-engines-windows-attach.md) | The shell hosts engines; windows attach to them as viewers | Accepted | 2026-11-11 |
| [0019](0019-read-only-agents-run-under-an-os-write-restriction.md) | Read-only agents' shell commands run under an operating-system write restriction | Superseded by [0020](0020-read-only-agents-stay-guarded-by-the-command-checker.md) | 2026-11-11 |
| [0020](0020-read-only-agents-stay-guarded-by-the-command-checker.md) | Read-only agents stay guarded by the command checker; no operating-system write restriction | Accepted | 2026-11-11 |
| [0021](0021-plugin-views-run-in-native-webviews.md) | Plugin views run in native child webviews with no IPC; their bridge is their own scheme | Accepted | 2026-11-13 |
| [0022](0022-plugin-code-runs-under-evos-runtimes-with-a-sealed-vault.md) | Plugin code runs under Evo's runtimes; its secrets live in a keychain-sealed vault and reach it through a loopback host API | Accepted | 2026-11-14 |
| [0023](0023-plugin-ai-runs-in-one-long-lived-engine-process.md) | Plugin AI runs in one long-lived engine process (`--mode plugin-ai`); the shell gates it | Accepted | 2026-11-14 |
| [0024](0024-repository-writes-and-turn-checkpoints.md) | Evo writes to the person's repository only on a click; turn checkpoints live under `refs/evo/` | Accepted | 2026-11-19 |
| [0025](0025-model-written-code-runs-in-an-embedded-interpreter.md) | Model-written code runs in an embedded interpreter in the engine, with no abilities except checked tool calls | Accepted | 2026-11-22 |
| [0026](0026-code-graph-indexing-in-a-short-lived-engine-process.md) | Code graph indexing runs in a short-lived engine process; indexers run only in trusted projects | Proposed | 2026-11-23 |
| [0027](0027-widgets-are-served-from-their-own-scheme.md) | `show_widget` documents are served from their own scheme (`evo-widget`) with their own CSP | Accepted | 2026-11-25 |
| [0028](0028-two-front-ends-in-one-app-process.md) | Evo Harness and Evo Mates are two front ends in one app process | Accepted | 2026-11-25 |
| [0029](0029-harness-evals-in-a-dev-only-crate.md) | The harness's evals live in a dev-only crate on top of the engine | Proposed | 2026-11-28 |
| [0030](0030-built-in-connectors-run-in-the-shell.md) | Built-in connectors run in the shell and are listed through the pool as local app servers | Accepted | 2026-11-30 |
| [0031](0031-a-thin-command-line-client-of-the-engine.md) | The command line is a thin client of the engine's protocol | Proposed | 2026-12-23 |
| [0032](0032-evo-is-an-acp-agent-in-the-command-line-client.md) | Other apps use Evo over the Agent Client Protocol, served by `evo` | Accepted | 2026-12-24 |
| [0033](0033-the-keelgate-build-is-the-engine-without-its-full-feature.md) | The keelgate build is the engine without its `full` feature | Accepted | 2026-12-25 |
| [0034](0034-the-keelgate-build-runs-programs-in-a-process-of-their-own.md) | The keelgate build runs `run_code` programs in a process of their own | Accepted | 2026-12-26 |

## Rules

- **When:** any change listed under "When the ADD changes" in
  [docs/README.md](../../README.md), or any decision a future contributor
  would otherwise reverse without knowing why.
- **How:** copy [../../templates/adr.md](../../templates/adr.md) to
  `NNNN-<kebab-slug>.md` with the next free number (four digits), add a row
  to the index above, and edit the ADD sections it affects in the same commit.
- **One decision per ADR.** The title states the decision, not the topic
  ("The engine runs as a child process", not "Engine process model").
- **Status:** `Proposed` while under review, then `Accepted`. Once accepted the
  body is not edited except for typos and links. To change a decision, write a
  new ADR and set the old one to `Superseded by NNNN` (both index rows too).
- Numbers are never reused, even for rejected proposals (keep them with status
  `Rejected`).

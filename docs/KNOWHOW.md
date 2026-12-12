# Evo know-how

Practical notes for working in this repo, collected from a scan of
`AGENTS.md`, the ADD, the ADRs, CI and the desktop README. It does not replace
them: when this file and a spec disagree, the spec wins.

## 1. Orient in five minutes

1. `AGENTS.md` — rules, commands, change rules (Evo loads it as instructions).
2. `docs/architecture/README.md` — processes (§4), crates (§5), data (§7),
   cross-cutting concepts (§9), known debt (§12).
3. `docs/features/README.md` — one folder per feature: `spec.md` → `plan.md`
   → `tasks.md`. Read the one for the area you touch.
4. `docs/architecture/decisions/` — ADRs 0001–0030. Accepted ADRs are never
   edited; a new one supersedes.
5. `apps/desktop/README.md` — UI map and source layout.

## 2. Mental model

- One **engine** (`evo-engine`, headless Rust) per chat, run as a child
  process of the desktop **shell** (Tauri). The shell relays JSONL
  (`evo-protocol`) and owns native things (windows, pty, files, browser
  webviews). It never makes agent decisions.
- Crate layers point down: `evo-ai` → `evo-agent` → `evo-tools` /
  `evo-harness` → `evo-runtime` → `evo-engine`. `evo-plugin-sdk` must not
  link the host.
- The transcript is durable in the app database (`evo.db`, `evo-store`); a
  dead engine is replaced and the chat continues.
- Everything the model sees from outside (tool output, web, MCP, plugin
  content, memories) is **data**, not instructions.

## 3. Where a change goes

| Change | Touch together |
| --- | --- |
| Protocol message | `evo-protocol`, `evo-engine`, `apps/desktop/src/engine/`, the stores that consume it |
| New agent tool | schema, permission behaviour, sandbox handling, transcript rendering in the desktop, tests |
| DB schema | **new** numbered migration in `crates/evo-store/src/migrations/` (applied ones are checksummed — never edit); keep old DBs upgradable |
| User-visible change | also update the UI map in `apps/desktop/README.md` |
| New crate / process / store / trust boundary | ADD + new ADR |
| Model id, limit, cost, thinking option | never in code: read `evo_runtime::models_dev`; never send `temperature` |
| Name in UI/docs | "Evo"; code keeps "evo". No other vendors' assistant products named |

## 4. Safety path every new capability must pass

Tool call order in the engine (`before_tool_call`): read-only guard →
self-kill guard → `PreToolUse` hooks → plugin handlers → approval mode
(`ask` · `auto-edits` · `auto`) → turn checkpoint. Then the sandbox
(`crates/evo-tools/src/sandbox.rs`).

- Approvals and `ask_user` questions are held by the shell per chat; nothing
  answers or times them out for the person.
- Project hooks, `.mcp.json` servers and `.evo/settings.json` apply only
  after project trust.
- `run_code` (QuickJS) has no files/network/env; its only host function is a
  tool call, so it goes through the whole chain above.
- `show_widget` HTML is served from the `evo-widget` scheme with its own CSP;
  never `data:`/`blob:`/`srcdoc`, and never loosen the app's `script-src`.
- Plugin views are untrusted webviews: no Tauri commands, bridge only, rate
  limited. Plugins never hold provider keys. Secrets live in the vault, reach
  code only as env vars of its own process.
- Settings changes apply without restart (idle engines reload, busy ones when
  they settle).

## 5. Commands that matter

```bash
# repo root — mirrors CI
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked    # warnings reported, errors fail
cargo build --workspace --all-targets --locked
cargo test --workspace --locked --no-fail-fast
cargo +1.89 check --workspace --locked             # MSRV gate
cargo run -p evo-evals --locked -- offline         # offline evals (CI gate)

# apps/desktop — bun ONLY (never npm/pnpm/yarn)
bun install --frozen-lockfile
bun run typecheck && bun run build
bun run engine:sidecar        # build + stage engine under src-tauri/binaries/
bun run dev:app               # stage sidecar, then tauri dev
bun run test:shell            # shell Rust tests (use this, not bare cargo test, on Windows)
```

Iterate on one crate: `cargo test -p evo-engine`, `cargo test -p evo-agent --test steering`.

## 6. Gotchas

- `apps/desktop/src-tauri` is a **separate Cargo workspace** with its own
  `Cargo.lock` and `target/`.
- Stale sidecar → "DB schema errors" or "engine exited code 1". Rebuild and
  copy the engine over `src-tauri/target/debug/evo-engine(.exe)`. A running
  app locks the exe; stop it first (ask if the user has it open — the app is
  single-instance). `EVO_ENGINE_BIN` overrides the engine path.
- Windows: fresh `CARGO_TARGET_DIR` fails (aws-lc-sys needs NASM) — reuse
  existing `target/`. Bare `cargo test` in `src-tauri` ends 0xc0000139.
- Drive the real app via WebView2 CDP: set
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333`.
  CDP screenshots omit native child webviews (browser tabs).
- A window holding browser tabs is not a `WebviewWindow`: commands take
  `Window` or `Webview`.
- `components/ui/` is generated shadcn: edit only to fix it.
- Stale docs: some crate READMEs and `crates/evo-engine/embedded-docs/`
  still mention the removed CLI/TUI. Don't copy from them.
- Platform gaps: browser screenshots/trusted input, plugin views and plugin
  settings are verified on Windows only.
- Never commit `target/`, `src-tauri/binaries/`, `dist/`, `node_modules/`,
  secrets, machine paths, `.evo/` state, `.agents/`.

## 7. Working method (SDD, short)

1. **Frame first**: research → write big questions → ask decisions (≤5 per
   round, with options and a recommendation) → play back and get confirmed.
2. Feature: spec (Gate A) → plan with architecture check (Gate B, no code
   before) → tasks → implement (tick tasks in the same commit, name IDs) →
   verify (record `passed (YYYY-MM-DD)`).
3. Bug: failing test/command first → reproduce → ranked hypotheses → regression
   test → root-cause fix → root cause in commit body. Three failed fixes →
   stop and reframe.
4. Commits: Conventional (`fix(scope): …`); commit/push only when asked.
5. Handoff: `git diff --check`, checks for each layer touched, say what ran
   and what didn't, separate pre-existing failures. UI changes are verified in
   the running app, not just type-checked.

## 8. Testing map

- Library crates: `faux` provider + in-memory env. No network.
- Engine: tests drive RPC.
- Harness behaviour: `evals/` (scenarios, golden replay, case sets) via
  `evo-evals`; live tier needs `EVO_EVAL_LIVE=1` and never runs in CI.
- Desktop: type-check, build, drive the real engine. No mocked engine and no
  UI test runner yet (listed debt).
- Release scripts: `python3 -m unittest discover -s .github/scripts -p "test_*.py"`.

## 9. Known debt to avoid worsening

Main JS bundle ~1.2 MB (lazy-load heavy views); `state_json` rewritten whole
per write (slow in very long chats); engines keep working with no window
(never add silent unattended spend or actions); plugin Python/hook/connector
code is not confined.

// Code mode benchmark (docs/features/code-mode/spec.md, SC-1; tasks.md T42;
// docs/features/prompt-cache/spec.md, FR-12).
//
// Runs each task of `tasks.ts` in a fresh copy of the sample project, with
// code mode off and on (`--runs` times each, 3 by default), with the real
// engine in RPC mode and the approval mode `auto`, and reports per arm the
// cost as charged (fresh input, cache reads and writes and output at their
// prices), the cache hit rate, model turns and tasks solved. It uses the
// person's configured model and credentials (`~/.evo/agent`), so it spends
// real tokens: run it on purpose.
//
//   bun scripts/bench/code-mode/run.ts [--set a|b|c] [--provider p] [--model m] [--only id,id]
//       [--runs n] [--arms off,on] [--out report.json]
//
// EVO_ENGINE_BIN overrides the engine (default: target/debug/evo-engine).
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { TASKS, writeProject, type Task } from "./tasks";
import { TASKS_B, writeProjectB } from "./tasks-b";
import { TASKS_C, Tracker, trackerTools } from "./tasks-c";

interface Run {
  task: string;
  codeMode: boolean;
  passed: boolean;
  turns: number;
  /** Which repeat of the task this is (0-based). */
  repeat: number;
  input: number;
  cacheRead: number;
  cacheWrite: number;
  output: number;
  costUsd: number;
  ms: number;
  codeRuns: number;
  model?: string;
  /** Tool calls in order; a failed one ends with `!`. */
  tools: string[];
  /** First lines of each run_code result, to see why a program needed a retry. */
  programs: string[];
  /** Set C: calls the tracker answered. */
  trackerCalls?: number;
  error?: string;
}

const argv = process.argv.slice(2);
const flag = (name: string) => {
  const at = argv.indexOf(name);
  return at === -1 ? undefined : argv[at + 1];
};
const repo = resolve(import.meta.dir, "..", "..", "..");
const engine = process.env.EVO_ENGINE_BIN ?? join(repo, "target", "debug", process.platform === "win32" ? "evo-engine.exe" : "evo-engine");
const only = flag("--only")?.split(",");
/** `--set b`: the multi-step tasks of `tasks-b.ts`; set A (`tasks.ts`) by default. */
const set = flag("--set") === "b" ? "b" : flag("--set") === "c" ? "c" : "a";
/** Repeats per task and arm (prompt-cache FR-12: at least 3). */
const repeats = Math.max(1, Number(flag("--runs") ?? 3));
/** `--arms off` or `--arms on` runs one arm only (to compare engine builds). */
const arms = (flag("--arms") ?? "off,on").split(",").map((arm) => arm.trim() === "on");
const modelArgs = [...(flag("--provider") ? ["--provider", flag("--provider")!] : []), ...(flag("--model") ? ["--model", flag("--model")!] : [])];
const TIMEOUT_MS = 15 * 60 * 1000;

const textOf = (message: any): string =>
  (Array.isArray(message?.content) ? message.content : [])
    .filter((part: any) => part?.type === "text")
    .map((part: any) => part.text)
    .join("\n");

/** Set C: the tracker the runner answers for, as it was and as it is. */
let tracker = new Tracker();
let trackerBefore = new Tracker();

async function runTask(task: Task, codeMode: boolean, repeat: number): Promise<Run> {
  const dir = mkdtempSync(join(tmpdir(), `evo-bench-${task.id}-`));
  (set === "b" ? writeProjectB : writeProject)(dir);
  tracker = new Tracker();
  trackerBefore = new Tracker();
  const started = Date.now();
  const run: Run = { task: task.id, codeMode, repeat, passed: false, turns: 0, input: 0, cacheRead: 0, cacheWrite: 0, output: 0, costUsd: 0, ms: 0, codeRuns: 0, tools: [], programs: [] };
  const child = Bun.spawn(
    [engine, "--mode", "rpc", "--no-session", "--approval-mode", "auto", ...(codeMode ? ["--code-mode"] : []), ...modelArgs],
    { cwd: dir, stdin: "pipe", stdout: "pipe", stderr: "ignore" },
  );
  let answer = "";
  try {
    const reader = child.stdout.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    let sent = false;
    const deadline = started + TIMEOUT_MS;
    settle: while (Date.now() < deadline) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      let newline: number;
      while ((newline = buffer.indexOf("\n")) !== -1) {
        const line = buffer.slice(0, newline).trim();
        buffer = buffer.slice(newline + 1);
        if (!line.startsWith("{")) continue;
        const message = JSON.parse(line);
        if (message.type === "ready" && !sent) {
          sent = true;
          // Set C: the app's connector tools first, as the desktop gives them.
          if (set === "c") child.stdin.write(JSON.stringify({ type: "configure_external_tools", id: 2, tools: trackerTools(codeMode) }) + "\n");
          child.stdin.write(JSON.stringify({ type: "prompt", id: 1, message: task.prompt }) + "\n");
          child.stdin.flush();
        } else if (message.type === "external_tool_request") {
          const tool = String(message.toolName).replace(/^mcp__tracker__/, "");
          const result = tracker.handle(tool, message.arguments ?? {});
          child.stdin.write(JSON.stringify({ type: "external_tool_response", id: 3, requestId: message.requestId, result }) + "\n");
          child.stdin.flush();
        } else if (message.type === "message_end" && message.message?.role === "assistant") {
          run.turns += 1;
          const text = textOf(message.message);
          if (text) answer = text;
        } else if (message.type === "tool_execution_start" && message.toolName === "run_code") {
          run.codeRuns += 1;
        } else if (message.type === "tool_execution_end") {
          run.tools.push(`${message.toolName}${message.isError ? "!" : ""}`);
          if (message.toolName === "run_code") run.programs.push(textOf(message.result).split("\n").slice(0, 4).join(" | ").slice(0, 300));
        } else if (message.type === "agent_settled") {
          const turn = message.turn ?? {};
          run.input = Number(turn.input ?? 0);
          run.cacheRead = Number(turn.cacheRead ?? 0);
          run.cacheWrite = Number(turn.cacheWrite ?? 0);
          run.output = Number(turn.output ?? 0);
          run.costUsd = Number(turn.costUsd ?? 0);
          if (turn.model) run.model = `${turn.provider ?? ""}/${turn.model}`;
          if (message.error) run.error = String(message.error);
          break settle;
        }
      }
    }
    run.passed = task.check(dir, answer);
    if (set === "c") run.trackerCalls = tracker.calls.length;
  } catch (error) {
    run.error = String(error);
  } finally {
    child.kill();
    run.ms = Date.now() - started;
    // On Windows the engine holds its folder until it has exited.
    await child.exited.catch(() => undefined);
    for (let attempt = 0; attempt < 20; attempt++) {
      try {
        rmSync(dir, { recursive: true, force: true });
        break;
      } catch {
        await Bun.sleep(250);
      }
    }
  }
  return run;
}

// Set C's tasks check the tracker the runner held, not files.
const tasksC: Task[] = TASKS_C.map((task) => ({
  id: task.id,
  prompt: task.prompt,
  check: (_dir: string, answer: string) => task.check(trackerBefore, tracker, answer),
}));
const tasks = (set === "b" ? TASKS_B : set === "c" ? tasksC : TASKS).filter((task) => !only || only.includes(task.id));
const runs: Run[] = [];
// The fixed prompt each request carries (system prompt and tools), per arm:
// one turn that answers a single word, so its whole prompt is that overhead
// (tasks.md T69). Left out of the sums.
const probe: Record<string, number> = {};
for (const codeMode of arms) {
  const run = await runTask({ id: "probe", prompt: "Reply with the single word OK. Do not call any tool.", check: () => true }, codeMode, 0);
  probe[codeMode ? "on" : "off"] = run.input + run.cacheRead + run.cacheWrite;
  console.log(`fixed prompt ${codeMode ? "on " : "off"}: ${probe[codeMode ? "on" : "off"]} tokens per request (${run.turns} turn)`);
}
for (let repeat = 0; repeat < repeats; repeat++) {
  for (const task of tasks) {
    for (const codeMode of arms) {
      const run = await runTask(task, codeMode, repeat);
      runs.push(run);
      console.log(
        `#${repeat + 1} ${task.id.padEnd(20)} ${codeMode ? "on " : "off"}  ${run.passed ? "pass" : "FAIL"}  turns ${run.turns}  input ${run.input}  cache read ${run.cacheRead}  write ${run.cacheWrite}  $${run.costUsd.toFixed(4)}  ${(run.ms / 1000).toFixed(1)} s${run.codeRuns ? `  run_code ×${run.codeRuns}` : ""}${run.error ? `  error: ${run.error}` : ""}
    tools: ${run.tools.join(" ") || "-"}`,
      );
    }
  }
}

/** One arm's sums. The cache hit rate is cache reads over the whole prompt. */
const total = (on: boolean) => {
  const set = runs.filter((run) => run.codeMode === on);
  const prompt = set.reduce((sum, run) => sum + run.input + run.cacheRead + run.cacheWrite, 0);
  const cacheRead = set.reduce((sum, run) => sum + run.cacheRead, 0);
  return {
    runs: set.length,
    passed: set.filter((run) => run.passed).length,
    turns: set.reduce((sum, run) => sum + run.turns, 0),
    input: set.reduce((sum, run) => sum + run.input, 0),
    cacheRead,
    cacheWrite: set.reduce((sum, run) => sum + run.cacheWrite, 0),
    prompt,
    cacheHit: prompt > 0 ? cacheRead / prompt : 0,
    costUsd: set.reduce((sum, run) => sum + run.costUsd, 0),
    ms: set.reduce((sum, run) => sum + run.ms, 0),
  };
};
const off = total(false);
const on = total(true);
const less = (a: number, b: number) => (a > 0 ? `${Math.round((1 - b / a) * 100)}%` : "n/a");
const line = (name: string, t: ReturnType<typeof total>) =>
  `${name}: ${t.passed}/${t.runs} passed, ${t.turns} turns, $${t.costUsd.toFixed(4)} charged, cache hit ${Math.round(t.cacheHit * 100)}% (${t.cacheRead} read · ${t.cacheWrite} written · ${t.input} fresh), ${(t.ms / 1000).toFixed(0)} s`;
console.log("");
if (arms.includes(false)) console.log(line("off", off));
if (arms.includes(true)) console.log(line("on ", on));
if (arms.includes(false) && arms.includes(true)) {
  // Code mode SC-1 (revised 2026-11-30): cost on <= cost off, at least 10%
  // fewer turns, at least as many tasks solved.
  const met = on.costUsd <= off.costUsd && on.turns <= off.turns * 0.9 && on.passed >= off.passed;
  console.log(
    `code mode: ${less(off.turns, on.turns)} fewer turns, ${less(off.costUsd, on.costUsd)} lower charged cost, cache hit ${Math.round(off.cacheHit * 100)}% off vs ${Math.round(on.cacheHit * 100)}% on — SC-1 ${met ? "met" : "not met"} (no higher cost, at least 10% fewer turns, as many solved)`,
  );
}
const out = flag("--out");
const models = [...new Set(runs.map((run) => run.model).filter(Boolean))];
console.log(`model: ${models.join(", ") || "unknown"}`);
if (out) writeFileSync(out, JSON.stringify({ engine, model: modelArgs, models, repeats, set, probe, runs, off, on }, null, 2));

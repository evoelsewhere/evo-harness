// Prompt cache benchmark (docs/features/prompt-cache/spec.md, SC-1; tasks T26).
//
// Two scenarios on one engine build, each repeated `--runs` times (3 by
// default), with the person's configured model and credentials: it spends
// real tokens, so run it on purpose. Compare builds with EVO_ENGINE_BIN.
//
// 1. reload: one chat of four prompts. Between prompts 1 and 2 an appended
//    instruction file changes and the engine reloads its resources (as a
//    settings or memory change does); between 2 and 3 it reloads with
//    nothing changed; prompt 4 follows with no change. Reports, per prompt,
//    the share of the prompt read from the cache.
// 2. cap: one `run_code` program reads 200 files (code mode FR-13: no cap on
//    calls). Reports whether it finished and how many calls it made.
//
//   bun scripts/bench/prompt-cache/run.ts [--provider p] [--model m] [--runs n]
//       [--only reload|cap] [--label name] [--out report.json]
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const argv = process.argv.slice(2);
const flag = (name: string) => {
  const at = argv.indexOf(name);
  return at === -1 ? undefined : argv[at + 1];
};
const repo = resolve(import.meta.dir, "..", "..", "..");
const engine = process.env.EVO_ENGINE_BIN ?? join(repo, "target", "debug", process.platform === "win32" ? "evo-engine.exe" : "evo-engine");
const repeats = Math.max(1, Number(flag("--runs") ?? 3));
const only = flag("--only");
const label = flag("--label") ?? "";
const modelArgs = [...(flag("--provider") ? ["--provider", flag("--provider")!] : []), ...(flag("--model") ? ["--model", flag("--model")!] : [])];
const TIMEOUT_MS = 10 * 60 * 1000;

interface Turn {
  input: number;
  cacheRead: number;
  cacheWrite: number;
  output: number;
  costUsd: number;
  hit: number;
}

/** One engine in RPC mode: send a command, wait for what it answers. */
class Engine {
  private buffer = "";
  private waiting: { test: (m: any) => boolean; done: (m: any) => void }[] = [];
  private seen: any[] = [];
  private child: ReturnType<typeof Bun.spawn>;
  private nextId = 1;
  model?: string;

  constructor(cwd: string, args: string[]) {
    this.child = Bun.spawn([engine, "--mode", "rpc", "--no-session", "--approval-mode", "auto", ...args, ...modelArgs], {
      cwd,
      stdin: "pipe",
      stdout: "pipe",
      stderr: "ignore",
    });
    void this.read();
  }

  private async read() {
    const reader = (this.child.stdout as ReadableStream<Uint8Array>).getReader();
    const decoder = new TextDecoder();
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return;
      this.buffer += decoder.decode(value, { stream: true });
      let newline: number;
      while ((newline = this.buffer.indexOf("\n")) !== -1) {
        const line = this.buffer.slice(0, newline).trim();
        this.buffer = this.buffer.slice(newline + 1);
        if (!line.startsWith("{")) continue;
        const message = JSON.parse(line);
        this.seen.push(message);
        this.waiting = this.waiting.filter((w) => (w.test(message) ? (w.done(message), false) : true));
      }
    }
  }

  wait(test: (m: any) => boolean): Promise<any> {
    const found = this.seen.find(test);
    if (found) return Promise.resolve(found);
    return new Promise((done, fail) => {
      const timer = setTimeout(() => fail(new Error("timed out")), TIMEOUT_MS);
      this.waiting.push({ test, done: (m) => (clearTimeout(timer), done(m)) });
    });
  }

  send(message: Record<string, unknown>): number {
    const id = this.nextId++;
    const stdin = this.child.stdin as import("bun").FileSink;
    stdin.write(JSON.stringify({ ...message, id }) + "\n");
    stdin.flush();
    return id;
  }

  /** Send a prompt and wait for its run to settle: the turn's usage. */
  async prompt(text: string): Promise<{ turn: Turn; messages: any[] }> {
    const from = this.seen.length;
    this.send({ type: "prompt", message: text });
    const settled = await this.wait((m) => m.type === "agent_settled" && this.seen.indexOf(m) >= from);
    const t = settled.turn ?? {};
    if (t.model) this.model = `${t.provider ?? ""}/${t.model}`;
    const input = Number(t.input ?? 0);
    const cacheRead = Number(t.cacheRead ?? 0);
    const cacheWrite = Number(t.cacheWrite ?? 0);
    const prompt = input + cacheRead + cacheWrite;
    return {
      turn: { input, cacheRead, cacheWrite, output: Number(t.output ?? 0), costUsd: Number(t.costUsd ?? 0), hit: prompt ? cacheRead / prompt : 0 },
      messages: this.seen.slice(from),
    };
  }

  async request(message: Record<string, unknown>): Promise<any> {
    const id = this.send(message);
    return this.wait((m) => m.id === id && (m.type === "response" || "success" in m));
  }

  async close() {
    this.child.kill();
    await this.child.exited.catch(() => undefined);
  }
}

async function removeDir(dir: string) {
  for (let attempt = 0; attempt < 20; attempt++) {
    try {
      rmSync(dir, { recursive: true, force: true });
      return;
    } catch {
      await Bun.sleep(250);
    }
  }
}

async function reloadScenario() {
  const dir = mkdtempSync(join(tmpdir(), "evo-bench-cache-"));
  const notes = join(dir, "notes.md");
  // A long enough prompt that providers cache it (most need 1,024+ tokens).
  const rules = Array.from({ length: 120 }, (_, i) => `- Rule ${i + 1}: keep answers short and plain; never use tools for this check.`).join("\n");
  writeFileSync(notes, `# Team notes\n\nVersion 1.\n\n${rules}\n`);
  const e = new Engine(dir, ["--append-system-prompt", notes]);
  const turns: Turn[] = [];
  try {
    await e.wait((m) => m.type === "ready");
    turns.push((await e.prompt("Reply with the single word OK.")).turn);
    writeFileSync(notes, `# Team notes\n\nVersion 2: a line changed mid-chat.\n\n${rules}\n`);
    await e.request({ type: "reload_resources" });
    turns.push((await e.prompt("Reply with the single word OK again.")).turn);
    await e.request({ type: "reload_resources" });
    turns.push((await e.prompt("Reply with OK once more.")).turn);
    turns.push((await e.prompt("Last one: reply with OK.")).turn);
  } finally {
    await e.close();
    await removeDir(dir);
  }
  return { turns, model: e.model };
}

async function capScenario() {
  const dir = mkdtempSync(join(tmpdir(), "evo-bench-cap-"));
  mkdirSync(join(dir, "data"));
  for (let i = 0; i < 200; i++) writeFileSync(join(dir, "data", `item-${String(i).padStart(3, "0")}.txt`), i % 7 === 0 ? "status: open\n" : "status: closed\n");
  const e = new Engine(dir, ["--code-mode"]);
  try {
    await e.wait((m) => m.type === "ready");
    const { turn, messages } = await e.prompt(
      "Use one run_code program that reads every file in data/ with read(path) (one read per file, no shell) and returns how many contain 'status: open'. Then answer with just that number.",
    );
    const ends = messages.filter((m) => m.type === "tool_execution_end" && m.toolName === "run_code");
    const details = ends.map((m) => m.result?.details ?? {});
    const calls = details.reduce((sum: number, d: any) => sum + (Array.isArray(d.calls) ? d.calls.length : 0), 0);
    const limited = details.some((d: any) => d.limit === "calls");
    const answer = messages
      .filter((m) => m.type === "message_end" && m.message?.role === "assistant")
      .map((m) => (m.message.content ?? []).filter((p: any) => p.type === "text").map((p: any) => p.text).join(""))
      .at(-1) ?? "";
    return { turn, programs: ends.length, calls, limited, correct: answer.includes("29"), model: e.model };
  } finally {
    await e.close();
    await removeDir(dir);
  }
}

const report: any = { label, engine, runs: [] as any[] };
for (let repeat = 0; repeat < repeats; repeat++) {
  if (!only || only === "reload") {
    const r = await reloadScenario();
    report.runs.push({ scenario: "reload", repeat, ...r });
    console.log(
      `#${repeat + 1} reload  ${r.turns.map((t, i) => `p${i + 1} hit ${Math.round(t.hit * 100)}% (read ${t.cacheRead} · write ${t.cacheWrite} · fresh ${t.input}) $${t.costUsd.toFixed(5)}`).join("  |  ")}`,
    );
  }
  if (!only || only === "cap") {
    const r = await capScenario();
    report.runs.push({ scenario: "cap", repeat, ...r });
    console.log(`#${repeat + 1} cap     programs ${r.programs}  calls ${r.calls}  ${r.limited ? "STOPPED at the call cap" : "no cap hit"}  ${r.correct ? "correct" : "WRONG"}  $${r.turn.costUsd.toFixed(5)}`);
  }
}

const reloads = report.runs.filter((r: any) => r.scenario === "reload");
if (reloads.length) {
  const avg = (i: number) => reloads.reduce((sum: number, r: any) => sum + r.turns[i].hit, 0) / reloads.length;
  const cost = reloads.reduce((sum: number, r: any) => sum + r.turns.reduce((s: number, t: Turn) => s + t.costUsd, 0), 0);
  report.reload = { hit: [0, 1, 2, 3].map(avg), costUsd: cost };
  console.log(`\nreload: mean hit per prompt ${report.reload.hit.map((h: number) => `${Math.round(h * 100)}%`).join(" / ")}, $${cost.toFixed(5)} in all`);
}
const caps = report.runs.filter((r: any) => r.scenario === "cap");
if (caps.length) {
  report.cap = { finished: caps.filter((r: any) => !r.limited).length, correct: caps.filter((r: any) => r.correct).length, of: caps.length };
  console.log(`cap: ${report.cap.finished}/${caps.length} finished without the call cap, ${report.cap.correct}/${caps.length} correct`);
}
const models = [...new Set(report.runs.map((r: any) => r.model).filter(Boolean))];
console.log(`model: ${models.join(", ") || "unknown"}${label ? `  (${label})` : ""}`);
const out = flag("--out");
if (out) writeFileSync(out, JSON.stringify({ ...report, models }, null, 2));

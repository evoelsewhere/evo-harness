import { expect, test } from "bun:test";

// The shell, as `invoke` reaches it: every call is recorded.
const calls: { cmd: string; args: unknown }[] = [];
(globalThis as { window?: unknown }).window ??= {};
(globalThis.window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
  invoke: async (cmd: string, args: { chat: string; runIds: string[] }) => {
    calls.push({ cmd, args });
    return args.runIds.includes("r2") ? { r2: ["other"] } : {};
  },
};

test("a transcript's overlap questions go to the shell as one call per chat", async () => {
  const { scm } = await import("./scm");
  const answers = await Promise.all([
    scm.turnOverlap("a", "r1"),
    scm.turnOverlap("a", "r2"),
    scm.turnOverlap("a", "r2"),
    scm.turnOverlap("b", "r9"),
  ]);
  expect(answers).toEqual([[], ["other"], ["other"], []]);
  expect(calls).toEqual([
    { cmd: "turn_overlaps", args: { chat: "a", runIds: ["r1", "r2"] } },
    { cmd: "turn_overlaps", args: { chat: "b", runIds: ["r9"] } },
  ]);
});

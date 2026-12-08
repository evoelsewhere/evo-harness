import { expect, test } from "bun:test";
import { overlapBatcher } from "./scm";

test("a transcript's overlap questions go to the shell as one call per chat", async () => {
  const calls: { chat: string; runIds: string[] }[] = [];
  const ask = overlapBatcher(async (chat, runIds) => {
    calls.push({ chat, runIds });
    return runIds.includes("r2") ? { r2: ["other"] } : {};
  });
  const answers = await Promise.all([ask("a", "r1"), ask("a", "r2"), ask("a", "r2"), ask("b", "r9")]);
  expect(answers).toEqual([[], ["other"], ["other"], []]);
  expect(calls).toEqual([
    { chat: "a", runIds: ["r1", "r2"] },
    { chat: "b", runIds: ["r9"] },
  ]);
});

test("a failed call answers every question with no overlap", async () => {
  const ask = overlapBatcher(async () => {
    throw new Error("no shell");
  });
  expect(await Promise.all([ask("a", "r1"), ask("a", "r2")])).toEqual([[], []]);
});

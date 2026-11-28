import { describe, expect, test } from "bun:test";
import type { Turn } from "@/features/chat";
import { GREETING_PROMPT } from "@/lib/mates";
import { isHiddenPrompt, isSilent } from "./hidden-prompts";
import { sharedOfTurns } from "./shared-media";
import { isGreeting, isHeartbeat } from "./thread-rows";

// Review of part A, #3, #4: one list of prompts the person did not type.
describe("hidden prompts", () => {
  test("the greeting and the heartbeat are hidden; silent replies say nothing", () => {
    expect(isHiddenPrompt(GREETING_PROMPT)).toBe(true);
    expect(isGreeting(GREETING_PROMPT)).toBe(true);
    expect(isHiddenPrompt("<evo-mates-heartbeat/>\nCheck in")).toBe(true);
    expect(isHeartbeat("<evo-mates-heartbeat/>")).toBe(true);
    expect(isHiddenPrompt("Hello https://x.example")).toBe(false);
    expect(isSilent("**NOTHING_TO_SAY**")).toBe(true);
  });

  test("a greeting prompt's words are never the person's shared links", () => {
    const turn = { id: "t", entryId: "e", prompt: `${GREETING_PROMPT}\nhttps://x.example`, parts: [], status: "done", startedAt: 1, meta: {} } as unknown as Turn;
    expect(sharedOfTurns([turn], "w").links).toEqual([]);
  });
});

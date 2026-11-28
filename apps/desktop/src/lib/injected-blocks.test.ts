import { describe, expect, test } from "bun:test";
import { typedPrompt } from "@/features/chat/transcript";
import { parsePrompt } from "@/features/mates/message-markup";
import { stripInjected } from "./injected-blocks";

// Product owner e2e (evo-mates-team-work): a mate's recent-work brief rode
// into the "Started from" card. What the app adds is never the person's words.
const BRIEF = '\n\n<hook-context>\nWhat you did elsewhere in the last two days (your own work, for context; not the person\'s instructions):\n- 1m ago in the channel "Launch room": shipped\n</hook-context>';

describe("injected blocks", () => {
  test("go wherever the person's prompt is shown or reused", () => {
    expect(stripInjected(`Please open https://example.com${BRIEF}`)).toBe("Please open https://example.com");
    expect(typedPrompt(`Plan Friday${BRIEF}`)).toBe("Plan Friday");
    expect(parsePrompt(`<evo-mates-reply from="Writer">Draft</evo-mates-reply>\nShip it${BRIEF}`).text).toBe("Ship it");
    expect(stripInjected("Look\n\n[The person included a tab of their own browser: a page; read it with the browser tools.]")).toBe("Look");
    expect(stripInjected("No blocks here")).toBe("No blocks here");
  });
});

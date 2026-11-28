import { describe, expect, test } from "bun:test";
import { BUBBLE_TEXT, dayCostLabel, detailsParts, panelFloats, replyCost } from "./bubble-style";

// The owner found Evo Mates scrolling sideways (qa-2026-11-28, H1): a mate's
// bubble with a long URL or word grew past the thread, in a mate's
// conversation and in a channel. Both bubbles share this style.
describe("a bubble's text", () => {
  test("breaks anywhere a long URL or word needs it, and may shrink", () => {
    expect(BUBBLE_TEXT.split(" ")).toContain("[overflow-wrap:anywhere]");
    expect(BUBBLE_TEXT.split(" ")).toContain("min-w-0");
    // Tables scroll inside their frame and keep whole words.
    expect(BUBBLE_TEXT.split(" ")).toContain("[&_table]:[overflow-wrap:normal]");
  });
});

// ux.md 2: the mate panel floats over the conversation in a narrow window
// (H2); Evo Mates UI v2 docks it only from 1100 px (FR-31).
describe("the mate panel", () => {
  test("floats over the conversation in a narrow window", () => {
    expect(panelFloats(1099)).toBe(true);
    expect(panelFloats(1100)).toBe(false);
  });
});

// evo-mates-team-work FR-9: cost first, then model, then time.
describe("a reply's details", () => {
  const seconds = (ms: number) => `${ms / 1000}s`;
  test("cost, model, time; small and missing costs", () => {
    expect(detailsParts({ cost: 0.004, model: "m-1", durationMs: 12_000 }, seconds)).toEqual(["$0.004", "m-1", "12s"]);
    expect(detailsParts({ cost: 0.0042, model: "m-1" }, seconds)).toEqual(["$0.0042", "m-1"]);
    expect(detailsParts({ cost: 0.1234, model: "m-1" }, seconds)).toEqual(["$0.123", "m-1"]);
    expect(detailsParts({ cost: 0.0004, model: "m-1", wholeTurn: true }, seconds)).toEqual(["<$0.001 (whole turn)", "m-1"]);
    expect(detailsParts({ cost: 0, model: "local" }, seconds)).toEqual(["local"]);
    expect(replyCost(0.01)).toBe("$0.010");
    expect(dayCostLabel(0.4213)).toBe("Today $0.42");
    expect(dayCostLabel(0.31, "launch")).toBe("Today $0.31 in #launch");
    expect(dayCostLabel(0)).toBeNull();
  });
});

// The model picker's plan bars (docs/features/app-database/spec.md, FR-16).
import { describe, expect, test } from "bun:test";
import { planLimits, resetsIn } from "./model-selector";

describe("plan bars", () => {
  test("the measured limits, a reached one first, then the most used", () => {
    const limits = planLimits({
      provider: "kimi",
      limits: [
        { id: "a", name: "Weekly", usedPercent: 60, unlimited: false, reached: false },
        { id: "b", name: "5-hour", usedPercent: 100, unlimited: false, reached: true },
        { id: "c", name: "Premium", usedPercent: null, unlimited: true, reached: false },
        { id: "d", name: "Monthly", usedPercent: 80, unlimited: false, reached: false },
      ],
    });
    expect(limits.map((l) => l.id)).toEqual(["b", "d", "a"]);
  });

  test("reset times read in minutes, hours or days", () => {
    const now = 1_000_000 * 1000;
    expect(resetsIn(1_000_000 + 600, now)).toBe("in 10 min");
    expect(resetsIn(1_000_000 + 3 * 3600, now)).toBe("in 3 h");
    expect(resetsIn(1_000_000 + 606 * 3600, now)).toBe("in 25 d");
  });
});

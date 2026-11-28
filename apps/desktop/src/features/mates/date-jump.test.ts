import { describe, expect, test } from "bun:test";
import { monthCells, startOfDay, targetDay } from "./date-jump";

// docs/features/evo-mates-team-work/spec.md (FR-7).
describe("jump to a date", () => {
  const day = (d: number) => new Date(2026, 10, d).getTime();
  const days = [day(3), day(12), day(13), day(20)];

  test("a day with messages, the next one, none after the last", () => {
    expect(targetDay(days, day(12) + 5 * 3_600_000)).toEqual({ day: day(12), moved: false });
    expect(targetDay(days, day(14))).toEqual({ day: day(20), moved: true });
    expect(targetDay(days, day(1))).toEqual({ day: day(3), moved: true });
    expect(targetDay(days, day(21))).toBeNull();
  });

  test("local midnight and a six-week month from Monday", () => {
    expect(startOfDay(day(5) + 13 * 3_600_000)).toBe(day(5));
    const cells = monthCells(2026, 10);
    expect(cells).toHaveLength(42);
    expect(new Date(cells[0]!).getDay()).toBe(1);
    expect(cells).toContain(day(1));
    expect(cells).toContain(day(30));
    expect(cells.indexOf(day(1))).toBeLessThan(7);
  });
});

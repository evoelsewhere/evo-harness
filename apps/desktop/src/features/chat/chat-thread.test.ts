// The thread jumps to a sent prompt only when the scroller left it out of
// view: a second jump would leave a screen of empty space under the reply.
import { describe, expect, test } from "bun:test";
import { inView, leftoverSpaceShows } from "./chat-thread";

const box = (top: number, bottom: number) => ({ getBoundingClientRect: () => ({ top, bottom }) as DOMRect });

describe("a sent prompt in view", () => {
  test("is in view when its top shows in the thread", () => {
    expect(inView(box(100, 140), box(0, 600))).toBe(true);
    // Anchored at the top, give or take a pixel.
    expect(inView(box(-0.5, 40), box(0, 600))).toBe(true);
  });

  test("is out of view above or below the thread", () => {
    expect(inView(box(-300, -260), box(0, 600))).toBe(false);
    expect(inView(box(700, 740), box(0, 600))).toBe(false);
  });
});

// A finished turn's leftover space settles only when the person can see it.
describe("the space left under a finished reply", () => {
  const area = (scrollTop: number, spacer: { hidden: boolean; offsetHeight: number } | null) => ({
    scrollHeight: 2000,
    clientHeight: 600,
    scrollTop,
    querySelector: () => spacer as never,
  });

  test("shows when the view reaches into it", () => {
    expect(leftoverSpaceShows(area(1400, { hidden: false, offsetHeight: 442 }))).toBe(true);
    expect(leftoverSpaceShows(area(1200, { hidden: false, offsetHeight: 442 }))).toBe(true);
  });

  test("does not show while the person reads above it, or when there is none", () => {
    expect(leftoverSpaceShows(area(900, { hidden: false, offsetHeight: 442 }))).toBe(false);
    expect(leftoverSpaceShows(area(1400, { hidden: true, offsetHeight: 0 }))).toBe(false);
    expect(leftoverSpaceShows(area(1400, null))).toBe(false);
  });
});

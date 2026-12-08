// A long thread mounts only its latest turns, and earlier ones as the person
// scrolls up or jumps to them.
import { describe, expect, test } from "bun:test";
import { clampStart, grownStart, initialStart, nearTop, startFor } from "./thread-window";

describe("the turns a thread mounts", () => {
  test("opens with its latest turns, or all of a short thread", () => {
    expect(initialStart(500, 20)).toBe(480);
    expect(initialStart(12, 20)).toBe(0);
    expect(initialStart(0, 20)).toBe(0);
  });

  test("mounts a batch at a time above the first mounted turn, down to the first", () => {
    expect(grownStart(480, 20)).toBe(460);
    expect(grownStart(15, 20)).toBe(0);
    expect(grownStart(0, 20)).toBe(0);
  });

  test("keeps new turns mounted as the thread goes on", () => {
    // Opened at 480 of 500; ten more turns later it still starts at 480.
    expect(clampStart(480, 510, 20)).toBe(480);
  });

  test("still shows the latest turns when the thread lost some", () => {
    expect(clampStart(480, 300, 20)).toBe(280);
    expect(clampStart(5, 3, 20)).toBe(0);
  });

  test("mounts a turn it jumps to, with a little above it", () => {
    expect(startFor(100, 480, 2)).toBe(98);
    expect(startFor(1, 480, 2)).toBe(0);
    // Already mounted, or not in the thread: nothing changes.
    expect(startFor(490, 480, 2)).toBe(480);
    expect(startFor(-1, 480, 2)).toBe(480);
  });

  test("mounts more only near the top of what is mounted", () => {
    expect(nearTop(0, 800)).toBe(true);
    expect(nearTop(1100, 800)).toBe(true);
    expect(nearTop(5000, 800)).toBe(false);
  });
});

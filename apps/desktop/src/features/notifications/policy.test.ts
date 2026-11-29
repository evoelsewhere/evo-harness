import { describe, expect, test } from "bun:test";
import {
  channels,
  DEFAULT_PREFS,
  dndUntilFor,
  FOREVER,
  held,
  inQuiet,
  kindOfSource,
  NO_CHANNELS,
  summary,
  withDefaults,
  type NotificationPrefs,
} from "./policy";

// Mirrors src-tauri/src/notification_prefs.rs's tests (notifications plan 3.9).

const NOW = 1_000_000;
const prefs = (patch: Partial<NotificationPrefs> = {}): NotificationPrefs => ({ ...DEFAULT_PREFS, ...patch });

describe("notification policy", () => {
  test("defaults follow the spec", () => {
    expect(DEFAULT_PREFS.kinds["needs-you"]).toEqual({ toast: true, desktop: true, sound: true });
    expect(DEFAULT_PREFS.kinds.reply).toEqual({ toast: true, desktop: true, sound: false });
    expect(DEFAULT_PREFS.kinds.app).toEqual({ toast: true, desktop: false, sound: false });
    expect([DEFAULT_PREFS.longRunSeconds, DEFAULT_PREFS.bundle, DEFAULT_PREFS.remindMinutes]).toEqual([30, true, 5]);
  });

  test("a partial record reads with defaults", () => {
    const read = withDefaults({ longRunSeconds: 60, kinds: { reply: { toast: false, desktop: true, sound: false } } as never });
    expect(read.longRunSeconds).toBe(60);
    expect(read.kinds.reply.toast).toBe(false);
    expect(read.kinds["needs-you"].sound).toBe(true);
    expect(read.quiet).toEqual(DEFAULT_PREFS.quiet);
    expect(withDefaults(null)).toEqual(DEFAULT_PREFS);
  });

  test("quiet hours wrap past midnight", () => {
    expect(inQuiet(23 * 60, "22:00", "08:00")).toBe(true);
    expect(inQuiet(7 * 60 + 59, "22:00", "08:00")).toBe(true);
    expect(inQuiet(8 * 60, "22:00", "08:00")).toBe(false);
    expect(inQuiet(12 * 60, "22:00", "08:00")).toBe(false);
    expect(inQuiet(13 * 60, "12:30", "14:00")).toBe(true);
    expect(inQuiet(14 * 60, "12:30", "14:00")).toBe(false);
    expect(inQuiet(5, "09:00", "09:00")).toBe(true);
    expect(inQuiet(5, "nope", "09:00")).toBe(false);
  });

  test("quiet hours and Do not disturb hold all but what needs you", () => {
    const quiet = prefs({ quiet: { on: true, from: "22:00", to: "08:00" } });
    expect(held("reply", quiet, NOW, 23 * 60)).toBe(true);
    expect(held("needs-you", quiet, NOW, 23 * 60)).toBe(false);
    expect(held("reply", quiet, NOW, 12 * 60)).toBe(false);
    expect(held("needs-you", { ...quiet, urgentThrough: false }, NOW, 23 * 60)).toBe(true);
    const dnd = prefs({ dndUntil: NOW + 1 });
    expect(held("problem", dnd, NOW, 600)).toBe(true);
    expect(held("problem", dnd, NOW + 1, 600)).toBe(false);
    expect(held("needs-you", dnd, NOW, 600)).toBe(false);
    expect(held("app", prefs({ dndUntil: FOREVER }), NOW, 0)).toBe(true);
  });

  test("channels follow focus, kind, mutes and holds", () => {
    expect(channels("reply", "agent", prefs(), true, NOW, 600)).toEqual({ toast: true, desktop: false, sound: false });
    expect(channels("reply", "agent", prefs(), false, NOW, 600)).toEqual({ toast: false, desktop: true, sound: false });
    expect(channels("needs-you", "agent", prefs(), false, NOW, 600)).toEqual({ toast: false, desktop: true, sound: true });
    expect(channels("app", "updates", prefs(), false, NOW, 600)).toEqual(NO_CHANNELS);
    expect(channels("needs-you", "agent", prefs({ mutedSources: ["agent"] }), false, NOW, 600)).toEqual(NO_CHANNELS);
    expect(channels("reply", "agent", prefs({ dndUntil: FOREVER }), true, NOW, 600)).toEqual(NO_CHANNELS);
  });

  test("kinds come from sources when the caller names none", () => {
    expect(kindOfSource("engine")).toBe("problem");
    expect(kindOfSource("scheduler")).toBe("scheduled");
    expect(kindOfSource("agent")).toBe("agent");
    expect(kindOfSource("updates")).toBe("app");
  });

  test("a bundle's summary counts kinds in order", () => {
    expect(summary(["problem", "reply", "reply"])).toBe("2 replies ready, 1 problem");
    expect(summary(["agent"])).toBe("1 agent message");
  });

  test("Do not disturb ends an hour later, at 8:00 or never", () => {
    const evening = new Date(2026, 10, 30, 21, 15);
    expect(dndUntilFor("hour", evening)).toBe(evening.getTime() + 3_600_000);
    expect(new Date(dndUntilFor("morning", evening)).getDate()).toBe(1);
    expect(new Date(dndUntilFor("morning", evening)).getHours()).toBe(8);
    const early = new Date(2026, 10, 30, 5, 0);
    expect(new Date(dndUntilFor("morning", early)).getDate()).toBe(30);
    expect(dndUntilFor("forever", evening)).toBe(FOREVER);
  });
});

// Cache use on the Usage page (docs/features/prompt-cache/spec.md, FR-8,
// FR-9): the hit rate counts only responses on a provider that caches, shows
// unknown without them, and a chat that keeps missing is named with its main
// reason.
import { describe, expect, test } from "bun:test";
import type { UsageSummary, UsageTotals } from "@/lib/db";
import { cacheHitRate, cacheMissInsights, missReasonText } from "./analysis";

const totals = (extra: Partial<UsageTotals> = {}): UsageTotals => ({
  requests: 10, input: 1000, output: 100, cacheRead: 0, cacheWrite: 0, reasoning: 0,
  costInput: 0, costOutput: 0, costCacheRead: 0, costCacheWrite: 0, costUsd: 0,
  errors: 0, costErrors: 0, timed: 0, timedMs: 0, timedOutput: 0,
  cacheKnown: 0, cacheKnownRead: 0, cacheKnownPrompt: 0, cacheMisses: 0,
  ...extra,
});

const chat = (title: string, extra: Partial<UsageTotals>, reason: string | null) => ({
  ...totals(extra),
  chatId: title,
  chatTitle: title,
  lastMs: 0,
  cacheMissReason: reason,
});

const summary = (byChat: UsageSummary["byChat"]): UsageSummary => ({
  totals: totals(),
  bucket: "day",
  series: [],
  byModel: [],
  byChat,
  bySource: [],
  firstMs: null,
} as unknown as UsageSummary);

describe("cache hit rate", () => {
  test("counts responses on caching providers only", () => {
    expect(cacheHitRate(totals({ cacheKnown: 4, cacheKnownRead: 900, cacheKnownPrompt: 1000 }))).toBeCloseTo(0.9);
  });
  test("is unknown without them", () => {
    expect(cacheHitRate(totals())).toBeNull();
    expect(cacheHitRate(totals({ cacheKnown: 3, cacheKnownPrompt: 0 }))).toBeNull();
  });
});

describe("cache miss observation", () => {
  const cold = chat("Cold chat", { cacheKnown: 10, cacheKnownRead: 200, cacheKnownPrompt: 1000, cacheMisses: 4 }, "expired");

  test("names a chat under 50% with three or more unexplained misses", () => {
    const notes = cacheMissInsights(summary([cold]));
    expect(notes).toHaveLength(1);
    expect(notes[0].tone).toBe("warn");
    expect(notes[0].text).toContain("Cold chat");
    expect(notes[0].text).toContain("20%");
    expect(notes[0].text).toContain(missReasonText("expired"));
  });

  test("leaves warm chats, few misses and unknown caches alone", () => {
    const warm = chat("Warm", { cacheKnown: 10, cacheKnownRead: 900, cacheKnownPrompt: 1000, cacheMisses: 5 }, "provider");
    const few = chat("Few", { cacheKnown: 10, cacheKnownRead: 100, cacheKnownPrompt: 1000, cacheMisses: 2 }, "expired");
    const unknown = chat("Unknown", { cacheMisses: 0 }, null);
    expect(cacheMissInsights(summary([warm, few, unknown]))).toEqual([]);
  });

  test("explains each reason in words", () => {
    expect(missReasonText("expired")).toMatch(/expired/);
    expect(missReasonText("unexpected:tools")).toMatch(/tool/);
    expect(missReasonText("unexpected:system")).toMatch(/system prompt/);
    expect(missReasonText("provider")).toMatch(/provider/);
  });
});

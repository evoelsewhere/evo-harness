import { describe, expect, test } from "bun:test";
import { dayStart, isEmptyQuery, mateNamed, parseSearch, searchHints, tokens } from "./search-query";

// docs/features/evo-mates-team-work/spec.md (FR-5, FR-6).
const mates = [
  { id: "w", chatId: "chat-w", name: "Writer" },
  { id: "w2", chatId: "chat-w2", name: "Writer 2" },
  { id: "k", chatId: "chat-k", name: "Kai Analyst" },
];
const channels = [{ id: "c", chatId: "chat-c", name: "launch" }];
const now = new Date(2026, 10, 29, 15, 0);

describe("search filters", () => {
  test("tokens keep phrases and quoted names whole", () => {
    expect(tokens('budget "due friday" from:"Writer 2" has:file')).toEqual([
      { text: "budget", quoted: false },
      { text: "due friday", quoted: true },
      { text: "from:Writer 2", quoted: false },
      { text: "has:file", quoted: false },
    ]);
  });

  test("from:Writer has:file names Writer and wants files", () => {
    const { query, errors, filtered } = parseSearch("from:Writer has:file", mates, channels, now);
    expect(errors).toEqual([]);
    expect(filtered).toBe(true);
    expect(query.from).toEqual(["w"]);
    expect(query.hasFile).toBe(true);
    expect(query.words).toEqual([]);
  });

  test("names: me, a quoted name, a word's start, unknown", () => {
    expect(parseSearch("from:me", mates, channels).query.from).toEqual(["you"]);
    expect(parseSearch('from:"writer 2"', mates, channels).query.from).toEqual(["w2"]);
    expect(parseSearch("from:ana", mates, channels).query.from).toEqual(["k"]);
    expect(mateNamed("wri", mates)).toBeNull(); // two mates start so
    expect(parseSearch("from:Nobody", mates, channels).errors).toEqual(["No mate called Nobody"]);
  });

  test("in: a mate's conversation or a channel", () => {
    expect(parseSearch("in:Writer", mates, channels).query.in).toEqual(["chat-w"]);
    expect(parseSearch("in:#launch", mates, channels).query.in).toEqual(["chat-c"]);
    expect(parseSearch("in:launch", mates, channels).query.in).toEqual(["chat-c"]);
    expect(parseSearch("in:#nope", mates, channels).errors).toEqual(["No channel called #nope"]);
    // Review of part A, #10: an exact channel name wins over a mate's prefix.
    const design = [{ id: "d", chatId: "chat-d", name: "Designer Dan" }];
    const designChannel = [{ id: "cd", chatId: "chat-cd", name: "design" }];
    expect(parseSearch("in:design", design, designChannel).query.in).toEqual(["chat-cd"]);
    expect(parseSearch("in:desig", design, designChannel).query.in).toEqual(["chat-d"]);
  });

  test("dates: local midnight; before and after; bad dates", () => {
    expect(dayStart("2026-11-20", now)).toBe(new Date(2026, 10, 20).getTime());
    expect(dayStart("today", now)).toBe(new Date(2026, 10, 29).getTime());
    expect(dayStart("yesterday", now)).toBe(new Date(2026, 10, 28).getTime());
    expect(dayStart("2026-02-30", now)).toBeNull();
    const { query, errors } = parseSearch("after:2026-11-01 before:today plan", mates, channels, now);
    expect(errors).toEqual([]);
    expect(query.afterMs).toBe(new Date(2026, 10, 1).getTime());
    expect(query.beforeMs).toBe(new Date(2026, 10, 29).getTime());
    expect(query.words).toEqual(["plan"]);
    expect(parseSearch("before:soon", mates, channels).errors[0]).toContain("takes a date");
    expect(parseSearch("has:photo", mates, channels).errors).toEqual(["has: takes file or link, not photo"]);
  });

  test("words with a colon that is no filter stay words; an empty filter waits", () => {
    const { query, filtered } = parseSearch("https://example.com note: from:", mates, channels);
    expect(query.words).toEqual(["https://example.com", "note:"]);
    expect(filtered).toBe(true);
    expect(isEmptyQuery(query)).toBe(false);
    expect(isEmptyQuery(parseSearch("from:", mates, channels).query)).toBe(true);
  });

  test("hints: the filters, then mates and channels", () => {
    expect(searchHints("", mates, channels).map((h) => h.label)).toEqual(["from:", "in:", "has:file", "has:link", "before:", "after:"]);
    expect(searchHints("budget ha", mates, channels).map((h) => h.value)).toEqual(["budget has:file ", "budget has:link "]);
    expect(searchHints("budget ", mates, channels)).toEqual([]);
    expect(searchHints("budget", mates, channels)).toEqual([]);
    expect(searchHints("from:W", mates, channels).map((h) => h.value)).toEqual(["from:Writer ", 'from:"Writer 2" ']);
    expect(searchHints("from:", mates, channels)[0]).toEqual({ label: "from:me", value: "from:me " });
    expect(searchHints("in:#", mates, channels).map((h) => h.label)).toEqual(["in:#launch"]);
    expect(searchHints("in:k", mates, channels).map((h) => h.label)).toEqual(["in:Kai Analyst"]);
  });
});

// Search filters (docs/features/evo-mates-team-work/spec.md, FR-5, FR-6):
// `from:`, `in:`, `has:file`, `has:link`, `before:`, `after:` typed into the
// roster's search box with words and "quoted phrases". The window reads the
// box, names the mates and channels it means, and sends the shell a query
// it only has to run. Pure: tested on its own.

/** The filter names, in the hint row's order. */
export const FILTERS = ["from:", "in:", "has:file", "has:link", "before:", "after:"] as const;

/** What the shell runs (`mates_search_lines`). */
export interface LineQuery {
  /** Every word must appear (lower case). */
  words: string[];
  /** Every phrase must appear as written (lower case). */
  phrases: string[];
  /** Authors: `you` or mates' ids; empty for anyone. */
  from: string[];
  /** Chats: a mate's chat or a channel's; empty for every one. */
  in: string[];
  hasFile: boolean;
  hasLink: boolean;
  /** Said before this time (ms), and at or after this one. */
  beforeMs: number | null;
  afterMs: number | null;
}

export interface ParsedSearch {
  query: LineQuery;
  /** What the person typed that names nothing ("No mate called Nobody"). */
  errors: string[];
  /** Whether the box holds a filter (message results only then, with no words). */
  filtered: boolean;
}

export interface Named {
  id: string;
  chatId: string;
  name: string;
}

/** The box split into words, keeping "quoted phrases" and `from:"Writer 2"` whole. */
export function tokens(text: string): { text: string; quoted: boolean }[] {
  const out: { text: string; quoted: boolean }[] = [];
  const re = /(\w+:)?"([^"]*)"?|\S+/g;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    if (m[2] !== undefined) out.push({ text: `${m[1] ?? ""}${m[2]}`, quoted: !m[1] });
    else out.push({ text: m[0], quoted: false });
  }
  return out.filter((t) => t.text.length > 0);
}

/** The one mate a word names: its whole name, or the start of one of its words when no other mate's matches. */
export function mateNamed<T extends { name: string }>(word: string, mates: T[]): T | null {
  const lower = word.toLowerCase();
  const exact = mates.filter((m) => m.name.toLowerCase() === lower);
  if (exact.length) return exact[0]!;
  const prefix = mates.filter((m) => m.name.toLowerCase().split(/\s+/).some((part) => part.startsWith(lower)));
  return prefix.length === 1 ? prefix[0]! : null;
}

/** Local midnight of `word`: `2026-11-20`, `today` or `yesterday`; `null` when it is none. */
export function dayStart(word: string, now = new Date()): number | null {
  const lower = word.toLowerCase();
  const base = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  if (lower === "today") return base.getTime();
  if (lower === "yesterday") return new Date(base.getFullYear(), base.getMonth(), base.getDate() - 1).getTime();
  const match = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(word);
  if (!match) return null;
  const [y, m, d] = [Number(match[1]), Number(match[2]), Number(match[3])];
  const day = new Date(y, m - 1, d);
  return day.getFullYear() === y && day.getMonth() === m - 1 && day.getDate() === d ? day.getTime() : null;
}

/** Read the search box (FR-5). */
export function parseSearch(text: string, mates: Named[], channels: Named[], now = new Date()): ParsedSearch {
  const query: LineQuery = { words: [], phrases: [], from: [], in: [], hasFile: false, hasLink: false, beforeMs: null, afterMs: null };
  const errors: string[] = [];
  let filtered = false;
  for (const token of tokens(text)) {
    if (token.quoted) {
      query.phrases.push(token.text.toLowerCase());
      continue;
    }
    const match = /^(from|in|has|before|after):(.*)$/i.exec(token.text);
    if (!match) {
      query.words.push(token.text.toLowerCase());
      continue;
    }
    const key = match[1]!.toLowerCase();
    const value = match[2]!.trim();
    filtered = true;
    if (!value) continue; // Still typing: the hints help (FR-6).
    if (key === "from") {
      if (["me", "you"].includes(value.toLowerCase())) query.from.push("you");
      else {
        const mate = mateNamed(value, mates);
        if (mate) query.from.push(mate.id);
        else errors.push(`No mate called ${value}`);
      }
    } else if (key === "in") {
      // An exact name wins over the start of one: `in:design` is the
      // channel "design", not the mate "Designer Dan" (review of part A, #10).
      const channelWord = value.startsWith("#") ? value.slice(1) : null;
      const channel = channelNamed(channelWord ?? value, channels);
      const exactMate = channelWord === null ? mates.find((m) => m.name.toLowerCase() === value.toLowerCase()) : undefined;
      const mate = exactMate ?? (channelWord === null && !channel ? mateNamed(value, mates) : null);
      if (mate) query.in.push(mate.chatId);
      else if (channel) query.in.push(channel.chatId);
      else errors.push(channelWord !== null ? `No channel called #${channelWord}` : `No mate or channel called ${value}`);
    } else if (key === "has") {
      const what = value.toLowerCase();
      if (what === "file" || what === "files") query.hasFile = true;
      else if (what === "link" || what === "links") query.hasLink = true;
      else errors.push(`has: takes file or link, not ${value}`);
    } else {
      const at = dayStart(value, now);
      if (at === null) errors.push(`${key}: takes a date like 2026-11-20, today or yesterday`);
      else if (key === "before") query.beforeMs = at;
      else query.afterMs = at;
    }
  }
  return { query, errors, filtered };
}

function channelNamed<T extends { name: string }>(word: string, channels: T[]): T | null {
  const lower = word.toLowerCase();
  return channels.find((c) => c.name.toLowerCase() === lower) ?? null;
}

/** Whether the query asks for anything at all. */
export function isEmptyQuery(query: LineQuery): boolean {
  return (
    !query.words.length &&
    !query.phrases.length &&
    !query.from.length &&
    !query.in.length &&
    !query.hasFile &&
    !query.hasLink &&
    query.beforeMs === null &&
    query.afterMs === null
  );
}

/** A hint: what the box shows, and the box's text once it is chosen. */
export interface Hint {
  label: string;
  value: string;
}

/**
 * Hints for the box (FR-6): the filters while it is empty or the last word
 * is a filter's start; mates and channels after `from:` or `in:`.
 */
export function searchHints(text: string, mates: { name: string }[], channels: { name: string }[]): Hint[] {
  const head = text.replace(/\S*$/, "");
  const last = /\S*$/.exec(text)?.[0] ?? "";
  const quote = (name: string) => (/\s/.test(name) ? `"${name}"` : name);
  const from = /^from:(.*)$/i.exec(last);
  if (from) {
    const start = from[1]!.toLowerCase();
    return [{ name: "me" }, ...mates]
      .filter((m) => m.name.toLowerCase().startsWith(start))
      .slice(0, 6)
      .map((m) => ({ label: `from:${m.name}`, value: `${head}from:${quote(m.name)} ` }));
  }
  const inside = /^in:(#?)(.*)$/i.exec(last);
  if (inside) {
    const start = inside[2]!.toLowerCase();
    const places = [
      ...(inside[1] ? [] : mates.map((m) => ({ label: m.name, word: quote(m.name) }))),
      ...channels.map((c) => ({ label: `#${c.name}`, word: `#${quote(c.name)}` })),
    ];
    return places
      .filter((p) => p.label.replace(/^#/, "").toLowerCase().startsWith(start))
      .slice(0, 6)
      .map((p) => ({ label: `in:${p.label}`, value: `${head}in:${p.word} ` }));
  }
  if (text.trim() && !last) return [];
  const start = last.toLowerCase();
  if (start && !FILTERS.some((f) => f.startsWith(start) && f !== start)) return [];
  return FILTERS.filter((f) => f.startsWith(start)).map((f) => ({ label: f, value: `${head}${f}${f.endsWith(":") ? "" : " "}` }));
}

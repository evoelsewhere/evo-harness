// Jump to a date (docs/features/evo-mates-team-work/spec.md, FR-7): the days
// a conversation has messages on, the day a pick lands on, and a month's
// calendar. Pure: tested on its own.

/** Local midnight of the day `at` is in. */
export function startOfDay(at: number): number {
  const d = new Date(at);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/**
 * Where a pick of `picked` lands among `days` (local midnights): that day,
 * or the next one with messages (`moved`); `null` after the last one.
 */
export function targetDay(days: number[], picked: number): { day: number; moved: boolean } | null {
  const want = startOfDay(picked);
  const next = [...days].sort((a, b) => a - b).find((d) => d >= want);
  return next === undefined ? null : { day: next, moved: next !== want };
}

/** A month's calendar: six weeks of local midnights from the Monday on or before the 1st. */
export function monthCells(year: number, month: number): number[] {
  const first = new Date(year, month, 1);
  const back = (first.getDay() + 6) % 7;
  return Array.from({ length: 42 }, (_, i) => new Date(year, month, 1 - back + i).getTime());
}

/** "Nothing on 12 Nov; showing 13 Nov." */
export function movedNote(picked: number, landed: number): string {
  const short = (at: number) => new Date(at).toLocaleDateString([], { day: "numeric", month: "short" });
  return `Nothing on ${short(picked)}; showing ${short(landed)}.`;
}

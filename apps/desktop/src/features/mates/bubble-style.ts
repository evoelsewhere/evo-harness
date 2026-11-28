// Shared layout rules of Evo Mates' messaging views (docs/features/evo-mates/
// ux.md 2, 3; spec FR-29, FR-58).

/**
 * A bubble's text box: it may shrink inside its row, and a long URL, path
 * or word breaks where it must instead of pushing the thread sideways. A
 * table keeps whole words: it scrolls inside its own frame.
 */
export const BUBBLE_TEXT = "min-w-0 max-w-full [overflow-wrap:anywhere] [&_table]:[overflow-wrap:normal]";

/**
 * Below this window width the mate panel floats over the conversation
 * (ux.md 2): from Evo Mates UI v2 (FR-31) it docks only from 1100 px, so a
 * folded or full sidebar always leaves the conversation room.
 */
export const PANEL_FLOAT_BELOW = 1100;

export function panelFloats(windowWidth: number): boolean {
  return windowWidth < PANEL_FLOAT_BELOW;
}

/** A reply's cost for its details (evo-mates-team-work FR-9): "$0.004", "<$0.001". */
export function replyCost(value: number): string {
  if (value < 0.001) return "<$0.001";
  if (value < 0.01) return `$${value.toFixed(4).replace(/0$/, "")}`;
  return `$${value.toFixed(3)}`;
}

/** The day's cost on a header (FR-10): "Today $0.42", "Today $0.31 in #launch"; none at zero. */
export function dayCostLabel(cost: number, channel?: string): string | null {
  if (!cost || cost <= 0) return null;
  const money = cost < 0.01 ? replyCost(cost) : `$${cost.toFixed(2)}`;
  return `Today ${money}${channel ? ` in #${channel}` : ""}`;
}

/**
 * A reply's details, cost first (FR-9): "$0.004 · model · 12s"; no cost when
 * none was recorded (a local model), "(whole turn)" when the turn wrote
 * several lines.
 */
export function detailsParts(
  meta: { cost?: number | null; model?: string | null; durationMs?: number | null; wholeTurn?: boolean },
  formatDuration: (ms: number) => string,
): string[] {
  const cost = meta.cost ? `${replyCost(meta.cost)}${meta.wholeTurn ? " (whole turn)" : ""}` : null;
  return [cost, meta.model ?? null, meta.durationMs ? formatDuration(meta.durationMs) : null].filter((x): x is string => Boolean(x));
}

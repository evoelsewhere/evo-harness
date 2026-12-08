/**
 * Which turns of a long thread are mounted. A thread opens with only its
 * latest turns; earlier ones mount a batch at a time as the person scrolls up
 * to them, and go again once they are back at the end. Turns out of view are
 * already skipped by layout and paint (content-visibility); this also keeps
 * them out of React and the DOM, so opening a long chat renders a few turns,
 * not hundreds.
 */

/** Turns mounted when a thread opens, and kept when the person is back at the end. */
export const TAIL_TURNS = 20;
/** Turns mounted each time the person scrolls near the first mounted one. */
export const BATCH_TURNS = 20;
/** Turns mounted above one the thread jumps to, so it does not sit at the very top of what is there. */
const JUMP_MARGIN = 2;

/** The first mounted turn when a thread of `count` turns opens. */
export function initialStart(count: number, tail = TAIL_TURNS): number {
  return Math.max(0, count - tail);
}

/**
 * The first mounted turn, given the one asked for: never past the tail, so a
 * thread that lost turns (a retry, an undo) still shows its latest ones.
 */
export function clampStart(start: number, count: number, tail = TAIL_TURNS): number {
  return Math.max(0, Math.min(start, initialStart(count, tail)));
}

/** The first mounted turn once the next batch above `start` mounts. */
export function grownStart(start: number, batch = BATCH_TURNS): number {
  return Math.max(0, start - batch);
}

/** The first mounted turn that brings turn `index` (and a little above it) in. */
export function startFor(index: number, start: number, margin = JUMP_MARGIN): number {
  if (index < 0) return start;
  return Math.min(start, Math.max(0, index - margin));
}

/** Whether the view is near enough to the top of what is mounted to mount more. */
export function nearTop(scrollTop: number, clientHeight: number): boolean {
  return scrollTop < clientHeight * 1.5;
}

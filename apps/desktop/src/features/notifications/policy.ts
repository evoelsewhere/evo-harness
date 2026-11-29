// The person's notification preferences and the rules that apply them
// (docs/features/notifications/spec.md, FR-16 – FR-24; plan 3.9). The shell
// applies the same rules to its own notices (src-tauri/src/notification_prefs.rs);
// the tests of both mirror each other.

/** What a notification is about (FR-16). */
export type NotificationKind = "needs-you" | "reply" | "problem" | "mates" | "agent" | "scheduled" | "app";

export const KINDS: NotificationKind[] = ["needs-you", "reply", "problem", "mates", "agent", "scheduled", "app"];

/** The settings page's names and lines for each kind. */
export const KIND_LABELS: Record<NotificationKind, { title: string; hint: string }> = {
  "needs-you": { title: "Needs you", hint: "Approvals and questions, and reminders when they wait" },
  reply: { title: "Replies ready", hint: "A run finished with a reply" },
  problem: { title: "Problems", hint: "A run failed, or the engine stopped" },
  mates: { title: "Mentions & mates", hint: "Mentions, retros and spending limits in Evo Mates" },
  agent: { title: "Agent messages", hint: "What the agent tells you with its notify tool" },
  scheduled: { title: "Scheduled runs", hint: "Tasks that ran on their schedule" },
  app: { title: "App", hint: "Updates, settings and everything else" },
};

export interface Channels {
  toast: boolean;
  desktop: boolean;
  sound: boolean;
}

export const NO_CHANNELS: Channels = { toast: false, desktop: false, sound: false };

export interface NotificationPrefs {
  kinds: Record<NotificationKind, Channels>;
  /** A reply pings only after a run this long; 0: every reply (FR-17). */
  longRunSeconds: number;
  bundle: boolean;
  /** Remind about a waiting approval after this long; 0: never (FR-19). */
  remindMinutes: number;
  /** Do not disturb until this time (ms); `FOREVER`: until turned off; null: off. */
  dndUntil: number | null;
  quiet: { on: boolean; from: string; to: string };
  /** Needs you comes through quiet hours and Do not disturb (FR-21). */
  urgentThrough: boolean;
  /** Desktop notifications name the event and the chat only (FR-22). */
  hideContent: boolean;
  badge: boolean;
  mutedSources: string[];
}

/** `dndUntil` for "until turned off". */
export const FOREVER = Number.MAX_SAFE_INTEGER;
/** How long a desktop notification holds the next ones back (FR-18). */
export const BUNDLE_MS = 60_000;

export function defaultChannels(kind: NotificationKind): Channels {
  if (kind === "needs-you") return { toast: true, desktop: true, sound: true };
  if (kind === "app") return { toast: true, desktop: false, sound: false };
  return { toast: true, desktop: true, sound: false };
}

export const DEFAULT_PREFS: NotificationPrefs = {
  kinds: Object.fromEntries(KINDS.map((kind) => [kind, defaultChannels(kind)])) as Record<NotificationKind, Channels>,
  longRunSeconds: 30,
  bundle: true,
  remindMinutes: 5,
  dndUntil: null,
  quiet: { on: false, from: "22:00", to: "08:00" },
  urgentThrough: true,
  hideContent: false,
  badge: true,
  mutedSources: [],
};

/** A saved record with every missing field at its default. */
export function withDefaults(saved: Partial<NotificationPrefs> | null | undefined): NotificationPrefs {
  const kinds = { ...DEFAULT_PREFS.kinds };
  for (const kind of KINDS) {
    const value = saved?.kinds?.[kind];
    if (value) kinds[kind] = { ...defaultChannels(kind), ...value };
  }
  return { ...DEFAULT_PREFS, ...(saved ?? {}), kinds, quiet: { ...DEFAULT_PREFS.quiet, ...(saved?.quiet ?? {}) } };
}

/** "22:00" as minutes into the day. */
function minuteOf(text: string): number | null {
  const match = /^\s*(\d{1,2}):(\d{2})\s*$/.exec(text);
  if (!match) return null;
  const [hours, minutes] = [Number(match[1]), Number(match[2])];
  return hours < 24 && minutes < 60 ? hours * 60 + minutes : null;
}

/** Whether `minute` falls in quiet hours from `from` to `to` (may wrap past midnight; equal ends: all day). */
export function inQuiet(minute: number, from: string, to: string): boolean {
  const [start, end] = [minuteOf(from), minuteOf(to)];
  if (start === null || end === null) return false;
  if (start === end) return true;
  return start < end ? minute >= start && minute < end : minute >= start || minute < end;
}

/** Minutes into the local day of `at`. */
export const localMinute = (at = new Date()) => at.getHours() * 60 + at.getMinutes();

export const dndActive = (prefs: NotificationPrefs, now = Date.now()) => prefs.dndUntil !== null && now < prefs.dndUntil;

export const quietNow = (prefs: NotificationPrefs, minute = localMinute()) =>
  prefs.quiet.on && inQuiet(minute, prefs.quiet.from, prefs.quiet.to);

/** Whether Do not disturb or quiet hours hold `kind` back (FR-20, FR-21). */
export function held(kind: NotificationKind, prefs: NotificationPrefs, now = Date.now(), minute = localMinute()): boolean {
  return (dndActive(prefs, now) || quietNow(prefs, minute)) && !(kind === "needs-you" && prefs.urgentThrough);
}

/** How a notification goes out: toast when focused, desktop when not, sound with either (FR-13, FR-23). */
export function channels(
  kind: NotificationKind,
  source: string,
  prefs: NotificationPrefs,
  focused: boolean,
  now = Date.now(),
  minute = localMinute(),
): Channels {
  if (held(kind, prefs, now, minute) || prefs.mutedSources.includes(source)) return NO_CHANNELS;
  const wanted = prefs.kinds[kind] ?? defaultChannels(kind);
  const toast = focused && wanted.toast;
  const desktop = !focused && wanted.desktop;
  return { toast, desktop, sound: wanted.sound && (toast || desktop) };
}

/** The kind of a notification a window raises, from its source, when the caller names none. */
export function kindOfSource(source: string): NotificationKind {
  switch (source) {
    case "agent":
      return "agent";
    case "engine":
      return "problem";
    case "scheduler":
      return "scheduled";
    default:
      return "app";
  }
}

const COUNTED: Record<NotificationKind, [string, string]> = {
  "needs-you": ["thing needs you", "things need you"],
  reply: ["reply ready", "replies ready"],
  problem: ["problem", "problems"],
  mates: ["from your mates", "from your mates"],
  agent: ["agent message", "agent messages"],
  scheduled: ["scheduled run", "scheduled runs"],
  app: ["app notice", "app notices"],
};

/** "2 replies ready" — how a merged toast or a bundle counts a kind. */
export const counted = (kind: NotificationKind, count: number) => `${count} ${COUNTED[kind][count === 1 ? 0 : 1]}`;

/** "2 replies ready, 1 problem", in the kinds' order (FR-18). */
export const summary = (kinds: NotificationKind[]) =>
  KINDS.map((kind) => [kind, kinds.filter((k) => k === kind).length] as const)
    .filter(([, count]) => count > 0)
    .map(([kind, count]) => counted(kind, count))
    .join(", ");

/** Do not disturb's choices (FR-20): an hour, until 8:00 tomorrow, until turned off. */
export type DndChoice = "hour" | "morning" | "forever";

export function dndUntilFor(choice: DndChoice, now = new Date()): number {
  if (choice === "forever") return FOREVER;
  if (choice === "hour") return now.getTime() + 60 * 60_000;
  const morning = new Date(now);
  morning.setDate(morning.getDate() + (now.getHours() < 8 ? 0 : 1));
  morning.setHours(8, 0, 0, 0);
  return morning.getTime();
}

/** "until 9:41", "until tomorrow 8:00", "until you turn it off". */
export function dndWords(until: number, now = new Date()): string {
  if (until >= FOREVER) return "until you turn it off";
  const at = new Date(until);
  const time = at.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return at.toDateString() === now.toDateString() ? `until ${time}` : `until tomorrow ${time}`;
}

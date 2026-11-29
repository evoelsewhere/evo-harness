// `notify()` — the one way a feature tells the user something happened.
//
// Every notification lands in the bell (the notification center). On top of
// that it is delivered on one channel, picked from where the user is, as the
// person's preferences allow for its kind (`policy.ts`, the shared
// `notification-prefs-store.ts`):
//
//   window focused      → an in-app toast (unless `toast: false`)
//   window not focused  → an OS notification (unless `system: false`)
//
// Do not disturb, quiet hours or muting the source silence both channels; the
// bell still collects everything. Toasts of one kind on screen merge, desktop
// notifications within a minute bundle, and a kind with Sound on chimes. See
// /docs/features/notifications/spec.md (FR-13 – FR-25) at the repo root.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import { inTauri } from "@/lib/platform";
import { useNotificationPrefs } from "@/stores/notification-prefs-store";
import {
  useNotificationStore,
  type AppNotification,
  type NotificationAction,
  type NotificationLevel,
  type NotificationTarget,
} from "@/stores/notification-store";
import { playChime } from "./chime";
import { BUNDLE_MS, channels, kindOfSource, NO_CHANNELS, summary, type NotificationKind } from "./policy";

export type { AppNotification, NotificationAction, NotificationLevel, NotificationTarget };

export interface NotifyOptions {
  title: string;
  body?: string;
  level?: NotificationLevel;
  /** The feature raising it: "engine", "scheduler", "plugins", … */
  source: string;
  target?: NotificationTarget;
  /** Replace the earlier notification with this key instead of adding one. */
  key?: string;
  /** Show a toast when the window is focused. Default true. */
  toast?: boolean;
  /** Send an OS notification when the window is not focused. Default true. */
  system?: boolean;
  /** Only record it in the bell, already read (a log entry, not news). Default false. */
  quiet?: boolean;
  /** Buttons on the toast and the bell row, run through `registerNotificationCommand()`. */
  actions?: NotificationAction[];
  /** What it is about (FR-16); by default from `source` (`kindOfSource`). */
  kind?: NotificationKind;
  /** Play the chime regardless of this window's own decision (the shell decided; FR-23). */
  sound?: boolean;
}

const newId = () => `n-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;

/** Whether the user is looking at the app right now. */
export const windowFocused = () => document.visibilityState === "visible" && document.hasFocus();

/** Record a notification and deliver it. Returns its id. */
export function notify(options: NotifyOptions): string {
  const store = useNotificationStore.getState();
  const prefs = useNotificationPrefs.getState().prefs;
  const kind = options.kind ?? kindOfSource(options.source);
  const notification: AppNotification = {
    id: newId(),
    level: options.level ?? "info",
    title: options.title,
    body: options.body,
    source: options.source,
    createdAt: Date.now(),
    read: options.quiet ?? false,
    target: options.target,
    key: options.key,
    actions: options.actions,
    kind,
  };
  const focused = windowFocused();
  const ways = options.quiet ? NO_CHANNELS : channels(kind, options.source, prefs, focused);
  const toast = ways.toast && options.toast !== false;
  const desktop = ways.desktop && options.system !== false;
  // Toasts of one kind merge, but what needs the person stays on its own (FR-18).
  store.add(notification, toast, prefs.bundle && kind !== "needs-you");
  if (desktop) offerDesktop(notification, kind, prefs.bundle);
  if (options.sound ?? (ways.sound && (toast || desktop))) playChime();
  return notification.id;
}

// ── Desktop bundles (FR-18): the few desktop notifications a window raises ────

let bundleUntil = 0;
let bundled: { notification: AppNotification; kind: NotificationKind }[] = [];

function offerDesktop(notification: AppNotification, kind: NotificationKind, bundle: boolean) {
  const now = Date.now();
  if (!bundle || kind === "needs-you") return void sendSystem(notification);
  if (now >= bundleUntil) {
    bundleUntil = now + BUNDLE_MS;
    bundled = [];
    return void sendSystem(notification);
  }
  bundled.push({ notification, kind });
  if (bundled.length === 1) window.setTimeout(flushDesktop, bundleUntil - now);
}

function flushDesktop() {
  const held = bundled;
  bundled = [];
  bundleUntil = 0;
  // Back in the app by now: the bell has them all.
  if (held.length === 0 || windowFocused()) return;
  if (held.length === 1) return void sendSystem(held[0].notification);
  void sendSystem({ ...held[0].notification, title: `${held.length} more updates`, body: summary(held.map((item) => item.kind)) });
}

// ── Notices from the shell ───────────────────────────────────────────────────
//
// The shell announces questions and the ends of runs in chats no focused
// window shows, once for the whole app (docs/features/shell-hosted-engines/spec.md,
// FR-9, FR-10; src-tauri/src/supervisor/notices.rs). It sends the OS
// notification itself and gives one window the bell entry (`notify://entry`);
// entries it recorded while no window was open wait for the next window
// (`notifications_take`).

/** A bell entry the shell recorded; clicking it opens `chat`. */
export interface ShellBellEntry {
  id: string;
  title: string;
  body: string;
  level: NotificationLevel;
  source: string;
  chat: string;
  key: string;
  at: number;
  /** What it is about (FR-16); entries of older versions have none. */
  kind?: NotificationKind;
  /** Whether a focused window shows it as a toast, and whether it chimes (FR-17, FR-23). */
  toast?: boolean;
  sound?: boolean;
  /** An approval's or question's request, for its buttons (FR-14). */
  requestId?: string;
}

/**
 * The buttons of a shell entry (FR-14), from what this window knows about its
 * request; `open-target.ts` provides them (it reaches the engine store).
 */
let entryActions: (entry: ShellBellEntry) => NotificationAction[] | undefined = () => undefined;

export function provideEntryActions(build: (entry: ShellBellEntry) => NotificationAction[] | undefined) {
  entryActions = build;
}

const shellEntry = (entry: ShellBellEntry): AppNotification => ({
  id: entry.id,
  level: entry.level,
  title: entry.title,
  body: entry.body,
  source: entry.source,
  createdAt: entry.at,
  read: false,
  // A scheduled run that made no chat opens nothing.
  target: entry.chat ? { type: "session", id: entry.chat } : undefined,
  key: entry.key,
  kind: entry.kind,
  actions: entryActions(entry),
});

let shellNotices = false;

/** Take the shell's bell entries in this window (`label`), from now on. */
export function startShellNotices(label: string) {
  if (shellNotices || !inTauri) return;
  shellNotices = true;
  void listen<{ entry: ShellBellEntry; window?: string }>("notify://entry", ({ payload }) => {
    if (payload.window && payload.window !== label) return;
    const { entry } = payload;
    // The shell sent the OS notification and decided the toast and the chime;
    // a toast when this window is in front.
    notify({
      title: entry.title,
      body: entry.body,
      level: entry.level,
      source: entry.source,
      key: entry.key,
      target: entry.chat ? { type: "session", id: entry.chat } : undefined,
      kind: entry.kind,
      actions: entryActions(entry),
      toast: entry.toast ?? true,
      sound: entry.sound ?? false,
      system: false,
    });
  }).catch(() => undefined);
  void invoke<ShellBellEntry[]>("notifications_take")
    .then((entries) => {
      const store = useNotificationStore.getState();
      for (const entry of entries) store.add(shellEntry(entry), false);
    })
    .catch(() => undefined);
}

// ── OS notifications ─────────────────────────────────────────────────────────

let permission: Promise<boolean> | null = null;

/** Ask once per run; the OS remembers the answer. */
function systemAllowed(): Promise<boolean> {
  permission ??= (async () => {
    if (inTauri) {
      if (await isPermissionGranted()) return true;
      return (await requestPermission()) === "granted";
    }
    if (typeof Notification === "undefined") return false;
    if (Notification.permission === "granted") return true;
    return (await Notification.requestPermission()) === "granted";
  })().catch(() => false);
  return permission;
}

async function sendSystem(notification: AppNotification) {
  if (!(await systemAllowed())) return;
  if (inTauri) sendNotification({ title: notification.title, body: notification.body });
  else new Notification(notification.title, { body: notification.body });
}

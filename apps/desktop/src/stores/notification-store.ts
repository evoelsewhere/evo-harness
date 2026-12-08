// The app's notifications: what the bell lists, plus the toasts on screen.
//
// Features do not write here directly — they call `notify()` from
// `@/features/notifications/notify`, which also decides whether a toast or an
// OS notification goes out. See /docs/features/notifications/spec.md at the repo root.

import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import { deferredStorage } from "@/lib/deferred-storage";
import type { NotificationKind } from "@/features/notifications/policy";
import type { CustomizeSection, PanelId, SettingsSection } from "@/stores/ui-store";

export type NotificationLevel = "info" | "success" | "warning" | "error";

/** Where clicking a notification takes the user. Plain data, so it survives a restart. */
export type NotificationTarget =
  | { type: "session"; id: string }
  | { type: "panel"; id: PanelId }
  | { type: "settings"; section?: SettingsSection }
  | { type: "customize"; section?: CustomizeSection }
  | { type: "url"; href: string };

/**
 * A button on a notification (notifications FR-14). Plain data, so it
 * survives a restart: `command` names a handler registered with
 * `registerNotificationCommand()`; with none registered the button is hidden.
 */
export interface NotificationAction {
  label: string;
  command: string;
}

export interface AppNotification {
  id: string;
  level: NotificationLevel;
  title: string;
  body?: string;
  /** The feature that raised it ("engine", "scheduler", …): shown as a label, used to filter and mute. */
  source: string;
  createdAt: number;
  read: boolean;
  target?: NotificationTarget;
  /**
   * Replaces an earlier notification with the same key instead of adding
   * another ("engine:exit", "scheduler:job-42"). The replacement is unread again.
   */
  key?: string;
  /** Buttons on the toast and the bell row; OS notifications have none. */
  actions?: NotificationAction[];
  /** What it is about (notifications FR-16); older records have none. */
  kind?: NotificationKind;
}

/** Notifications kept in the bell; the oldest go first. */
export const MAX_NOTIFICATIONS = 200;
/** Toasts on screen at once; a new one pushes the oldest out (it stays in the bell). */
export const MAX_TOASTS = 3;

const sameToast = (a: AppNotification, b: AppNotification) =>
  a.level === b.level && a.title === b.title && a.body === b.body;

interface NotificationStore {
  notifications: AppNotification[];
  /** Ids of notifications shown as toasts right now (not persisted). */
  toasts: string[];
  /**
   * How many notifications a toast stands for when toasts of one kind merged
   * (notifications FR-18): "2 replies ready". Not persisted.
   */
  toastCounts: Record<string, number>;

  /** `merge`: a toast of the same kind on screen gives way to this one, which counts both. */
  add(notification: AppNotification, toast: boolean, merge?: boolean): void;
  markRead(id: string): void;
  markAllRead(): void;
  remove(id: string): void;
  clear(): void;
  dismissToast(id: string): void;
}

export const useNotificationStore = create<NotificationStore>()(
  persist(
    (set) => ({
      notifications: [],
      toasts: [],
      toastCounts: {},

      add: (notification, toast, merge = false) =>
        set((s) => {
          const replaced = notification.key ? s.notifications.find((n) => n.key === notification.key) : undefined;
          const rest = replaced ? s.notifications.filter((n) => n.id !== replaced.id) : s.notifications;
          // A toast of the same kind on screen merges into this one (FR-18).
          const merged =
            toast && merge && notification.kind
              ? s.toasts.find((id) => id !== replaced?.id && s.notifications.find((n) => n.id === id)?.kind === notification.kind)
              : undefined;
          const toastCounts = merged
            ? { ...s.toastCounts, [notification.id]: (s.toastCounts[merged] ?? 1) + 1 }
            : s.toastCounts;
          // A repeat of a toast already on screen replaces it rather than stacking.
          const keep = (id: string) => {
            if (id === replaced?.id) return false;
            if (!toast) return true;
            if (id === merged) return false;
            const shown = s.notifications.find((n) => n.id === id);
            return !shown || !sameToast(shown, notification);
          };
          return {
            notifications: [notification, ...rest].slice(0, MAX_NOTIFICATIONS),
            toasts: [...(toast ? [notification.id] : []), ...s.toasts.filter(keep)].slice(0, MAX_TOASTS),
            toastCounts,
          };
        }),
      markRead: (id) =>
        set((s) => ({ notifications: s.notifications.map((n) => (n.id === id ? { ...n, read: true } : n)) })),
      markAllRead: () => set((s) => ({ notifications: s.notifications.map((n) => (n.read ? n : { ...n, read: true })) })),
      remove: (id) =>
        set((s) => ({
          notifications: s.notifications.filter((n) => n.id !== id),
          toasts: s.toasts.filter((t) => t !== id),
        })),
      clear: () => set({ notifications: [], toasts: [] }),
      dismissToast: (id) =>
        set((s) => {
          const { [id]: _gone, ...toastCounts } = s.toastCounts;
          return { toasts: s.toasts.filter((t) => t !== id), toastCounts };
        }),
    }),
    {
      name: "evo.notifications",
      storage: createJSONStorage(deferredStorage(() => localStorage)),
      // Do not disturb and the muted sources live in the shared preferences
      // now (`notification-prefs-store.ts`, notifications FR-24).
      partialize: (s) => ({ notifications: s.notifications }),
    },
  ),
);

export const unreadCount = (s: { notifications: AppNotification[] }) => s.notifications.filter((n) => !n.read).length;

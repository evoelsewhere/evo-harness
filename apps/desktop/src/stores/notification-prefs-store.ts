// The notification preferences in this window (docs/features/notifications/spec.md,
// FR-24; plan 3.9): one record the shell keeps in the app database and
// shares with every window (`notification_prefs_get` / `_set`,
// `notifications://prefs`). In the browser preview it lives in
// `localStorage`. Read with selectors; change with `update()`.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import { DEFAULT_PREFS, FOREVER, withDefaults, type NotificationPrefs } from "@/features/notifications/policy";
import { inTauri } from "@/lib/platform";

const PREVIEW_KEY = "evo.notification-prefs";
/** Where earlier versions kept Do not disturb and the muted sources, per window. */
const LEGACY_KEY = "evo.notifications";

interface PrefsStore {
  prefs: NotificationPrefs;
  loaded: boolean;
  /** Change some preferences; saved and shared at once. */
  update(change: Partial<NotificationPrefs> | ((prefs: NotificationPrefs) => Partial<NotificationPrefs>)): void;
}

export const useNotificationPrefs = create<PrefsStore>()((set, get) => ({
  prefs: DEFAULT_PREFS,
  loaded: false,
  update(change) {
    const current = get().prefs;
    const next = withDefaults({ ...current, ...(typeof change === "function" ? change(current) : change) });
    set({ prefs: next });
    void save(next);
  },
}));

async function save(prefs: NotificationPrefs) {
  if (inTauri) {
    await invoke("notification_prefs_set", { prefs }).catch(() => undefined);
    return;
  }
  try {
    localStorage.setItem(PREVIEW_KEY, JSON.stringify(prefs));
  } catch {
    // Private mode: the change lasts until the page reloads.
  }
}

/** Do not disturb and mutes an earlier version kept in this window, if any (carried over once). */
function legacy(): Partial<NotificationPrefs> | null {
  try {
    const state = JSON.parse(localStorage.getItem(LEGACY_KEY) ?? "null")?.state;
    const muted: string[] = Array.isArray(state?.mutedSources) ? state.mutedSources : [];
    if (!state?.doNotDisturb && muted.length === 0) return null;
    return { dndUntil: state?.doNotDisturb ? FOREVER : null, mutedSources: muted };
  } catch {
    return null;
  }
}

/** Read before the notification store rewrites its saved copy without them. */
const LEGACY = legacy();

let started = false;

/** Load the preferences and follow changes from other windows; once per window. */
export function startNotificationPrefs() {
  if (started) return;
  started = true;
  if (!inTauri) {
    try {
      useNotificationPrefs.setState({ prefs: withDefaults(JSON.parse(localStorage.getItem(PREVIEW_KEY) ?? "null")), loaded: true });
    } catch {
      useNotificationPrefs.setState({ loaded: true });
    }
    return;
  }
  void listen<NotificationPrefs>("notifications://prefs", ({ payload }) =>
    useNotificationPrefs.setState({ prefs: withDefaults(payload), loaded: true }),
  ).catch(() => undefined);
  void invoke<{ prefs: NotificationPrefs; saved: boolean }>("notification_prefs_get")
    .then(({ prefs, saved }) => {
      useNotificationPrefs.setState({ prefs: withDefaults(prefs), loaded: true });
      const carried = saved ? null : LEGACY;
      if (carried) useNotificationPrefs.getState().update(carried);
    })
    .catch(() => useNotificationPrefs.setState({ loaded: true }));
}

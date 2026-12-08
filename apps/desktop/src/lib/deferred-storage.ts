import type { StateStorage } from "zustand/middleware";

/** How long a store's save waits for more changes. */
const SAVE_DELAY_MS = 300;

const flushers = new Set<() => void>();

/** Write every store's waiting save now: before another window reads them. */
export function flushDeferredStorage() {
  for (const flush of flushers) flush();
}

/**
 * A store's saved state, written at most once per {@link SAVE_DELAY_MS} and
 * only when it changed. Zustand's `persist` saves on every `set`, and each
 * save wrote the whole state to localStorage synchronously on the UI thread;
 * a store that changes while a reply streams paid that each time. Reads see
 * the latest value at once, and what waits is written when the window hides
 * or closes, or before another window opens ({@link flushDeferredStorage}).
 */
export function deferredStorage(getStorage: () => StateStorage): () => StateStorage {
  return () => {
    const storage = getStorage();
    const pending = new Map<string, string | null>();
    const written = new Map<string, string | null>();
    let timer: ReturnType<typeof setTimeout> | null = null;

    const flush = () => {
      if (timer !== null) clearTimeout(timer);
      timer = null;
      for (const [key, value] of pending) {
        if (written.get(key) === value) continue;
        if (value === null) void storage.removeItem(key);
        else void storage.setItem(key, value);
        written.set(key, value);
      }
      pending.clear();
    };
    const schedule = () => {
      timer ??= setTimeout(flush, SAVE_DELAY_MS);
    };
    flushers.add(flush);
    if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
      window.addEventListener("pagehide", flush);
      window.addEventListener("beforeunload", flush);
    }
    if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
      // A window closed to the tray only hides; quitting from there may not unload it.
      document.addEventListener("visibilitychange", () => {
        if (document.visibilityState === "hidden") flush();
      });
    }

    return {
      getItem: (key) => (pending.has(key) ? (pending.get(key) ?? null) : storage.getItem(key)),
      setItem: (key, value) => {
        pending.set(key, value);
        schedule();
      },
      removeItem: (key) => {
        pending.set(key, null);
        schedule();
      },
    };
  };
}

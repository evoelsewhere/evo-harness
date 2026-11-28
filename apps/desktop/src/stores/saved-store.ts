// Saved messages in the Mates window (docs/features/evo-mates-team-work/
// spec.md, FR-1 – FR-3): the list across every conversation and, per chat,
// which lines are saved. Read again on `mates://saved`.

import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { savedApi, type SavedItem } from "@/lib/mates";

/** What a bubble or line gives to be saved. */
export interface SaveRequest {
  chatId: string;
  line: string;
  thread?: string | null;
  text: string;
  author: string;
  at: number;
}

interface SavedState {
  items: SavedItem[];
  load(): Promise<void>;
  toggle(request: SaveRequest): Promise<void>;
  remove(chatId: string, line: string): Promise<void>;
}

/** `chat\u0000line`: one saved message. */
export const savedKey = (chatId: string, line: string) => `${chatId}\u0000${line}`;

export const useSavedStore = create<SavedState>()((set, get) => ({
  items: [],
  async load() {
    const items = await savedApi.list().catch(() => null);
    if (items && JSON.stringify(items) !== JSON.stringify(get().items)) set({ items });
  },
  async toggle(request) {
    const saved = get().items.some((i) => i.chatId === request.chatId && i.line === request.line);
    if (saved) return get().remove(request.chatId, request.line);
    await savedApi
      .add({ chatId: request.chatId, line: request.line, thread: request.thread ?? null, excerpt: request.text, author: request.author, saidMs: request.at })
      .catch(() => undefined);
    await get().load();
  },
  async remove(chatId, line) {
    set((s) => ({ items: s.items.filter((i) => !(i.chatId === chatId && i.line === line)) }));
    await savedApi.remove(chatId, line).catch(() => undefined);
    await get().load();
  },
}));

/** The saved lines of every chat, as `savedKey`s (stable while the list is). */
let lastItems: SavedItem[] | null = null;
let lastKeys = new Set<string>();
export function savedKeys(items: SavedItem[]): Set<string> {
  if (items !== lastItems) {
    lastItems = items;
    lastKeys = new Set(items.map((i) => savedKey(i.chatId, i.line)));
  }
  return lastKeys;
}

/** Keep saved messages fresh (once per window). */
export function watchSaved(): () => void {
  void useSavedStore.getState().load();
  let stop: (() => void) | undefined;
  let live = true;
  void listen("mates://saved", () => void useSavedStore.getState().load())
    .then((unlisten) => {
      if (live) stop = unlisten;
      else unlisten();
    })
    .catch(() => undefined);
  return () => {
    live = false;
    stop?.();
  };
}

// Chat windows: "Open in › New window" shows one chat in a window of its own
// (src-tauri/src/window.rs). That window owns the chat's engine; the main
// window focuses it instead of showing the chat.

import { invoke } from "@tauri-apps/api/core";
import { flushDeferredStorage } from "@/lib/deferred-storage";
import { inTauri } from "@/lib/platform";

declare global {
  interface Window {
    __EVO_CHAT_WINDOW__?: string;
  }
}

/** The chat this window shows on its own; `null` in the main window. */
export const chatWindowId: string | null = (typeof window !== "undefined" && window.__EVO_CHAT_WINDOW__) || null;

/**
 * This page is the quick entry box, which shows one chat at a time as a
 * viewer (docs/features/quick-entry/spec.md, FR-11; plan 3.2).
 */
export const quickEntryWindow: boolean =
  typeof window !== "undefined" && window.location.pathname.endsWith("quick-entry.html");

/** This page is the Evo Mates window (docs/features/evo-mates/spec.md, FR-1). */
export const matesWindow: boolean = typeof window !== "undefined" && window.location.pathname.endsWith("mates.html");

/**
 * Not the main window: a chat window, the quick entry box or Evo Mates. Such
 * a window shows chats but leaves background chats, updates, split view and
 * the shell's requests to the main window.
 */
export const viewerWindow: boolean = chatWindowId !== null || quickEntryWindow || matesWindow;

export function openChatWindow(chat: string, title: string): Promise<void> {
  // The new window starts from the saved state: save what is waiting first.
  flushDeferredStorage();
  return invoke("chat_window_open", { chat, title });
}

/** Focus `chat`'s window; false when it has none. */
export function focusChatWindow(chat: string): Promise<boolean> {
  if (!inTauri || chat === chatWindowId) return Promise.resolve(false);
  return invoke<boolean>("chat_window_focus", { chat }).catch(() => false);
}

export function closeChatWindow(chat: string): Promise<void> {
  if (!inTauri) return Promise.resolve();
  return invoke<void>("chat_window_close", { chat }).catch(() => undefined);
}

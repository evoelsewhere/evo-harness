import * as React from "react";
import type { DragDropEvent } from "@tauri-apps/api/webview";
import { getCurrentWebview } from "@tauri-apps/api/webview";

/**
 * Files dragged from the system onto the window. `onEvent` sees every drag
 * event (enter, over, drop, leave) and may change between renders; nothing
 * listens while `enabled` is false or outside Tauri (a browser preview).
 */
export function useFileDrop(onEvent: (event: DragDropEvent) => void, enabled = true) {
  const handler = React.useRef(onEvent);
  handler.current = onEvent;

  React.useEffect(() => {
    if (!enabled) return;
    let stop: (() => void) | undefined;
    let live = true;
    let webview: ReturnType<typeof getCurrentWebview>;
    try {
      webview = getCurrentWebview();
    } catch {
      return;
    }
    void webview
      .onDragDropEvent((event) => handler.current(event.payload))
      .then((unlisten) => {
        if (live) stop = unlisten;
        else unlisten();
      })
      .catch(() => undefined);
    return () => {
      live = false;
      stop?.();
    };
  }, [enabled]);
}

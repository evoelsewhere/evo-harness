// Evo Harness's taskbar or dock badge (docs/features/notifications/spec.md,
// FR-15): how many chats wait for the person — an approval or a question in
// a runtime of this window, or the shell's `waiting` work for a chat no
// window runs. Off with the Badge switch in Settings → Notifications.

import * as React from "react";
import { setTaskbarBadge } from "@/lib/taskbar-badge";
import { useEngineStore } from "@/stores/engine-store";
import { useNotificationPrefs } from "@/stores/notification-prefs-store";
import { useSessionStore } from "@/stores/session-store";

/** Chats of `ids` that wait: a pending request in `asking`, or `waiting` work. */
export function waitingCount(ids: string[], asking: Set<string>, work: Record<string, string | undefined>): number {
  return ids.filter((id) => asking.has(id) || work[id] === "waiting").length;
}

/** Keeps the badge current; renders nothing. Mount once in the main window. */
export function WaitingBadge() {
  const on = useNotificationPrefs((s) => s.prefs.badge);
  const ids = useSessionStore((s) => s.sessions.map((c) => c.id).join("\n"));
  const work = useSessionStore((s) => s.work);
  // Chats with a request waiting in this window, as one stable string.
  const asking = useEngineStore((s) =>
    Object.entries(s.runtimes)
      .filter(([, runtime]) => (runtime?.transcript.permissions?.length ?? 0) > 0)
      .map(([chat]) => chat)
      .sort()
      .join("\n"),
  );
  const count = React.useMemo(
    () => waitingCount(ids ? ids.split("\n") : [], new Set(asking ? asking.split("\n") : []), work),
    [ids, asking, work],
  );
  React.useEffect(() => setTaskbarBadge(on ? count : 0), [on, count]);
  return null;
}

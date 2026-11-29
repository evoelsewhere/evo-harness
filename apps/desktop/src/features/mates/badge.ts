// The unread count on Evo Mates' taskbar or dock icon
// (docs/features/evo-mates-messaging/spec.md, FR-16): mates and channels
// that are unread or wait on the person. The drawing and the call to the
// shell are shared with Evo Harness (`lib/taskbar-badge.ts`).

import * as React from "react";
import { setTaskbarBadge } from "@/lib/taskbar-badge";
import { useMatesStore } from "@/stores/mates-store";
import { useSessionStore } from "@/stores/session-store";

export { badgeText } from "@/lib/taskbar-badge";

/** How many places to count: unread or waiting, hidden ones left out. */
export function badgeCount(
  places: { chat: string; seats: (string | null)[]; hidden: boolean }[],
  unread: Set<string>,
  work: Record<string, string | undefined>,
): number {
  return places.filter((p) => !p.hidden && (unread.has(p.chat) || [p.chat, ...p.seats].some((c) => c && work[c] === "waiting"))).length;
}

/** Keep the window's icon badge current (FR-16). */
export function useIconBadge() {
  const mates = useMatesStore((s) => s.mates);
  const channels = useMatesStore((s) => s.channels);
  const sessions = useSessionStore((s) => s.sessions);
  const work = useSessionStore((s) => s.work);
  const count = React.useMemo(() => {
    const unread = new Set(sessions.filter((c) => c.unread).map((c) => c.id));
    const places = [
      ...mates.map((m) => ({ chat: m.chatId, seats: [] as (string | null)[], hidden: m.hidden })),
      ...channels.map((c) => ({ chat: c.chatId, seats: c.members.map((m) => m.seatChatId), hidden: c.hidden })),
    ];
    return badgeCount(places, unread, work);
  }, [mates, channels, sessions, work]);
  React.useEffect(() => setTaskbarBadge(count), [count]);
  return count;
}

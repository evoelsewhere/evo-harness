import * as React from "react";
import {
  MessageScroller,
  MessageScrollerProvider,
  MessageScrollerButton,
  MessageScrollerContent,
  MessageScrollerItem,
  MessageScrollerViewport,
  useMessageScroller,
} from "@/components/ui/message-scroller";
import { Button } from "@/components/ui/button";
import { useEngineStore, usePaneEngine, useRestoring } from "@/stores/engine-store";
import { useSessionStore } from "@/stores/session-store";
import { ChatSkeleton } from "./chat-skeleton";
import { AssistantMessage, UserMessage } from "./chat-turn";
import type { Turn } from "./transcript";
import { clampStart, grownStart, initialStart, nearTop, startFor } from "./thread-window";
import { LearnedLine } from "@/components/learned-line";
import { usePaneChat } from "@/stores/engine-store";

/**
 * One turn of the thread. A delta replaces only the running turn's object, so
 * every earlier turn skips rendering while a reply streams.
 */
const ThreadTurn = React.memo(function ThreadTurn({ turn }: { turn: Turn }) {
  const chat = usePaneChat();
  return (
    <div className="flex flex-col gap-6">
      <MessageScrollerItem messageId={`${turn.id}-prompt`} scrollAnchor>
        <UserMessage turn={turn} />
      </MessageScrollerItem>
      <MessageScrollerItem messageId={`${turn.id}-reply`}>
        <AssistantMessage turn={turn} />
        {/* A learned skill changed after this reply (learning-layers FR-18). */}
        {chat && turn.status !== "running" && <LearnedLine chat={chat} turnEntry={turn.entryId} className="mt-2" />}
      </MessageScrollerItem>
    </div>
  );
});

/**
 * Whether this pane shows a new chat's empty screen: nothing said yet, nothing
 * loading and no load error. The chat view then centres the composer.
 */
export function useThreadEmpty(): boolean {
  const empty = usePaneEngine((s) => s.transcript.turns.length === 0);
  const restoring = useRestoring();
  const activeId = usePaneEngine((s) => s.activeId);
  const focused = useEngineStore((s) => s.activeId === activeId);
  const switching = useSessionStore((s) => {
    if (!focused || !s.currentId || s.currentId === activeId) return false;
    const target = s.sessions.find((chat) => chat.id === s.currentId) ?? s.archived.find((chat) => chat.id === s.currentId);
    return Boolean(target && !target.draft);
  });
  const failed = usePaneEngine((s) => (s.status === "ready" ? s.error : undefined));
  return empty && !switching && !restoring && !failed;
}

/**
 * Chats whose next new turn the thread brings into view: the person just sent
 * it, maybe while reading older turns. Auto-scroll alone only follows a thread
 * that is already at its end, and the turn appears once the engine has it.
 */
const followNext = new Set<string>();

/** Bring this chat's next turn into view when it appears (the composer sent it). */
export function followNextTurn(chatId: string | null | undefined, on = true) {
  if (!chatId) return;
  if (on) followNext.add(chatId);
  else followNext.delete(chatId);
}

/** Whether `element` shows in `area`, its top at least (a prompt the scroller brought into view). */
export function inView(element: Pick<HTMLElement, "getBoundingClientRect">, area: Pick<HTMLElement, "getBoundingClientRect">): boolean {
  const box = element.getBoundingClientRect();
  const view = area.getBoundingClientRect();
  return box.top >= view.top - 1 && box.top < view.bottom;
}

/**
 * Whether the scroller's space under the last prompt shows in `area`: the
 * spacer is there and the view reaches into it (it is the last thing in the
 * thread, so the view reaches it when it is within its height of the end).
 */
export function leftoverSpaceShows(area: Pick<HTMLElement, "scrollHeight" | "scrollTop" | "clientHeight" | "querySelector">): boolean {
  const spacer = area.querySelector<HTMLElement>("[data-message-scroller-spacer]");
  if (!spacer || spacer.hidden) return false;
  const height = spacer.offsetHeight;
  if (height <= 0) return false;
  return area.scrollHeight - area.scrollTop - area.clientHeight < height;
}

/** The prompt of turn `id` in the thread, if it is mounted. */
function promptElement(area: HTMLElement, id: string): HTMLElement | null {
  return area.querySelector<HTMLElement>(`[data-message-id="${CSS.escape(`${id}-prompt`)}"]`);
}

/** The scrolling thread of one chat; its scroller state is fresh per mount. */
function ThreadScroller() {
  const turns = usePaneEngine((s) => s.transcript.turns);
  const busy = usePaneEngine((s) => s.transcript.busy);
  const { scrollToMessage, scrollToEnd } = useMessageScroller();
  const lastTurn = turns.at(-1)?.id;
  const chatId = usePaneEngine((s) => s.activeId);
  const viewport = React.useRef<HTMLDivElement>(null);
  // Only the latest turns are mounted; earlier ones mount as the person
  // scrolls up to them (thread-window.ts).
  const [start, setStart] = React.useState(() => initialStart(turns.length));
  const from = clampStart(start, turns.length);
  const shown = from === 0 ? turns : turns.slice(from);
  const live = React.useRef({ from, count: turns.length, busy, first: shown[0]?.id });
  live.current = { from, count: turns.length, busy, first: shown[0]?.id };
  // Where the first mounted prompt sat before a batch mounted above it, so the
  // view stays on what the person was reading.
  const anchor = React.useRef<{ id: string; top: number } | null>(null);
  // A smooth jump to a turn is under way (until this time, or until it ends
  // or the person scrolls): mounting more above it would throw it off.
  const jumping = React.useRef(0);
  const pendingJump = React.useRef<string | null>(null);
  const grow = React.useCallback(() => {
    const area = viewport.current;
    const { from, first } = live.current;
    if (!area || from === 0 || anchor.current || Date.now() < jumping.current) return;
    if (!nearTop(area.scrollTop, area.clientHeight)) return;
    const prompt = first ? promptElement(area, first) : null;
    if (prompt && first) anchor.current = { id: first, top: prompt.getBoundingClientRect().top };
    setStart(grownStart(from));
  }, []);
  React.useLayoutEffect(() => {
    const area = viewport.current;
    const held = anchor.current;
    anchor.current = null;
    if (area && held) {
      const prompt = promptElement(area, held.id);
      const moved = prompt ? prompt.getBoundingClientRect().top - held.top : 0;
      if (Math.abs(moved) > 0.5) area.scrollTop += moved;
    }
    // Still near the top (short turns, a tall window): mount the next batch.
    const frame = requestAnimationFrame(grow);
    return () => cancelAnimationFrame(frame);
  }, [from, grow]);
  /**
   * Go to turn `id`'s prompt: smoothly, or at once from far away (a smooth
   * scroll would lay out every turn it passes).
   */
  const jumpTo = React.useCallback(
    (id: string, behavior: ScrollBehavior = "smooth") => {
      jumping.current = Date.now() + 5000;
      scrollToMessage(`${id}-prompt`, { align: "start", behavior });
    },
    [scrollToMessage],
  );
  // Scrolling near the top mounts earlier turns; back at the end of a
  // finished thread, the turns mounted above the latest ones go again.
  React.useEffect(() => {
    const area = viewport.current;
    if (!area) return;
    let timer = 0;
    const settled = () => {
      if (!jumping.current) return;
      jumping.current = 0;
      grow();
    };
    const onScroll = () => {
      grow();
      window.clearTimeout(timer);
      const { from, count, busy } = live.current;
      if (busy || from >= initialStart(count) || Date.now() < jumping.current) return;
      if (area.scrollHeight - area.scrollTop - area.clientHeight > 2) return;
      timer = window.setTimeout(() => {
        const now = live.current;
        if (now.busy || Date.now() < jumping.current || area.scrollHeight - area.scrollTop - area.clientHeight > 2) return;
        setStart(initialStart(now.count));
      }, 400);
    };
    const intents = ["scrollend", "wheel", "touchstart", "keydown", "pointerdown"] as const;
    area.addEventListener("scroll", onScroll, { passive: true });
    for (const name of intents) area.addEventListener(name, settled, { passive: true });
    return () => {
      window.clearTimeout(timer);
      area.removeEventListener("scroll", onScroll);
      for (const name of intents) area.removeEventListener(name, settled);
    };
  }, [grow]);
  React.useEffect(() => {
    if (!chatId || !lastTurn || !followNext.has(chatId)) return;
    followNext.delete(chatId);
    // The scroller anchors a new prompt at the top by itself, and then keeps
    // the space under it only as tall as the reply still needs. Jumping to it
    // again would switch that off and leave a screen of empty space under
    // the finished reply, so jump only when the prompt did not come into
    // view (after the turn has laid out and the scroller has had its frame).
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        const area = viewport.current;
        const prompt = area && promptElement(area, lastTurn);
        if (area && prompt && inView(prompt, area)) return;
        jumpTo(lastTurn);
      });
    });
    return () => cancelAnimationFrame(frame);
  }, [chatId, lastTurn]);
  // While a reply streams, the scroller keeps space under the sent prompt so
  // the prompt can sit at the top. Once the turn is over that space is only
  // empty: when it shows, the thread settles to its real end (the reply at
  // the bottom); scrolled up, it goes when the person scrolls down to it.
  React.useEffect(() => {
    const area = viewport.current;
    if (busy || !area) return;
    const settle = () => {
      if (leftoverSpaceShows(area)) scrollToEnd({ behavior: "auto" });
    };
    const frame = requestAnimationFrame(settle);
    area.addEventListener("scroll", settle, { passive: true });
    return () => {
      cancelAnimationFrame(frame);
      area.removeEventListener("scroll", settle);
    };
  }, [busy, scrollToEnd]);
  // Quick entry's Open in Evo / Review in Evo: go to the turn, or to the
  // latest one for a question, which shows by the composer (quick-entry FR-15).
  const openTarget = useEngineStore((s) => (s.openTarget && s.openTarget.chat === chatId ? s.openTarget : null));
  React.useEffect(() => {
    if (!openTarget || openTarget.kind === "panel") return;
    const turn = openTarget.kind === "turn" ? openTarget.id : lastTurn;
    if (!turn) return;
    // A turn above the mounted ones mounts first, then the thread goes to it.
    const next = startFor(turns.findIndex((item) => item.id === turn), from);
    if (next < from) {
      jumping.current = Date.now() + 5000;
      pendingJump.current = turn;
      setStart(next);
      return;
    }
    const frame = requestAnimationFrame(() => jumpTo(turn));
    return () => cancelAnimationFrame(frame);
  }, [openTarget?.at]);
  React.useEffect(() => {
    const turn = pendingJump.current;
    const area = viewport.current;
    // The turn mounts with the next render: the effect asking for it may run
    // in the same commit as this one (a chat that opens at a turn).
    if (!turn || !area || !promptElement(area, turn)) return;
    pendingJump.current = null;
    const frame = requestAnimationFrame(() => jumpTo(turn, "auto"));
    return () => cancelAnimationFrame(frame);
  }, [from]);
  return (
    <MessageScroller>
      <MessageScrollerViewport ref={viewport}>
        <MessageScrollerContent aria-busy={busy} className="mx-auto w-full max-w-(--chat-width) gap-8 px-6 py-6">
          {shown.map((turn) => (
            <ThreadTurn key={turn.id} turn={turn} />
          ))}
        </MessageScrollerContent>
      </MessageScrollerViewport>
      <MessageScrollerButton />
    </MessageScroller>
  );
}

/** The thread (shadcn/ui AI Elements · Chat): the person's turn anchors the scroll. */
export function ChatThread() {
  const turns = usePaneEngine((s) => s.transcript.turns);
  const restoring = useRestoring();
  // A chat was clicked and is on its way (the sidebar shows it, the thread not yet).
  const activeId = usePaneEngine((s) => s.activeId);
  // Only the focused pane follows the sidebar's pick (split view, FR-4).
  const focused = useEngineStore((s) => s.activeId === activeId);
  const switching = useSessionStore((s) => {
    if (!focused || !s.currentId || s.currentId === activeId) return false;
    const target = s.sessions.find((chat) => chat.id === s.currentId) ?? s.archived.find((chat) => chat.id === s.currentId);
    return Boolean(target && !target.draft);
  });
  // A saved chat that could not be loaded (the engine is up but said no).
  const failed = usePaneEngine((s) => (s.status === "ready" ? s.error : undefined));

  // A saved chat is loading: its shape, not the previous chat or the empty "new chat" screen.
  if (switching || (restoring && turns.length === 0)) return <ChatSkeleton />;

  if (turns.length === 0) {
    if (failed) {
      return (
        <div className="grid h-full place-items-center px-6">
          <div className="flex max-w-md flex-col items-center gap-3 text-center">
            <p className="text-sm text-muted-foreground" data-selectable>
              {failed}
            </p>
            <Button size="sm" variant="outline" onClick={() => void useEngineStore.getState().start()}>
              Try again
            </Button>
          </div>
        </div>
      );
    }
    // The empty screen sits with the composer in the chat view (useThreadEmpty).
    return null;
  }

  // The provider applies "open at the end" only once, so each chat (and each
  // remount after loading) gets a fresh one and opens at its latest message.
  return (
    <MessageScrollerProvider key={activeId} autoScroll>
      <ThreadScroller />
    </MessageScrollerProvider>
  );
}

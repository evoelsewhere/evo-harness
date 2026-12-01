// What a line offers beyond its text (docs/features/evo-mates-messaging/
// spec.md, FR-3, FR-5, FR-10, FR-14, FR-17): reaction chips with who reacted,
// the hover bar (reactions, Reply, Pin, Forward), and a link's card.

import * as React from "react";
import { listen } from "@tauri-apps/api/event";
import { ArrowUpRightIcon, BookmarkIcon, BookmarkMinusIcon, ForwardIcon, InfoIcon, LinkIcon, MessagesSquareIcon, PinIcon, PinOffIcon, ReplyIcon, Share2Icon } from "lucide-react";
import { firstMessageLink } from "./links-logic";
import { reactionsFor } from "./reaction-answer";
import type { Shared } from "./message-markup";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { channelsApi, matesApi, type ChannelReaction, type LinkPreview, type ReactionKind } from "@/lib/mates";
import { inTauri } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { useMatesPrefs } from "@/stores/mates-prefs-store";
import { emojiOf, REACTIONS } from "./message-markup";

/** A channel's reactions by line, read again when any changes (FR-3). */
export function useChannelReactions(channel: string): Map<string, ChannelReaction[]> {
  const [list, setList] = React.useState<ChannelReaction[]>([]);
  React.useEffect(() => {
    let gone = false;
    const read = () =>
      void channelsApi
        .reactions(channel)
        .then((next) => !gone && setList(next))
        .catch(() => undefined);
    read();
    const stop = inTauri ? listen<{ channel?: string }>("mates://reactions", ({ payload }) => payload?.channel === channel && read()) : null;
    return () => {
      gone = true;
      void stop?.then((off) => off());
    };
  }, [channel]);
  return React.useMemo(() => {
    const map = new Map<string, ChannelReaction[]>();
    for (const r of list) map.set(r.message, [...(map.get(r.message) ?? []), r]);
    return map;
  }, [list]);
}

/** The chips under a line: one per reaction with its count; hover says who (FR-3). */
export function ReactionChips({
  reactions,
  nameOf,
  onToggle,
  align,
}: {
  reactions: ChannelReaction[];
  nameOf(reactor: string): string;
  onToggle(kind: ReactionKind): void;
  align: "start" | "end";
}) {
  if (!reactions.length) return null;
  const groups = REACTIONS.map((r) => ({ ...r, by: reactions.filter((x) => x.reaction === r.kind) })).filter((g) => g.by.length);
  return (
    <div className={cn("mt-1 flex flex-wrap gap-1", align === "end" ? "justify-end" : "justify-start")}>
      {groups.map((group) => {
        const mine = group.by.some((r) => r.reactor === "person");
        const names = group.by.map((r) => (r.reactor === "person" ? "You" : nameOf(r.reactor)));
        return (
          <Tooltip key={group.kind}>
            <TooltipTrigger
              render={
                <button
                  type="button"
                  aria-pressed={mine}
                  aria-label={`${group.label}: ${names.join(", ")}`}
                  onClick={() => onToggle(group.kind)}
                  className={cn(
                    "flex h-6 items-center gap-1 rounded-full px-2 text-xs shadow-[0_0_0_1px_var(--border)] transition-colors hover:bg-accent",
                    mine ? "bg-brand/10 text-foreground shadow-[0_0_0_1px_var(--brand)]" : "bg-background text-muted-foreground",
                  )}
                />
              }
            >
              <span>{group.emoji}</span>
              <span className="tabular-nums">{group.by.length}</span>
            </TooltipTrigger>
            <TooltipContent>{names.join(", ")}</TooltipContent>
          </Tooltip>
        );
      })}
    </div>
  );
}

/** A member's line's details, read when the tooltip opens (evo-mates-team-work FR-9). */
function LineDetails({ load }: { load(): Promise<string[]> }) {
  const [text, setText] = React.useState<string | null>(null);
  return (
    <Tooltip
      onOpenChange={(open) => {
        if (open && text === null)
          void load()
            .then((parts) => setText(parts.length ? parts.join(" · ") : "No cost recorded for this line"))
            .catch(() => setText("No cost recorded for this line"));
      }}
    >
      <TooltipTrigger
        render={
          <button
            type="button"
            aria-label={text ? `Details: ${text}` : "Details"}
            className="flex size-7 items-center justify-center rounded-full text-muted-foreground hover:bg-muted hover:text-foreground"
          />
        }
      >
        <InfoIcon className="size-3.5" />
      </TooltipTrigger>
      <TooltipContent>{text ?? "…"}</TooltipContent>
    </Tooltip>
  );
}

/** The hover bar of a channel line or a bubble (FR-3, FR-5, FR-10, FR-14). */
export function LineBar({
  side,
  mine,
  pinned,
  onReact,
  onReply,
  onPin,
  onForward,
  onThread,
  onShare,
  onCopyLink,
  saved = false,
  onSave,
  details,
  question = false,
}: {
  side: "start" | "end";
  mine?: ReactionKind;
  pinned: boolean;
  onReact?(kind: ReactionKind | null): void;
  onReply?(): void;
  onPin(): void;
  onForward(): void;
  /** Reply in thread (evo-mates-threads-board FR-1). */
  onThread?(): void;
  /** Share it, or select more to share (FR-16). */
  onShare?(): void;
  /** Copy its link (FR-17). */
  onCopyLink?(): void;
  /** Save it for later (evo-mates-team-work FR-1). */
  saved?: boolean;
  onSave?(): void;
  /** A member's line: its cost, model and time (evo-mates-team-work FR-9). */
  details?(): Promise<string[]>;
  /** A question to the person: 👍 and 👎 first, "React to answer" (messaging FR-21). */
  question?: boolean;
}) {
  const button = "flex size-7 items-center justify-center rounded-full text-muted-foreground hover:bg-muted hover:text-foreground";
  return (
    <div
      className={cn(
        // Shown once the pointer rests on the message, not as it passes (owner, 2026-12-01); at once for the keyboard.
        "pointer-events-none invisible absolute -top-4 z-10 flex items-center gap-0.5 rounded-full bg-popover p-0.5 opacity-0 shadow-md ring-1 ring-foreground/10 transition-[opacity,visibility] duration-100",
        "group-hover/line:pointer-events-auto group-hover/line:visible group-hover/line:opacity-100 group-hover/line:delay-[400ms]",
        "group-focus-within/line:pointer-events-auto group-focus-within/line:visible group-focus-within/line:opacity-100 group-focus-within/line:delay-0",
        side === "end" ? "right-2" : "left-2",
      )}
    >
      {onReact && question && <span className="px-1.5 text-[11px] whitespace-nowrap text-muted-foreground">React to answer</span>}
      {onReact &&
        reactionsFor(question).map((r) => (
          <button
            key={r.kind}
            type="button"
            aria-label={r.label}
            aria-pressed={mine === r.kind}
            onClick={() => onReact(mine === r.kind ? null : r.kind)}
            className={cn("flex size-7 items-center justify-center rounded-full text-[13px] motion-safe:hover:scale-125", mine === r.kind && "bg-brand/15")}
          >
            {r.emoji}
          </button>
        ))}
      {onReact && <span className="mx-0.5 h-4 w-px bg-border" />}
      {onReply && (
        <button type="button" aria-label="Reply" title="Reply" onClick={onReply} className={button}>
          <ReplyIcon className="size-4" />
        </button>
      )}
      {onThread && (
        <button type="button" aria-label="Reply in thread" title="Reply in thread" onClick={onThread} className={button}>
          <MessagesSquareIcon className="size-3.5" />
        </button>
      )}
      <button type="button" aria-label={pinned ? "Unpin" : "Pin"} title={pinned ? "Unpin" : "Pin"} onClick={onPin} className={button}>
        {pinned ? <PinOffIcon className="size-3.5" /> : <PinIcon className="size-3.5" />}
      </button>
      {onSave && (
        <button type="button" aria-label={saved ? "Remove from saved" : "Save for later"} title={saved ? "Remove from saved" : "Save for later"} onClick={onSave} className={button}>
          {saved ? <BookmarkMinusIcon className="size-3.5" /> : <BookmarkIcon className="size-3.5" />}
        </button>
      )}
      <button type="button" aria-label="Forward" title="Forward" onClick={onForward} className={button}>
        <ForwardIcon className="size-3.5" />
      </button>
      {onShare && (
        <button type="button" aria-label="Share to another conversation" title="Share…" onClick={onShare} className={button}>
          <Share2Icon className="size-3.5" />
        </button>
      )}
      {onCopyLink && (
        <button type="button" aria-label="Copy link" title="Copy link" onClick={onCopyLink} className={button}>
          <LinkIcon className="size-3.5" />
        </button>
      )}
      {details && <LineDetails load={details} />}
    </div>
  );
}

/** Lines shared from another conversation, as a card with a link back (evo-mates-threads-board FR-16). */
export function SharedCard({ shared, onOpen, me = false }: { shared: Shared; onOpen(path: string): void; me?: boolean }) {
  const link = firstMessageLink(shared.link);
  return (
    <div className={cn("mb-1.5 rounded-xl px-2.5 py-2 text-[12.5px]", me ? "bg-white/15" : "bg-background/70 shadow-[0_0_0_1px_var(--border)]")}>
      <div className={cn("mb-1 flex items-center gap-1.5 text-[11.5px] font-medium", me ? "text-brand-foreground/80" : "text-muted-foreground")}>
        <Share2Icon className="size-3" />
        Shared from {shared.from} · {shared.lines} {shared.lines === 1 ? "message" : "messages"}
        {link && (
          <button type="button" onClick={() => onOpen(`message/${link.chat}/${link.line}`)} className="ml-auto flex items-center gap-0.5 underline-offset-2 hover:underline">
            Open
            <ArrowUpRightIcon className="size-3" />
          </button>
        )}
      </div>
      <div className="line-clamp-6 text-[13px] whitespace-pre-wrap">{shared.text}</div>
    </div>
  );
}

/** A message link in a line, as a card that opens the message (FR-17). */
export function MessageLinkCard({ text, placeOfChat, onOpen }: { text: string; placeOfChat(chat: string): string | null; onOpen(path: string): void }) {
  const link = firstMessageLink(text);
  if (!link) return null;
  const place = placeOfChat(link.chat);
  return (
    <button
      type="button"
      onClick={() => onOpen(`message/${link.chat}/${link.line}`)}
      className="mt-1 flex max-w-72 items-center gap-2 rounded-xl bg-muted/60 px-3 py-1.5 text-left text-[12.5px] shadow-[0_0_0_1px_var(--border)] hover:bg-muted"
    >
      <LinkIcon className="size-3.5 shrink-0 text-muted-foreground" />
      <span className="min-w-0 truncate">
        A message in <span className="font-medium text-foreground">{place ?? "another conversation"}</span>
      </span>
      <ArrowUpRightIcon className="size-3.5 shrink-0 text-muted-foreground" />
    </button>
  );
}

/** The first web address in a text. */
export function firstLink(text: string): string | null {
  const match = /\bhttps?:\/\/[^\s<>()"'`\]]+[^\s<>()"'`\].,;:!?]/i.exec(text);
  return match ? match[0] : null;
}

/** A link's card under a line, when link previews are on (FR-17). */
export function LinkCard({ text }: { text: string }) {
  const on = useMatesPrefs((s) => s.linkPreviews);
  const url = on ? firstLink(text) : null;
  const [card, setCard] = React.useState<LinkPreview | null>(null);
  React.useEffect(() => {
    setCard(null);
    if (!url || !inTauri) return;
    let gone = false;
    void matesApi
      .linkPreview(url)
      .then((found) => !gone && setCard(found))
      .catch(() => undefined);
    return () => {
      gone = true;
    };
  }, [url]);
  if (!card) return null;
  return (
    <a
      href={card.url}
      target="_blank"
      rel="noreferrer noopener"
      className="mt-1 flex max-w-sm min-w-0 overflow-hidden rounded-2xl bg-card text-left shadow-[0_0_0_1px_var(--border)] transition-colors hover:bg-accent/40"
    >
      {card.image && <img src={card.image} alt="" className="h-20 w-24 shrink-0 object-cover" referrerPolicy="no-referrer" />}
      <span className="flex min-w-0 flex-col gap-0.5 px-3 py-2">
        <span className="truncate text-[11px] text-muted-foreground">{card.site}</span>
        <span className="line-clamp-2 text-[13px] font-medium text-foreground">{card.title}</span>
        {card.description && <span className="line-clamp-1 text-xs text-muted-foreground">{card.description}</span>}
      </span>
    </a>
  );
}

export { emojiOf };

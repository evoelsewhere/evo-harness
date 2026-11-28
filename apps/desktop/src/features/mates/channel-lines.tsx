// The lines of a channel (docs/features/evo-mates/spec.md, FR-14 – FR-19):
// bubbles, who answers, hand-off cards, notices and retro cards, with what
// each line can do (react, reply, pin, forward, reply in thread). Shared by
// the channel's feed and its thread panel (evo-mates-threads-board FR-1).

import * as React from "react";
import { ArrowRightIcon, BookmarkIcon, CheckIcon, ChevronRightIcon, Columns3Icon, Share2Icon } from "lucide-react";
import { openAppLink, openLinkPath } from "./app-links";
import { answerDisplay } from "./reaction-answer";
import { linkPlaces, splitLinks, type Place } from "./links-logic";
import { showCardLink, useBoardStore } from "@/stores/board-store";
import { linkCards } from "./board-logic";
import { Markdown } from "@/components/markdown";
import { openFileRef } from "@/components/open-file-ref";
import { MateFace } from "@/components/mate-face/mate-face";
import { formatRelative } from "@/lib/format";
import type { ChannelReaction, Mate, ReactionKind } from "@/lib/mates";
import { cn } from "@/lib/utils";
import { boldMentions, handoffSummary, handoffVerb, mentionParts, type ChannelRow, type ThreadSummary } from "./channel-rows";
import { MatePresenceFace } from "./presence-face";
import { clockTime } from "./thread-rows";
import { BUBBLE_TEXT } from "./bubble-style";
import { splitMessage } from "./attachments";
import { NamedFiles, SentByMe } from "./attachment-views";
import { RetroCard } from "./retro-card";
import { LineBar, LinkCard, MessageLinkCard, ReactionChips, SharedCard } from "./line-tools";
import { parsePrompt, type ReplyTo } from "./message-markup";
import { jumpToMessage } from "./pins-bar";

/** "3 replies · Writer, Analyst · 2 min ago" under a thread's parent (FR-2). */
function ThreadSummaryButton({
  summary,
  resolved,
  faceOf,
  nameOf,
  onOpen,
}: {
  summary: ThreadSummary;
  /** Resolved threads fold to this line (FR-21). */
  resolved: boolean;
  faceOf(id: string): Mate | undefined;
  nameOf(id: string): string;
  onOpen(): void;
}) {
  const names = summary.repliers.slice(0, 2).map((id) => (id === "person" ? "You" : nameOf(id)));
  const more = summary.repliers.length - names.length;
  return (
    <button
      type="button"
      onClick={onOpen}
      className="mt-1 flex max-w-full items-center gap-1.5 rounded-full py-0.5 pr-2.5 pl-1 text-[11.5px] text-muted-foreground transition-colors hover:bg-muted"
    >
      <span className="flex shrink-0 -space-x-1">
        {summary.repliers
          .filter((id) => id !== "person")
          .slice(0, 3)
          .map((id) => {
            const mate = faceOf(id);
            return mate ? <MateFace key={id} avatar={mate.avatar} size={16} plate={false} label={mate.name} className="rounded-full ring-1 ring-background" /> : null;
          })}
      </span>
      {resolved && <span className="shrink-0 rounded-full bg-emerald-500/10 px-1.5 text-[11px] font-medium text-emerald-700 dark:text-emerald-300">Resolved</span>}
      <span className="shrink-0 font-medium text-brand">
        {summary.count} {summary.count === 1 ? "reply" : "replies"}
      </span>
      <span className="min-w-0 truncate">
        · {names.join(", ")}
        {more > 0 ? ` +${more}` : ""} · {formatRelative(summary.last)}
      </span>
    </button>
  );
}

function Line({ children, tone = "muted" }: { children: React.ReactNode; tone?: "muted" | "warn" }) {
  return (
    <div className="flex justify-center px-6 py-1.5">
      <span
        className={cn(
          "max-w-[85%] rounded-full px-3 py-1 text-center text-[11.5px]",
          // A hand-off's long URL breaks like a bubble's (qa-2026-11-28, H1).
          BUBBLE_TEXT,
          tone === "warn" ? "bg-destructive/10 text-destructive" : "bg-muted/60 text-muted-foreground",
        )}
      >
        {children}
      </span>
    </div>
  );
}

/** A hand-off as a card: sender → receiver, the verb, a summary that opens (FR-20; QA C1). */
function HandoffCard({ row, faceOf, folder }: { row: Extract<ChannelRow, { kind: "handoff" }>; faceOf(id: string): Mate | undefined; folder: string | null }) {
  const [open, setOpen] = React.useState(false);
  const from = faceOf(row.from);
  const to = faceOf(row.to);
  const summary = handoffSummary(row.text);
  const full = handoffSummary(row.text, 4000);
  const long = full !== summary;
  return (
    <div className="flex flex-col items-center px-6 py-1">
      <button
        type="button"
        aria-expanded={long ? open : undefined}
        onClick={() => long && setOpen(!open)}
        className={cn(
          "flex max-w-[min(560px,90%)] min-w-0 items-start gap-2 rounded-2xl bg-muted/50 px-3 py-1.5 text-left text-[12px] text-muted-foreground shadow-[0_0_0_1px_var(--border)]",
          long && "hover:bg-muted",
          BUBBLE_TEXT,
        )}
      >
        <span className="flex shrink-0 items-center gap-1 pt-px">
          {from ? <MatePresenceFace mate={from} size={18} ring="var(--background)" /> : null}
          <ArrowRightIcon className="size-3" />
          {to ? <MatePresenceFace mate={to} size={18} ring="var(--background)" /> : null}
        </span>
        <span className={cn("min-w-0 flex-1", !open && "line-clamp-1")}>
          <span className="font-medium text-foreground">{row.fromName}</span> {handoffVerb(row.handoff)}{" "}
          <span className="font-medium text-foreground">{row.toName}</span>
          {summary && <span data-find-text>: {open ? full : summary}</span>}
        </span>
        {long && <ChevronRightIcon className={cn("mt-0.5 size-3 shrink-0 transition-transform", open && "rotate-90")} />}
      </button>
      {/* Files given with it (evo-mates-messaging FR-6). */}
      {row.files.length > 0 && (
        <div className="mt-1 flex max-w-[min(560px,90%)] justify-center">
          <NamedFiles text="" paths={row.files} root={folder} />
        </div>
      )}
    </div>
  );
}

/** What every line of a channel can do (evo-mates-messaging FR-3, FR-5, FR-10, FR-14). */
export interface LineActions {
  reactions: Map<string, ChannelReaction[]>;
  react(message: string, kind: ReactionKind | null): void;
  reply(to: ReplyTo): void;
  pinned: Set<string>;
  pin(key: string, text: string): void;
  forward(from: string, text: string): void;
  nameOf(id: string): string;
  /** Open the thread under a line; absent inside a thread (evo-mates-threads-board FR-1, D3). */
  openThread?(root: string): void;
  /** Start sharing from a line (FR-16), and select mode's lines. */
  share?(line: string): void;
  selecting?: Set<string> | null;
  toggleSelect?(line: string): void;
  /** Copy a line's link (FR-17). */
  copyLink?(line: string): void;
  /** Threads resolved in this channel (FR-21). */
  resolved?: Set<string>;
  /** Mates' lines that ask the person, and those answered by a reaction (messaging FR-19 – FR-21). */
  questions?: Set<string>;
  answered?: Set<string>;
  /** `#channel` and `@mate` as links, and a chat's place name (FR-17). */
  places?: Place[];
  placeOfChat?(chat: string): string | null;
  /** Lines saved for later, and saving one (evo-mates-team-work FR-1). */
  saved?: Set<string>;
  save?(key: string, text: string, author: string): void;
  /** A member's line's cost, model and time (evo-mates-team-work FR-9). */
  details?(key: string, author: string): Promise<string[]>;
}
export const LineContext = React.createContext<LineActions | null>(null);

/** A line that mentions the person (`@you`, FR-18). */
const MENTIONS_YOU = /(^|[^\p{L}\p{N}@])@you(?![\p{L}\p{N}_])/iu;

export function RowView({ row, faceOf, names, folder }: { row: ChannelRow; faceOf(id: string): Mate | undefined; names: string[]; folder: string | null }) {
  switch (row.kind) {
    case "day":
      return null;
    case "time":
      return <div className="mt-2 py-1 text-center text-[11px] text-muted-foreground tabular-nums">{clockTime(row.at)}</div>;
    case "route":
      // Who answers, with their faces (FR-20; evo-mates FR-36).
      return (
        <div className="flex justify-center px-6 py-1">
          <span className={cn("flex max-w-[85%] items-center gap-1.5 rounded-full bg-muted/60 py-0.5 pr-3 pl-1 text-[11.5px] text-muted-foreground", BUBBLE_TEXT)}>
            <span className="flex -space-x-1">
              {row.picked.slice(0, 3).map((id) => {
                const mate = faceOf(id);
                return mate ? <MatePresenceFace key={id} mate={mate} size={18} ring="var(--background)" /> : null;
              })}
            </span>
            {!row.picked.length && <span className="w-1.5" />}
            {row.text}
          </span>
        </div>
      );
    case "handoff":
      return <HandoffCard row={row} faceOf={faceOf} folder={folder ?? faceOf(row.from)?.folder ?? null} />;
    case "notice":
      return <Line tone={row.stop ? "warn" : "muted"}>{row.text}</Line>;
    case "share":
      return <ShareLine row={row} faceOf={faceOf} />;
    case "board":
      // A card's change: its key opens the card (evo-mates-threads-board FR-13).
      return (
        <Line>
          <Columns3Icon className="mr-1 inline size-3 -translate-y-px" />
          {row.text.split(row.card).map((part, i, all) => (
            <React.Fragment key={i}>
              {part}
              {i < all.length - 1 && (
                <button type="button" onClick={() => useBoardStore.getState().showCard(row.card)} className="font-medium text-link hover:underline">
                  {row.card}
                </button>
              )}
            </React.Fragment>
          ))}
        </Line>
      );
    case "retro":
      return <RetroCard card={row.card} />;
    case "bubble":
      return <BubbleLine row={row} faceOf={faceOf} names={names} folder={folder} />;
  }
}

/** A mate's share into this channel (FR-18): who, from where, what. */
function ShareLine({ row, faceOf }: { row: Extract<ChannelRow, { kind: "share" }>; faceOf(id: string): Mate | undefined }) {
  const mate = faceOf(row.by);
  return (
    <div data-entry={row.key} className="flex justify-start gap-2 px-4 pt-2">
      <span className="w-7 shrink-0">{mate && <MateFace avatar={mate.avatar} size={28} plate={false} label={mate.name} />}</span>
      <div className="flex max-w-[75%] min-w-0 flex-col items-start">
        <span className="mb-0.5 ml-2 text-[11px] font-medium text-muted-foreground">{row.name}</span>
        <div className="rounded-[20px] rounded-bl-[6px] bg-muted px-3.5 py-2 text-[14px] leading-[20px]">
          <div className="mb-1 flex items-center gap-1.5 text-[11.5px] font-medium text-muted-foreground">
            <Share2Icon className="size-3" />
            Shared from {row.from}
          </div>
          <div className={cn("whitespace-pre-wrap", BUBBLE_TEXT)}>{row.text}</div>
        </div>
        {row.files.length > 0 && <NamedFiles text="" paths={row.files} root={null} />}
      </div>
    </div>
  );
}

function BubbleLine({ row, faceOf, names, folder }: { row: Extract<ChannelRow, { kind: "bubble" }>; faceOf(id: string): Mate | undefined; names: string[]; folder: string | null }) {
  const actions = React.useContext(LineContext);
  const cardKeys = useBoardStore((s) => s.keys);
  const places = actions?.places ?? [];
  const channelPlaces = React.useMemo(() => places.filter((p) => p.word.startsWith("#")), [places]);
  const placeOfChat = actions?.placeOfChat ?? (() => null);
  const selecting = actions?.selecting ?? null;
  const selected = Boolean(selecting?.has(row.key));
  {
      const mate = row.me ? undefined : faceOf(row.author);
      // The person's pictures, files and pasted text show as chips (FR-83);
      // a quote they replied with, or a forward, shows above (FR-5, FR-10).
      const split = row.me ? splitMessage(row.text) : null;
      const parsed = split ? parsePrompt(split.text) : null;
      const said = split && parsed ? { ...split, text: parsed.text } : null;
      const quote = row.me ? (parsed?.reply ? { name: parsed.reply.from === "you" ? "You" : parsed.reply.from, text: parsed.reply.text, id: null as string | null } : null) : row.quote ? { ...row.quote } : null;
      const root = folder ?? mate?.projectFolder ?? mate?.folder ?? null;
      const reactions = actions?.reactions.get(row.key) ?? [];
      const mine = reactions.find((r) => r.reactor === "person")?.reaction;
      // An answer by reaction shows the answer only (e2e re-run 2, #2).
      const plain = (row.me ? answerDisplay(said?.text ?? row.text) : null) ?? said?.text ?? row.text;
      const mentionsYou = !row.me && MENTIONS_YOU.test(row.text);
      const jump = () => {
        if (quote?.id && jumpToMessage(quote.id)) return;
        // A quote of the person names no id: find the line by its words.
        const head = (quote?.text ?? "").replace(/\u2026$/, "").slice(0, 60);
        const found = [...document.querySelectorAll<HTMLElement>("[data-entry]")].find((el) => (el.textContent ?? "").includes(head));
        if (found?.dataset.entry) jumpToMessage(found.dataset.entry);
      };
      return (
        <div
          data-entry={row.key}
          onClickCapture={
            selecting
              ? (event) => {
                  // Select mode (FR-16): a click picks the line instead of acting on it.
                  event.preventDefault();
                  event.stopPropagation();
                  actions?.toggleSelect?.(row.key);
                }
              : undefined
          }
          aria-selected={selecting ? selected : undefined}
          className={cn(
            "group/line relative flex items-end gap-2 px-4 pt-1",
            row.me ? "justify-end" : "justify-start",
            row.first ? "mt-2" : "mt-0.5",
            mentionsYou && "bg-amber-500/[0.06] shadow-[inset_2px_0_0_0_rgb(245_158_11/0.7)]",
            selecting && "cursor-pointer",
            selected && "bg-brand/[0.07]",
          )}
        >
          {selecting && (
            <span
              aria-hidden
              className={cn(
                "absolute top-1/2 left-1 flex size-4 -translate-y-1/2 items-center justify-center rounded-full border",
                selected ? "border-brand bg-brand text-brand-foreground" : "border-muted-foreground/50 bg-background",
              )}
            >
              {selected && <CheckIcon className="size-3" />}
            </span>
          )}
          {!row.me && (
            <span className="w-7 shrink-0">
              {row.last && mate && <MateFace avatar={mate.avatar} size={28} plate={false} label={mate.name} />}
            </span>
          )}
          <div className={cn("relative flex max-w-[75%] min-w-0 flex-col", row.me ? "items-end" : "items-start")}>
            {!row.me && row.first && <span className="mb-0.5 ml-2 text-[11px] font-medium text-muted-foreground">{row.name}</span>}
            {parsed?.forwarded && (
              <span className="mb-0.5 mr-2 text-[11px] text-muted-foreground">Forwarded from {parsed.forwarded.from}</span>
            )}
            {quote && (
              <button
                type="button"
                onClick={jump}
                title="Go to the message"
                className={cn(
                  "mb-0.5 flex max-w-full items-stretch gap-2 rounded-2xl bg-muted/50 py-1 pr-3 pl-1.5 text-left text-xs text-muted-foreground transition-colors hover:bg-muted",
                  row.me ? "mr-2" : "ml-2",
                )}
              >
                <span aria-hidden className="w-0.5 shrink-0 rounded-full bg-brand/60" />
                <span className="min-w-0 truncate">
                  <span className="font-medium text-foreground/80">{quote.name}</span> {quote.text}
                </span>
              </button>
            )}
            <div
              data-bubble
              className={cn(
                "rounded-[20px] px-3.5 py-2 text-[14px] leading-[20px]",
                BUBBLE_TEXT,
                row.me ? "bg-brand text-brand-foreground" : "bg-muted text-foreground",
                row.last && (row.me ? "rounded-br-[6px]" : "rounded-bl-[6px]"),
                row.failed && "opacity-70",
                "[&_p]:my-0 [&_p+p]:mt-2 [&_ul]:my-1 [&_ol]:my-1 [&_li]:my-0 [&_ul]:pl-4 [&_ol]:pl-4",
              )}
            >
              {said && <SentByMe files={said.files} pasted={said.pasted} />}
              {parsed?.shared && <SharedCard shared={parsed.shared} me onOpen={(path) => void openAppLink(path)} />}
              {parsed?.forwarded && (
                <div className="mb-1 border-l-2 border-white/40 pl-2 text-[13px] whitespace-pre-wrap opacity-90">{parsed.forwarded.text}</div>
              )}
              <div data-find-text>
              {row.me ? (
                <span className="whitespace-pre-wrap break-words">
                  {mentionParts(plain, names).map((part, i) =>
                    part.mention ? (
                      <span key={i} className="rounded-md bg-white/20 px-0.5 font-semibold">
                        {part.text}
                      </span>
                    ) : (
                      <React.Fragment key={i}>
                        {splitLinks(part.text, cardKeys, channelPlaces).map((piece, j) =>
                          piece.card || piece.path ? (
                            <button
                              key={j}
                              type="button"
                              onClick={() => (piece.card ? useBoardStore.getState().showCard(piece.card) : void openAppLink(piece.path!))}
                              className="rounded bg-white/20 px-0.5 font-medium underline-offset-2 hover:underline"
                            >
                              {piece.path?.startsWith("message/") ? `message in ${placeOfChat(piece.path.split("/")[1]!) ?? "a conversation"}` : piece.text}
                            </button>
                          ) : (
                            <React.Fragment key={j}>{piece.text}</React.Fragment>
                          ),
                        )}
                      </React.Fragment>
                    ),
                  )}
                </span>
              ) : (
                <Markdown
                  blocks
                  onCardLink={showCardLink}
                  onAppLink={openLinkPath}
                  onLocalLink={(reference) => {
                    // A seat works in the channel's folder, else in its mate's (rich-replies FR-37).
                    const author = faceOf(row.author);
                    void openFileRef(reference, folder ?? author?.projectFolder ?? author?.folder ?? null, "mates");
                  }}
                >
                  {linkCards(boldMentions(linkPlaces(row.text, places, placeOfChat), [...names, "you"]), cardKeys)}
                </Markdown>
              )}
              </div>
            </div>
            {/* The files a mate's line names that exist, under it (FR-83). */}
            {!row.me && <NamedFiles text={row.text} root={root} />}
            {!row.me && <LinkCard text={row.text} />}
            <MessageLinkCard text={plain} placeOfChat={placeOfChat} onOpen={(path) => void openAppLink(path)} />
            {actions?.saved?.has(row.key) && (
              <span className={cn("mt-0.5 flex items-center gap-1 text-[11px] text-brand", row.me ? "mr-2" : "ml-2")}>
                <BookmarkIcon aria-hidden className="size-3 fill-current" />
                Saved
              </span>
            )}
            {actions?.answered?.has(row.key) && (
              <span className="mt-0.5 ml-2 rounded-full bg-muted px-2 py-px text-[11px] text-muted-foreground">Answered by reaction</span>
            )}
            {row.alsoThread && actions?.openThread && (
              <button type="button" onClick={() => actions.openThread?.(row.alsoThread!)} className="mt-0.5 mr-2 text-[11px] text-muted-foreground hover:text-foreground hover:underline">
                Replied in a thread · View
              </button>
            )}
            {actions && (
              <ReactionChips
                reactions={reactions}
                nameOf={actions.nameOf}
                align={row.me ? "end" : "start"}
                onToggle={(kind) => actions.react(row.key, mine === kind ? null : kind)}
              />
            )}
            {actions && (
              <LineBar
                side={row.me ? "end" : "start"}
                mine={mine}
                pinned={actions.pinned.has(row.key)}
                onReact={(kind) => actions.react(row.key, kind)}
                onReply={() => actions.reply({ from: row.me ? "you" : row.name, text: plain })}
                onPin={() => actions.pin(row.key, plain)}
                onForward={() => actions.forward(row.me ? "You" : row.name, plain)}
                // An also-sent copy belongs to its thread (part C review #6).
                onThread={actions.openThread ? () => actions.openThread?.(row.alsoThread ?? row.key) : undefined}
                onShare={actions.share ? () => actions.share?.(row.key) : undefined}
                onCopyLink={actions.copyLink ? () => actions.copyLink?.(row.key) : undefined}
                saved={Boolean(actions.saved?.has(row.key))}
                onSave={actions.save ? () => actions.save?.(row.key, plain, row.author) : undefined}
                details={actions.details && !row.me ? () => actions.details!(row.key, row.author) : undefined}
                question={Boolean(actions.questions?.has(row.key))}
              />
            )}
            {/* Its thread: replies, who, when (evo-mates-threads-board FR-2). */}
            {actions?.openThread && row.thread && (
              <ThreadSummaryButton summary={row.thread} resolved={Boolean(actions.resolved?.has(row.key))} faceOf={faceOf} nameOf={actions.nameOf} onOpen={() => actions.openThread?.(row.key)} />
            )}
            {row.steers && <span className="mt-0.5 mr-2 text-[11px] text-muted-foreground">Seen by {row.steers} while working</span>}
            {row.me && !row.steers && row.seenBy && row.seenBy.length > 0 && (
              <span className="mt-0.5 mr-2 flex items-center gap-1 text-[11px] text-muted-foreground" aria-label={`Seen by ${row.seenBy.map((id) => faceOf(id)?.name ?? id).join(", ")}`}>
                Seen by
                <span className="flex -space-x-1">
                  {row.seenBy.slice(0, 4).map((id) => {
                    const seer = faceOf(id);
                    return seer ? <MateFace key={id} avatar={seer.avatar} size={14} plate={false} label={seer.name} className="rounded-full ring-1 ring-background" /> : null;
                  })}
                </span>
              </span>
            )}
          </div>
        </div>
      );
  }
}

// A mate's conversation as a phone messaging app shows it
// (docs/features/evo-mates/spec.md, FR-58 – FR-61; ux.md 3), refined by
// Evo Mates UI v2 (docs/features/evo-mates-ui-v2/spec.md, FR-10 – FR-18):
// day separators that stick, a "New" line where the person left off, a
// "Jump to latest" pill, time on hover, folded long messages, reply quotes
// that jump to their message, steps as a chip that opens, a Stopped line,
// and no typing dots while the mate waits on a card.

import * as React from "react";
import { LearnedLine } from "@/components/learned-line";
import { ArrowDownIcon, BookmarkIcon, BookmarkMinusIcon, CopyIcon, EyeOffIcon, ForwardIcon, InfoIcon, LinkIcon, PencilIcon, PinIcon, PinOffIcon, ReplyIcon, RotateCcwIcon, Share2Icon, SquareIcon, XIcon } from "lucide-react";
import { openAppLink, copyMessageLink, openLinkPath } from "./app-links";
import { linkPlaces, type Place } from "./links-logic";
import { ShareDialog, type Sharing } from "./share-dialog";
import { SharedCard } from "./line-tools";
import { Markdown } from "@/components/markdown";
import { openFileRef } from "@/components/open-file-ref";
import { ContextMenu, ContextMenuContent, ContextMenuTrigger } from "@/components/ui/context-menu";
import { DropdownMenuItem, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { TurnError, type Turn } from "@/features/chat";
import { notify } from "@/features/notifications/notify";
import { formatDuration } from "@/lib/format";
import { matesApi, type Mate, type ReactionKind } from "@/lib/mates";
import { cn } from "@/lib/utils";
import { NamedFiles, SentByMate, SentByMe } from "./attachment-views";
import { BUBBLE_TEXT, detailsParts } from "./bubble-style";
import { useEngineStore, useRestoring } from "@/stores/engine-store";
import { MatesThreadSkeleton } from "./thread-skeleton";
import { takeOpenedUnread, useMatesStore } from "@/stores/mates-store";
import { useMatesUiStore } from "@/stores/mates-ui-store";
import { useSessionStore } from "@/stores/session-store";
import { emojiOf, parsePrompt, REACTIONS, type ReplyTo } from "./message-markup";
import { asksSomething, reactionsFor } from "./reaction-answer";
import { replaceShortcodes } from "./emoji";
import { ForwardDialog, type Forwarding } from "./forward-dialog";
import { LinkCard } from "./line-tools";
import { useMatesPrefs } from "@/stores/mates-prefs-store";
import { excerpt } from "./message-markup";
import { replaceVisibleText } from "./edit-prompt";
import { StepsChip } from "./steps-chip";
import { JumpToDate } from "./jump-to-date";
import { startOfDay } from "./date-jump";
import { showCardLink, useBoardStore } from "@/stores/board-store";
import { savedKey, savedKeys, useSavedStore } from "@/stores/saved-store";
import { linkCards } from "./board-logic";
import { clockTime, dayLabel, isHeartbeat, isLong, threadRows, type Bubble, type Row } from "./thread-rows";

/** A reply's details, cost first (evo-mates-team-work FR-9). */
function metaParts(turn: Turn): string[] {
  return detailsParts(turn.meta, formatDuration);
}

function BarButton({ label, onClick, children }: { label: string; onClick(): void; children: React.ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <button
            type="button"
            aria-label={label}
            onClick={onClick}
            className="flex size-7 items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
          />
        }
      >
        {children}
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}

/** What else a bubble offers (evo-mates-messaging FR-7 - FR-9). */
interface MoreActions {
  edit?(): void;
  retry?(): void;
  hide(): void;
  /** Pin or unpin it (evo-mates-messaging FR-14). */
  pin(): void;
  pinned: boolean;
  /** Forward it (FR-10). */
  forward(): void;
  /** Share it into another conversation, and copy its link (evo-mates-threads-board FR-16, FR-17). */
  share(): void;
  copyLink(): void;
  /** Save it for later, or remove it from Saved (evo-mates-team-work FR-1); none until the turn is saved. */
  save?(): void;
  saved: boolean;
}

/** The hover bar (FR-13): reactions, Reply, Copy and, on a mate's reply, its details. */
function BubbleActions({
  bubble,
  reaction,
  onReact,
  onReply,
  details,
  more,
  question,
}: {
  bubble: Bubble;
  reaction?: ReactionKind;
  onReact(kind: ReactionKind | null): void;
  onReply(): void;
  details: string[];
  more: MoreActions;
  /** The mate's open question to the person: 👍 👎 first (messaging FR-21). */
  question?: boolean;
}) {
  return (
    <div
      className={cn(
        // Shown once the pointer rests on the message, not as it passes (owner, 2026-12-01); at once for the keyboard.
        "pointer-events-none invisible absolute -top-4 z-10 flex items-center gap-0.5 rounded-full bg-popover p-0.5 opacity-0 shadow-md ring-1 ring-foreground/10 transition-[opacity,visibility] duration-100",
        "group-hover/bubble:pointer-events-auto group-hover/bubble:visible group-hover/bubble:opacity-100 group-hover/bubble:delay-[400ms]",
        "group-focus-within/bubble:pointer-events-auto group-focus-within/bubble:visible group-focus-within/bubble:opacity-100 group-focus-within/bubble:delay-0",
        bubble.side === "me" ? "right-2" : "left-2",
      )}
    >
      {question && <span className="px-1.5 text-[11px] whitespace-nowrap text-muted-foreground">React to answer</span>}
      {reactionsFor(Boolean(question)).map((r) => (
        <button
          key={r.kind}
          type="button"
          aria-label={r.label}
          aria-pressed={reaction === r.kind}
          onClick={() => onReact(reaction === r.kind ? null : r.kind)}
          className={cn(
            "flex size-7 items-center justify-center rounded-full text-[13px] transition-transform motion-safe:hover:scale-125",
            reaction === r.kind && "bg-brand/15",
          )}
        >
          {r.emoji}
        </button>
      ))}
      <span className="mx-0.5 h-4 w-px bg-border" />
      <BarButton label="Reply" onClick={onReply}>
        <ReplyIcon className="size-4" />
      </BarButton>
      <BarButton label="Copy" onClick={() => void navigator.clipboard.writeText(bubble.text)}>
        <CopyIcon className="size-3.5" />
      </BarButton>
      {more.edit && (
        <BarButton label="Edit" onClick={more.edit}>
          <PencilIcon className="size-3.5" />
        </BarButton>
      )}
      {more.retry && (
        <BarButton label="Try again" onClick={more.retry}>
          <RotateCcwIcon className="size-3.5" />
        </BarButton>
      )}
      <BarButton label={more.pinned ? "Unpin" : "Pin"} onClick={more.pin}>
        {more.pinned ? <PinOffIcon className="size-3.5" /> : <PinIcon className="size-3.5" />}
      </BarButton>
      {more.save && (
        <BarButton label={more.saved ? "Remove from saved" : "Save for later"} onClick={more.save}>
          {more.saved ? <BookmarkMinusIcon className="size-3.5" /> : <BookmarkIcon className="size-3.5" />}
        </BarButton>
      )}
      <BarButton label="Forward" onClick={more.forward}>
        <ForwardIcon className="size-3.5" />
      </BarButton>
      <BarButton label="Share…" onClick={more.share}>
        <Share2Icon className="size-3.5" />
      </BarButton>
      <BarButton label="Copy link" onClick={more.copyLink}>
        <LinkIcon className="size-3.5" />
      </BarButton>
      {details.length > 0 && (
        <Tooltip>
          <TooltipTrigger
            render={
              <button
                type="button"
                aria-label={`Details: ${details.join(", ")}`}
                className="flex size-7 items-center justify-center rounded-full text-muted-foreground hover:bg-muted hover:text-foreground"
              />
            }
          >
            <InfoIcon className="size-3.5" />
          </TooltipTrigger>
          <TooltipContent>{details.join(" · ")}</TooltipContent>
        </Tooltip>
      )}
    </div>
  );
}

/** Text that folds past 16 lines or 1,200 characters (FR-14). */
function Folding({ long, children, me }: { long: boolean; children: React.ReactNode; me: boolean }) {
  const [open, setOpen] = React.useState(false);
  if (!long) return <>{children}</>;
  return (
    <>
      <div className={cn("relative", !open && "max-h-[320px] overflow-hidden")}>
        {children}
        {!open && (
          <div
            aria-hidden
            className={cn("pointer-events-none absolute inset-x-0 bottom-0 h-16 bg-linear-to-t", me ? "from-brand" : "from-muted", "to-transparent")}
          />
        )}
      </div>
      <button
        type="button"
        onClick={() => setOpen(!open)}
        className={cn("mt-1 text-[12px] font-medium hover:underline", me ? "text-brand-foreground" : "text-brand")}
      >
        {open ? "Show less" : "Show more"}
      </button>
    </>
  );
}

function BubbleView({
  row,
  mate,
  reaction,
  onReact,
  onReply,
  onQuote,
  more,
  editing,
  edited,
  onSaveEdit,
  onCancelEdit,
  question,
}: {
  row: Extract<Row, { kind: "bubble" }>;
  /** The mate's open question to the person (messaging FR-19). */
  question?: boolean;
  mate: Mate;
  reaction?: ReactionKind;
  onReact(kind: ReactionKind | null): void;
  onReply(): void;
  onQuote(quote: ReplyTo): void;
  more: MoreActions;
  /** The person edits this bubble now (FR-7). */
  editing: boolean;
  edited: boolean;
  onSaveEdit(text: string): void;
  onCancelEdit(): void;
}) {
  const { bubble, first, last } = row;
  const me = bubble.side === "me";
  // Files the mate names open from its working folder (rich-replies FR-37).
  const root = mate.projectFolder ?? mate.folder;
  // `KEY-n` of a board opens its card (evo-mates-threads-board FR-14).
  const cardKeys = useBoardStore((s) => s.keys);
  // `#channel`, `@mate` and message links in a reply (FR-17).
  const allMates = useMatesStore((s) => s.mates);
  const allChannels = useMatesStore((s) => s.channels);
  const places = React.useMemo<Place[]>(
    () => [
      ...allChannels.filter((c) => !c.hidden).map((c) => ({ word: `#${c.name}`, path: `channel/${c.id}` })),
      ...allMates.filter((m) => !m.hidden).map((m) => ({ word: `@${m.name}`, path: `mate/${m.id}` })),
    ],
    [allChannels, allMates],
  );
  const placeOfChat = React.useCallback(
    (chat: string) => (allChannels.find((c) => c.chatId === chat) ? `#${allChannels.find((c) => c.chatId === chat)!.name}` : (allMates.find((m) => m.chatId === chat)?.name ?? null)),
    [allChannels, allMates],
  );
  const openRef = React.useCallback((reference: string) => void openFileRef(reference, root, "mates"), [root]);
  const details = !me && last && !bubble.streaming ? metaParts(bubble.turn) : [];
  return (
    <div className={cn("flex w-full px-4", me ? "justify-end" : "justify-start", first ? "mt-2" : "mt-0.5")}>
      <div data-key={bubble.key} className={cn("group/bubble relative flex max-w-[78%] flex-col pt-1", me ? "items-end" : "items-start")}>
        {bubble.forwarded && <span className="mr-2 mb-0.5 text-[11px] text-muted-foreground">Forwarded from {bubble.forwarded.from}</span>}
        {bubble.reply && (
          <button
            type="button"
            onClick={() => onQuote(bubble.reply!)}
            title="Go to the message"
            className={cn(
              "mb-0.5 flex max-w-full items-stretch gap-2 rounded-2xl bg-muted/50 py-1 pr-3 pl-1.5 text-left text-xs text-muted-foreground transition-colors hover:bg-muted",
              me ? "mr-2" : "ml-2",
            )}
          >
            <span aria-hidden className="w-0.5 shrink-0 rounded-full bg-brand/60" />
            <span className="min-w-0 truncate">
              <span className="font-medium text-foreground/80">{bubble.reply.from === "you" ? "You" : bubble.reply.from}</span> {bubble.reply.text}
            </span>
          </button>
        )}
        <div className={cn("flex max-w-full min-w-0 items-end gap-1.5", me && "flex-row-reverse")}>
          <ContextMenu>
            <ContextMenuTrigger
              render={
                <div
                  data-bubble
                  className={cn(
                    "relative rounded-[20px] px-3.5 py-2 text-[14px] leading-[20px]",
                    BUBBLE_TEXT,
                    me ? "bg-brand text-brand-foreground" : "bg-muted text-foreground",
                    last && (me ? "rounded-br-[6px]" : "rounded-bl-[6px]"),
                    // Replies are markdown: tighter blocks in a bubble.
                    "[&_p]:my-0 [&_p+p]:mt-2 [&_ul]:my-1 [&_ol]:my-1 [&_li]:my-0 [&_li]:leading-5 [&_li_p]:my-0 [&_ul]:pl-4 [&_ol]:pl-4",
                    me && "[&_a]:text-brand-foreground [&_a]:underline [&_code]:bg-white/15",
                  )}
                />
              }
            >
              {/* The person's pictures, files and pasted text (FR-81). */}
              <SentByMe images={bubble.images} files={bubble.files} pasted={bubble.pasted} />
              {bubble.forwarded && (
                <div className="mb-1 border-l-2 border-white/40 pl-2 text-[13px] whitespace-pre-wrap opacity-90">{bubble.forwarded.text}</div>
              )}
              {bubble.shared && <SharedCard shared={bubble.shared} me onOpen={(path) => void openAppLink(path)} />}
              {bubble.answeredBy && <span className="mb-0.5 block text-[11px] opacity-80">{emojiOf(bubble.answeredBy)} Answered by reaction</span>}
              {editing ? (
                <EditField text={bubble.text} onSave={onSaveEdit} onCancel={onCancelEdit} />
              ) : (
              <Folding long={!bubble.streaming && isLong(bubble.text)} me={me}>
                <div data-find-text>
                  {me ? (
                    <span className="whitespace-pre-wrap break-words">{bubble.text}</span>
                  ) : (
                    <Markdown
                      streaming={bubble.streaming}
                      blocks
                      onLocalLink={openRef}
                      onCardLink={showCardLink}
                      onAppLink={openLinkPath}
                    >
                      {linkCards(linkPlaces(bubble.text, places, placeOfChat), cardKeys)}
                    </Markdown>
                  )}
                </div>
              </Folding>
              )}
              {reaction && (
                <span
                  className={cn(
                    "absolute -top-3 flex size-6 items-center justify-center rounded-full bg-background text-xs shadow ring-1 ring-border",
                    me ? "-left-3" : "-right-3",
                  )}
                  aria-label={`Reacted ${reaction}`}
                >
                  {emojiOf(reaction)}
                </span>
              )}
            </ContextMenuTrigger>
            <ContextMenuContent className="w-48">
              <div className="flex gap-0.5 px-1 pb-1">
                {REACTIONS.map((r) => (
                  <button
                    key={r.kind}
                    type="button"
                    aria-label={r.label}
                    onClick={() => onReact(reaction === r.kind ? null : r.kind)}
                    className="flex size-7 items-center justify-center rounded-full text-sm hover:bg-accent"
                  >
                    {r.emoji}
                  </button>
                ))}
              </div>
              <DropdownMenuSeparator />
              <DropdownMenuItem onClick={onReply}>
                <ReplyIcon />
                Reply
              </DropdownMenuItem>
              <DropdownMenuItem onClick={() => void navigator.clipboard.writeText(bubble.text)}>
                <CopyIcon />
                Copy
              </DropdownMenuItem>
              {more.edit && (
                <DropdownMenuItem onClick={more.edit}>
                  <PencilIcon />
                  Edit
                </DropdownMenuItem>
              )}
              {more.retry && (
                <DropdownMenuItem onClick={more.retry}>
                  <RotateCcwIcon />
                  Try again
                </DropdownMenuItem>
              )}
              <DropdownMenuItem onClick={more.pin}>
                {more.pinned ? <PinOffIcon /> : <PinIcon />}
                {more.pinned ? "Unpin" : "Pin"}
              </DropdownMenuItem>
              {more.save && (
                <DropdownMenuItem onClick={more.save}>
                  {more.saved ? <BookmarkMinusIcon /> : <BookmarkIcon />}
                  {more.saved ? "Remove from saved" : "Save for later"}
                </DropdownMenuItem>
              )}
              <DropdownMenuItem onClick={more.forward}>
                <ForwardIcon />
                Forward…
              </DropdownMenuItem>
              <DropdownMenuItem onClick={more.share}>
                <Share2Icon />
                Share to a conversation…
              </DropdownMenuItem>
              <DropdownMenuItem onClick={more.copyLink}>
                <LinkIcon />
                Copy link
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem onClick={more.hide}>
                <EyeOffIcon />
                Delete for me
              </DropdownMenuItem>
            </ContextMenuContent>
          </ContextMenu>
          {/* Saved for later (evo-mates-team-work FR-1). */}
          {more.saved && <BookmarkIcon aria-label="Saved" className="mb-1.5 size-3 shrink-0 fill-current text-brand" />}
          {/* Time on hover, inside a run too (FR-13). */}
          <span className="mb-1 hidden shrink-0 text-[10.5px] text-muted-foreground tabular-nums group-hover/bubble:inline">{clockTime(bubble.at)}</span>
        </div>
        {edited && !editing && <span className="mt-0.5 px-2 text-[10.5px] text-muted-foreground">Edited</span>}
        {/* A link's card, when link previews are on (evo-mates-messaging FR-17). */}
        {!me && !bubble.streaming && <LinkCard text={bubble.text} />}
        {!editing && <BubbleActions bubble={bubble} reaction={reaction} onReact={onReact} onReply={onReply} details={details} more={more} question={question} />}
        <span className="sr-only">{me ? "You" : mate.name}</span>
      </div>
    </div>
  );
}

/** Editing the person's message in place (FR-7): Enter saves, Esc cancels. */
function EditField({ text, onSave, onCancel }: { text: string; onSave(text: string): void; onCancel(): void }) {
  const [value, setValue] = React.useState(text);
  const field = React.useRef<HTMLTextAreaElement>(null);
  React.useEffect(() => {
    const el = field.current;
    if (!el) return;
    el.focus();
    el.setSelectionRange(el.value.length, el.value.length);
  }, []);
  React.useLayoutEffect(() => {
    const el = field.current;
    if (!el) return;
    el.style.height = "0px";
    el.style.height = `${Math.min(el.scrollHeight, 200)}px`;
  }, [value]);
  const save = () => (value.trim() && value.trim() !== text.trim() ? onSave(replaceShortcodes(value.trim())) : onCancel());
  return (
    <div className="flex min-w-60 flex-col gap-1.5">
      <textarea
        ref={field}
        value={value}
        aria-label="Edit your message"
        onChange={(event) => setValue(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            onCancel();
          } else if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
            event.preventDefault();
            save();
          }
        }}
        className="min-h-6 w-full resize-none border-0 bg-transparent text-[14px] leading-5 text-brand-foreground shadow-none ring-0 outline-none focus:outline-none focus-visible:ring-0 focus-visible:outline-none"
      />
      <div className="flex justify-end gap-1">
        <button type="button" onClick={onCancel} className="flex items-center gap-1 rounded-full bg-white/15 px-2 py-0.5 text-xs hover:bg-white/25">
          <XIcon className="size-3" />
          Cancel
        </button>
        <button type="button" onClick={save} className="rounded-full bg-white px-2.5 py-0.5 text-xs font-medium text-brand hover:bg-white/90">
          Save
        </button>
      </div>
    </div>
  );
}

function Typing({ step }: { step: string | null }) {
  return (
    <div className="mt-2 flex flex-col items-start gap-1 px-4" aria-live="polite" aria-label="Working">
      <div className="flex items-center gap-1 rounded-[20px] rounded-bl-[6px] bg-muted px-3.5 py-3">
        {[0, 150, 300].map((delay) => (
          <span
            key={delay}
            className="size-2 rounded-full bg-muted-foreground/70 motion-safe:animate-bounce"
            style={{ animationDelay: `${delay}ms`, animationDuration: "1s" }}
          />
        ))}
      </div>
      {step && <span className="px-1 text-xs text-brand">{step}</span>}
    </div>
  );
}

/** A line across the thread: "New", or a day (a button: Jump to date, evo-mates-team-work FR-7). */
function Divider({ label, tone, scopeId }: { label: string; tone: "new" | "day"; scopeId?: string }) {
  if (tone === "day")
    return (
      // The label floats over a band that fades the text behind it (e2e re-run 2, #3).
      <div className="pointer-events-none sticky top-0 z-[5] -mb-1 flex justify-center bg-gradient-to-b from-background from-60% to-transparent pt-1.5 pb-4">
        {scopeId ? (
          <JumpToDate scopeId={scopeId} trigger={<button type="button" title="Jump to date" className="pointer-events-auto rounded-full bg-background px-3 py-1 text-[11.5px] font-medium text-foreground shadow-[0_0_0_1px_var(--border),0_2px_8px_-4px_rgb(0_0_0/0.2)] transition-colors hover:bg-accent">{label}</button>} />
        ) : (
          <span className="pointer-events-auto rounded-full bg-background px-3 py-1 text-[11.5px] font-medium text-foreground shadow-[0_0_0_1px_var(--border),0_2px_8px_-4px_rgb(0_0_0/0.2)]">{label}</span>
        )}
      </div>
    );
  return (
    <div role="separator" aria-label="New messages" className="my-2 flex items-center gap-2 px-4">
      <span className="h-px flex-1 bg-brand/50" />
      <span className="text-[11px] font-semibold text-brand">{label}</span>
      <span className="h-px flex-1 bg-brand/50" />
    </div>
  );
}

/** The first mate bubble after the person's last message: where "New" goes (FR-12, A-2). */
export function firstNewKey(rows: Row[]): string | null {
  let lastMine = -1;
  rows.forEach((row, i) => {
    if (row.kind === "bubble" && row.bubble.side === "me") lastMine = i;
  });
  const next = rows.slice(lastMine + 1).find((row) => row.kind === "bubble" && row.bubble.side === "mate");
  return next?.kind === "bubble" ? next.bubble.key : null;
}

/** The bubble a reply quotes: the one whose text starts as the quote does (FR-16). */
export function quotedKey(rows: Row[], quote: ReplyTo): string | null {
  const flat = (t: string) => t.replace(/\s+/g, " ").trim().toLowerCase();
  const head = flat(quote.text.replace(/…$/, "")).slice(0, 80);
  if (!head) return null;
  const hit = [...rows].reverse().find((row) => row.kind === "bubble" && flat(row.bubble.text).startsWith(head));
  return hit?.kind === "bubble" ? hit.bubble.key : null;
}

/** The thread of `mate`'s conversation, shown when the engine store shows its chat. */
export function MateThread({
  mate,
  reactions,
  onReact,
  onReply,
  empty,
  waiting,
  scopeId,
}: {
  mate: Mate;
  reactions: Record<string, ReactionKind>;
  /** `open`: the bubble is the mate's open question to the person (messaging FR-19). */
  onReact(bubble: Bubble, kind: ReactionKind | null, open: boolean): void;
  onReply(reply: ReplyTo): void;
  empty: React.ReactNode;
  /** A question, approval or secret waits on the person: no typing dots (FR-10, QA B5). */
  waiting: boolean;
  /** The element find searches (FR-15). */
  scopeId: string;
}) {
  const turns = useEngineStore((s) => s.transcript.turns);
  const busy = useEngineStore((s) => s.transcript.busy);
  const queued = useEngineStore((s) => s.transcript.queued);
  // Loading: picked but its engine not attached yet, or its saved messages still coming.
  const restoring = useRestoring();
  // The mate's working folder: where the paths its replies name are.
  const folder = useEngineStore((s) => s.runtimes[mate.chatId]?.cwd);
  const attaching = useEngineStore((s) => Boolean(s.activeId && !s.runtimes[s.activeId]));
  const shellWorking = useSessionStore((s) => s.work[mate.chatId] === "working");
  const hiddenKeys = useMatesUiStore((s) => s.hidden[mate.chatId]);
  const editedPrompts = useMatesUiStore((s) => s.edited[mate.chatId]);
  const savedLines = savedKeys(useSavedStore((s) => s.items));
  const rows = React.useMemo(() => {
    const all = threadRows(turns, busy, shellWorking && !busy);
    // Deleted for the person (FR-9).
    return hiddenKeys?.length ? all.filter((row) => !(row.kind === "bubble" && hiddenKeys.includes(row.bubble.key))) : all;
  }, [turns, busy, shellWorking, hiddenKeys]);
  // A turn that got its saved entry id moves its marks along (review 1a #5).
  React.useEffect(() => {
    for (const turn of turns) if (turn.entryId && turn.entryId !== turn.id) useMatesUiStore.getState().rekey(mate.chatId, turn.id, turn.entryId);
  }, [turns, mate.chatId]);
  const [editing, setEditing] = React.useState<string | null>(null);
  const [forwarding, setForwarding] = React.useState<Forwarding | null>(null);
  const [sharing, setSharing] = React.useState<Sharing | null>(null);
  const pinnedKeys = useMatesPrefs((s) => s.pins[mate.chatId]);
  const idle = !busy && !shellWorking;
  const lastMine = [...rows].reverse().find((r) => r.kind === "bubble" && r.bubble.side === "me");
  const lastMate = [...rows].reverse().find((r) => r.kind === "bubble" && r.bubble.side === "mate");
  const lastTurn = turns.at(-1);
  // The mate's last word, when it asks the person and nothing runs (messaging FR-19).
  const openQuestion = React.useMemo(() => {
    const last = [...rows].reverse().find((r) => r.kind === "bubble");
    return !busy && last?.kind === "bubble" && last.bubble.side === "mate" && asksSomething(last.bubble.text) ? last.bubble.key : null;
  }, [rows, busy]);
  // An edit left open closes when the mate starts working (review 1a #10).
  React.useEffect(() => {
    if (!idle) setEditing(null);
  }, [idle]);
  // Up in an empty box edits the last message (FR-7, FR-12).
  React.useEffect(() => {
    const onEdit = (event: Event) => {
      if ((event as CustomEvent<string>).detail !== mate.chatId) return;
      if (idle && lastMine?.kind === "bubble" && lastMine.bubble.turn === lastTurn) setEditing(lastMine.bubble.key);
    };
    window.addEventListener("mates:edit-last", onEdit);
    return () => window.removeEventListener("mates:edit-last", onEdit);
  }, [idle, lastMine, lastTurn, mate.chatId]);
  const saveEdit = (bubble: Bubble, text: string) => {
    setEditing(null);
    const engine = useEngineStore.getState();
    // The mate started meanwhile: the words go back to the box, not lost (review 1a #10).
    if (engine.transcript.busy || useSessionStore.getState().work[mate.chatId] === "working") {
      useMatesUiStore.getState().setDraft(mate.chatId, text);
      window.dispatchEvent(new CustomEvent("mates:draft", { detail: mate.chatId }));
      notify({ source: "mates", title: `${mate.name} started working`, body: "Your edit is in the message box.", system: false });
      return;
    }
    // The prompt keeps its quote, notes and files: only the person's words change (review 1a #8).
    const prompt = replaceVisibleText(bubble.turn.prompt, bubble.text, text);
    if (prompt === null) {
      notify({ source: "mates", level: "warning", title: "Couldn't edit this message", body: "Its words could not be told apart from what it carries.", system: false });
      return;
    }
    void runEdit(bubble.turn.id, prompt, true);
  };
  // No wake may start a turn between the branch and the new prompt (review 1a #10).
  // Edit and Try again make a new turn: its saved lines follow it (review of part A, #9).
  const carry = React.useRef<string | null>(null);
  React.useEffect(() => {
    const from = carry.current;
    const last = turns.at(-1);
    if (!from || !last?.entryId || `${last.entryId}:` === from) return;
    carry.current = null;
    if (!useSavedStore.getState().items.some((i) => i.chatId === mate.chatId && i.line.startsWith(from))) return;
    void matesApi
      .savedRekey(mate.chatId, from, `${last.entryId}:`)
      .then(() => useSavedStore.getState().load())
      .catch(() => undefined);
  }, [turns, mate.chatId]);
  const runEdit = async (turn: string, prompt: string, mark: boolean) => {
    const engine = useEngineStore.getState();
    engine.setComposing(mate.chatId, true);
    const old = turns.find((t) => t.id === turn);
    if (old?.entryId) carry.current = `${old.entryId}:`;
    try {
      await engine.editMessage(turn, prompt);
      const sent = useEngineStore.getState().runtimes[mate.chatId]?.transcript.turns.at(-1);
      if (mark && sent) useMatesUiStore.getState().markEdited(mate.chatId, `${sent.entryId ?? sent.id}:prompt`);
    } catch (error) {
      notify({ source: "mates", level: "warning", title: mark ? "Couldn't edit the message" : "Couldn't try again", body: String(error), system: false });
    } finally {
      useEngineStore.getState().setComposing(mate.chatId, false);
    }
  };
  const retry = (bubble: Bubble) => void runEdit(bubble.turn.id, bubble.turn.prompt, false);
  const moreFor = (bubble: Bubble): MoreActions => ({
    edit:
      idle && bubble.side === "me" && lastMine?.kind === "bubble" && lastMine.bubble.key === bubble.key && bubble.turn === lastTurn
        ? () => setEditing(bubble.key)
        : undefined,
    retry:
      idle &&
      bubble.side === "mate" &&
      lastMate?.kind === "bubble" &&
      lastMate.bubble.key === bubble.key &&
      bubble.turn === lastTurn &&
      !isHeartbeat(bubble.turn.prompt)
        ? () => retry(bubble)
        : undefined,
    hide: () => useMatesUiStore.getState().hide(mate.chatId, bubble.key),
    pinned: Boolean(pinnedKeys?.some((p) => p.key === bubble.key)),
    pin: () => useMatesPrefs.getState().togglePin(mate.chatId, { key: bubble.key, excerpt: excerpt(bubble.text, 120) }),
    forward: () => setForwarding({ from: bubble.side === "me" ? "You" : mate.name, text: bubble.text, chat: mate.chatId }),
    share: () => setSharing({ chat: mate.chatId, place: mate.name, lines: [{ id: bubble.key, author: bubble.side === "me" ? "You" : mate.name, text: bubble.text }] }),
    copyLink: () => copyMessageLink(mate.chatId, bubble.key),
    saved: savedLines.has(savedKey(mate.chatId, bubble.key)),
    save: bubble.turn.entryId
      ? () =>
          void useSavedStore.getState().toggle({ chatId: mate.chatId, line: bubble.key, text: bubble.text, author: bubble.side === "me" ? "you" : mate.id, at: bubble.at })
      : undefined,
  });
  const scroller = React.useRef<HTMLDivElement>(null);
  const pinned = React.useRef(true);
  const [away, setAway] = React.useState(false);
  const [unseen, setUnseen] = React.useState(0);
  const bubbleCount = rows.filter((r) => r.kind === "bubble").length;
  const seenCount = React.useRef(bubbleCount);

  // Where "New" goes: decided once, as the conversation opens unread (FR-12, A-2).
  const [openedUnread] = React.useState(() => ({ current: takeOpenedUnread(mate.chatId) }));
  const [newKey, setNewKey] = React.useState<string | null>(null);
  const placed = React.useRef(false);
  React.useLayoutEffect(() => {
    if (placed.current || rows.length === 0) return;
    placed.current = true;
    const key = openedUnread.current ? firstNewKey(rows) : null;
    setNewKey(key);
    const el = scroller.current;
    if (!el) return;
    if (key) {
      // The line renders with the next frame.
      requestAnimationFrame(() => {
        (el.querySelector("[data-new-line]") as HTMLElement | null)?.scrollIntoView({ block: "start" });
        pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
        setAway(!pinned.current);
      });
    } else el.scrollTop = el.scrollHeight;
  }, [rows]);

  // Follow new messages while the person is at the bottom; else count them (FR-12).
  React.useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || !placed.current) return;
    if (pinned.current) {
      el.scrollTop = el.scrollHeight;
      seenCount.current = bubbleCount;
      setUnseen(0);
    } else setUnseen(Math.max(0, bubbleCount - seenCount.current));
  }, [rows, bubbleCount]);

  const toBottom = () => {
    const el = scroller.current;
    if (!el) return;
    el.scrollTo({ top: el.scrollHeight, behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
    pinned.current = true;
    seenCount.current = bubbleCount;
    setUnseen(0);
  };

  const jumpTo = (quote: ReplyTo) => {
    const key = quotedKey(rows, quote);
    const el = key ? scroller.current?.querySelector(`[data-key="${CSS.escape(key)}"] [data-bubble]`) : null;
    if (!el) {
      notify({ source: "mates", title: "Not in this part of the conversation", system: false });
      return;
    }
    el.scrollIntoView({ block: "center", behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
    el.classList.remove("mates-flash");
    void (el as HTMLElement).offsetWidth;
    el.classList.add("mates-flash");
    window.setTimeout(() => el.classList.remove("mates-flash"), 1600);
  };

  const days = React.useMemo(() => {
    const out: { key: string; at: number | null; rows: Row[] }[] = [];
    for (const row of rows) {
      if (row.kind === "day") out.push({ key: row.key, at: row.at, rows: [] });
      else {
        if (!out.length) out.push({ key: "start", at: null, rows: [] });
        out[out.length - 1].rows.push(row);
      }
    }
    return out;
  }, [rows]);

  // Its saved messages still loading: their shape, not the greeting of a new mate (ui-v2 FR-32).
  if (rows.length === 0) return restoring || attaching ? <MatesThreadSkeleton /> : <div className="flex h-full items-center justify-center">{empty}</div>;
  return (
    <div className="relative h-full">
      <ForwardDialog item={forwarding} onClose={() => setForwarding(null)} />
      <ShareDialog item={sharing} onClose={() => setSharing(null)} />
      <div
        ref={scroller}
        id={scopeId}
        data-thread
        onScroll={(event) => {
          const el = event.currentTarget;
          pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          setAway(el.scrollHeight - el.scrollTop - el.clientHeight > 240);
          if (pinned.current) {
            seenCount.current = bubbleCount;
            setUnseen(0);
          }
        }}
        className="h-full overflow-y-auto pt-2 pb-6"
      >
        <div className="mx-auto flex max-w-3xl flex-col">
          {/* One section per day, so each day's label sticks only over its own messages (FR-11). */}
          {days.map((day) => (
            <section key={day.key} className="flex flex-col" data-day={day.at !== null ? startOfDay(day.at) : undefined}>
              {day.at !== null && <Divider label={dayLabel(day.at)} tone="day" scopeId={scopeId} />}
              {day.rows.map((row) => {
            switch (row.kind) {
              case "day":
                return null;
              case "time":
                return (
                  <div key={row.key} className="mt-3 mb-0.5 text-center text-[11px] text-muted-foreground tabular-nums">
                    {clockTime(row.at)}
                  </div>
                );
              case "bubble":
                return (
                  <React.Fragment key={row.bubble.key}>
                    {row.bubble.key === newKey && (
                      <div data-new-line>
                        <Divider label="New" tone="new" />
                      </div>
                    )}
                    <BubbleView
                      row={row}
                      mate={mate}
                      reaction={reactions[row.bubble.key]}
                      onReact={(kind) => onReact(row.bubble, kind, row.bubble.key === openQuestion)}
                      question={row.bubble.key === openQuestion}
                      onReply={() => onReply({ from: row.bubble.side === "me" ? "you" : mate.name, text: row.bubble.text })}
                      onQuote={jumpTo}
                      more={moreFor(row.bubble)}
                      editing={editing === row.bubble.key}
                      edited={row.bubble.side === "me" && Boolean(editedPrompts?.includes(row.bubble.key))}
                      onSaveEdit={(text) => saveEdit(row.bubble, text)}
                      onCancelEdit={() => setEditing(null)}
                    />
                  </React.Fragment>
                );
              case "files":
                // What the turn sent and showed, on the mate's side (FR-82).
                return (
                  <div key={row.key} className="mt-1 flex px-4">
                    <div className="flex flex-col items-start gap-1">
                      {(row.files.length > 0 || row.pictures.length > 0) && <SentByMate files={row.files} pictures={row.pictures} />}
                      {/* Pictures its reply names by path, when they exist. */}
                      {row.named.length > 0 && <NamedFiles text="" paths={row.named} root={folder ?? null} />}
                    </div>
                  </div>
                );
              case "typing":
                return waiting ? null : <Typing key={row.key} step={row.step} />;
              case "steps":
                return (
                  <div key={row.key} className="mt-1 px-4">
                    <StepsChip text={row.text} turn={row.turn} />
                  </div>
                );
              case "stopped":
                return (
                  <div key={row.key} className="mt-1 flex items-center gap-1.5 px-5 text-[11.5px] text-muted-foreground">
                    <SquareIcon className="size-2.5 fill-current" />
                    Stopped
                  </div>
                );
              case "learned":
                return <LearnedLine key={row.key} chat={mate.chatId} turnEntry={row.turn.entryId} className="mt-1 px-4" />;
              case "asked":
                // An answered question card, as a compact record (e2e re-run 2, #4).
                return (
                  <div key={row.key} className="mt-1.5 flex flex-col gap-0.5 px-4">
                    {row.items.map((item, i) => (
                      <span key={i} className="max-w-[78%] rounded-2xl bg-muted/60 px-3 py-1.5 text-[12px] text-muted-foreground">
                        <span className="font-medium text-foreground">{mate.name} asked:</span> {item.question}{" "}
                        <span className="text-muted-foreground">·</span> <span className="font-medium text-foreground">You:</span> {item.answer}
                      </span>
                    ))}
                  </div>
                );
              case "memory":
                return (
                  <div key={row.key} className="mt-1 px-4">
                    <span className="inline-flex items-center rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">Saved to memory</span>
                  </div>
                );
              case "error":
                return (
                  <div key={row.key} className="mt-2 px-4">
                    <TurnError error={row.turn.error!} provider={row.turn.meta.provider} prompt={row.turn.prompt || undefined} />
                  </div>
                );
              case "delivered":
                return (
                  <div key={row.key} className="mt-0.5 px-5 text-right text-[11px] text-muted-foreground" aria-live="polite">
                    {row.word}
                  </div>
                );
              default:
                return null;
            }
              })}
            </section>
          ))}
          {/* Messages sent while the mate works (FR-49): sent bubbles, as in a chat, saying when it reads them. */}
          {(queued ?? []).map((message) => (
            <div key={message.entryId} className="mt-1 flex flex-col items-end px-4">
              <div className="max-w-[72%] rounded-[20px] rounded-br-[6px] bg-brand px-3.5 py-2 text-[14px] leading-5 whitespace-pre-wrap text-brand-foreground">
                {parsePrompt(message.text).text}
              </div>
              <span className="mt-0.5 flex items-center gap-1.5 px-1 text-[11px] text-muted-foreground">
                {message.deliverAs === "steer" ? `Sent · ${mate.name} reads it at its next step` : `Sent · ${mate.name} reads it after this turn`}
                <button
                  type="button"
                  onClick={() =>
                    void useEngineStore
                      .getState()
                      .cancelQueued(message.entryId)
                      .then((outcome) => {
                        // Taken in already: the message stays, and says so (review 1a #4).
                        if (outcome === "alreadyconsumed") notify({ source: "mates", title: "Already seen", body: `${mate.name} read it while working.`, system: false });
                      })
                  }
                  className="rounded-full px-1.5 hover:bg-muted hover:text-foreground"
                >
                  Unsend
                </button>
              </span>
            </div>
          ))}
        </div>
      </div>
      {/* Jump to latest (FR-12). */}
      {(away || unseen > 0) && !pinned.current && (
        <button
          type="button"
          onClick={toBottom}
          className="absolute bottom-3 left-1/2 z-10 flex -translate-x-1/2 items-center gap-1.5 rounded-full bg-popover px-3 py-1.5 text-[12px] font-medium text-foreground shadow-lg ring-1 ring-foreground/10 animate-in fade-in slide-in-from-bottom-1 duration-150 hover:bg-accent"
        >
          <ArrowDownIcon className="size-3.5" />
          Jump to latest
          {unseen > 0 && <span className="rounded-full bg-brand px-1.5 text-[10.5px] font-semibold text-brand-foreground">{unseen} new</span>}
        </button>
      )}
    </div>
  );
}

export type { Bubble };

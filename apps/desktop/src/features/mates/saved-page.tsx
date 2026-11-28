// **Saved** (docs/features/evo-mates-team-work/spec.md, FR-3): every message
// the person saved for later, newest saved first, with who said it, where
// and when. A box filters by words; a row opens the message where it is
// (FR-8); ✕ removes it.

import * as React from "react";
import { BookmarkIcon, HashIcon, MessagesSquareIcon, SearchIcon, UserIcon, XIcon } from "lucide-react";
import { plainSnippet } from "./plain-preview";
import { MateFace } from "@/components/mate-face/mate-face";
import { formatRelative } from "@/lib/format";
import type { SavedItem } from "@/lib/mates";
import { useMatesStore } from "@/stores/mates-store";
import { useSavedStore } from "@/stores/saved-store";
import { openMessage } from "./app-links";
import { EmptyState } from "./empty-state";

/** Where a saved message is: "#launch", "Thread in #launch" or "with Rio". */
export function placeOf(item: Pick<SavedItem, "chatId" | "thread">, channels: { chatId: string; name: string }[], mates: { chatId: string; name: string }[]): string {
  const channel = channels.find((c) => c.chatId === item.chatId);
  if (channel) return item.thread ? `Thread in #${channel.name}` : `#${channel.name}`;
  const mate = mates.find((m) => m.chatId === item.chatId);
  return mate ? `with ${mate.name}` : "A conversation";
}

/** Saved items whose excerpt has every word of `query`. */
export function filterSaved(items: SavedItem[], query: string): SavedItem[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return items;
  return items.filter((item) => words.every((w) => item.excerpt.toLowerCase().includes(w)));
}

function SavedRow({ item }: { item: SavedItem }) {
  const mates = useMatesStore((s) => s.mates);
  const channels = useMatesStore((s) => s.channels);
  const author = item.author === "you" ? null : mates.find((m) => m.id === item.author);
  const channel = channels.some((c) => c.chatId === item.chatId);
  return (
    <li className="group/saved relative border-b border-border/50 last:border-b-0">
      <button
        type="button"
        onClick={() => void openMessage(item.chatId, item.line, item.thread)}
        className="flex w-full items-start gap-3 py-2.5 pr-10 pl-3.5 text-left transition-colors hover:bg-accent/60"
      >
        {author ? (
          <MateFace avatar={author.avatar} size={30} plate={false} label={author.name} />
        ) : (
          <span aria-hidden className="flex size-[30px] shrink-0 items-center justify-center rounded-full bg-brand/15 text-brand">
            <UserIcon className="size-4" />
          </span>
        )}
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="flex min-w-0 items-center gap-1 text-xs text-muted-foreground">
            <span className="font-medium text-foreground">{author ? author.name : item.author === "you" ? "You" : "A mate"}</span>
            <span aria-hidden>·</span>
            {channel ? item.thread ? <MessagesSquareIcon aria-hidden className="size-3 shrink-0" /> : <HashIcon aria-hidden className="size-3 shrink-0" /> : null}
            <span className="truncate">{placeOf(item, channels, mates)}</span>
            <span aria-hidden>·</span>
            <span className="shrink-0">{formatRelative(item.saidMs)}</span>
          </span>
          <span className="line-clamp-2 text-[13px] break-words text-foreground">{plainSnippet(item.excerpt) || "A message"}</span>
        </span>
      </button>
      <button
        type="button"
        aria-label="Remove from saved"
        title="Remove from saved"
        onClick={() => void useSavedStore.getState().remove(item.chatId, item.line)}
        className="absolute top-2.5 right-2.5 rounded-full p-1.5 text-muted-foreground opacity-0 transition-opacity group-focus-within/saved:opacity-100 group-hover/saved:opacity-100 hover:bg-muted hover:text-foreground focus-visible:opacity-100"
      >
        <XIcon className="size-3.5" />
      </button>
    </li>
  );
}

export function SavedPage() {
  const items = useSavedStore((s) => s.items);
  const [query, setQuery] = React.useState("");
  React.useEffect(() => {
    void useSavedStore.getState().load();
  }, []);
  const shown = filterSaved(items, query);
  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto flex max-w-3xl flex-col gap-4 px-6 py-8">
        <div>
          <h1 className="text-[22px] font-semibold tracking-tight text-foreground">Saved</h1>
          <p className="text-[13px] text-muted-foreground">
            {items.length === 0 ? "Messages you save for later show here." : `${items.length} saved ${items.length === 1 ? "message" : "messages"}`}
          </p>
        </div>
        {items.length === 0 ? (
          <EmptyState icon={<BookmarkIcon />} title="Nothing saved yet" text="Hover a message and choose Save for later. It stays here until you remove it." />
        ) : (
          <>
            <label className="flex items-center gap-2 rounded-full bg-card px-3 py-1.5 shadow-[0_0_0_1px_var(--border)]">
              <SearchIcon aria-hidden className="size-4 text-muted-foreground" />
              <input
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder="Filter saved messages"
                aria-label="Filter saved messages"
                className="min-w-0 flex-1 bg-transparent text-[13px] outline-none placeholder:text-muted-foreground"
              />
            </label>
            {shown.length === 0 ? (
              <p className="px-1 text-[13px] text-muted-foreground">No saved message has those words.</p>
            ) : (
              <ul className="flex flex-col overflow-hidden rounded-2xl bg-card shadow-[0_0_0_1px_var(--border)]">
                {shown.map((item) => (
                  <SavedRow key={item.id} item={item} />
                ))}
              </ul>
            )}
          </>
        )}
      </div>
    </div>
  );
}

// Messages under the roster while searching (docs/features/evo-mates/spec.md,
// FR-76; evo-mates-team-work FR-4 – FR-6): the messages whose words match,
// narrowed by `from:`, `in:`, `has:file`, `has:link`, `before:` and
// `after:`, each with who, where, when and a snippet; choosing one opens the
// conversation at the message (FR-8). Hints list the filters, then mates
// and channels. Evo Harness's chats never show (the shell reads mates' and
// channels' chats only).

import * as React from "react";
import { HashIcon, MessagesSquareIcon } from "lucide-react";
import { MateFace } from "@/components/mate-face/mate-face";
import { formatRelative } from "@/lib/format";
import { matesApi, type LineHit } from "@/lib/mates";
import { useMatesStore } from "@/stores/mates-store";
import { openAppLink } from "./app-links";
import { isEmptyQuery, parseSearch, searchHints, type Hint } from "./search-query";

/** Wait this long after the last key before searching. */
const DEBOUNCE_MS = 200;

/** The element holding the results, for the box's arrow keys. */
export const HITS_ID = "mates-search-hits";

/** Move the focus between results and the box (NFR-3): ↓ from the box, ↑ ↓ between rows. */
export function moveInHits(from: Element | null, delta: 1 | -1, box: HTMLInputElement | null): boolean {
  const rows = Array.from(document.querySelectorAll<HTMLElement>(`#${HITS_ID} [data-search-hit]`));
  if (!rows.length) return false;
  const at = from ? rows.indexOf(from as HTMLElement) : -1;
  const next = at + delta;
  if (next < 0) box?.focus();
  else rows[Math.min(next, rows.length - 1)]?.focus();
  return true;
}

/** Open the first result (Enter in the box). */
export function openFirstHit(): boolean {
  const first = document.querySelector<HTMLElement>(`#${HITS_ID} [data-search-hit]`);
  first?.click();
  return Boolean(first);
}

/** `text` with the words of the search marked. */
function Marked({ text, needles }: { text: string; needles: string[] }) {
  const words = needles.filter((n) => n.length > 0).map((n) => n.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (!words.length) return <>{text}</>;
  const parts = text.split(new RegExp(`(${words.join("|")})`, "gi"));
  return (
    <>
      {parts.map((part, i) =>
        i % 2 === 1 ? (
          <mark key={i} className="rounded-sm bg-brand/20 px-px text-foreground">
            {part}
          </mark>
        ) : (
          <React.Fragment key={i}>{part}</React.Fragment>
        ),
      )}
    </>
  );
}

/** The search's hints (FR-6): a click or Tab completes the box. */
export function SearchHints({ query, onPick }: { query: string; onPick(value: string): void }) {
  const mates = useMatesStore((s) => s.mates);
  const channels = useMatesStore((s) => s.channels);
  const hints = searchHints(query, mates.filter((m) => !m.hidden), channels.filter((c) => !c.hidden));
  if (!hints.length) return null;
  return (
    <div className="flex flex-wrap gap-1 px-3 pt-1 pb-1.5" aria-label="Search filters">
      {hints.map((hint) => (
        <button
          key={hint.label}
          type="button"
          // Keep the box focused: the hint completes it.
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => onPick(hint.value)}
          className="no-drag rounded-full bg-sidebar-accent/70 px-2 py-0.5 font-mono text-[11.5px] text-sidebar-foreground transition-colors hover:bg-sidebar-accent"
        >
          {hint.label}
        </button>
      ))}
    </div>
  );
}

/** The first hint for `query`, for Tab. */
export function firstHint(query: string): Hint | null {
  const { mates, channels } = useMatesStore.getState();
  return searchHints(query, mates.filter((m) => !m.hidden), channels.filter((c) => !c.hidden))[0] ?? null;
}

export function MessageHits({ query }: { query: string }) {
  const mates = useMatesStore((s) => s.mates);
  const channels = useMatesStore((s) => s.channels);
  const [hits, setHits] = React.useState<LineHit[] | null>(null);
  const parsed = React.useMemo(() => parseSearch(query, mates, channels), [query, mates, channels]);
  const asked = !isEmptyQuery(parsed.query) && (parsed.filtered || query.trim().length >= 2);
  const key = JSON.stringify(parsed.query);

  React.useEffect(() => {
    if (!asked || parsed.errors.length) {
      setHits(null);
      return;
    }
    let gone = false;
    const timer = window.setTimeout(() => {
      void matesApi
        .searchLines(JSON.parse(key))
        .then((found) => !gone && setHits(found))
        .catch(() => !gone && setHits([]));
    }, DEBOUNCE_MS);
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
    // `key` stands for the query.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, asked, parsed.errors.length]);

  if (parsed.errors.length)
    return (
      <section className="px-2 pt-3" aria-label="Messages">
        <h2 className="px-2 pb-1 text-xs text-muted-foreground">Messages</h2>
        {parsed.errors.map((error) => (
          <p key={error} role="status" className="px-2 py-0.5 text-[13px] text-amber-700 dark:text-amber-300">
            {error}
          </p>
        ))}
      </section>
    );
  if (!asked || hits === null) return null;
  const needles = [...parsed.query.phrases, ...parsed.query.words];
  const rows = hits.flatMap((hit) => {
    const mate = hit.kind === "mate" ? mates.find((m) => m.chatId === hit.chatId) : undefined;
    const channel = hit.kind === "channel" ? channels.find((c) => c.chatId === hit.chatId) : undefined;
    if (!mate && !channel) return [];
    const author = hit.author === "you" ? null : mates.find((m) => m.id === hit.author);
    return [{ hit, mate, channel, author }];
  });
  return (
    <section className="px-2 pt-3" aria-label="Messages">
      <h2 className="px-2 pb-1 text-xs text-muted-foreground">
        Messages{rows.length > 0 && <span className="opacity-70"> · {rows.length >= 50 ? "50 newest" : rows.length}</span>}
      </h2>
      {rows.length === 0 ? (
        <p className="px-2 py-1 text-[13px] text-muted-foreground/80">No message matches</p>
      ) : (
        <ul id={HITS_ID} className="flex flex-col gap-0.5">
          {rows.map(({ hit, mate, channel, author }) => (
            <li key={`${hit.chatId}:${hit.line}`}>
              <button
                type="button"
                data-search-hit
                onClick={() => void openAppLink(`message/${hit.chatId}/${hit.line}`)}
                onKeyDown={(event) => {
                  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                    event.preventDefault();
                    moveInHits(event.currentTarget, event.key === "ArrowDown" ? 1 : -1, document.querySelector<HTMLInputElement>("[data-mates-search]"));
                  }
                }}
                className="no-drag flex w-full items-start gap-2 rounded-xl px-2.5 py-2 text-left text-sidebar-foreground transition-colors hover:bg-sidebar-accent/70 focus-visible:bg-sidebar-accent/70 focus-visible:outline-none"
              >
                {author ? (
                  <MateFace avatar={author.avatar} size={24} plate={false} label={author.name} />
                ) : (
                  <span className="flex size-6 shrink-0 items-center justify-center rounded-full bg-brand/15 text-[9.5px] font-semibold text-brand">You</span>
                )}
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="flex min-w-0 items-center gap-1.5">
                    <span className="min-w-0 truncate text-[13px] font-medium">{author ? author.name : "You"}</span>
                    <span className="flex min-w-0 flex-1 items-center gap-0.5 truncate text-[11px] text-muted-foreground">
                      {channel ? hit.thread ? <MessagesSquareIcon aria-hidden className="size-3 shrink-0" /> : <HashIcon aria-hidden className="size-3 shrink-0" /> : null}
                      <span className="truncate">{channel ? channel.name : `with ${mate!.name}`}</span>
                    </span>
                    <span className="shrink-0 text-[11px] text-muted-foreground">{formatRelative(hit.at)}</span>
                  </span>
                  <span className="line-clamp-2 text-xs break-words text-muted-foreground">
                    <Marked text={hit.snippet} needles={needles} />
                  </span>
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

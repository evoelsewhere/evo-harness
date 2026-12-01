// A conversation or channel being opened in Evo Mates (docs/features/
// evo-mates-ui-v2/spec.md, FR-32): the thread's shape — the mate's bubbles
// with a face on the left, the person's on the right — until its messages
// arrive, instead of an empty pane or a greeting meant for a new mate. It
// fades in after a beat so a conversation that opens at once does not flash it.

import { Skeleton } from "@/components/ui/skeleton";
import { cn } from "@/lib/utils";

/** One run of bubbles: whose side, the bubble's width and its lines. */
const PATTERN: { me: boolean; width: string; lines: number }[] = [
  { me: false, width: "w-3/5", lines: 2 },
  { me: true, width: "w-2/5", lines: 1 },
  { me: false, width: "w-1/2", lines: 3 },
  { me: false, width: "w-1/3", lines: 1 },
  { me: true, width: "w-1/2", lines: 2 },
  { me: false, width: "w-7/12", lines: 2 },
];
/** Enough runs to fill a tall window; the oldest are cut off at the top, as in a long thread. */
const ROWS = [...PATTERN, ...PATTERN, ...PATTERN, ...PATTERN];

export function MatesThreadSkeleton({ label = "Loading the conversation" }: { label?: string }) {
  return (
    <div
      role="status"
      aria-busy
      aria-label={label}
      className="mx-auto flex h-full w-full max-w-3xl animate-in flex-col justify-end gap-3 overflow-hidden px-4 pb-4 delay-150 duration-300 fill-mode-both fade-in"
    >
      {ROWS.map((row, index) => (
        <div key={index} className={cn("flex shrink-0 items-end gap-2", row.me && "justify-end")}>
          {!row.me && <Skeleton className="size-7 shrink-0 rounded-full" />}
          <Skeleton
            className={cn("shrink-0 rounded-[20px]", row.me ? "rounded-br-[6px]" : "rounded-bl-[6px]", row.width)}
            style={{ height: `${16 + row.lines * 20}px` }}
          />
        </div>
      ))}
    </div>
  );
}

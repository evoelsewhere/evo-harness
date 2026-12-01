// The frame of a card a mate waits on (docs/features/evo-mates/spec.md,
// FR-12, FR-27), in its conversation and in a channel, and the message
// boxes' rule that an Escape typed in them never answers such a card.

import type * as React from "react";
import type { Mate } from "@/lib/mates";
import { MatePresenceFace } from "./presence-face";

/** What the card asks for, in the person's words (FR-27). */
function cardKind(kind: string): string {
  if (kind === "secret") return "A secret";
  if (kind === "questions") return "A question";
  return "Your approval";
}

/** A card the mate waits on, under a header with its face (FR-27). */
export function NeedsYouFrame({ mate, kind, children }: { mate: Mate; kind: string; children: React.ReactNode }) {
  return (
    <section aria-label={`${mate.name} needs you`} className="overflow-hidden rounded-[22px] bg-card shadow-[0_0_0_1px_var(--border),0_8px_24px_-16px_rgb(0_0_0/0.3)]">
      <header className="flex items-center gap-2 px-3.5 pt-3 pb-1">
        <MatePresenceFace mate={mate} size={24} ring="var(--card)" />
        <span className="text-[13px] font-semibold text-foreground">{mate.name} needs you</span>
        <span className="rounded-full bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-700 dark:text-amber-300">{cardKind(kind)}</span>
      </header>
      <div className="[&>*]:shadow-none">{children}</div>
    </section>
  );
}

/**
 * An Escape typed in a message box while a card waits stays in the box: it
 * must not deny the approval the card's keys listen for (Enter is always
 * the box's own).
 */
export function keepEscapeFromCards(event: React.KeyboardEvent) {
  if (event.key === "Escape" && !event.defaultPrevented && document.querySelector("[data-mate-card]")) {
    event.preventDefault();
  }
}

// Jump to a date (docs/features/evo-mates-team-work/spec.md, FR-7): a month
// calendar over a conversation or a channel. Days with messages carry a
// dot; days after the last message are off. Picking a day scrolls to its
// first message, or to the next day that has one, and says so. In a mate's
// conversation, a day older than what is loaded loads the older messages.

import * as React from "react";
import { ChevronLeftIcon, ChevronRightIcon } from "lucide-react";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { notify } from "@/features/notifications/notify";
import { useEngineStore } from "@/stores/engine-store";
import { cn } from "@/lib/utils";
import { monthCells, movedNote, startOfDay, targetDay } from "./date-jump";

/** The days (local midnights) of `scopeId`'s day sections (`data-day`). */
function daysIn(scopeId: string): number[] {
  const scope = document.getElementById(scopeId);
  if (!scope) return [];
  return Array.from(scope.querySelectorAll<HTMLElement>("[data-day]"))
    .map((el) => Number(el.dataset.day))
    .filter((n) => Number.isFinite(n));
}

/** Scroll `scopeId` to the day section of `day` and flash its first message. */
export function scrollToDay(scopeId: string, day: number): boolean {
  const section = document.getElementById(scopeId)?.querySelector<HTMLElement>(`[data-day="${day}"]`);
  if (!section) return false;
  section.scrollIntoView({ block: "start", behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  const first = section.querySelector("[data-bubble]") ?? section.querySelector("[data-entry]");
  if (first) {
    first.classList.remove("mates-flash");
    void (first as HTMLElement).offsetWidth;
    first.classList.add("mates-flash");
    window.setTimeout(() => first.classList.remove("mates-flash"), 1600);
  }
  return true;
}

const WEEKDAYS = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

function Calendar({ days, onPick }: { days: number[]; onPick(day: number): void }) {
  const has = React.useMemo(() => new Set(days), [days]);
  const last = days.length ? Math.max(...days) : startOfDay(Date.now());
  const [month, setMonth] = React.useState(() => {
    const d = new Date(last);
    return { year: d.getFullYear(), month: d.getMonth() };
  });
  const today = startOfDay(Date.now());
  const cells = monthCells(month.year, month.month);
  const step = (delta: number) =>
    setMonth(({ year, month: m }) => {
      const d = new Date(year, m + delta, 1);
      return { year: d.getFullYear(), month: d.getMonth() };
    });
  const title = new Date(month.year, month.month, 1).toLocaleDateString([], { month: "long", year: "numeric" });
  return (
    <div className="flex w-[252px] flex-col gap-2">
      <div className="flex items-center justify-between">
        <button type="button" aria-label="Previous month" onClick={() => step(-1)} className="rounded-full p-1 text-muted-foreground hover:bg-muted hover:text-foreground">
          <ChevronLeftIcon className="size-4" />
        </button>
        <span className="text-[13px] font-medium text-foreground" aria-live="polite">
          {title}
        </span>
        <button
          type="button"
          aria-label="Next month"
          disabled={new Date(month.year, month.month + 1, 1).getTime() > last}
          onClick={() => step(1)}
          className="rounded-full p-1 text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-30"
        >
          <ChevronRightIcon className="size-4" />
        </button>
      </div>
      <div role="grid" aria-label={title} className="grid grid-cols-7 gap-0.5 text-center">
        {WEEKDAYS.map((w) => (
          <span key={w} className="pb-1 text-[10.5px] text-muted-foreground">
            {w}
          </span>
        ))}
        {cells.map((cell) => {
          const date = new Date(cell);
          const inMonth = date.getMonth() === month.month;
          const after = cell > last;
          const label = date.toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" });
          return (
            <button
              key={cell}
              type="button"
              disabled={after}
              aria-label={has.has(cell) ? `${label}, has messages` : label}
              onClick={() => onPick(cell)}
              className={cn(
                "relative flex h-8 flex-col items-center justify-center rounded-lg text-[12.5px] tabular-nums transition-colors hover:bg-accent disabled:pointer-events-none disabled:opacity-30",
                inMonth ? "text-foreground" : "text-muted-foreground/60",
                cell === today && "ring-1 ring-brand/50",
                has.has(cell) && "font-semibold",
              )}
            >
              {date.getDate()}
              {has.has(cell) && <span aria-hidden className="absolute bottom-1 size-1 rounded-full bg-brand" />}
            </button>
          );
        })}
      </div>
    </div>
  );
}

/** A Jump to date popover over `scopeId`, opened by `trigger`. */
export function JumpToDate({ scopeId, trigger }: { scopeId: string; trigger: React.ReactElement<Record<string, unknown>> }) {
  const [open, setOpen] = React.useState(false);
  const [days, setDays] = React.useState<number[]>([]);
  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        if (next) setDays(daysIn(scopeId));
        setOpen(next);
      }}
    >
      <PopoverTrigger render={trigger} />
      <PopoverContent align="center" className="w-auto p-3">
        <Calendar
          days={days}
          onPick={(picked) => {
            setOpen(false);
            void (async () => {
              let known = days;
              // Older than what the window loaded: load the rest first (review of part A, #7).
              const chat = scopeId.startsWith("thread-") ? scopeId.slice("thread-".length) : null;
              const earliest = known.length ? Math.min(...known) : null;
              if (chat && (earliest === null || startOfDay(picked) < earliest) && (await useEngineStore.getState().loadEarlier(chat))) {
                await new Promise((resolve) => setTimeout(resolve, 400));
                known = daysIn(scopeId);
              }
              const target = targetDay(known, picked);
              if (!target) return;
              scrollToDay(scopeId, target.day);
              if (target.moved) notify({ source: "mates", title: movedNote(picked, target.day), body: "", system: false });
            })();
          }}
        />
      </PopoverContent>
    </Popover>
  );
}

import * as React from "react";
import { CheckIcon, CopyIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

// Pieces shared by the Customize sections: list rows, badges, a properties
// grid, empty notes and the list/detail split.

export function IconAction({ label, onClick, children }: { label: string; onClick(): void; children: React.ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger render={<Button size="icon-sm" variant="ghost" aria-label={label} onClick={onClick} className="text-muted-foreground" />}>
        {children}
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}

export function Badge({ children, tone }: { children: React.ReactNode; tone?: "brand" }) {
  return (
    <span
      className={cn(
        "inline-flex h-5 items-center rounded-md px-1.5 text-[11px]",
        tone === "brand" ? "bg-brand/12 text-brand" : "bg-muted text-muted-foreground dark:bg-accent",
      )}
    >
      {children}
    </span>
  );
}

/** Label/value pairs in a quiet grid. */
export function Properties({ items }: { items: [string, React.ReactNode][] }) {
  const shown = items.filter(([, value]) => value !== null && value !== undefined && value !== "");
  if (!shown.length) return null;
  return (
    <dl className="grid grid-cols-[max-content_1fr] gap-x-6 gap-y-1.5 text-[13px] @2xl:grid-cols-[max-content_1fr_max-content_1fr]">
      {shown.map(([label, value]) => (
        <React.Fragment key={label}>
          <dt className="text-muted-foreground">{label}</dt>
          <dd className="min-w-0 break-words">{value}</dd>
        </React.Fragment>
      ))}
    </dl>
  );
}

export type StatusTone = "ok" | "warn" | "error" | "info" | "off";

/** A status dot: the only place colour other than the accent appears (DESIGN.md §2). */
export function StatusDot({ tone, className }: { tone: StatusTone; className?: string }) {
  return (
    <span
      aria-hidden
      className={cn(
        "inline-block size-2 shrink-0 rounded-full",
        tone === "ok" && "bg-status-ok",
        tone === "warn" && "bg-status-warn",
        tone === "error" && "bg-status-error",
        tone === "info" && "bg-status-info",
        tone === "off" && "bg-muted-foreground/35",
        className,
      )}
    />
  );
}

/** Text clamped to three lines, with Show more / Show less when it is longer. */
export function ClampText({ children, className }: { children: React.ReactNode; className?: string }) {
  const ref = React.useRef<HTMLParagraphElement>(null);
  const [open, setOpen] = React.useState(false);
  const [long, setLong] = React.useState(false);
  React.useLayoutEffect(() => {
    const el = ref.current;
    if (!el || open) return;
    const check = () => setLong(el.scrollHeight > el.clientHeight + 1);
    check();
    const observer = new ResizeObserver(check);
    observer.observe(el);
    return () => observer.disconnect();
  }, [children, open]);
  return (
    <div className="flex flex-col items-start gap-1">
      <p ref={ref} className={cn(className, !open && "line-clamp-3")}>
        {children}
      </p>
      {(long || open) && (
        <button
          type="button"
          onClick={() => setOpen(!open)}
          className="text-xs text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
        >
          {open ? "Show less" : "Show more"}
        </button>
      )}
    </div>
  );
}

/** The top of a detail pane: icon, name, a quiet meta line, actions, and the description. */
export function DetailHeader({
  icon,
  title,
  meta,
  description,
  actions,
}: {
  icon: React.ReactNode;
  title: string;
  meta: React.ReactNode[];
  description?: string;
  actions?: React.ReactNode;
}) {
  const shown = meta.filter(Boolean);
  return (
    <header className="flex flex-col gap-3">
      <div className="flex items-center gap-3">
        {icon}
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <h2 className="truncate text-lg leading-6 font-semibold tracking-[-0.01em]">{title}</h2>
          {shown.length > 0 && (
            <p className="flex min-w-0 flex-wrap items-center gap-x-1.5 text-xs text-muted-foreground">
              {shown.map((item, index) => (
                <React.Fragment key={index}>
                  {index > 0 && <span aria-hidden>·</span>}
                  <span className="truncate">{item}</span>
                </React.Fragment>
              ))}
            </p>
          )}
        </div>
        {actions && <div className="flex shrink-0 items-center gap-1">{actions}</div>}
      </div>
      {description && <ClampText className="max-w-4xl text-[13px] leading-6 text-foreground/80">{description}</ClampText>}
    </header>
  );
}

export interface Fact {
  label: string;
  value: React.ReactNode;
  hint?: React.ReactNode;
  /** A small button at the tile's top right (copy, open). */
  action?: React.ReactNode;
}

/** The few facts that matter most, as a row of tiles that wraps on a narrow pane. */
export function Facts({ items }: { items: Fact[] }) {
  return (
    <div className="flex flex-wrap gap-px overflow-hidden rounded-xl bg-border/70 shadow-border">
      {items.map((item) => (
        <div key={item.label} className="flex min-w-0 flex-1 basis-48 flex-col gap-1 bg-background px-4 py-3">
          <div className="flex h-5 items-center justify-between gap-2">
            <span className="text-xs text-muted-foreground">{item.label}</span>
            {item.action}
          </div>
          <div className="flex min-w-0 items-center gap-2 text-[13px] font-medium">{item.value}</div>
          {item.hint && <div className="min-w-0 text-xs text-muted-foreground">{item.hint}</div>}
        </div>
      ))}
    </div>
  );
}

/** Secondary label/value pairs, one per line with hairlines between. */
export function DetailList({ items }: { items: [string, React.ReactNode][] }) {
  const shown = items.filter(([, value]) => value !== null && value !== undefined && value !== "" && value !== false);
  if (!shown.length) return null;
  return (
    <dl className="flex flex-col divide-y divide-border/60 rounded-xl px-4 text-[13px] shadow-border">
      {shown.map(([label, value]) => (
        <div key={label} className="grid grid-cols-1 gap-x-6 gap-y-0.5 py-2.5 @md:grid-cols-[9rem_1fr]">
          <dt className="text-muted-foreground">{label}</dt>
          <dd className="min-w-0 break-words">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

/** A copy button that shows a tick for a moment. */
export function CopyAction({ text, label }: { text: string; label: string }) {
  const [done, setDone] = React.useState(false);
  React.useEffect(() => {
    if (!done) return;
    const timer = setTimeout(() => setDone(false), 1200);
    return () => clearTimeout(timer);
  }, [done]);
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={label}
            onClick={() => void navigator.clipboard.writeText(text).then(() => setDone(true), () => undefined)}
            className="-mr-1.5 text-muted-foreground"
          />
        }
      >
        {done ? <CheckIcon /> : <CopyIcon />}
      </TooltipTrigger>
      <TooltipContent>{done ? "Copied" : label}</TooltipContent>
    </Tooltip>
  );
}

/** A section heading inside a detail pane, with an optional count and actions. */
export function SectionTitle({ children, count, actions }: { children: React.ReactNode; count?: number; actions?: React.ReactNode }) {
  return (
    <div className="flex min-h-7 items-center gap-2">
      <h3 className="text-[13px] font-medium">{children}</h3>
      {count !== undefined && <span className="text-xs text-muted-foreground tabular-nums">{count}</span>}
      {actions && <div className="ml-auto flex items-center gap-1">{actions}</div>}
    </div>
  );
}

export function ListRow({
  selected,
  onSelect,
  icon,
  title,
  meta,
  description,
  trailing,
  dimmed,
}: {
  selected: boolean;
  onSelect(): void;
  icon: React.ReactNode;
  title: string;
  meta?: React.ReactNode;
  description: string;
  trailing?: React.ReactNode;
  dimmed?: boolean;
}) {
  return (
    <div
      role="option"
      aria-selected={selected}
      tabIndex={0}
      onClick={onSelect}
      onKeyDown={(event) => (event.key === "Enter" || event.key === " ") && (event.preventDefault(), onSelect())}
      className={cn(
        "group flex cursor-default items-start gap-3 rounded-lg px-2.5 py-2 outline-none transition-colors focus-visible:ring-2 focus-visible:ring-brand/40",
        selected ? "bg-brand/10" : "hover:bg-accent/60",
      )}
    >
      <span
        className={cn(
          "mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-md [&_svg]:size-4",
          selected ? "bg-brand/15 text-brand" : "bg-muted text-muted-foreground dark:bg-accent",
        )}
      >
        {icon}
      </span>
      <span className={cn("flex min-w-0 flex-1 flex-col gap-0.5", dimmed && "opacity-50")}>
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="truncate text-[13px] font-medium">{title}</span>
          {meta}
        </span>
        <span className="line-clamp-2 text-xs text-muted-foreground">{description || "No description"}</span>
      </span>
      {trailing && (
        <span className="shrink-0 pt-1" onClick={(event) => event.stopPropagation()}>
          {trailing}
        </span>
      )}
    </div>
  );
}

export function EmptyNote({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-col gap-1.5 px-3 py-8 text-center">
      <p className="text-[13px] font-medium">{title}</p>
      <div className="text-xs text-balance text-muted-foreground [&_code]:rounded-sm [&_code]:bg-muted [&_code]:px-1">{children}</div>
    </div>
  );
}

export function Split({
  list,
  detail,
  intro,
  footer,
}: {
  list: React.ReactNode;
  detail: React.ReactNode;
  intro?: string;
  /** Below the list, outside its scroll (settings for the whole section). */
  footer?: React.ReactNode;
}) {
  return (
    <div className="flex min-h-0 flex-1">
      <div className="flex w-80 max-w-[42%] shrink-0 flex-col border-r border-border/60">
        <div role="listbox" className="scrollbar-slim min-h-0 flex-1 overflow-y-auto px-2 pb-4">
          {intro && <p className="px-2.5 pt-3 text-xs text-muted-foreground">{intro}</p>}
          {list}
        </div>
        {footer && <div className="shrink-0 border-t border-border/60 p-2">{footer}</div>}
      </div>
      <div className="scrollbar-slim min-w-0 flex-1 overflow-y-auto">
        {/* Full width, left-anchored: prose caps its own line length, frames and tiles use the room. */}
        <div className="@container px-8 py-6">{detail}</div>
      </div>
    </div>
  );
}


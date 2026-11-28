// Add a mate to this conversation (docs/features/evo-mates-team-work/
// spec.md, FR-13, FR-14): pick other mates; a new channel with them and this
// mate opens, its first line "Started from your chat with Writer" with the
// last messages (on by default, 0 – 30).

import * as React from "react";
import { create } from "zustand";
import { CheckIcon, MinusIcon, PlusIcon, SearchIcon } from "lucide-react";
import { MateFace } from "@/components/mate-face/mate-face";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Switch } from "@/components/ui/switch";
import { channelsApi, type Mate } from "@/lib/mates";
import { cn } from "@/lib/utils";
import { useMatesStore } from "@/stores/mates-store";

/** Which mate's Add a mate dialog is open (one per window). */
const useAddMate = create<{ mate: string | null }>(() => ({ mate: null }));

/** Open Add a mate for `mate` (its ⋯ menu, its Overview). */
export function openAddMate(mate: string) {
  useAddMate.setState({ mate });
}

/** The window's Add a mate dialog. */
export function AddMateHost() {
  const id = useAddMate((s) => s.mate);
  const mate = useMatesStore((s) => s.mates.find((m) => m.id === id));
  if (!mate) return null;
  return <AddMateDialog mate={mate} open onOpenChange={(open) => !open && useAddMate.setState({ mate: null })} />;
}

const LAST_DEFAULT = 10;
const LAST_MAX = 30;

export function AddMateDialog({ mate, open, onOpenChange }: { mate: Mate; open: boolean; onOpenChange(open: boolean): void }) {
  const mates = useMatesStore((s) => s.mates);
  const [picked, setPicked] = React.useState<string[]>([]);
  const [query, setQuery] = React.useState("");
  const [bring, setBring] = React.useState(true);
  const [last, setLast] = React.useState(LAST_DEFAULT);
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  React.useEffect(() => {
    if (!open) return;
    setPicked([]);
    setQuery("");
    setBring(true);
    setLast(LAST_DEFAULT);
    setError(null);
  }, [open]);
  const others = mates.filter((m) => m.id !== mate.id && !m.hidden && m.name.toLowerCase().includes(query.trim().toLowerCase()));
  const create = async () => {
    setBusy(true);
    setError(null);
    try {
      const channel = await channelsApi.fromChat({ mate: mate.id, others: picked, last: bring ? last : 0 });
      await useMatesStore.getState().load();
      onOpenChange(false);
      await useMatesStore.getState().openChannel(channel.id);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>Add a mate</DialogTitle>
          <DialogDescription>A new channel with {mate.name} and the mates you pick. Your chat with {mate.name} stays as it is.</DialogDescription>
        </DialogHeader>
        <label className="flex items-center gap-2 rounded-lg bg-muted/60 px-2.5 py-1.5">
          <SearchIcon aria-hidden className="size-4 text-muted-foreground" />
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Find a mate"
            aria-label="Find a mate"
            className="min-w-0 flex-1 bg-transparent text-[13px] outline-none placeholder:text-muted-foreground"
          />
        </label>
        <div className="flex max-h-60 flex-col gap-0.5 overflow-y-auto" role="listbox" aria-multiselectable aria-label="Mates">
          {others.length === 0 ? (
            <p className="px-2 py-3 text-[13px] text-muted-foreground">No other mate{query.trim() ? " matches" : " yet"}.</p>
          ) : (
            others.map((other) => {
              const on = picked.includes(other.id);
              return (
                <button
                  key={other.id}
                  type="button"
                  role="option"
                  aria-selected={on}
                  onClick={() => setPicked((p) => (on ? p.filter((id) => id !== other.id) : [...p, other.id]))}
                  className={cn("flex items-center gap-2.5 rounded-xl px-2.5 py-2 text-left transition-colors hover:bg-accent/60", on && "bg-brand/10")}
                >
                  <MateFace avatar={other.avatar} size={28} plate={false} label={other.name} />
                  <span className="flex min-w-0 flex-1 flex-col">
                    <span className="truncate text-[13px] font-medium text-foreground">{other.name}</span>
                    <span className="truncate text-xs text-muted-foreground">{other.role}</span>
                  </span>
                  <span className={cn("flex size-5 items-center justify-center rounded-full", on ? "bg-brand text-brand-foreground" : "shadow-[0_0_0_1px_var(--border)]")}>
                    {on && <CheckIcon className="size-3.5" />}
                  </span>
                </button>
              );
            })
          )}
        </div>
        <div className="flex items-center gap-3 rounded-xl bg-muted/40 px-3 py-2">
          <Switch checked={bring} onCheckedChange={setBring} aria-label="Bring the last messages" />
          <span className="min-w-0 flex-1 text-[13px] text-foreground">Bring the last messages</span>
          <div className={cn("flex items-center gap-1", !bring && "opacity-40")}>
            <button type="button" aria-label="Fewer messages" disabled={!bring || last <= 1} onClick={() => setLast((n) => Math.max(1, n - 1))} className="rounded-full p-1 hover:bg-muted disabled:pointer-events-none">
              <MinusIcon className="size-3.5" />
            </button>
            <span className="w-6 text-center text-[13px] tabular-nums" aria-live="polite">
              {last}
            </span>
            <button type="button" aria-label="More messages" disabled={!bring || last >= LAST_MAX} onClick={() => setLast((n) => Math.min(LAST_MAX, n + 1))} className="rounded-full p-1 hover:bg-muted disabled:pointer-events-none">
              <PlusIcon className="size-3.5" />
            </button>
          </div>
        </div>
        {error && (
          <p role="alert" className="text-[13px] text-destructive">
            {error}
          </p>
        )}
        <DialogFooter>
          <Button variant="ghost" onClick={() => onOpenChange(false)}>
            Cancel
          </Button>
          <Button disabled={!picked.length || busy} onClick={() => void create()}>
            Create channel
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

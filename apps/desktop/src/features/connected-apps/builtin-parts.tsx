import * as React from "react";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { builtinApi, type Builtin, type BuiltinItem, type BuiltinStatus } from "@/lib/connected-apps";
import { cn } from "@/lib/utils";
import { useConnectedAppsStore } from "@/stores/connected-apps-store";
import { useConnectorsStore } from "@/stores/connectors-store";
import { ServiceTile } from "./apps-parts";

// Connectors built into Evo (evo-customize, ADR 0030), plug and play: the
// Evo Official mark and one page for any of them, drawn from its card and
// status alone — the account, its list of items (Microsoft 365's apps) with
// their state, Connect, Sign in again and Disconnect. A new connector needs
// no code here (docs/features/microsoft-365/spec.md, FR-1, FR-4, FR-10, FR-11).

/** "Evo Official": built into Evo, talking to the service directly. */
export function EvoOfficialBadge({ className }: { className?: string }) {
  return (
    <span
      title="Built into Evo: it talks to the service directly"
      className={cn("inline-flex h-5 shrink-0 items-center rounded-md bg-foreground/8 px-1.5 text-[11px] font-medium text-foreground", className)}
    >
      Evo Official
    </span>
  );
}

export function useBuiltins(): Builtin[] {
  return useConnectedAppsStore((s) => s.builtins);
}

function setStatus(id: string, status: BuiltinStatus) {
  useConnectedAppsStore.setState((s) => ({ builtins: s.builtins.map((b) => (b.card.id === id ? { ...b, status } : b)) }));
}

/** Sign in in the browser; the status also follows from the shell's event. */
export async function connectBuiltin(id: string) {
  try {
    setStatus(id, await builtinApi.connect(id));
  } finally {
    void useConnectorsStore.getState().load();
  }
}

const stateWord: Record<BuiltinStatus["state"], string> = {
  disconnected: "Not connected",
  signing_in: "Waiting for the browser…",
  connected: "Connected",
  sign_in_again: "Needs signing in again",
};

const stateTone: Record<BuiltinStatus["state"], string> = {
  disconnected: "bg-muted-foreground/40",
  signing_in: "bg-amber-500",
  connected: "bg-status-ok",
  sign_in_again: "bg-amber-500",
};

const itemTone: Record<BuiltinItem["tone"], string> = {
  ok: "bg-status-ok/12 text-status-ok",
  limited: "bg-amber-500/12 text-amber-700 dark:text-amber-400",
  off: "bg-muted text-muted-foreground dark:bg-accent",
};

/** A built-in connector's page. */
export function BuiltinHeader({ id }: { id: string }) {
  const builtin = useConnectedAppsStore((s) => s.builtins.find((b) => b.card.id === id));
  const [confirm, setConfirm] = React.useState(false);
  const [busy, setBusy] = React.useState(false);
  React.useEffect(() => {
    void useConnectedAppsStore.getState().load();
  }, []);
  if (!builtin) return null;
  const { card, status } = builtin;
  const signingIn = status.state === "signing_in";
  const connect = () => {
    setBusy(true);
    void connectBuiltin(id).finally(() => setBusy(false));
  };
  return (
    <div className="flex flex-col gap-4">
      <header className="flex items-start gap-3">
        <ServiceTile slug={card.logoSlug} name={card.name} className="size-11 rounded-xl" />
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <h2 className="flex items-center gap-2 truncate text-base font-semibold">
            {card.name} <EvoOfficialBadge />
          </h2>
          <p className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
            <span className={cn("size-1.5 shrink-0 rounded-full", stateTone[status.state])} />
            <span className="truncate">
              {stateWord[status.state]}
              {status.signedInAs && ` · ${status.signedInAs}`}
            </span>
          </p>
        </div>
        {signingIn ? (
          <>
            <Spinner className="mt-2 size-4 text-muted-foreground" />
            <Button size="sm" variant="ghost" onClick={() => void builtinApi.cancel(id)}>
              Cancel
            </Button>
          </>
        ) : status.state === "disconnected" ? (
          <Button size="sm" disabled={busy} onClick={connect}>
            Connect
          </Button>
        ) : (
          <>
            <Button size="sm" variant={status.state === "sign_in_again" ? "default" : "outline"} disabled={busy} onClick={connect}>
              Sign in again
            </Button>
            {confirm ? (
              <Button
                size="sm"
                variant="destructive"
                onBlur={() => setConfirm(false)}
                onClick={async () => {
                  const next = await builtinApi.disconnect(id).catch(() => null);
                  if (next) setStatus(id, next);
                  setConfirm(false);
                  void useConnectorsStore.getState().load();
                }}
              >
                Disconnect
              </Button>
            ) : (
              <Button size="sm" variant="ghost" className="text-muted-foreground" onClick={() => setConfirm(true)}>
                Disconnect
              </Button>
            )}
          </>
        )}
      </header>
      <p className="text-xs text-muted-foreground">{status.about}</p>
      {signingIn && <p className="text-xs text-muted-foreground">Finish the sign-in in your browser, then come back here.</p>}
      {status.error && (
        <div role="alert" className="flex flex-col gap-1.5 rounded-xl bg-amber-500/8 px-3.5 py-3 text-[13px] shadow-[0_0_0_1px_rgb(245_158_11/0.3)]">
          <p className="font-medium">{status.error.message}</p>
          {status.error.details && (
            <details className="text-xs text-muted-foreground">
              <summary className="cursor-default select-none hover:text-foreground">Details</summary>
              <p className="mt-1 font-mono break-words">{status.error.details}</p>
            </details>
          )}
        </div>
      )}
      {status.account.length > 0 && (
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 rounded-xl bg-muted/40 px-4 py-3 text-xs dark:bg-accent/30">
          {status.account.map((field) => (
            <React.Fragment key={field.label}>
              <dt className="text-muted-foreground">{field.label}</dt>
              <dd className="truncate">{field.value}</dd>
            </React.Fragment>
          ))}
        </dl>
      )}
      {status.items.length > 0 && (
        <section className="flex flex-col gap-2">
          <h3 className="text-xs font-medium text-muted-foreground">{status.itemsTitle}</h3>
          {status.itemsHint && <p className="text-xs text-muted-foreground">{status.itemsHint}</p>}
          <ul className="divide-y divide-border/60 overflow-hidden rounded-xl border border-border/70" aria-label={`${card.name} ${status.itemsTitle}`}>
            {status.items.map((item) => (
              <li key={item.id} className="flex items-start gap-3 px-3.5 py-2.5">
                <ServiceTile slug={item.logoSlug ?? card.logoSlug} name={item.name} className={cn("mt-px size-7 rounded-md", item.tone === "off" && "opacity-60")} />
                <div className="flex min-w-0 flex-1 flex-col gap-0.5 self-center">
                  <span className="text-[13px] font-medium">{item.name}</span>
                  {item.note && <span className="text-xs text-muted-foreground">{item.note}</span>}
                </div>
                {item.label && <span className={cn("inline-flex h-5 shrink-0 items-center rounded-md px-1.5 text-[11px]", itemTone[item.tone])}>{item.label}</span>}
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}


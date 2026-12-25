// An endpoint of the person's own in Settings → Providers: the form that adds
// or changes one, and the read-only view of one written in `models.json`.
// Spec: docs/features/own-endpoints/spec.md. The form's rules are in
// `lib/endpoint-draft.ts`.

import * as React from "react";
import { CheckIcon, LoaderCircleIcon, PlusIcon, SearchIcon, Trash2Icon, XIcon, ZapIcon } from "lucide-react";
import { ConfirmDialog } from "@/components/confirm-dialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import type { EndpointModel, ProviderRow } from "@/engine/protocol";
import {
  addModels,
  ASSUMED,
  draftOf,
  ENDPOINT_APIS,
  formOf,
  hasModel,
  isChanged,
  newHeader,
  newModel,
  problemWith,
  type EndpointForm as Form,
  type HeaderField,
  type ModelField,
} from "@/lib/endpoint-draft";
import { formatDuration, formatTokens } from "@/lib/format";
import { cn } from "@/lib/utils";
import { NEW_ENDPOINT, useProviderStore } from "@/stores/provider-store";
import { Segmented } from "../settings-controls";

const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** The name of an API as the form shows it. */
export const apiLabel = (api: string) => ENDPOINT_APIS.find((known) => known.value === api)?.label ?? api;

function Field({ label, note, id, children }: { label: string; note?: React.ReactNode; id?: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between gap-3">
        <label htmlFor={id} id={id ? `${id}-label` : undefined} className="text-[13px] font-medium">
          {label}
        </label>
        {note && <span className="text-[11px] text-muted-foreground">{note}</span>}
      </div>
      {children}
    </div>
  );
}

function Headers({ headers, onChange }: { headers: HeaderField[]; onChange(headers: HeaderField[]): void }) {
  const set = (key: string, patch: Partial<HeaderField>) => onChange(headers.map((h) => (h.key === key ? { ...h, ...patch } : h)));
  return (
    <div className="flex flex-col gap-2">
      {headers.map((header) => (
        <div key={header.key} className="flex items-center gap-2">
          <Input
            value={header.name}
            // A saved value belongs to its header: another name needs its own.
            readOnly={header.saved}
            onChange={(event) => set(header.key, { name: event.target.value })}
            placeholder="X-Team"
            aria-label="Header name"
            autoComplete="off"
            spellCheck={false}
            className="w-2/5 font-mono text-xs"
          />
          <Input
            type="password"
            value={header.value}
            onChange={(event) => set(header.key, { value: event.target.value })}
            placeholder={header.saved ? "Saved — enter a new value to replace it" : "Value"}
            aria-label={`Value of ${header.name || "the header"}`}
            autoComplete="off"
            className="flex-1 font-mono"
          />
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={`Remove the header ${header.name}`.trim()}
            onClick={() => onChange(headers.filter((h) => h.key !== header.key))}
          >
            <XIcon />
          </Button>
        </div>
      ))}
      <Button type="button" variant="ghost" size="sm" className="-ml-2.5 self-start" onClick={() => onChange([...headers, newHeader()])}>
        <PlusIcon />
        Add header
      </Button>
    </div>
  );
}

function ModelRow({ model, onChange, onRemove }: { model: ModelField; onChange(patch: Partial<ModelField>): void; onRemove(): void }) {
  const name = model.id.trim() || "the model";
  return (
    <li className="flex flex-col gap-2 px-3 py-2.5">
      <div className="flex items-center gap-2">
        <Input
          value={model.id}
          onChange={(event) => onChange({ id: event.target.value, name: undefined })}
          placeholder="Model id, as the endpoint knows it"
          aria-label="Model id"
          autoComplete="off"
          spellCheck={false}
          className="flex-1 font-mono text-xs"
        />
        <Button type="button" variant="ghost" size="icon-sm" aria-label={`Remove ${name}`} onClick={onRemove}>
          <XIcon />
        </Button>
      </div>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-xs text-muted-foreground">
        <label className="flex items-center gap-2">
          Context
          <Input
            value={model.contextWindow}
            onChange={(event) => onChange({ contextWindow: event.target.value })}
            placeholder={String(ASSUMED.contextWindow)}
            inputMode="numeric"
            aria-label={`Context window of ${name}, in tokens`}
            className="h-7 w-24 text-xs text-foreground tabular-nums"
          />
        </label>
        <label className="flex items-center gap-2">
          Max output
          <Input
            value={model.maxTokens}
            onChange={(event) => onChange({ maxTokens: event.target.value })}
            placeholder={String(ASSUMED.maxTokens)}
            inputMode="numeric"
            aria-label={`Output limit of ${name}, in tokens`}
            className="h-7 w-24 text-xs text-foreground tabular-nums"
          />
        </label>
        <label className="flex items-center gap-2">
          <Checkbox checked={model.vision} onCheckedChange={(on) => onChange({ vision: on === true })} />
          Pictures
        </label>
        <label className="flex items-center gap-2">
          <Checkbox checked={model.reasoning} onCheckedChange={(on) => onChange({ reasoning: on === true })} />
          Reasoning
        </label>
      </div>
    </li>
  );
}

/** What the endpoint listed; the person picks which of them to add. */
function FoundModels({ found, form, onAdd, onClose }: { found: EndpointModel[]; form: Form; onAdd(models: EndpointModel[]): void; onClose(): void }) {
  const [filter, setFilter] = React.useState("");
  const [picked, setPicked] = React.useState<Set<string>>(() => new Set());
  const query = filter.trim().toLowerCase();
  const shown = found.filter((model) => `${model.id} ${model.name ?? ""}`.toLowerCase().includes(query));
  const open = shown.filter((model) => !hasModel(form, model.id));
  const chosen = found.filter((model) => picked.has(model.id) && !hasModel(form, model.id));
  const toggle = (id: string, on: boolean) =>
    setPicked((current) => {
      const next = new Set(current);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  return (
    <div role="group" aria-label="Models the endpoint lists" className="flex flex-col gap-2 rounded-lg p-3 shadow-hairline">
      <div className="flex items-center gap-2">
        <Input value={filter} onChange={(event) => setFilter(event.target.value)} placeholder={`Filter ${found.length} models`} aria-label="Filter the listed models" className="h-7 flex-1 text-xs" />
        <Button type="button" variant="ghost" size="sm" disabled={open.length === 0} onClick={() => setPicked(new Set([...picked, ...open.map((model) => model.id)]))}>
          Select all
        </Button>
        <Button type="button" variant="ghost" size="icon-sm" aria-label="Close the list" onClick={onClose}>
          <XIcon />
        </Button>
      </div>
      <ul className="max-h-56 overflow-y-auto">
        {shown.map((model) => {
          const there = hasModel(form, model.id);
          return (
            <li key={model.id}>
              <label className={cn("flex items-center gap-2.5 rounded-md px-1.5 py-1 text-xs", there ? "text-muted-foreground" : "hover:bg-muted/50")}>
                <Checkbox checked={there || picked.has(model.id)} disabled={there} onCheckedChange={(on) => toggle(model.id, on === true)} />
                <span className="min-w-0 flex-1 truncate font-mono" title={model.id}>
                  {model.id}
                </span>
                <span className="shrink-0 text-muted-foreground tabular-nums">
                  {there ? "Added" : model.contextWindow ? formatTokens(model.contextWindow) : ""}
                </span>
              </label>
            </li>
          );
        })}
        {shown.length === 0 && <li className="px-1.5 py-1 text-xs text-muted-foreground">No model matches.</li>}
      </ul>
      <Button
        type="button"
        size="sm"
        variant="outline"
        className="self-end"
        disabled={chosen.length === 0}
        onClick={() => {
          onAdd(chosen);
          onClose();
        }}
      >
        {chosen.length > 0 ? `Add ${chosen.length} ${chosen.length === 1 ? "model" : "models"}` : "Add models"}
      </Button>
    </div>
  );
}

/** Add an endpoint, or change the one of `row`. */
export function OwnEndpointForm({ row, onSaved, onCancel }: { row?: ProviderRow; onSaved?(id: string): void; onCancel?(): void }) {
  const busy = useProviderStore((s) => s.busy[row?.id ?? NEW_ENDPOINT]);
  const save = useProviderStore((s) => s.saveEndpoint);
  const find = useProviderStore((s) => s.findEndpointModels);
  const test = useProviderStore((s) => s.testEndpoint);
  const remove = useProviderStore((s) => s.remove);
  const [form, setForm] = React.useState<Form>(() => formOf(row));
  const [asking, setAsking] = React.useState<"finding" | "testing" | null>(null);
  const [found, setFound] = React.useState<EndpointModel[] | null>(null);
  const [message, setMessage] = React.useState<{ tone: "ok" | "error"; text: string } | null>(null);
  const [confirming, setConfirming] = React.useState(false);
  const id = React.useId();
  const set = (patch: Partial<Form>) => {
    setForm((current) => ({ ...current, ...patch }));
    setMessage(null);
  };
  const hasKey = row?.endpoint?.hasKey === true && !form.removeKey;
  const waiting = Boolean(busy) || asking !== null;

  /** Run `work` unless the form lacks something for `use`; then say what. */
  async function attempt(use: "find" | "test" | "save", work: () => Promise<void>) {
    const problem = problemWith(form, use);
    if (problem) return setMessage({ tone: "error", text: `${problem}.` });
    setMessage(null);
    if (use !== "save") setAsking(use === "find" ? "finding" : "testing");
    try {
      await work();
    } catch (error) {
      setMessage({ tone: "error", text: messageOf(error) });
    } finally {
      setAsking(null);
    }
  }

  const findModels = () => attempt("find", async () => setFound(await find(draftOf(form))));

  const runTest = () =>
    attempt("test", async () => {
      const result = await test(draftOf(form));
      setMessage(
        result.ok
          ? { tone: "ok", text: `${result.model} answered in ${formatDuration(result.ms)}.` }
          : { tone: "error", text: `${result.model} did not answer: ${result.error}` },
      );
    });

  const submit = (event: React.FormEvent) => {
    event.preventDefault();
    if (waiting) return;
    void attempt("save", async () => {
      const result = await save(draftOf(form));
      if (result.reload?.error) return setMessage({ tone: "error", text: `Saved, but the engine could not switch: ${result.reload.error}` });
      if (result.provider) setForm(formOf(result.provider));
      setFound(null);
      const count = result.provider?.modelCount ?? 0;
      setMessage({ tone: "ok", text: `Saved. ${count === 1 ? "Its model" : `Its ${count} models`} can be chosen in any chat.` });
      if (!row && result.provider) onSaved?.(result.provider.id);
    });
  };

  return (
    <form onSubmit={submit} className="flex flex-col gap-4">
      <Field label="Name" id={`${id}-name`} note={row ? <span className="font-mono">{row.id}</span> : undefined}>
        <Input id={`${id}-name`} value={form.name} onChange={(event) => set({ name: event.target.value })} placeholder="My server" autoComplete="off" autoFocus={!row} />
      </Field>
      <Field label="Address" id={`${id}-address`} note="Often ends in /v1">
        <Input
          id={`${id}-address`}
          value={form.baseUrl}
          onChange={(event) => set({ baseUrl: event.target.value })}
          placeholder="http://localhost:8000/v1"
          autoComplete="off"
          spellCheck={false}
          className="font-mono text-xs"
        />
      </Field>
      <div className="flex flex-col gap-1.5">
        <span id={`${id}-api`} className="text-[13px] font-medium">
          API
        </span>
        <div>
          <Segmented value={form.api} onValueChange={(api) => set({ api })} options={ENDPOINT_APIS} labelledBy={`${id}-api`} />
        </div>
        <p className="text-xs text-muted-foreground">{ENDPOINT_APIS.find((api) => api.value === form.api)?.hint}</p>
      </div>
      <Field label="API key" id={`${id}-key`} note="Optional">
        <div className="flex items-center gap-2">
          <Input
            id={`${id}-key`}
            type="password"
            value={form.apiKey}
            onChange={(event) => set({ apiKey: event.target.value, removeKey: false })}
            placeholder={hasKey ? "Saved — enter a new value to replace it" : form.removeKey ? "Removed when you save" : "Leave empty if it needs none"}
            autoComplete="off"
            className="flex-1 font-mono"
          />
          {hasKey && !form.apiKey && (
            <Button type="button" variant="ghost" size="sm" onClick={() => set({ removeKey: true })}>
              Remove key
            </Button>
          )}
        </div>
      </Field>
      <div className="flex flex-col gap-1.5">
        <span className="text-[13px] font-medium">Extra headers</span>
        <Headers headers={form.headers} onChange={(headers) => set({ headers })} />
      </div>

      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-3">
          <span className="text-[13px] font-medium">Models</span>
          <Button type="button" variant="outline" size="sm" disabled={waiting} onClick={() => void findModels()}>
            {asking === "finding" ? <LoaderCircleIcon className="animate-spin" /> : <SearchIcon />}
            Find models
          </Button>
        </div>
        {found && <FoundModels found={found} form={form} onAdd={(models) => setForm((current) => addModels(current, models))} onClose={() => setFound(null)} />}
        {form.models.length > 0 && (
          <ul className="divide-y rounded-lg shadow-hairline">
            {form.models.map((model) => (
              <ModelRow
                key={model.key}
                model={model}
                onChange={(patch) => set({ models: form.models.map((m) => (m.key === model.key ? { ...m, ...patch } : m)) })}
                onRemove={() => set({ models: form.models.filter((m) => m.key !== model.key) })}
              />
            ))}
          </ul>
        )}
        <Button type="button" variant="ghost" size="sm" className="-ml-2.5 self-start" onClick={() => set({ models: [...form.models, newModel()] })}>
          <PlusIcon />
          Add model
        </Button>
      </div>

      {message && (
        <p
          role={message.tone === "error" ? "alert" : "status"}
          className={cn("flex items-start gap-1.5 text-[13px] break-words", message.tone === "error" ? "text-destructive" : "text-muted-foreground")}
        >
          {message.tone === "ok" && <CheckIcon className="mt-0.5 size-3.5 shrink-0" />}
          <span className="min-w-0">{message.text}</span>
        </p>
      )}

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="-ml-2.5">
          {row ? (
            <Button type="button" variant="ghost" size="sm" disabled={waiting} onClick={() => setConfirming(true)}>
              {busy === "removing" ? <LoaderCircleIcon className="animate-spin" /> : <Trash2Icon />}
              Remove
            </Button>
          ) : (
            <Button type="button" variant="ghost" size="sm" onClick={onCancel}>
              Cancel
            </Button>
          )}
        </div>
        <div className="flex items-center gap-2">
          <Button type="button" variant="outline" size="sm" disabled={waiting} title="Sends one short message to the first model" onClick={() => void runTest()}>
            {asking === "testing" ? <LoaderCircleIcon className="animate-spin" /> : <ZapIcon />}
            Test
          </Button>
          <Button type="submit" size="sm" disabled={waiting || !isChanged(form, row)}>
            {busy === "saving" && <LoaderCircleIcon className="animate-spin" />}
            {row ? "Save" : "Add endpoint"}
          </Button>
        </div>
      </div>
      {row && (
        <ConfirmDialog
          open={confirming}
          onOpenChange={setConfirming}
          title={`Remove ${row.label}?`}
          description="Its address, key, headers and models are deleted from this computer. Chats that use one of its models need another."
          action="Remove"
          onConfirm={() => void remove(row.id).catch((error) => setMessage({ tone: "error", text: messageOf(error) }))}
        />
      )}
    </form>
  );
}

/** An entry a person wrote in `models.json`: Evo reads that file and never changes it. */
export function WrittenEndpoint({ row }: { row: ProviderRow }) {
  const models = row.endpoint?.models ?? [];
  return (
    <div className="flex flex-col gap-3">
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 rounded-lg px-3 py-2.5 text-[13px] shadow-hairline">
        <dt className="text-muted-foreground">Status</dt>
        <dd>{row.connected ? "Connected" : "Its key is missing"}</dd>
        <dt className="text-muted-foreground">Endpoint</dt>
        <dd className="truncate font-mono text-xs leading-5" title={row.baseUrl}>
          {row.baseUrl || "—"}
        </dd>
        <dt className="text-muted-foreground">API</dt>
        <dd className="font-mono text-xs leading-5">{row.api}</dd>
        <dt className="text-muted-foreground">Models</dt>
        <dd className="font-mono text-xs leading-5 break-words">{models.map((model) => model.id).join(", ") || "—"}</dd>
      </dl>
      <p className="text-[13px] text-muted-foreground">
        Written by hand in <code className="font-mono text-xs">~/.evo/agent/models.json</code>. Evo reads that file and never changes it, so edit this endpoint there.
      </p>
    </div>
  );
}

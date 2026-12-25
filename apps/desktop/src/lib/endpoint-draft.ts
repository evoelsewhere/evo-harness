// The form of an endpoint of the person's own (Settings → Providers): what
// is typed, what may be sent, and the draft the engine takes. No React here.
// Spec: docs/features/own-endpoints/spec.md.

import type { EndpointApi, EndpointDraft, EndpointModel, ProviderRow } from "@/engine/protocol";

export const ENDPOINT_APIS: { value: EndpointApi; label: string; hint: string }[] = [
  { value: "openai-completions", label: "Chat Completions", hint: "The OpenAI-compatible API most model servers and gateways have." },
  { value: "openai-responses", label: "Responses", hint: "OpenAI's newer API, on servers that have it." },
  { value: "anthropic-messages", label: "Messages", hint: "Anthropic's API, on servers that have it." },
];

/** What the engine assumes when a limit is left empty (`provider_catalog.rs`). */
export const ASSUMED = { contextWindow: 128_000, maxTokens: 8_192 };

export interface HeaderField {
  key: string;
  name: string;
  value: string;
  /** The engine holds a value: leaving `value` empty keeps it. */
  saved: boolean;
}

export interface ModelField {
  key: string;
  id: string;
  name?: string | null;
  contextWindow: string;
  maxTokens: string;
  vision: boolean;
  reasoning: boolean;
  /** Reasoning efforts the endpoint listed; kept, not edited. */
  efforts?: string[] | null;
}

export interface EndpointForm {
  /** The saved endpoint being changed. */
  id?: string;
  name: string;
  baseUrl: string;
  api: EndpointApi;
  /** A new key; empty keeps the saved one. */
  apiKey: string;
  removeKey: boolean;
  headers: HeaderField[];
  models: ModelField[];
}

let keys = 0;
const nextKey = () => `f${++keys}`;

export const newHeader = (): HeaderField => ({ key: nextKey(), name: "", value: "", saved: false });

export const newModel = (): ModelField => ({ key: nextKey(), id: "", contextWindow: "", maxTokens: "", vision: false, reasoning: false });

const modelField = (model: EndpointModel): ModelField => ({
  key: nextKey(),
  id: model.id,
  name: model.name,
  contextWindow: model.contextWindow ? String(model.contextWindow) : "",
  maxTokens: model.maxTokens ? String(model.maxTokens) : "",
  vision: model.vision === true,
  reasoning: model.reasoning === true,
  efforts: model.efforts,
});

/** The form for `row`, or an empty one. Secrets are never in it. */
export function formOf(row?: ProviderRow): EndpointForm {
  return {
    id: row?.id,
    name: row?.label ?? "",
    baseUrl: row?.baseUrl ?? "",
    api: ENDPOINT_APIS.find((api) => api.value === row?.api)?.value ?? "openai-completions",
    apiKey: "",
    removeKey: false,
    headers: (row?.endpoint?.headers ?? []).map((name) => ({ key: nextKey(), name, value: "", saved: true })),
    models: (row?.endpoint?.models ?? []).map(modelField),
  };
}

/** "128000", "128 000", "128k", "1m" → a number; empty → undefined; else null. */
export function parseLimit(text: string): number | undefined | null {
  const typed = text.replace(/[\s,_]/g, "").toLowerCase();
  if (!typed) return undefined;
  const match = /^(\d+(?:\.\d+)?)([km]?)$/.exec(typed);
  if (!match) return null;
  const value = Number(match[1]) * (match[2] === "k" ? 1_000 : match[2] === "m" ? 1_000_000 : 1);
  return Number.isInteger(value) && value > 0 ? value : null;
}

const blankHeader = (header: HeaderField) => !header.name.trim() && !header.value.trim();
const blankModel = (model: ModelField) => !model.id.trim();

/**
 * What stops the form from being used, in the order it is filled in. Finding
 * models and testing need less than saving. The engine checks everything
 * again: this only says early what is missing.
 */
export function problemWith(form: EndpointForm, use: "find" | "test" | "save"): string | undefined {
  if (use === "save" && !form.name.trim()) return "Give the endpoint a name";
  if (!/^https?:\/\/[^/]/i.test(form.baseUrl.trim())) return "Enter an address that starts with http:// or https://";
  for (const header of form.headers) {
    if (!blankHeader(header) && !header.name.trim()) return "Every header needs a name";
    if (header.name.trim() && !header.value.trim() && !header.saved) return `Enter a value for the header ${header.name.trim()}`;
  }
  if (use === "find") return undefined;
  const models = form.models.filter((model) => !blankModel(model));
  if (models.length === 0) return "Add at least one model";
  for (const model of models) {
    if (parseLimit(model.contextWindow) === null || parseLimit(model.maxTokens) === null)
      return `The limits of ${model.id.trim()} are numbers, such as 128000 or 128k`;
  }
  return undefined;
}

/** What the engine takes. An absent `apiKey` keeps the saved key. */
export function draftOf(form: EndpointForm): EndpointDraft {
  const key = form.apiKey.trim();
  return {
    ...(form.id ? { id: form.id } : {}),
    name: form.name.trim(),
    baseUrl: form.baseUrl.trim(),
    api: form.api,
    ...(key ? { apiKey: key } : form.removeKey ? { apiKey: "" } : {}),
    headers: form.headers
      .filter((header) => !blankHeader(header))
      .map((header) => ({ name: header.name.trim(), ...(header.value.trim() ? { value: header.value.trim() } : {}) })),
    models: form.models
      .filter((model) => !blankModel(model))
      .map((model) => ({
        id: model.id.trim(),
        ...(model.name ? { name: model.name } : {}),
        ...(parseLimit(model.contextWindow) ? { contextWindow: parseLimit(model.contextWindow)! } : {}),
        ...(parseLimit(model.maxTokens) ? { maxTokens: parseLimit(model.maxTokens)! } : {}),
        vision: model.vision,
        reasoning: model.reasoning,
        ...(model.reasoning && model.efforts?.length ? { efforts: model.efforts } : {}),
      })),
  };
}

const same = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();

export const hasModel = (form: EndpointForm, id: string) => form.models.some((model) => same(model.id, id));

/** `found` added to the list; a model that is there keeps what was typed. */
export function addModels(form: EndpointForm, found: EndpointModel[]): EndpointForm {
  const fresh = found.filter((model) => !hasModel(form, model.id)).map(modelField);
  return { ...form, models: [...form.models.filter((model) => !blankModel(model)), ...fresh] };
}

/** Whether saving would change anything. */
export function isChanged(form: EndpointForm, row?: ProviderRow): boolean {
  if (!row) return true;
  if (form.apiKey.trim() || form.removeKey || form.headers.some((header) => header.value.trim())) return true;
  return JSON.stringify(draftOf(form)) !== JSON.stringify(draftOf(formOf(row)));
}

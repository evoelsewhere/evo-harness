// Model providers: the catalog the engine knows, which ones are connected,
// and the actions that connect, sign in, refresh and disconnect them.
//
// The engine owns every credential. This store only ever sends a secret once,
// on save; rows coming back say whether one is saved, never what it is.
// Changes take effect immediately: the engine hot-swaps its provider runtimes,
// so the chat keeps its session and the model list refreshes.

import { create } from "zustand";
import type { EndpointDraft, EndpointModel, EndpointTest, LoginState, ModelsDevStatus, ProviderMutation, ProviderRow, ProvidersList, ProviderUsage } from "@/engine/protocol";
import { notify } from "@/features/notifications/notify";
import { useEngineStore } from "@/stores/engine-store";

/** Field values from a provider form; `""` clears a field. */
export type ProviderValues = Record<string, string>;

interface ProviderStore {
  providers: ProviderRow[];
  recommended: string[];
  connected: number;
  modelsDev?: ModelsDevStatus;
  loading: boolean;
  error?: string;
  /** Provider ids with a save, refresh, sign-in or removal in flight. */
  busy: Record<string, "saving" | "refreshing" | "removing" | "signing-in" | undefined>;

  load(): Promise<void>;
  save(id: string, values: ProviderValues): Promise<ProviderMutation>;
  refreshModels(id: string): Promise<ProviderMutation>;
  remove(id: string): Promise<ProviderMutation>;
  /** Add or change an endpoint of the person's own. */
  saveEndpoint(draft: EndpointDraft): Promise<ProviderMutation>;
  /** The models an endpoint says it has; nothing is saved. */
  findEndpointModels(draft: EndpointDraft): Promise<EndpointModel[]>;
  /** One short message to `model`, or to the first of the draft; nothing is saved. */
  testEndpoint(draft: EndpointDraft, model?: string): Promise<EndpointTest>;
  /** Start a sign-in; the engine reports the outcome with `providers_changed`. */
  login(id: string): Promise<LoginState>;
  /** Plan usage and quota of a subscription provider. */
  usage(id: string): Promise<ProviderUsage>;
  /**
   * The same, kept for a minute and `undefined` for a provider without plan
   * usage: what the model picker shows each time it opens.
   */
  cachedUsage(id: string): Promise<ProviderUsage | undefined>;
  cancelLogin(id: string): Promise<void>;
  refreshCatalog(): Promise<void>;
}

const engine = () => useEngineStore.getState();

/** Stands for the endpoint being added where a provider id is needed. */
export const NEW_ENDPOINT = "new endpoint";

/** Plan usage the model picker shows, per provider, for a minute. */
const USAGE_TTL_MS = 60_000;
const usageCache = new Map<string, { at: number; usage: ProviderUsage | undefined }>();

export const useProviderStore = create<ProviderStore>((set, get) => {
  const replaceRow = (row: ProviderRow | null | undefined) => {
    if (!row) return;
    set((store) => {
      const known = store.providers.some((p) => p.id === row.id);
      const providers = known ? store.providers.map((p) => (p.id === row.id ? row : p)) : [...store.providers, row];
      return { providers, connected: providers.filter((p) => p.connected).length };
    });
  };

  /** Replace one row and recount, then let the chat pick up new models. */
  const applyMutation = (result: ProviderMutation) => {
    replaceRow(result.provider);
    if (result.reload?.modelChanged && !result.reload.unconfigured && result.reload.modelId) {
      notify({
        source: "engine",
        level: "success",
        title: "Model switched",
        body: `Now using ${result.reload.provider}/${result.reload.modelId}.`,
        key: "providers:model",
      });
    }
    void engine().refreshState();
    return result;
  };

  const run = async (
    id: string,
    kind: "saving" | "refreshing" | "removing",
    command: () => Promise<ProviderMutation>,
  ) => {
    set((store) => ({ busy: { ...store.busy, [id]: kind } }));
    try {
      return applyMutation(await command());
    } finally {
      set((store) => ({ busy: { ...store.busy, [id]: undefined } }));
    }
  };

  // Sign-ins finish in the background; the engine announces them.
  if (typeof window !== "undefined") {
    window.addEventListener("evo:providers-changed", (event) => {
      const detail = (event as CustomEvent).detail as { provider?: string; reason?: string } | undefined;
      if (detail?.provider) set((store) => ({ busy: { ...store.busy, [detail.provider!]: undefined } }));
      void get().load();
      if (detail?.reason === "login" && detail.provider) {
        const label = get().providers.find((p) => p.id === detail.provider)?.label ?? detail.provider;
        notify({ source: "engine", level: "success", title: "Signed in", body: `${label} is connected.`, key: `providers:${detail.provider}` });
      }
    });
  }

  return {
    providers: [],
    recommended: [],
    connected: 0,
    loading: false,
    busy: {},

    async load() {
      set({ loading: get().providers.length === 0, error: undefined });
      try {
        const list = await engine().request<ProvidersList>("get_providers");
        set({
          providers: list.providers,
          recommended: list.recommended,
          connected: list.connected,
          modelsDev: list.modelsDev,
          loading: false,
        });
      } catch (error) {
        set({ loading: false, error: error instanceof Error ? error.message : String(error) });
      }
    },

    save(id, values) {
      return run(id, "saving", () => engine().request<ProviderMutation>("set_provider", { provider: id, values }));
    },

    refreshModels(id) {
      return run(id, "refreshing", () => engine().request<ProviderMutation>("refresh_provider_models", { provider: id }));
    },

    async remove(id) {
      const result = await run(id, "removing", () => engine().request<ProviderMutation>("remove_provider", { provider: id }));
      // An endpoint of the person's own has no row left to show.
      if (!result.provider)
        set((store) => {
          const providers = store.providers.filter((p) => p.id !== id);
          return { providers, connected: providers.filter((p) => p.connected).length };
        });
      return result;
    },

    saveEndpoint(draft) {
      return run(draft.id ?? NEW_ENDPOINT, "saving", () => engine().request<ProviderMutation>("save_endpoint", { endpoint: draft }));
    },

    async findEndpointModels(draft) {
      return (await engine().request<{ models: EndpointModel[] }>("find_endpoint_models", { endpoint: draft })).models;
    },

    testEndpoint(draft, model) {
      return engine().request<EndpointTest>("test_endpoint", { endpoint: draft, ...(model ? { model } : {}) });
    },

    async login(id) {
      set((store) => ({ busy: { ...store.busy, [id]: "signing-in" } }));
      try {
        const result = await engine().request<{ provider: string; login: LoginState }>("provider_login", { provider: id });
        set((store) => ({
          providers: store.providers.map((p) => (p.id === id ? { ...p, loginState: result.login } : p)),
        }));
        return result.login;
      } catch (error) {
        set((store) => ({ busy: { ...store.busy, [id]: undefined } }));
        throw error;
      }
    },

    usage(id) {
      return engine().request<ProviderUsage>("get_provider_usage", { provider: id });
    },

    async cachedUsage(id) {
      const hit = usageCache.get(id);
      if (hit && Date.now() - hit.at < USAGE_TTL_MS) return hit.usage;
      const usage = await get()
        .usage(id)
        .catch(() => undefined);
      usageCache.set(id, { at: Date.now(), usage });
      return usage;
    },

    async cancelLogin(id) {
      await engine().request("provider_login_cancel", { provider: id }).catch(() => undefined);
      set((store) => ({
        busy: { ...store.busy, [id]: undefined },
        providers: store.providers.map((p) => (p.id === id ? { ...p, loginState: null } : p)),
      }));
    },

    async refreshCatalog() {
      await engine().request("refresh_models_catalog");
      await get().load();
    },
  };
});

/** Rows in the order the page shows them within a section. */
export function byRank(a: ProviderRow, b: ProviderRow): number {
  return a.rank - b.rank || a.label.localeCompare(b.label);
}

export function matchesProvider(row: ProviderRow, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return [row.label, row.id, row.description, row.api, row.source === "own" || row.source === "models.json" ? "custom own endpoint" : ""].some((text) => text.toLowerCase().includes(q));
}

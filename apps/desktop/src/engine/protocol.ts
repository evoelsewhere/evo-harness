// Types for the evo engine's JSONL RPC protocol (see crates/evo-protocol).
// Only the fields the UI reads are typed; everything else stays open.

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

/** Any line the engine writes to stdout. */
export interface EngineMessage {
  type: string;
  [key: string]: any;
}

/**
 * What a run used, on its `agent_settled` line (absent on a compaction run,
 * and from an engine whose `ready` lacks `turnTotals`). The shell records it
 * in the chat's row (docs/features/shell-hosted-engines/spec.md, FR-6;
 * plan 3.3; crates/evo-engine/src/modes.rs).
 */
export interface TurnTotals {
  provider?: string;
  model?: string;
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  /** The run's own responses. */
  costUsd: number;
  /** Subagents and plugin children settled since the last turn. */
  childCostUsd: number;
  childTokens: number;
  /** The start of the final text; absent for an incognito chat. */
  preview?: string;
}

export interface ResponseMessage extends EngineMessage {
  type: "response";
  id?: string;
  command: string;
  success: boolean;
  data?: any;
  error?: string;
}

export interface ContentPart {
  type: string;
  text?: string;
  thinking?: string;
  [key: string]: any;
}

export interface AgentMessage {
  role: "user" | "assistant" | "toolResult" | string;
  content: ContentPart[] | string;
  stopReason?: string;
  errorMessage?: string;
  model?: string;
  provider?: string;
  usage?: { input: number; output: number; totalTokens: number };
}

export interface ModelDescriptor {
  id: string;
  name: string;
  api: string;
  provider: string;
  reasoning: boolean;
  contextWindow: number;
  maxTokens: number;
  /** USD per million tokens, from models.dev (absent from older engines). */
  cost?: ModelCost;
  /** Whether models.dev (or the user) gave a price, including a free one. */
  costConfigured?: boolean;
  /** Speed modes models.dev lists for the model (absent from older engines). */
  modes?: ModelMode[];
  /** The mode applied; absent or null = Standard. */
  mode?: string | null;
}

/** A speed mode (docs/features/model-speed-modes): its name and whether models.dev prices it. */
export interface ModelMode {
  name: string;
  priced: boolean;
}

export interface ModelCostRates {
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
}

export interface ModelCost extends ModelCostRates {
  /** Higher rates once a request's input passes `inputTokensAbove`. */
  tiers?: (ModelCostRates & { inputTokensAbove: number })[];
}

export interface EngineState {
  modelId?: string;
  model?: string;
  provider?: string;
  /** The chat's speed mode; absent or null = Standard (model-speed-modes FR-2). */
  mode?: string | null;
  thinkingLevel?: string;
  activeTools?: string[];
  context?: { tokens: number; window: number; percent: number };
  /** The approval mode and this chat's grants (absent from older engines). */
  approval?: ApprovalState;
}

// ── Approvals (docs/features/approval-modes/spec.md) ────────────────────────

/** Which tool calls wait for the person: edits and commands, commands only, or none. */
export type ApprovalMode = "ask" | "auto-edits" | "auto";

/** A kind of call the person allowed for the rest of the chat. */
export type ApprovalGrant = "edit" | "command";

/** `get_state`'s `approval` field and the answer of `get_approval_state`. */
export interface ApprovalState {
  mode: ApprovalMode;
  grants: ApprovalGrant[];
}

/**
 * The extra field of an approval prompt (`ui_dialog_request`, `ui.kind`
 * `"confirm"`): what is asked, which tool, the subagent that asks, and
 * whether the call comes from a `run_code` program
 * (docs/features/code-mode/spec.md, FR-11).
 */
export interface ApprovalPrompt {
  kind: "command" | "edit";
  tool: string;
  agent?: string;
  origin?: "code";
}

// ── Providers (`get_providers`, `set_provider`, `remove_provider`, `refresh_provider_models`, `save_endpoint`) ──

export type ProviderKind = "api_key" | "oauth" | "local" | "cloud";

/** One credential field. Secret values never leave the engine. */
export interface ProviderField {
  /** `apiKey`, `baseUrl`, or a provider-specific field (`region`, `accessKeyId`, `deployments`…). */
  name: string;
  label: string;
  secret: boolean;
  required: boolean;
  /** Environment variable the engine also reads for this field. */
  env?: string | null;
  /** A key is saved (its value is not sent). */
  hasValue?: boolean;
  /** No key is saved, but this environment variable supplies one. */
  fromEnv?: string | null;
  /** Saved non-secret value (the base-URL override). */
  value?: string | null;
  placeholder?: string;
}

export interface ProviderRow {
  id: string;
  label: string;
  description: string;
  kind: ProviderKind;
  api: string;
  /**
   * `curated` (hand-maintained), `catalog` (models.dev long tail), `own` (an
   * endpoint the person added here) or `models.json` (one written by hand in
   * that file, shown and never changed).
   */
  source: "curated" | "catalog" | "own" | "models.json" | string;
  supported: boolean;
  unsupportedReason?: string | null;
  recommended: boolean;
  rank: number;
  docsUrl: string;
  modelsDocUrl: string;
  baseUrl: string;
  connected: boolean;
  status?: "missing" | "ready" | "expired" | "anonymous" | null;
  credentialSource?: string | null;
  modelCount: number;
  /** `decision` models answer set questions with a probability and cannot chat: no picker lists them. */
  modelKind?: "chat" | "decision";
  /** The models of a `decision` provider, as it reported them. */
  decisionModels?: { id: string; name?: string | null }[] | null;
  discoveredAt?: number | null;
  discoveryError?: string | null;
  /** Sign-in flow (`codex`, `copilot`) instead of a key. */
  login?: string | null;
  loginState?: LoginState | null;
  /** Signed-in account (email or GitHub login). */
  account?: string | null;
  /** A sign-in that creates an API key (`xiaomi`), offered beside the key field. */
  keyLogin?: string | null;
  /** The provider reports plan usage (`get_provider_usage`). */
  usage?: boolean;
  fields: ProviderField[];
  /** Set for `own` and `models.json` rows. Header names only: values never come back. */
  endpoint?: { hasKey?: boolean; headers?: string[]; models: EndpointModel[] };
}

export type EndpointApi = "openai-completions" | "openai-responses" | "anthropic-messages";

/** One model of an endpoint, with what is known about it. */
export interface EndpointModel {
  id: string;
  name?: string | null;
  contextWindow?: number | null;
  maxTokens?: number | null;
  /** Takes pictures. */
  vision?: boolean | null;
  reasoning?: boolean | null;
  efforts?: string[] | null;
}

/**
 * What `save_endpoint`, `find_endpoint_models` and `test_endpoint` take
 * (docs/features/own-endpoints/plan.md, 3.3). An absent `apiKey` keeps the
 * saved key and an empty one removes it; a header without a `value` keeps its
 * saved value and one that is not listed is removed.
 */
export interface EndpointDraft {
  id?: string;
  name: string;
  baseUrl: string;
  api: EndpointApi;
  apiKey?: string;
  headers: { name: string; value?: string }[];
  models: EndpointModel[];
}

export type EndpointTest = { ok: true; model: string; ms: number } | { ok: false; model: string; error: string };

/** One limit of a subscription plan. */
export interface UsageLimit {
  id: string;
  name: string;
  /** 0–100. */
  usedPercent?: number | null;
  windowMinutes?: number | null;
  /** Unix seconds. */
  resetsAt?: number | null;
  used?: number | null;
  total?: number | null;
  unlimited: boolean;
  reached: boolean;
}

/** `get_provider_usage`. */
export interface ProviderUsage {
  provider: string;
  plan?: string | null;
  limits: UsageLimit[];
}

export interface LoginState {
  status: "pending" | "success" | "error";
  /** Page to open: the sign-in page, or GitHub's device page. */
  url?: string;
  /** Code to enter on GitHub's device page. */
  userCode?: string;
  error?: string;
  account?: string;
}

/** Where the model database in use came from. */
export interface ModelsDevStatus {
  source: "models.dev" | "bundled";
  fetchedAt?: number | null;
  checkedAt?: number | null;
  modelCount: number;
}

export interface ProvidersList {
  providers: ProviderRow[];
  recommended: string[];
  connected: number;
  modelsDev?: ModelsDevStatus;
}

export interface ProviderMutation {
  provider: ProviderRow | null;
  discovery?: { ok: boolean; modelCount?: number; skipped?: boolean; error?: string };
  reload?: {
    provider?: string;
    modelId?: string;
    modelChanged?: boolean;
    unconfigured?: boolean;
    modelCount?: number;
    error?: string;
    requiresRestart?: boolean;
  };
}

/** Provider id of the engine's placeholder when no provider is connected. */
export const UNCONFIGURED_PROVIDER = "unconfigured";

// ── Context window (`get_context_breakdown`) ────────────────────────────────

export interface ContextCategory {
  id: "messages" | "system_tools" | "plugin_tools" | "system_prompt" | "context_files" | "skills" | "autocompact_buffer" | "free" | string;
  label: string;
  tokens: number;
  percent: number;
}

export interface ContextBreakdown {
  window: number;
  total: number;
  percent: number;
  /** A character estimate until the provider reports a prompt size. */
  estimated: boolean;
  compactionEnabled: boolean;
  /** The share of the window at which a chat compacts; null with the older "window minus reserve" rule. */
  triggerPercent?: number | null;
  /** The context size (tokens) at which a chat compacts. */
  threshold?: number;
  untilCompact: number | null;
  categories: ContextCategory[];
  tools: { name: string; tokens: number; source: "builtin" | "plugin" }[];
  skills: { name: string; tokens: number }[];
  contextFiles: { path: string; tokens: number }[];
}

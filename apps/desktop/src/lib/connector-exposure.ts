// How code mode reaches a connector's tools (docs/features/code-mode/spec.md,
// FR-23): saved as one app setting, `connectors.exposure`, a map of
// `"<connector key>"` and `"<connector key>/<tool>"` to an exposure. A tool's
// own entry wins over its connector's; the default is "code". The shell reads
// it when it gives a chat its connector tools (src-tauri/src/agent_tools/mcp.rs).

export type Exposure = "direct" | "code" | "deferred" | "hidden";

export const EXPOSURE_KEY = "connectors.exposure";

export const exposures: { id: Exposure; label: string; hint: string }[] = [
  { id: "code", label: "From code", hint: "Programs call it; the agent is not told about it directly." },
  { id: "direct", label: "Direct", hint: "The agent has it as a tool, and programs can call it too." },
  { id: "deferred", label: "On search", hint: "The agent loads it with tool_search when it needs it." },
  { id: "hidden", label: "Hidden", hint: "Neither the agent nor programs can reach it." },
];

export type ExposureMap = Record<string, Exposure>;

const known = (value: unknown): value is Exposure => exposures.some((e) => e.id === value);

/** The saved map, keeping only known values. */
export function exposureMap(value: unknown): ExposureMap {
  const out: ExposureMap = {};
  if (value && typeof value === "object" && !Array.isArray(value)) {
    for (const [key, exposure] of Object.entries(value)) if (known(exposure)) out[key] = exposure;
  }
  return out;
}

/** A connector's exposure, or one of its tools'. */
export function exposureOf(map: ExposureMap, connector: string, tool?: string): Exposure {
  return (tool !== undefined ? map[`${connector}/${tool}`] : undefined) ?? map[connector] ?? "code";
}

/** Whether `tool` has its own entry. */
export function hasOwnExposure(map: ExposureMap, connector: string, tool: string): boolean {
  return `${connector}/${tool}` in map;
}

/** The map with `key` set to `exposure`, or without it for `null`. */
export function withExposure(map: ExposureMap, key: string, exposure: Exposure | null): ExposureMap {
  const next = { ...map };
  if (exposure === null) delete next[key];
  else next[key] = exposure;
  return next;
}

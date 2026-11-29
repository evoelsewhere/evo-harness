import * as React from "react";
import {
  BracesIcon,
  ChevronRightIcon,
  CircleAlertIcon,
  DownloadIcon,
  FolderOpenIcon,
  RotateCcwIcon,
  SparklesIcon,
  Trash2Icon,
} from "lucide-react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { Switch } from "@/components/ui/switch";
import { baseName } from "@/lib/format";
import { cn } from "@/lib/utils";
import { useEngineStore } from "@/stores/engine-store";
import { StatusDot, type StatusTone } from "./customize-parts";

// Customize → Code intelligence: the language servers that check the files
// the agent changes (their errors come with each edit) and, when switched on,
// answer the agent's `lsp` tool (definitions, references, hover, symbols).
// Two switches on top; then the project's languages as one list with a
// status dot per server and a tally above it, then every other language. A
// row only offers what a server that is not set up needs (Install, Retry);
// Reinstall, Show in folder and Uninstall sit in its expanded details. Every
// server shows where it comes from (installed by evo, on PATH, the Rust
// toolchain, or an editor extension) and can be switched off. RPC
// `list_language_servers`, `set_code_intelligence_options`,
// `install_language_server`, … (crates/evo-engine/src/tools/lsp.rs;
// docs/features/code-intelligence/spec.md FR-12, FR-20).

interface ServerInfo {
  id: string;
  name: string;
  language: string;
  extensions: string[];
  install: { kind: string; packages?: string[]; module?: string; component?: string; tool?: string; gem?: string; repo?: string; hint?: string };
  requires: string[];
  missing: string[];
  installed: { path: string; source: "managed" | "path" | "toolchain" | "editor" } | null;
  enabled: boolean;
  installing: boolean;
  log: string[];
  error: string | null;
  /** Why the installed server will not work as it is and what fixes it (Reinstall, a missing program); missing from older engines. */
  problem?: string | null;
}

interface Detected {
  server: string;
  files: number;
  markers: string[];
}

export interface LanguagesState {
  /** Missing from engines older than the edit check. */
  options?: { editDiagnostics: boolean; lspTool: boolean };
  servers: ServerInfo[];
  detected: Detected[];
  running: { server: string; root: string; indexing: boolean; alive: boolean }[];
  lspDir: string;
  folder: string;
}

const SOURCE: Record<string, string> = {
  managed: "Installed by Evo",
  path: "On PATH",
  toolchain: "Rust toolchain",
  editor: "From your editor",
};

const PROGRAM: Record<string, string> = { node: "Node.js", npm: "npm", go: "Go", dotnet: ".NET SDK", gem: "Ruby", rustup: "rustup", java: "Java" };

function howItInstalls(install: ServerInfo["install"]): string {
  switch (install.kind) {
    case "npm":
      return `npm install ${install.packages?.join(" ")}`;
    case "go":
      return `go install ${install.module}@latest`;
    case "rustup":
      return `rustup component add ${install.component}`;
    case "dotnet":
      return `dotnet tool install ${install.tool}`;
    case "gem":
      return `gem install ${install.gem}`;
    case "githubRelease":
      return `Latest release of ${install.repo} from GitHub`;
    default:
      return install.hint ?? "Comes with its toolchain";
  }
}

function useLanguages() {
  const ready = useEngineStore((s) => (s.activeId ? s.runtimes[s.activeId]?.status === "ready" : false));
  const chat = useEngineStore((s) => s.activeId);
  const [state, setState] = React.useState<LanguagesState | null>(null);
  const [error, setError] = React.useState<string | null>(null);
  const request = React.useCallback(async (command: string, args?: Record<string, unknown>) => {
    try {
      setState(await useEngineStore.getState().request<LanguagesState>(command, args));
      setError(null);
    } catch (e) {
      setError(String(e).replace(/^Error:\s*/, ""));
    }
  }, []);
  React.useEffect(() => {
    if (ready) void request("list_language_servers");
  }, [ready, chat, request]);
  // Follow installs while they run.
  const installing = state?.servers.some((s) => s.installing);
  React.useEffect(() => {
    if (!installing) return;
    const timer = setInterval(() => void request("list_language_servers"), 1500);
    return () => clearInterval(timer);
  }, [installing, request]);
  // A switch flips at once; the list that comes back confirms it.
  const setOption = React.useCallback(
    (key: "editDiagnostics" | "lspTool", on: boolean) => {
      setState((s) => (s?.options ? { ...s, options: { ...s.options, [key]: on } } : s));
      void request("set_code_intelligence_options", { [key]: on });
    },
    [request],
  );
  return { state, error, ready, request, setOption };
}

/** Where a server stands, as a dot and a word. */
function statusOf(server: ServerInfo, running: boolean): { tone: StatusTone; label: string } {
  if (server.installing) return { tone: "info", label: "Installing" };
  if (server.installed) {
    if (server.problem) return { tone: "warn", label: "Needs attention" };
    if (!server.enabled) return { tone: "off", label: "Off" };
    return running ? { tone: "ok", label: "Running" } : { tone: "ok", label: "Ready" };
  }
  if (server.error) return { tone: "error", label: "Install failed" };
  return { tone: "off", label: "Not installed" };
}

/** Evo can install (or reinstall) it here: not a system server, not someone else's install, nothing missing. */
const installable = (server: ServerInfo) =>
  server.install.kind !== "system" && (!server.installed || server.installed.source === "managed") && !server.missing.length;

const programs = (names: string[]) => names.map((m) => PROGRAM[m] ?? m).join(" and ");

/** The row's own action: only what a server that is not set up needs. */
function RowAction({ server, onInstall }: { server: ServerInfo; onInstall(): void }) {
  if (server.installing) return <Spinner className="size-4 text-muted-foreground" />;
  if (server.installed) return null;
  if (server.install.kind === "system") return <span className="text-xs text-muted-foreground">Comes with its toolchain</span>;
  if (server.missing.length) return <span className="text-xs text-muted-foreground">Needs {programs(server.missing)}</span>;
  return (
    <Button size="sm" variant="outline" className="gap-1.5" onClick={onInstall}>
      {server.error ? <RotateCcwIcon className="size-3.5" /> : <DownloadIcon className="size-3.5" />}
      {server.error ? "Retry" : "Install"}
    </Button>
  );
}

function Problem({ text, tone, clamp }: { text: string; tone: "warn" | "error"; clamp?: boolean }) {
  return (
    <p className="flex items-start gap-1.5 text-xs">
      <CircleAlertIcon className={cn("mt-px size-3.5 shrink-0", tone === "warn" ? "text-status-warn" : "text-status-error")} />
      <span className={cn("min-w-0 whitespace-pre-wrap text-foreground/80 [overflow-wrap:anywhere]", clamp && "line-clamp-2")}>{text}</span>
    </p>
  );
}

function ServerRow({
  server,
  detected,
  running,
  request,
}: {
  server: ServerInfo;
  detected?: Detected;
  running: boolean;
  request(command: string, args?: Record<string, unknown>): Promise<void>;
}) {
  const [open, setOpen] = React.useState(false);
  const status = statusOf(server, running);
  const install = () => void request("install_language_server", { server: server.id });
  const ext = server.extensions[0];
  const source = server.installed ? SOURCE[server.installed.source] : null;
  const issue = server.problem && !server.installing ? server.problem : server.error && !server.installing ? server.error : null;
  return (
    <div className={cn("transition-colors", open && "bg-muted/30 dark:bg-accent/15")}>
      <div className="flex items-center gap-3 py-2.5 pr-3 pl-2">
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="flex min-w-0 flex-1 items-center gap-2.5 rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-brand/40"
        >
          <ChevronRightIcon className={cn("size-3.5 shrink-0 text-muted-foreground transition-transform", open && "rotate-90")} />
          <span
            className={cn(
              "flex h-7 w-9 shrink-0 items-center justify-center rounded-md font-mono text-[10px] shadow-border",
              server.installed && server.enabled ? "bg-background text-foreground" : "bg-muted/60 text-muted-foreground dark:bg-accent/40",
            )}
          >
            {ext ? ext.slice(0, 4) : <BracesIcon className="size-3.5" />}
          </span>
          <span className="flex min-w-0 flex-col">
            <span className="flex min-w-0 items-center gap-2">
              <StatusDot tone={status.tone} className="@xl:hidden" />
              <span className={cn("truncate text-[13px] font-medium", server.installed && !server.enabled && "text-muted-foreground")}>
                {server.language}
              </span>
              {detected && (
                <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                  {detected.files} {detected.files === 1 ? "file" : "files"}
                </span>
              )}
            </span>
            <span className="truncate text-xs text-muted-foreground">
              {server.name}
              {source ? ` · ${source}` : ""}
            </span>
          </span>
        </button>
        <span className="hidden w-32 shrink-0 items-center gap-1.5 text-xs text-muted-foreground @xl:flex">
          <StatusDot tone={status.tone} />
          {status.label}
        </span>
        {/* A fixed-width slot, so the status column lines up whether a row has a switch or a button. */}
        <span className="flex min-w-24 shrink-0 items-center justify-end">
          <RowAction server={server} onInstall={install} />
          {server.installed && (
            <Switch
              aria-label={`Use ${server.name}`}
              checked={server.enabled}
              onCheckedChange={(on) => void request("set_language_server_enabled", { server: server.id, enabled: on })}
            />
          )}
        </span>
      </div>
      {issue && !open && (
        <div className="-mt-1 pr-3 pb-2.5 pl-[4.75rem]">
          <Problem text={issue} tone={server.problem ? "warn" : "error"} clamp />
        </div>
      )}
      {server.installing && server.log.length > 0 && !open && (
        <p className="-mt-1 truncate pr-3 pb-2.5 pl-[4.75rem] font-mono text-[11px] text-muted-foreground">{server.log.at(-1)}</p>
      )}
      {open && (
        <div className="flex flex-col gap-3 pr-4 pb-4 pl-[4.75rem] text-xs">
          <dl className="grid grid-cols-[5rem_1fr] gap-x-4 gap-y-1.5">
            <dt className="text-muted-foreground">Status</dt>
            <dd className="flex items-center gap-1.5">
              <StatusDot tone={status.tone} />
              {status.label}
            </dd>
            <dt className="text-muted-foreground">Files</dt>
            <dd className="font-mono">{server.extensions.map((e) => `.${e}`).join("  ")}</dd>
            {detected && (
              <>
                <dt className="text-muted-foreground">Project</dt>
                <dd>
                  {detected.files} {detected.files === 1 ? "file" : "files"}
                  {detected.markers.length ? ` · ${detected.markers.join(", ")}` : ""}
                </dd>
              </>
            )}
            <dt className="text-muted-foreground">Install</dt>
            <dd className="font-mono [overflow-wrap:anywhere]">{howItInstalls(server.install)}</dd>
            {server.requires.length > 0 && (
              <>
                <dt className="text-muted-foreground">Needs</dt>
                <dd className="flex flex-wrap gap-x-3 gap-y-1">
                  {server.requires.map((r) => (
                    <span key={r} className="flex items-center gap-1.5">
                      <StatusDot tone={server.missing.includes(r) ? "error" : "ok"} />
                      {PROGRAM[r] ?? r}
                      {server.missing.includes(r) && <span className="text-muted-foreground">missing</span>}
                    </span>
                  ))}
                </dd>
              </>
            )}
            {server.installed && (
              <>
                <dt className="text-muted-foreground">Path</dt>
                <dd className="truncate font-mono" title={server.installed.path}>
                  {server.installed.path}
                </dd>
              </>
            )}
          </dl>
          {issue && <Problem text={issue} tone={server.problem ? "warn" : "error"} />}
          {server.log.length > 0 && (
            <pre className="scrollbar-slim max-h-40 overflow-auto rounded-md bg-muted px-2.5 py-2 font-mono text-[11px] leading-4 whitespace-pre-wrap [overflow-wrap:anywhere] dark:bg-accent/40">
              {server.log.join("\n")}
            </pre>
          )}
          {!server.installing && (server.installed || (installable(server) && server.error)) && (
            <div className="flex flex-wrap items-center gap-1">
              {server.installed && installable(server) && (
                <Button size="sm" variant="outline" className="gap-1.5" onClick={install}>
                  <RotateCcwIcon className="size-3.5" /> Reinstall
                </Button>
              )}
              {server.installed && (
                <Button
                  size="sm"
                  variant="ghost"
                  className="gap-1.5 text-muted-foreground"
                  onClick={() => void revealItemInDir(server.installed!.path).catch(() => undefined)}
                >
                  <FolderOpenIcon className="size-3.5" /> Show in folder
                </Button>
              )}
              {server.installed?.source === "managed" && (
                <Button
                  size="sm"
                  variant="ghost"
                  className="gap-1.5 text-muted-foreground hover:text-destructive"
                  onClick={() => void request("uninstall_language_server", { server: server.id })}
                >
                  <Trash2Icon className="size-3.5" /> Uninstall
                </Button>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function OptionRow({
  title,
  description,
  checked,
  onChange,
}: {
  title: string;
  description: string;
  checked: boolean;
  onChange(on: boolean): void;
}) {
  return (
    <label className="flex cursor-default items-center gap-4 px-4 py-3">
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="text-[13px] font-medium">{title}</span>
        <span className="text-xs text-muted-foreground">{description}</span>
      </span>
      <Switch aria-label={title} checked={checked} onCheckedChange={onChange} />
    </label>
  );
}

/** One group of servers: a heading with a summary, then the rows in one framed list. */
function ServerGroup({
  title,
  summary,
  action,
  children,
}: {
  title: React.ReactNode;
  summary?: React.ReactNode;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="flex flex-col gap-2.5">
      <div className="flex min-h-8 items-end gap-3">
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <h3 className="truncate text-[13px] font-medium">{title}</h3>
          {summary && <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">{summary}</p>}
        </div>
        {action}
      </div>
      <div className="flex flex-col divide-y divide-border/60 overflow-hidden rounded-xl shadow-border">{children}</div>
    </section>
  );
}

function Tally({ tone, count, label }: { tone: StatusTone; count: number; label: string }) {
  if (!count) return null;
  return (
    <span className="flex items-center gap-1.5">
      <StatusDot tone={tone} />
      <span className="tabular-nums">{count}</span> {label}
    </span>
  );
}

export function LanguagesSection({ query }: { query: string }) {
  const { state, error, ready, request, setOption } = useLanguages();
  if (!state) {
    return (
      <div className="flex flex-1 items-center justify-center p-6 text-center text-[13px] text-muted-foreground">
        {error ? `Could not read language servers: ${error}` : ready ? <Spinner className="size-4" /> : "Open a chat to set up code intelligence."}
      </div>
    );
  }
  const q = query.trim().toLowerCase();
  const matches = (s: ServerInfo) =>
    !q || `${s.language} ${s.name} ${s.extensions.join(" ")}`.toLowerCase().includes(q);
  const detectedOf = (id: string) => state.detected.find((d) => d.server === id);
  const runningOf = (id: string) => state.running.some((r) => r.server === id && r.alive);
  const project = state.detected
    .map((d) => state.servers.find((s) => s.id === d.server))
    .filter((s): s is ServerInfo => Boolean(s) && matches(s!));
  const rest = state.servers.filter((s) => !detectedOf(s.id) && matches(s));
  const missing = project.filter((s) => !s.installed && !s.installing && !s.error && installable(s));
  const labels = project.map((s) => statusOf(s, runningOf(s.id)).label);
  const count = (...of: string[]) => labels.filter((l) => of.includes(l)).length;
  const installedElsewhere = rest.filter((s) => s.installed).length;
  const footnote = (
    <>
      Evo installs servers into <span className="font-mono [overflow-wrap:anywhere]">{state.lspDir}</span>. Servers already on
      your PATH, in the Rust toolchain or bundled with VS Code-style editors are used as they are.
    </>
  );

  // Left-anchored and full width: on a wide window the intro and the switches
  // sit in a sticky column on the left and the servers fill the rest; on a very
  // wide one the project's languages and the others stand side by side.
  return (
    <div className="@container scrollbar-slim min-h-0 flex-1 overflow-y-auto">
      <div className="grid gap-7 px-8 py-6 @5xl:grid-cols-[22rem_minmax(0,1fr)] @5xl:gap-10">
        <aside className="flex flex-col gap-5 @5xl:sticky @5xl:top-6 @5xl:self-start">
          <header className="flex flex-col gap-1.5">
            <h2 className="text-lg leading-6 font-semibold tracking-[-0.01em]">Code intelligence</h2>
            <p className="max-w-3xl text-[13px] leading-6 text-foreground/80">
              Language servers check each file the agent changes: the compiler's errors come back with the edit, so the
              agent fixes what it broke without being asked. A server starts the first time the agent edits a file of its
              language and runs while the chat is open.
            </p>
          </header>

          {state.options && (
            <section className="flex flex-col divide-y divide-border/60 rounded-xl shadow-border">
              <OptionRow
                title="Show errors after edits"
                description="Add the language server's new errors to the result of each edit."
                checked={state.options.editDiagnostics}
                onChange={(on) => setOption("editDiagnostics", on)}
              />
              <OptionRow
                title="Code navigation tool"
                description="Give the agent an lsp tool for definitions, references, types and outlines. Applies to new chats."
                checked={state.options.lspTool}
                onChange={(on) => setOption("lspTool", on)}
              />
            </section>
          )}

          <p className="hidden text-[11px] leading-4 text-muted-foreground @5xl:block">{footnote}</p>
        </aside>

        <div className="grid min-w-0 items-start gap-7 @[104rem]:grid-cols-2 @[104rem]:gap-8">
        {project.length > 0 && (
          <ServerGroup
            title={
              <span className="flex items-center gap-1.5">
                <SparklesIcon className="size-3.5 text-brand" />
                Used in {baseName(state.folder)}
              </span>
            }
            summary={
              <>
                <Tally tone="ok" count={count("Ready", "Running")} label="ready" />
                <Tally tone="warn" count={count("Needs attention")} label="needs attention" />
                <Tally tone="error" count={count("Install failed")} label="failed" />
                <Tally tone="info" count={count("Installing")} label="installing" />
                <Tally tone="off" count={count("Not installed")} label="not installed" />
                <Tally tone="off" count={count("Off")} label="off" />
              </>
            }
            action={
              missing.length > 1 && (
                <Button
                  size="sm"
                  className="gap-1.5"
                  onClick={() => missing.forEach((s) => void request("install_language_server", { server: s.id }))}
                >
                  <DownloadIcon className="size-3.5" /> Install all {missing.length}
                </Button>
              )
            }
          >
            {project.map((server) => (
              <ServerRow key={server.id} server={server} detected={detectedOf(server.id)} running={runningOf(server.id)} request={request} />
            ))}
          </ServerGroup>
        )}

        {rest.length === 0 ? (
          q && !project.length && <p className="text-center text-xs text-muted-foreground">No languages match "{query.trim()}".</p>
        ) : (
          <ServerGroup
            title={project.length ? "Other languages" : "Languages"}
            summary={
              <span>
                {rest.length} {rest.length === 1 ? "server" : "servers"}
                {installedElsewhere ? ` · ${installedElsewhere} installed` : ""}
              </span>
            }
          >
            {rest.map((server) => (
              <ServerRow key={server.id} server={server} running={runningOf(server.id)} request={request} />
            ))}
          </ServerGroup>
        )}

        </div>

        <p className="text-[11px] text-muted-foreground @5xl:hidden">{footnote}</p>
      </div>
    </div>
  );
}

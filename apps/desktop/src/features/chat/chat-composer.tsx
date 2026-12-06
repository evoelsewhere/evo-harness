import * as React from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  AtSignIcon,
  BrainIcon,
  ChevronDownIcon,
  GhostIcon,
  PaperclipIcon,
  PlugIcon,
  PlusIcon,
  ShieldCheckIcon,
  SlashIcon,
  XIcon,
} from "lucide-react";
import { ModelSelector } from "@/components/ai-elements/model-selector";
import { PromptInput, type PromptAttachment } from "@/components/ai-elements/prompt-input";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { InputGroupButton } from "@/components/ui/input-group";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { UNCONFIGURED_PROVIDER } from "@/engine/protocol";
import { composeCodeComments } from "@/lib/code-comments";
import { composeAnnotatedMessage } from "@/lib/document-annotations";
import { connectorLabel, mcp, type Connector } from "@/lib/mcp";
import { cn } from "@/lib/utils";
import { useAnnotationsStore } from "@/stores/annotations-store";
import { useConnectorsStore } from "@/stores/connectors-store";
import { useCustomizeStore } from "@/stores/customize-store";
import { useProviderStore } from "@/stores/provider-store";
import { useApprovalGrants, useDeferred, useEngineStore, usePaneEngine, useRestoring } from "@/stores/engine-store";
import { useSessionStore } from "@/stores/session-store";
import { useUiStore, type ApprovalMode } from "@/stores/ui-store";
import { ComposerAnnotations, ComposerCodeComments } from "./annotation-chips";
import { CommandMenu, commandItems, leadingCommand, matchCommands, type CommandItem } from "./command-menu";
import {
  attachmentsFromPaths,
  attachmentsFromTransfer,
  buildPrompt,
  fileAttachment,
  isLongPaste,
  releaseAttachment,
  textAttachment,
} from "./composer-input";
import { followNextTurn } from "./chat-thread";
import { QueuedMessages } from "./queued-messages";
import { ComposerActions } from "@/features/plugin-ui";

const approvals: { id: ApprovalMode; name: string; hint: string }[] = [
  { id: "ask", name: "Ask every time", hint: "Asks before edits and commands" },
  { id: "auto-edits", name: "Approve edits", hint: "Edits run, commands ask" },
  { id: "auto", name: "Approve for me", hint: "Everything runs" },
];

/** What a chat's grant is called in its chip next to the mode (docs/features/approval-modes/spec.md FR-7). */
const grantChips = {
  command: { long: "Commands allowed in this chat", short: "Commands" },
  edit: { long: "Edits allowed in this chat", short: "Edits" },
} as const;

interface ComposerDraft {
  listeners: Set<(text: string) => void>;
  insertListeners: Set<(text: string) => void>;
  attachListeners: Set<(path: string) => void>;
  set(text: string): void;
  insert(text: string): void;
  attach(path: string): void;
}

/**
 * A draft the empty state or a suggestion can prefill. One object for the
 * window: a reloaded copy of this module (development) keeps reaching the
 * composer that registered with the first one (Source control's "Attach to
 * message" went nowhere after a hot update).
 */
export const composerDraft: ComposerDraft = ((globalThis as { __evoComposerDraft?: ComposerDraft }).__evoComposerDraft ??= {
  listeners: new Set<(text: string) => void>(),
  insertListeners: new Set<(text: string) => void>(),
  attachListeners: new Set<(path: string) => void>(),
  set(text: string) {
    for (const listener of this.listeners) listener(text);
  },
  /** Put text in at the caret, keeping the draft (a plugin's `composer.insert`; plugin-ui FR-6). */
  insert(text: string) {
    for (const listener of this.insertListeners) listener(text);
  },
  /** Attach a file or folder to the next message (Files tool → Attach as context, Source control's menu). */
  attach(path: string) {
    for (const listener of this.attachListeners) listener(path);
  },
});

export function ChatComposer() {
  const [text, setText] = React.useState("");
  const [attachments, setAttachments] = React.useState<PromptAttachment[]>([]);
  const status = usePaneEngine((s) => s.status);
  const busy = usePaneEngine((s) => s.transcript.busy);
  const models = usePaneEngine((s) => s.models);
  const state = usePaneEngine((s) => s.state);
  const unconfigured = state.provider === UNCONFIGURED_PROVIDER;
  // The engine starts, or the chat loads before its engine reports a model
  // (ux-polish FR-3): the picker says the models are on their way.
  const restoring = useRestoring();
  const modelsLoading = status === "starting" || (!unconfigured && !state.provider && !(state.modelId ?? state.model) && (restoring || status === "ready"));
  const thinkingLevels = usePaneEngine((s) => s.thinkingLevels);
  const defaultModel = usePaneEngine((s) => s.defaultModel);
  const pinnedModels = useUiStore((s) => s.pinnedModels);
  const { sendPrompt, queueMessage, abort, setModel, setThinkingLevel, setDefaultModel } = useEngineStore.getState();
  const queuedCount = usePaneEngine((s) => s.transcript.queued?.length ?? 0);
  const [problem, setProblem] = React.useState<string | null>(null);
  const [dropping, setDropping] = React.useState(false);
  const chatId = usePaneEngine((s) => s.activeId);
  const approval = useUiStore((s) => s.approval);
  const setApproval = useUiStore((s) => s.setApproval);
  const approvalNoteSeen = useUiStore((s) => s.approvalNoteSeen);
  const grants = useApprovalGrants();
  const [approvalMenuOpen, setApprovalMenuOpen] = React.useState(false);
  // A new chat's engine starts with its first message: it takes the message
  // and model picks before that (ux-polish FR-14).
  const deferred = useDeferred();
  const ready = status === "ready" || deferred;
  const customizations = useCustomizeStore((s) => s.data);
  const connectors = useConnectorsStore((s) => s.servers);
  const textareaRef = React.useRef<HTMLTextAreaElement>(null);
  // The `/` menu: open while the name after `/` is being typed, until Esc.
  const [menuActive, setMenuActive] = React.useState(0);
  const [menuDismissed, setMenuDismissed] = React.useState(false);
  const items = React.useMemo(() => commandItems(customizations, connectors), [customizations, connectors]);
  const slash = /^\/(\S*)$/.exec(text);
  const query = slash?.[1] ?? "";
  const matches = React.useMemo(() => (slash ? matchCommands(items, query) : []), [items, query, slash !== null]);
  const menuOpen = !!slash && !menuDismissed && ready;
  const command = leadingCommand(text, items);

  // Skills and commands are read when the menu could open, and once ready.
  React.useEffect(() => {
    if (ready) void useCustomizeStore.getState().load();
  }, [ready]);
  React.useEffect(() => {
    if (menuOpen) void useCustomizeStore.getState().load();
  }, [menuOpen]);
  React.useEffect(() => setMenuActive(0), [query]);

  // A draft in the field holds this chat's automated wakes (a nested session's
  // note, a background agent's report) until it is sent or cleared: a wake
  // would turn the person's Send into a steer of a run they did not start.
  const drafting = text.trim().length > 0 || attachments.length > 0;
  React.useEffect(() => {
    if (!chatId || !drafting) return;
    const { setComposing } = useEngineStore.getState();
    setComposing(chatId, true);
    return () => setComposing(chatId, false);
  }, [chatId, drafting]);

  // With two panes, only the focused pane's composer takes what is put into
  // "the composer" from elsewhere (split view, FR-4).
  const chatIdRef = React.useRef(chatId);
  chatIdRef.current = chatId;
  const focused = () => useEngineStore.getState().activeId === chatIdRef.current;
  React.useEffect(() => {
    const listener = (draft: string) => {
      if (focused()) setText(draft);
    };
    composerDraft.listeners.add(listener);
    const insertListener = (insert: string) => {
      if (!focused()) return;
      const field = textareaRef.current;
      setText((current) => {
        const at = field && document.activeElement === field ? field.selectionStart : current.length;
        return current.slice(0, at) + insert + current.slice(at);
      });
      requestAnimationFrame(() => textareaRef.current?.focus());
    };
    composerDraft.insertListeners.add(insertListener);
    const attachListener = (path: string) => {
      if (focused()) addAttachments([fileAttachment(path)]);
    };
    composerDraft.attachListeners.add(attachListener);
    return () => {
      composerDraft.listeners.delete(listener);
      composerDraft.insertListeners.delete(insertListener);
      composerDraft.attachListeners.delete(attachListener);
    };
  }, []);

  /** Add attachments, skipping a path already attached. */
  function addAttachments(list: PromptAttachment[]) {
    if (list.length === 0) return;
    setProblem(null);
    setAttachments((current) => [...current, ...list.filter((file) => !current.some((c) => c.id === file.id))]);
  }

  function removeAttachment(id: string) {
    setAttachments((current) => {
      const gone = current.find((file) => file.id === id);
      if (gone) releaseAttachment(gone);
      return current.filter((file) => file.id !== id);
    });
  }

  async function attach() {
    const files = await open({ multiple: true, title: "Attach files" });
    const list = Array.isArray(files) ? files : files ? [files] : [];
    addAttachments(await attachmentsFromPaths(list));
  }

  /** Pictures and files from the clipboard; long text becomes an attachment. */
  function onPaste(event: React.ClipboardEvent<HTMLTextAreaElement>) {
    const data = event.clipboardData;
    const hasFiles = data.files.length > 0 || [...data.items].some((item) => item.kind === "file");
    if (hasFiles) {
      event.preventDefault();
      void attachmentsFromTransfer(data)
        .then(addAttachments)
        .catch((error) => setProblem(String(error)));
      return;
    }
    const pasted = data.getData("text/plain");
    if (pasted && isLongPaste(pasted)) {
      event.preventDefault();
      addAttachments([textAttachment(pasted)]);
    }
  }

  // Files dragged from the system onto the window attach to the message.
  React.useEffect(() => {
    let stop: (() => void) | undefined;
    let live = true;
    // Outside Tauri (a browser preview) there is no webview: no drops.
    let webview: ReturnType<typeof getCurrentWebview>;
    try {
      webview = getCurrentWebview();
    } catch {
      return;
    }
    void webview
      .onDragDropEvent((event) => {
        if (!focused()) return;
        const kind = event.payload.type;
        setDropping(kind === "enter" || kind === "over");
        if (kind === "drop" && event.payload.paths.length > 0) {
          void attachmentsFromPaths(event.payload.paths).then(addAttachments);
          textareaRef.current?.focus();
        }
      })
      .then((unlisten) => {
        if (live) stop = unlisten;
        else unlisten();
      })
      .catch(() => undefined);
    return () => {
      live = false;
      stop?.();
    };
  }, []);

  /** Run a command the app handles itself. */
  function runBuiltin(name: string) {
    const engine = useEngineStore.getState();
    if (name === "clear") void engine.newChat();
    else if (name === "compact") void engine.compact();
    else if (name === "fork" && engine.activeId) void engine.forkChat(engine.activeId);
    else if (name === "customize") useUiStore.getState().openCustomize();
    setText("");
  }

  /**
   * Send `message` with the attachments and the chat's document annotations
   * (their block goes last, docs/features/office-v3-parity/spec.md). While the
   * agent works it is read at its next step, or with `queue` once it
   * finishes; otherwise it starts a turn.
   */
  async function send(message: string, queue = false) {
    const files = attachments;
    const chat = useEngineStore.getState().activeId;
    const annotations = chat ? (useAnnotationsStore.getState().pending[chat] ?? []) : [];
    const comments = chat ? (useAnnotationsStore.getState().code[chat] ?? []) : [];
    setText("");
    setAttachments([]);
    setProblem(null);
    // The caret stays in the composer, also after a click on Send (ux-polish FR-12).
    requestAnimationFrame(() => textareaRef.current?.focus());
    if (chat && annotations.length > 0) useAnnotationsStore.getState().clear(chat);
    if (chat && comments.length > 0) useAnnotationsStore.getState().clearCode(chat);
    try {
      const prompt = await buildPrompt(await withResources(message), files);
      // Comments on changed lines go in the text; the office block stays last.
      const text = composeAnnotatedMessage(composeCodeComments(prompt.text, comments), annotations);
      if (useEngineStore.getState().transcript.busy) {
        await queueMessage(text, prompt.images, queue ? "followUp" : "steer");
      } else {
        // The new turn comes into view even if older turns were being read.
        followNextTurn(chat);
        await sendPrompt(text, prompt.images);
      }
      files.forEach(releaseAttachment);
    } catch (error) {
      followNextTurn(chat, false);
      // Put everything back so nothing is lost.
      setText((current) => current || message);
      setAttachments((current) => (current.length ? current : files));
      if (chat) useAnnotationsStore.getState().restore(chat, annotations);
      if (chat) useAnnotationsStore.getState().restoreCode(chat, comments);
      setProblem(error instanceof Error ? error.message : String(error));
    }
  }

  // The viewer's "Send now" sends the batch (with whatever is typed) through
  // this composer, as Enter would.
  const submitRequest = useAnnotationsStore((s) => s.submitRequest);
  const pendingAnnotations = useAnnotationsStore((s) =>
    chatId ? (s.pending[chatId]?.length ?? 0) + (s.code[chatId]?.length ?? 0) : 0,
  );
  const handledSubmit = React.useRef(submitRequest?.nonce ?? 0);
  // The effect runs with this render's `send`, `text` and state.
  React.useEffect(() => {
    if (!submitRequest || submitRequest.chatId !== chatId) return;
    if (submitRequest.nonce === handledSubmit.current) return;
    handledSubmit.current = submitRequest.nonce;
    // As v3: nothing is sent while the engine starts or a `/command` is being typed.
    if (!ready || slash !== null) return;
    void send(text, false);
  }, [chatId, submitRequest]);

  /**
   * `@server:uri` of a connected connector: read the resource and add it to
   * the message (the mention stays where it was typed).
   */
  async function withResources(message: string): Promise<string> {
    const known = new Map(
      useConnectorsStore
        .getState()
        .servers.filter((c) => c.status === "connected" && !c.project)
        .map((c) => [c.name, c] as const),
    );
    const mentions = [...message.matchAll(/(^|\s)@([A-Za-z0-9_-]+):(\S+)/g)].filter((m) => known.has(m[2]));
    if (!mentions.length) return message;
    const blocks = await Promise.all(
      mentions.map(async ([, , server, uri]) => {
        const text = await mcp.readResource(server, uri);
        return `<resource server="${server}" uri="${uri.replace(/"/g, "&quot;")}">\n${text}\n</resource>`;
      }),
    );
    return `${message}\n\n${blocks.join("\n\n")}`;
  }

  /** Stop the run; messages it never read go back into the field. */
  async function stop() {
    const unread = await abort();
    if (unread.length) setText((current) => [...unread, current].filter((part) => part.trim()).join("\n\n"));
  }

  // A message that reached the engine just as the run ended stays queued for
  // the next one: send what is left as a new turn.
  React.useEffect(() => {
    if (busy || queuedCount === 0) return;
    const engine = useEngineStore.getState();
    const left = engine.transcript.queued ?? [];
    void engine.request("clear_queue").then(() => {
      for (const item of left) void engine.cancelQueued(item.entryId);
      const text = left.map((item) => item.text).join("\n\n");
      if (text.trim()) void engine.sendPrompt(text);
    });
  }, [busy, queuedCount]);

  /** A connector's prompt: its server fills it in, and that text is sent. */
  async function runMcpPrompt(item: CommandItem, rest: string) {
    if (!item.mcp) return;
    const words = rest.trim() ? rest.trim().split(/\s+/) : [];
    const args: Record<string, string> = {};
    item.mcp.args.forEach((name, index) => {
      // The last argument takes the rest of the line.
      const value = index === item.mcp!.args.length - 1 ? words.slice(index).join(" ") : words[index];
      if (value) args[name] = value;
    });
    setText("");
    try {
      const prompt = await mcp.getPrompt(item.mcp.server, item.mcp.prompt, args);
      void send(prompt || `/${item.name} ${rest}`.trim());
    } catch (error) {
      // Put it back so nothing typed is lost.
      setText(`/${item.name} ${rest}`.trim());
      console.warn(`[connectors] ${item.name}: ${String(error)}`);
    }
  }

  function submit(queue: boolean) {
    if (command?.kind === "builtin") return runBuiltin(command.name);
    if (command?.kind === "mcp") return void runMcpPrompt(command, text.slice(command.name.length + 1));
    void send(text, queue);
  }

  /** Tab, or a command that takes arguments: put it in the input. Enter otherwise runs it. */
  function pick(item: CommandItem, how: "run" | "complete") {
    setMenuDismissed(false);
    if (item.kind === "builtin" && how === "run") return runBuiltin(item.name);
    if (item.kind === "mcp" && how === "run" && !item.argumentHint) return void runMcpPrompt(item, "");
    if (how === "complete" || item.argumentHint) {
      setText(`/${item.name} `);
      requestAnimationFrame(() => textareaRef.current?.focus());
      return;
    }
    void send(`/${item.name}`);
  }

  function onMenuKey(event: React.KeyboardEvent<HTMLTextAreaElement>): boolean {
    if (!menuOpen || event.nativeEvent.isComposing) return false;
    if (event.key === "Escape") {
      event.preventDefault();
      setMenuDismissed(true);
      return true;
    }
    if (matches.length === 0) return false;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      setMenuActive((index) => (index + step + matches.length) % matches.length);
      return true;
    }
    if (event.key === "Tab" || (event.key === "Enter" && !event.shiftKey)) {
      event.preventDefault();
      const item = matches[Math.min(menuActive, matches.length - 1)];
      if (item) pick(item, event.key === "Tab" ? "complete" : "run");
      return true;
    }
    return false;
  }

  const currentApproval = approvals.find((a) => a.id === approval) ?? approvals[0];

  return (
    <PromptInput
      canSubmitEmpty={pendingAnnotations > 0}
      value={text}
      onChange={(value) => {
        if (!value.startsWith("/")) setMenuDismissed(false);
        setText(value);
      }}
      textareaRef={textareaRef}
      onKeyDownCapture={onMenuKey}
      highlight={command ? { length: command.name.length + 1, hint: command.argumentHint } : null}
      popover={
        menuOpen ? (
          <CommandMenu
            items={matches}
            query={query}
            active={Math.min(menuActive, Math.max(0, matches.length - 1))}
            onActiveChange={setMenuActive}
            onPick={(item) => pick(item, "run")}
          />
        ) : null
      }
      onSubmit={submit}
      onStop={() => void stop()}
      onPaste={onPaste}
      dropActive={dropping}
      header={
        <>
          <QueuedMessages
            onEdit={(queued) => {
              setText((current) => [current, queued].filter((part) => part.trim()).join("\n\n"));
              requestAnimationFrame(() => textareaRef.current?.focus());
            }}
          />
          <ComposerAnnotations chatId={chatId} />
          <ComposerCodeComments chatId={chatId} />
          {!approvalNoteSeen && (
            <p role="note" className="mx-3 mb-1.5 flex items-start gap-2 text-xs text-muted-foreground">
              <span className="min-w-0 flex-1">
                Approvals now apply. {currentApproval.name}: {currentApproval.hint.toLowerCase()}.{" "}
                <button
                  type="button"
                  className="text-link underline-offset-4 hover:underline"
                  onClick={() => {
                    useUiStore.getState().dismissApprovalNote();
                    setApprovalMenuOpen(true);
                  }}
                >
                  Change it
                </button>
              </span>
              <button
                type="button"
                aria-label="Dismiss"
                className="shrink-0 rounded-sm p-0.5 hover:text-foreground"
                onClick={() => useUiStore.getState().dismissApprovalNote()}
              >
                <XIcon className="size-3.5" />
              </button>
            </p>
          )}
          {problem && (
            <p role="alert" className="mx-3 mb-1.5 text-xs text-destructive">
              {problem}
            </p>
          )}
        </>
      }
      busy={busy}
      disabled={!ready}
      placeholder={
        !ready
          ? "Starting the engine…"
          : busy
            ? "Enter to send now, Ctrl+Enter to queue for later"
            : "Ask anything — @ to tag files, / for commands"
      }
      attachments={attachments}
      onRemoveAttachment={removeAttachment}
      leading={
        <PlusMenu
          connectors={connectors}
          onAttach={() => void attach()}
          onCommands={() => {
            setText("/");
            requestAnimationFrame(() => textareaRef.current?.focus());
          }}
          onResource={(mention) => {
            setText((current) => `${current}${current && !current.endsWith(" ") ? " " : ""}${mention} `);
            requestAnimationFrame(() => textareaRef.current?.focus());
          }}
        />
      }
      toolbar={
        <>
          <ModelSelector
            loading={modelsLoading}
            models={models}
            provider={unconfigured ? undefined : state.provider}
            modelId={unconfigured ? undefined : (state.modelId ?? state.model)}
            defaultModel={defaultModel}
            pinned={pinnedModels}
            thinkingLevel={state.thinkingLevel}
            thinkingLevels={thinkingLevels}
            disabled={!ready || busy}
            onModelChange={(model) => void setModel(model)}
            onPinnedChange={(keys) => useUiStore.getState().setPinnedModels(keys)}
            onDefaultChange={(model) => void setDefaultModel(model)}
            onThinkingChange={(level) => void setThinkingLevel(level)}
            mode={state.mode}
            loadPlanUsage={(id) => useProviderStore.getState().cachedUsage(id)}
            onModeChange={(mode) => void useEngineStore.getState().setMode(mode)}
          />
          <DropdownMenu open={approvalMenuOpen} onOpenChange={setApprovalMenuOpen}>
            <DropdownMenuTrigger
              render={
                <InputGroupButton
                  size="sm"
                  variant="ghost"
                  aria-label={`Approvals: ${currentApproval.name}`}
                  title={currentApproval.name}
                />
              }
            >
              <ShieldCheckIcon />
              <span className="hidden @2xl:inline">{currentApproval.name}</span>
              <ChevronDownIcon className="hidden @2xl:block" />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" side="top" className="w-64">
              <DropdownMenuGroup>
                <DropdownMenuLabel>Approvals</DropdownMenuLabel>
                <DropdownMenuRadioGroup value={approval} onValueChange={(value) => setApproval(value as ApprovalMode)}>
                  {approvals.map((item) => (
                    <DropdownMenuRadioItem key={item.id} value={item.id} closeOnClick>
                      <div className="flex flex-col">
                        <span>{item.name}</span>
                        <span className="text-xs text-muted-foreground">{item.hint}</span>
                      </div>
                    </DropdownMenuRadioItem>
                  ))}
                </DropdownMenuRadioGroup>
              </DropdownMenuGroup>
            </DropdownMenuContent>
          </DropdownMenu>
          <ChatFlagsMark />
          {/* Plugins' composer actions (docs/features/plugin-ui/spec.md, FR-6). */}
          <ComposerActions />
          {chatId &&
            grants.filter((grant) => grant in grantChips).map((grant) => (
              <InputGroupButton
                key={grant}
                size="xs"
                variant="secondary"
                aria-label={`${grantChips[grant].long}: clear`}
                title={`${grantChips[grant].long} — clear`}
                onClick={() => void useEngineStore.getState().clearApprovalGrants(chatId)}
              >
                <span className="hidden @2xl:inline">{grantChips[grant].long}</span>
                <span className="@2xl:hidden">{grantChips[grant].short}</span>
                <XIcon />
              </InputGroupButton>
            ))}
        </>
      }
    />
  );
}

const dot: Record<string, string> = {
  connected: "bg-status-ok",
  connecting: "bg-amber-500",
  "needs-auth": "bg-amber-500",
  failed: "bg-destructive",
  off: "bg-muted-foreground/40",
};

/**
 * The composer's + menu: attach files, browse commands, switch connectors on
 * or off for this chat, and mention a connector's resources.
 */
function PlusMenu({
  connectors,
  onAttach,
  onCommands,
  onResource,
}: {
  connectors: Connector[];
  onAttach(): void;
  onCommands(): void;
  onResource(mention: string): void;
}) {
  const chat = usePaneEngine((s) => s.activeId);
  const off = useUiStore((s) => (chat ? s.chatConnectorsOff[chat] : undefined)) ?? [];
  const cwd = usePaneEngine((s) => s.cwd);
  // Memory and incognito are chosen before the first message; a saved chat's
  // choice is locked (docs/features/memory-topics-and-chat-recall/spec.md, FR-6, FR-19).
  const row = useSessionStore((s) => s.sessions.find((x) => x.id === chat));
  const started = usePaneEngine((s) => (s.activeId ? (s.runtimes[s.activeId]?.transcript.turns.length ?? 0) > 0 : false));
  const locked = !chat || !row?.draft || started;
  const setFlags = (flags: { memoryOff?: boolean; incognito?: boolean }) =>
    chat && void useEngineStore.getState().setChatFlags(chat, flags);
  // Your connectors, and the approved servers of this chat's project.
  const shown = connectors.filter((c) => !c.project || (cwd && c.project && cwdIn(cwd, c.project)));
  const withResources = shown.filter((c) => c.status === "connected" && !c.project && c.resources.length > 0);
  return (
    <DropdownMenu>
      <Tooltip>
        <TooltipTrigger
          render={
            <DropdownMenuTrigger render={<InputGroupButton size="icon-sm" variant="ghost" aria-label="Add files, connectors and more" />} />
          }
        >
          <PlusIcon />
        </TooltipTrigger>
        <TooltipContent>Add files, connectors and more</TooltipContent>
      </Tooltip>
      <DropdownMenuContent align="start" side="top" className="w-60">
        <DropdownMenuGroup>
          <DropdownMenuItem onClick={onAttach}>
            <PaperclipIcon />
            Attach files…
          </DropdownMenuItem>
          <DropdownMenuItem onClick={onCommands}>
            <SlashIcon />
            Commands and skills
          </DropdownMenuItem>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>
            <PlugIcon />
            Connectors
            {shown.length > 0 && (
              <span className="ml-auto text-xs text-muted-foreground tabular-nums">
                {shown.filter((c) => c.status === "connected" && !off.includes(c.key)).length}/{shown.length}
              </span>
            )}
          </DropdownMenuSubTrigger>
          <DropdownMenuSubContent className="w-64">
            <DropdownMenuGroup>
              <DropdownMenuLabel>In this chat</DropdownMenuLabel>
              {shown.length === 0 && <p className="px-2 py-1.5 text-xs text-muted-foreground">No connectors yet.</p>}
              {shown.map((connector) => (
                <DropdownMenuCheckboxItem
                  key={connector.key}
                  checked={!off.includes(connector.key)}
                  disabled={!chat}
                  onCheckedChange={(on) => chat && void useEngineStore.getState().setChatConnector(chat, connector.key, on)}
                >
                  <span className={cn("size-1.5 shrink-0 rounded-full", dot[connector.status] ?? dot.off)} />
                  <span className="truncate">{connectorLabel(connector)}</span>
                  <span className="ml-auto text-[11px] text-muted-foreground tabular-nums">
                    {connector.status === "connected" ? connector.tools.length : ""}
                  </span>
                </DropdownMenuCheckboxItem>
              ))}
            </DropdownMenuGroup>
            <DropdownMenuSeparator />
            <DropdownMenuItem onClick={() => useUiStore.getState().openCustomize("connectors")}>Manage connectors…</DropdownMenuItem>
          </DropdownMenuSubContent>
        </DropdownMenuSub>
        <DropdownMenuSeparator />
        <DropdownMenuGroup>
          <DropdownMenuLabel>{locked ? "Set when this chat started" : "For this chat"}</DropdownMenuLabel>
          <DropdownMenuCheckboxItem
            checked={!row?.memoryOff}
            disabled={locked || !!row?.incognito}
            onCheckedChange={(on) => setFlags({ memoryOff: !on })}
          >
            <BrainIcon />
            Memory
          </DropdownMenuCheckboxItem>
          <DropdownMenuCheckboxItem checked={!!row?.incognito} disabled={locked} onCheckedChange={(on) => setFlags({ incognito: on })}>
            <GhostIcon />
            Incognito chat
          </DropdownMenuCheckboxItem>
        </DropdownMenuGroup>
        {withResources.length > 0 && (
          <DropdownMenuSub>
            <DropdownMenuSubTrigger>
              <AtSignIcon />
              Resources
            </DropdownMenuSubTrigger>
            <DropdownMenuSubContent className="max-h-80 w-72 overflow-y-auto">
              {withResources.map((connector) => (
                <DropdownMenuGroup key={connector.key}>
                  <DropdownMenuLabel>{connector.name}</DropdownMenuLabel>
                  {connector.resources.slice(0, 30).map((resource) => (
                    <DropdownMenuItem key={resource.uri} onClick={() => onResource(`@${connector.name}:${resource.uri}`)}>
                      <span className="truncate" title={resource.uri}>
                        {resource.name ?? resource.uri}
                      </span>
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuGroup>
              ))}
            </DropdownMenuSubContent>
          </DropdownMenuSub>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Says in the toolbar that this chat has no memory, or is incognito. */
function ChatFlagsMark() {
  const chat = usePaneEngine((s) => s.activeId);
  const row = useSessionStore((s) => s.sessions.find((x) => x.id === chat));
  if (!row?.memoryOff && !row?.incognito) return null;
  const incognito = !!row.incognito;
  const hint = incognito
    ? "Incognito: this chat uses no memory and is removed when it ends"
    : "Memory is off for this chat: nothing is remembered from it";
  return (
    <span className="flex items-center gap-1 px-1.5 text-xs text-muted-foreground" title={hint} aria-label={hint}>
      {incognito ? <GhostIcon className="size-3.5" /> : <BrainIcon className="size-3.5 opacity-50" />}
      <span className="hidden @2xl:inline">{incognito ? "Incognito" : "Memory off"}</span>
    </span>
  );
}

/** Whether the chat's folder `cwd` is inside the project root `root` (a pool key). */
function cwdIn(cwd: string, root: string): boolean {
  const norm = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
  const c = norm(cwd);
  const r = norm(root);
  return c === r || c.startsWith(`${r}/`);
}

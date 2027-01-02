import * as React from "react";
import { Confirmation } from "@/components/ai-elements/confirmation";
import { Kbd } from "@/components/ui/kbd";
import { EvoFace } from "@/components/icons/evo-face";
import { PaneChatContext, useEngineStore, usePaneEngine } from "@/stores/engine-store";
import type { PermissionRequest } from "./transcript";

/**
 * The request the chat shows: the oldest one still unanswered. Others wait
 * behind it (two subagents may ask at once) and show one after the other.
 */
export function usePendingPermission(): PermissionRequest | undefined {
  return usePaneEngine((s) => s.transcript.permissions?.[0]);
}

/**
 * What the prompt says. A subagent's call names the agent ("explore-2 wants to
 * run a command"); engine prompts without `approval` read as they are. A call
 * from a `run_code` program is labelled "From code"
 * (docs/features/code-mode/spec.md, FR-11).
 */
function approvalTitle(permission: PermissionRequest): string {
  const agent = permission.approval?.agent;
  const fromCode = permission.approval?.origin === "code";
  if (!agent) return fromCode ? `From code · ${permission.title}` : permission.title;
  const what = permission.title.replace(/\?\s*$/, "");
  const asks = `${agent} wants to ${what.charAt(0).toLowerCase()}${what.slice(1)}`;
  return fromCode ? `From code · ${asks}` : asks;
}

const rejects = (option: { title: string; permission?: string }) =>
  option.permission?.startsWith("reject") || /^(deny|reject|no)\b/i.test(option.title);

export interface ApprovalKeyPress {
  key: string;
  /** Ctrl, Shift, Alt or Meta is held. */
  modified: boolean;
  focus: "nowhere" | "panel" | "button" | "elsewhere";
  /** The prompt's pane is the one with the focus (always, without a split). */
  activePane: boolean;
}

/**
 * What a key press answers (approval-modes FR-6). A key meant for something
 * else answers nothing: a field being typed in, a focused button (Enter on
 * Deny presses Deny), the prompt of another pane.
 */
export function approvalKey({ key, modified, focus, activePane }: ApprovalKeyPress): "allow" | "deny" | undefined {
  if (!activePane || modified || focus === "button" || focus === "elsewhere") return undefined;
  return key === "Enter" ? "allow" : key === "Escape" ? "deny" : undefined;
}

/** Where the focus is, for `approvalKey`. */
function focusOf(panel: HTMLElement | null): ApprovalKeyPress["focus"] {
  const active = document.activeElement;
  // The composer the prompt replaced is hidden and may still hold the focus.
  if (!active || active === document.body || active.getClientRects().length === 0) return "nowhere";
  if (active.tagName === "BUTTON") return "button";
  return panel?.contains(active) ? "panel" : "elsewhere";
}

/**
 * A permission request takes the composer's place until it is answered, as in
 * DeepSeek Harness: Enter allows once, Esc rejects (shadcn/ui AI Elements ·
 * Confirmation). It sits outside the thread because it is a prompt, not
 * activity.
 */
export function ApprovalPanel({
  permission,
  compact = false,
  extra,
}: {
  permission: PermissionRequest;
  /**
   * The quick entry box: the request in one line, no details or diff, the
   * same choices (docs/features/quick-entry/spec.md, FR-14).
   */
  compact?: boolean;
  /** Shown beside the hint line (the box's **Review in Evo**). */
  extra?: React.ReactNode;
}) {
  const answerPermission = usePaneEngine((s) => s.answerPermission);
  // Requests waiting behind this one.
  const waiting = usePaneEngine((s) => Math.max(0, (s.transcript.permissions?.length ?? 0) - 1));
  const allowIndex = permission.options.findIndex((option) => !rejects(option));
  const rejectIndex = permission.options.findIndex(rejects);
  const answer = React.useCallback(
    (index: number) => {
      const option = permission.options[index];
      if (option) void answerPermission(permission.requestId, option, index);
    },
    [answerPermission, permission],
  );

  const panel = React.useRef<HTMLDivElement>(null);
  const pane = React.useContext(PaneChatContext);
  React.useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      // A held key answers one request, not the ones waiting behind it.
      if (event.defaultPrevented || event.isComposing || event.repeat) return;
      const key = approvalKey({
        key: event.key,
        modified: event.shiftKey || event.altKey || event.ctrlKey || event.metaKey,
        focus: focusOf(panel.current),
        activePane: pane === null || pane === useEngineStore.getState().activeId,
      });
      if (!key) return;
      const index = key === "allow" ? allowIndex : rejectIndex;
      if (index === -1) return;
      event.preventDefault();
      answer(index);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [answer, allowIndex, pane, rejectIndex]);

  const title = approvalTitle(permission);
  return (
    <div ref={panel} className="flex flex-col gap-2" role="alertdialog" aria-label={title}>
      <div className="flex items-center gap-2 px-1 text-xs text-muted-foreground">
        {/* Evo waits, looking down at the choices (subagents FR-26). */}
        <EvoFace size={18} mode="live" state="waiting" lookAt={{ x: 0, y: 1 }} />
        Waiting for your approval
        {waiting > 0 && <span className="tabular-nums">· {waiting} more waiting</span>}
        <span className="ml-auto flex items-center gap-1.5">
          {allowIndex !== -1 && (
            <>
              <Kbd>Enter</Kbd> {permission.options[allowIndex].title.toLowerCase()}
            </>
          )}
          {rejectIndex !== -1 && (
            <>
              <Kbd className="ml-2">Esc</Kbd> {permission.options[rejectIndex].title.toLowerCase()}
            </>
          )}
          {extra}
        </span>
      </div>
      <Confirmation
        title={title}
        description={compact ? undefined : permission.description}
        mono={permission.approval?.kind === "command"}
        options={permission.options}
        onAnswer={(_, index) => answer(index)}
      />
    </div>
  );
}

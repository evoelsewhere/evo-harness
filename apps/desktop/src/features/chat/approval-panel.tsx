import * as React from "react";
import { Confirmation } from "@/components/ai-elements/confirmation";
import { Kbd } from "@/components/ui/kbd";
import { EvoFace } from "@/components/icons/evo-face";
import { usePaneEngine } from "@/stores/engine-store";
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

  React.useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      // A held key answers one request, not the ones waiting behind it.
      if (event.defaultPrevented || event.isComposing || event.repeat) return;
      if (event.key === "Enter" && allowIndex !== -1) {
        event.preventDefault();
        answer(allowIndex);
      } else if (event.key === "Escape" && rejectIndex !== -1) {
        event.preventDefault();
        answer(rejectIndex);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [answer, allowIndex, rejectIndex]);

  const title = approvalTitle(permission);
  return (
    <div className="flex flex-col gap-2" role="alertdialog" aria-label={title}>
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

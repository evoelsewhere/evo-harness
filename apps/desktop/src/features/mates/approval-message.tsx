// A mate asks for approval the way a person asks in a chat app
// (docs/features/evo-mates/spec.md, FR-12, A-30): a message from the mate,
// with its face, saying what it needs to do and quick-reply buttons under
// it. The action shown is Evo's — the exact command or file from the
// approval request — never the mate's own words, so what the person
// approves is what runs. Only a click on a choice answers: no Enter or Esc,
// and a typed "ok" goes to the mate as a message.

import * as React from "react";
import { MateFace } from "@/components/mate-face/mate-face";
import type { PermissionRequest } from "@/features/chat/transcript";
import type { Mate } from "@/lib/mates";
import { cn } from "@/lib/utils";
import { useEngineStore } from "@/stores/engine-store";
import { BUBBLE_TEXT } from "./bubble-style";

const rejects = (option: { title: string; permission?: string }) =>
  option.permission?.startsWith("reject") || /^(deny|reject|no)\b/i.test(option.title);

/** What the mate says it needs, in the first person (Evo's action follows it). */
export function approvalWords(permission: PermissionRequest): string {
  const kind = permission.approval?.kind;
  const agent = permission.approval?.agent;
  const fromCode = permission.approval?.origin === "code";
  const what = kind === "command" ? "run a command" : kind === "edit" ? "change a file" : null;
  if (agent && what) return `My helper ${agent} needs to ${what}${fromCode ? " from a script" : ""}:`;
  if (what) return `I need to ${what}${fromCode ? " from a script I wrote" : ""}:`;
  // An older or other prompt: its own title, as a question.
  return permission.title;
}

/** `face`: the mate's face beside the bubble, as in a channel; a 1:1 thread draws none. */
export function ApprovalMessage({ mate, permission, chat, face = true }: { mate: Mate; permission: PermissionRequest; chat?: string; face?: boolean }) {
  const [answered, setAnswered] = React.useState<number | null>(null);
  React.useEffect(() => setAnswered(null), [permission.requestId]);
  const answer = (index: number) => {
    const option = permission.options[index];
    if (!option || answered !== null) return;
    setAnswered(index);
    void useEngineStore.getState().answerPermission(permission.requestId, option, index, chat);
  };
  const action = permission.description?.trim();
  const allowFirst = permission.options.findIndex((option) => !rejects(option));

  return (
    <div className="flex flex-col items-start gap-1.5" data-mate-approval aria-label={`${mate.name} asks for your approval`}>
      {/* In a channel, laid out as its other lines: name above, face in its own column. */}
      {face && <span className="-mb-1 ml-11 text-[11px] font-medium text-muted-foreground">{mate.name}</span>}
      <div className={cn("flex min-w-0 items-end", face ? "max-w-[85%] gap-2" : "max-w-[78%]")}>
        {face && (
          <span className="w-7 shrink-0">
            <MateFace avatar={mate.avatar} size={28} mood="waiting" plate={false} label={mate.name} />
          </span>
        )}
        <div className={cn("rounded-[20px] rounded-bl-[6px] bg-muted px-3.5 py-2 text-[14px] leading-5 text-foreground", BUBBLE_TEXT)}>
          <p>{approvalWords(permission)}</p>
          {action && (
            <pre className="mt-1.5 max-h-40 overflow-auto rounded-xl bg-background/70 px-2.5 py-1.5 font-mono text-[12.5px] leading-[18px] whitespace-pre-wrap">
              {action}
            </pre>
          )}
          <p className="mt-1.5">Is that OK?</p>
        </div>
      </div>
      {/* Quick replies, as a chat app's buttons under a message. */}
      <div className={cn("flex flex-wrap gap-1.5", face && "pl-9")} role="group" aria-label="Your answer">
        {permission.options.map((option, index) => (
          <button
            key={`${index}:${option.title}`}
            type="button"
            disabled={answered !== null}
            onClick={() => answer(index)}
            className={cn(
              "h-8 rounded-full px-3.5 text-[13px] font-medium transition-colors disabled:opacity-50",
              index === allowFirst
                ? "bg-brand text-brand-foreground hover:bg-brand/90"
                : "bg-background text-foreground shadow-[0_0_0_1px_var(--border)] hover:bg-muted",
              answered === index && "ring-2 ring-brand/40",
            )}
          >
            {option.title}
          </button>
        ))}
      </div>
    </div>
  );
}

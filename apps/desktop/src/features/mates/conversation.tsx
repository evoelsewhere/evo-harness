// A mate's conversation (docs/features/evo-mates/spec.md, FR-58 – FR-62):
// the messaging thread, the mate's approval or question when it asks
// (Harness's cards), and the pill message box. Reactions are kept by the
// shell and shown on their bubbles; Reply puts a quote above the box.

import * as React from "react";
import { QuestionsPanel, usePendingPermission } from "@/features/chat";
import { log } from "@/lib/db";
import { matesApi, type Mate, type ReactionKind } from "@/lib/mates";
import { MateComposer } from "./composer";
import { FindBar } from "./find-bar";
import { PinsBar } from "./pins-bar";
import { excerpt, type ReplyTo } from "./message-markup";
import { SecretCard } from "./secret-card";
import { NeedsYouFrame } from "./needs-you";
import { ApprovalMessage } from "./approval-message";
import { Starters, startersFor } from "./starters";
import { isGreeting, isHeartbeat } from "./thread-rows";
import { useEngineStore } from "@/stores/engine-store";
import { useMatesStore } from "@/stores/mates-store";
import { MateSuggestions } from "./suggestion-card";
import { MateThread } from "./thread";
import { notify } from "@/features/notifications/notify";
import { answerPrompt, numberedQuestions, reactionAnswer } from "./reaction-answer";

export function MateConversation({ mate, empty }: { mate: Mate; empty: React.ReactNode }) {
  const permission = usePendingPermission();
  const [reply, setReply] = React.useState<ReplyTo | null>(null);
  const [reactions, setReactions] = React.useState<Record<string, ReactionKind>>({});
  const templates = useMatesStore((s) => s.templates);
  const busy = useEngineStore((s) => s.activeId === mate.chatId && s.transcript.busy);
  const turnsCount = useEngineStore((s) => s.transcript.turns.length);
  // Still loading its saved messages: whether the person wrote is not known yet (ui-v2 FR-32).
  const loading = useEngineStore((s) => {
    const rt = s.runtimes[mate.chatId];
    return !rt || (Boolean(rt.restore) && rt.transcript.turns.length === 0);
  });
  // The person has written: neither a greeting nor a heartbeat is theirs.
  const wrote = useEngineStore((s) =>
    s.activeId === mate.chatId ? s.transcript.turns.some((t) => !isGreeting(t.prompt) && !isHeartbeat(t.prompt)) : true,
  );

  React.useEffect(() => {
    setReply(null);
    let gone = false;
    void matesApi
      .reactions(mate.chatId)
      .then((list) => !gone && setReactions(Object.fromEntries(list.map((r) => [r.message, r.reaction]))))
      .catch(() => undefined);
    return () => {
      gone = true;
    };
  }, [mate.chatId]);

  return (
    <div className="flex h-full min-h-0 flex-col">
      {/* Pinned messages (evo-mates-messaging FR-14). */}
      <PinsBar chat={mate.chatId} />
      <div className="relative min-h-0 flex-1">
        <FindBar scopeId={`thread-${mate.chatId}`} version={turnsCount} />
        <MateThread
          key={mate.chatId}
          scopeId={`thread-${mate.chatId}`}
          waiting={Boolean(permission)}
          mate={mate}
          reactions={reactions}
          empty={empty}
          onReply={setReply}
          onReact={(bubble, kind, open) => {
            // 👍 👎 ❓ on the mate's open question answer it (messaging FR-19).
            if (kind && open && reactionAnswer(kind)) {
              if (numberedQuestions(bubble.text)) {
                notify({ source: "mates", title: "Reply to answer the questions", body: "A reaction can't answer several questions at once.", system: false });
              } else {
                void useEngineStore.getState().sendPrompt(answerPrompt(kind, bubble.text)).catch(() => undefined);
              }
            }
            setReactions((current) => {
              const next = { ...current };
              if (kind) next[bubble.key] = kind;
              else delete next[bubble.key];
              return next;
            });
            void matesApi
              .react(mate.chatId, bubble.key, kind, excerpt(bubble.text))
              .catch((error) => log("warn", "mates", `could not save a reaction: ${String(error)}`));
          }}
        />
      </div>
      {/* An approval is the mate's message with quick replies; a secret or an
          older engine's questions keep their form (FR-12, FR-87). */}
      {permission && permission.kind !== "secret" && permission.kind !== "questions" && (
        <div className="mx-auto w-full max-w-3xl px-4 pb-2">
          <ApprovalMessage key={permission.requestId} mate={mate} permission={permission} face={false} />
        </div>
      )}
      {permission && (permission.kind === "secret" || permission.kind === "questions") && (
        <div className="mx-auto w-full max-w-3xl px-4 pb-2" data-mate-card>
          <NeedsYouFrame mate={mate} kind={permission.kind}>
            {permission.kind === "secret" ? (
              <SecretCard key={permission.requestId} mate={mate} permission={permission} />
            ) : (
              <QuestionsPanel key={permission.requestId} permission={permission} asker={mate.name} />
            )}
          </NeedsYouFrame>
        </div>
      )}
      {!permission && <MateSuggestions mate={mate} />}
      {/* What to ask first (FR-74), until the person writes: a new mate greets first (FR-34). */}
      {!permission && !loading && !wrote && !busy && !mate.paused && (
        <div className="mx-auto flex w-full max-w-3xl justify-center px-4 pb-2">
          <Starters starters={startersFor(mate, templates)} />
        </div>
      )}
      {/* The box stays while a card waits: a message then reaches the mate once it goes on, as in a chat (FR-49). */}
      <MateComposer mate={mate} reply={reply} onReplyDone={() => setReply(null)} />
    </div>
  );
}

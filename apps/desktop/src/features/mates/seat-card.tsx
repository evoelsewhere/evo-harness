// A mate that needs the person in a channel (docs/features/evo-mates/spec.md,
// FR-12): its seat's approval, secret or question shows as a card in the
// channel and is answered there, never in another window. The Mates window
// attaches the seat's engine while its card shows (`watchChat`).

import * as React from "react";
import { QuestionsPanel } from "@/features/chat";
import { ApprovalMessage } from "./approval-message";
import { MateFace } from "@/components/mate-face/mate-face";
import type { Mate } from "@/lib/mates";
import { PaneChatContext, useEngineStore } from "@/stores/engine-store";
import { NeedsYouFrame } from "./needs-you";
import { SecretCard } from "./secret-card";

/** One waiting mate's message or card, answered for its seat. */
function SeatCard({ mate, seat }: { mate: Mate; seat: string }) {
  const permission = useEngineStore((s) => s.runtimes[seat]?.transcript.permissions?.[0]);
  const [looked, setLooked] = React.useState(false);
  React.useEffect(() => {
    let gone = false;
    void useEngineStore
      .getState()
      .watchChat(seat)
      .finally(() => !gone && setLooked(true));
    return () => {
      gone = true;
      useEngineStore.getState().unwatchChat(seat);
    };
  }, [seat]);

  if (!permission) {
    return (
      <div className="flex justify-center px-6 py-1.5">
        <span className="flex items-center gap-2 rounded-full bg-amber-500/10 px-2.5 py-1 text-[12px] text-amber-700 dark:text-amber-300">
          <MateFace avatar={mate.avatar} size={18} mood="waiting" plate={false} label={mate.name} />
          {mate.name} needs you
          {looked ? "" : " · opening…"}
        </span>
      </div>
    );
  }
  // An approval is the mate's message in the feed with quick replies (FR-12).
  if (permission.kind !== "secret" && permission.kind !== "questions") {
    return (
      <div className="px-4 pt-2 pb-1">
        <ApprovalMessage key={permission.requestId} mate={mate} permission={permission} chat={seat} />
      </div>
    );
  }
  return (
    <div className="mx-auto w-full max-w-3xl px-4 py-1.5" data-mate-card>
      <PaneChatContext.Provider value={seat}>
        <NeedsYouFrame mate={mate} kind={permission.kind}>
          {permission.kind === "secret" ? (
            <SecretCard key={permission.requestId} mate={mate} permission={permission} chat={seat} />
          ) : (
            <QuestionsPanel key={permission.requestId} permission={permission} asker={mate.name} chat={seat} />
          )}
        </NeedsYouFrame>
      </PaneChatContext.Provider>
    </div>
  );
}

/** The messages and cards of the channel's mates that wait on the person. */
export function SeatCards({ waiting }: { waiting: { mate: Mate; seat: string }[] }) {
  return (
    <>
      {waiting.map(({ mate, seat }) => (
        <SeatCard key={seat} mate={mate} seat={seat} />
      ))}
    </>
  );
}

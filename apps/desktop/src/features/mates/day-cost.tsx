// The day's cost on a header (docs/features/evo-mates-team-work/spec.md,
// FR-10): read when the tooltip opens, never polled; no tooltip at zero.

import * as React from "react";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { matesApi } from "@/lib/mates";
import { dayCostLabel } from "./bubble-style";

/** `trigger` with "Today $0.42" (a mate) or "Today $0.31 in #launch" (a channel) on hover. */
export function DayCost({
  place,
  channel,
  trigger,
  children,
}: {
  place: string;
  channel?: string;
  trigger: React.ReactElement<Record<string, unknown>>;
  children: React.ReactNode;
}) {
  const [label, setLabel] = React.useState<string | null>(null);
  const [open, setOpen] = React.useState(false);
  return (
    <Tooltip
      open={open && label !== null}
      onOpenChange={(next) => {
        setOpen(next);
        if (next)
          void matesApi
            .costToday(place)
            .then((cost) => setLabel(dayCostLabel(cost, channel)))
            .catch(() => setLabel(null));
      }}
    >
      <TooltipTrigger render={trigger}>{children}</TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}

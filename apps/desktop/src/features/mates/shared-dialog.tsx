// A channel's Shared dialog (docs/features/evo-mates-team-work/spec.md,
// FR-15): the photos, files and links of its lines and threads.

import * as React from "react";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { useChannelStore } from "@/stores/channel-store";
import { sharedOfEntries } from "./shared-media";
import { SharedView } from "./shared-view";

const NO_ENTRIES: never[] = [];

export function SharedDialog({ chat, name, open, onOpenChange }: { chat: string; name: string; open: boolean; onOpenChange(open: boolean): void }) {
  const entries = useChannelStore((s) => s.entries[chat] ?? NO_ENTRIES);
  const media = React.useMemo(() => (open ? sharedOfEntries(entries) : { photos: [], files: [], links: [] }), [entries, open]);
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[80vh] max-w-lg overflow-y-auto">
        <DialogHeader>
          <DialogTitle>Shared in #{name}</DialogTitle>
          <DialogDescription>Pictures, files and links from its lines and threads, newest first.</DialogDescription>
        </DialogHeader>
        <SharedView media={media} />
      </DialogContent>
    </Dialog>
  );
}

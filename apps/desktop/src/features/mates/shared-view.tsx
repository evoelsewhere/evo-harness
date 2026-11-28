// Shared in this conversation (docs/features/evo-mates-team-work/spec.md,
// FR-15, FR-16): Photos, Files and Links of a mate's conversation (the
// profile's Shared tab, with its Folder) or a channel (its Shared dialog),
// each part with its count, newest first.

import * as React from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Link2Icon } from "lucide-react";
import { MateFace } from "@/components/mate-face/mate-face";
import { formatRelative } from "@/lib/format";
import { cn } from "@/lib/utils";
import { useMatesStore } from "@/stores/mates-store";
import { FileChip, Thumb } from "./attachment-views";
import { EmptyState } from "./empty-state";
import type { SharedItem, SharedMedia } from "./shared-media";

type Part = "photos" | "files" | "links" | "folder";

const LABEL: Record<Part, string> = { photos: "Photos", files: "Files", links: "Links", folder: "Folder" };
const EMPTY_TEXT: Record<Exclude<Part, "folder">, string> = {
  photos: "No pictures yet. Pictures you or a mate send show here.",
  files: "No files yet. Files you or a mate send show here.",
  links: "No links yet. Web links in messages show here.",
};

/** Who and when, under an item. */
function Byline({ item }: { item: SharedItem }) {
  const mates = useMatesStore((s) => s.mates);
  const mate = item.who === "you" ? null : mates.find((m) => m.id === item.who);
  return (
    <span className="flex min-w-0 items-center gap-1 text-[11px] text-muted-foreground">
      {mate && <MateFace avatar={mate.avatar} size={14} plate={false} label={mate.name} />}
      <span className="truncate">
        {mate ? mate.name : "You"} · {formatRelative(item.at)}
      </span>
    </span>
  );
}

export function SharedView({ media, folder }: { media: SharedMedia; folder?: React.ReactNode }) {
  const parts: Part[] = folder ? ["photos", "files", "links", "folder"] : ["photos", "files", "links"];
  const [part, setPart] = React.useState<Part>("photos");
  const count = (p: Part) => (p === "folder" ? null : media[p].length);
  return (
    <div className="flex flex-col gap-3">
      <div role="tablist" aria-label="Shared" className="flex rounded-full bg-muted p-0.5">
        {parts.map((p) => (
          <button
            key={p}
            type="button"
            role="tab"
            aria-selected={part === p}
            onClick={() => setPart(p)}
            className={cn(
              "flex h-7 min-w-0 flex-1 items-center justify-center gap-1 rounded-full px-2 text-[12px]",
              part === p ? "bg-background font-medium text-foreground shadow-sm" : "text-muted-foreground hover:text-foreground",
            )}
          >
            <span className="truncate">{LABEL[p]}</span>
            {count(p) !== null && <span className="text-[11px] tabular-nums opacity-70">{count(p)}</span>}
          </button>
        ))}
      </div>
      {part === "folder" ? (
        folder
      ) : media[part].length === 0 ? (
        <EmptyState compact text={EMPTY_TEXT[part]} />
      ) : part === "photos" ? (
        <div className="grid grid-cols-3 gap-1.5">
          {media.photos.map((item, i) => (
            <div key={`${item.key}:${i}`} className="flex min-w-0 flex-col gap-0.5">
              <div className="aspect-square overflow-hidden rounded-lg bg-muted [&_button]:block [&_button]:size-full [&_button]:rounded-lg [&_img]:size-full [&_img]:max-h-none! [&_img]:max-w-none! [&_img]:object-cover">
                {item.src.startsWith("data:") ? <Thumb src={item.src} size={120} /> : <Thumb path={item.src} size={120} />}
              </div>
              <Byline item={item} />
            </div>
          ))}
        </div>
      ) : part === "files" ? (
        <ul className="flex flex-col gap-1.5">
          {media.files.map((item, i) => (
            <li key={`${item.key}:${i}`} className="flex min-w-0 flex-col gap-0.5">
              <FileChip path={item.src} name={item.name} size={item.size} />
              <Byline item={item} />
            </li>
          ))}
        </ul>
      ) : (
        <ul className="flex flex-col gap-1">
          {media.links.map((item, i) => (
            <li key={`${item.key}:${i}`}>
              <button
                type="button"
                onClick={() => void openUrl(item.src)}
                className="flex w-full min-w-0 items-start gap-2 rounded-xl px-2 py-1.5 text-left transition-colors hover:bg-accent/60"
              >
                <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground">
                  <Link2Icon className="size-3.5" />
                </span>
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate text-[13px] text-foreground">{item.name}</span>
                  <Byline item={item} />
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

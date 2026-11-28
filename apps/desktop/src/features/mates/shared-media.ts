// Shared in this conversation (docs/features/evo-mates-team-work/spec.md,
// FR-15, FR-16): the photos, files and links of a mate's conversation or a
// channel, either side's, newest first. Each item keeps the message it came
// from, so a click can open it there. Pure: tested on its own.

import type { Turn } from "@/features/chat";
import type { ChannelEntry } from "@/lib/mates";
import { isPicture, picturesOf, sentFilesOf, splitMessage } from "./attachments";
import { parsePrompt } from "./message-markup";
import { isHiddenPrompt, isSilent } from "./hidden-prompts";

export interface SharedItem {
  /** A path, a data URL (a picture without a file) or a web address. */
  src: string;
  name: string;
  /** `you` or a mate's id. */
  who: string;
  at: number;
  /** The message it is in: a bubble key or a channel line's id. */
  key: string;
  size?: number;
}

export interface SharedMedia {
  photos: SharedItem[];
  files: SharedItem[];
  links: SharedItem[];
}

const URL_RE = /https?:\/\/[^\s<>"'`)\]]+/g;

/** The web links in `text` outside code, once each, without a closing full stop. */
export function linksIn(text: string): string[] {
  const prose = text.replace(/```[\s\S]*?```/g, " ").replace(/`[^`]*`/g, " ");
  const out: string[] = [];
  for (const match of prose.matchAll(URL_RE)) {
    const url = match[0].replace(/[.,;:!?]+$/, "");
    if (!out.includes(url)) out.push(url);
  }
  return out;
}

/** A path's last part. */
export function fileName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

function empty(): SharedMedia {
  return { photos: [], files: [], links: [] };
}

function addPath(out: SharedMedia, path: string, item: Omit<SharedItem, "src" | "name">) {
  (isPicture(path) ? out.photos : out.files).push({ ...item, src: path, name: fileName(path) });
}

function addLinks(out: SharedMedia, text: string, item: Omit<SharedItem, "src" | "name">) {
  for (const url of linksIn(text)) out.links.push({ ...item, src: url, name: url.replace(/^https?:\/\//, "").replace(/\/$/, "") });
}

function newestFirst(out: SharedMedia): SharedMedia {
  const sort = (items: SharedItem[]) => items.sort((a, b) => b.at - a.at);
  return { photos: sort(out.photos), files: sort(out.files), links: sort(out.links) };
}

/** A mate's conversation (FR-15): the person's attachments and links, the mate's files, pictures and links. */
export function sharedOfTurns(turns: Turn[], mate: string): SharedMedia {
  const out = empty();
  for (const turn of turns) {
    const base = turn.entryId ?? turn.id;
    if (!isHiddenPrompt(turn.prompt)) {
      const mine = { who: "you", at: turn.startedAt, key: `${base}:prompt` };
      const { text, files } = splitMessage(parsePrompt(turn.prompt).text);
      for (const image of turn.images ?? []) out.photos.push({ ...mine, src: image, name: "Picture" });
      for (const path of files) addPath(out, path, mine);
      addLinks(out, text, mine);
    }
    const theirs = { who: mate, at: turn.endedAt ?? turn.startedAt, key: `${base}:reply:0` };
    for (const file of sentFilesOf(turn)) (isPicture(file.path) ? out.photos : out.files).push({ ...theirs, src: file.path, name: file.name || fileName(file.path), size: file.size });
    for (const picture of picturesOf(turn)) out.photos.push({ ...theirs, src: picture, name: "Picture" });
    const said = turn.parts.flatMap((part) => (part.kind === "text" && !isSilent(part.text) ? [part.text] : [])).join("\n");
    addLinks(out, said, theirs);
  }
  return newestFirst(out);
}

/** A channel's lines, threads too (FR-15): messages, shares and hand-offs. */
export function sharedOfEntries(entries: ChannelEntry[]): SharedMedia {
  const out = empty();
  for (const entry of entries) {
    if (entry.kind === "message") {
      const item = { who: entry.author === "person" ? "you" : entry.author, at: entry.at, key: entry.id };
      const { text, files } = entry.author === "person" ? splitMessage(entry.text) : { text: entry.text, files: [] as string[] };
      const own = "files" in entry && Array.isArray((entry as { files?: unknown }).files) ? ((entry as { files: string[] }).files) : [];
      for (const path of [...files, ...own]) addPath(out, path, item);
      addLinks(out, text, item);
    } else if (entry.kind === "share") {
      const item = { who: entry.by, at: entry.at, key: entry.id };
      for (const path of entry.files ?? []) addPath(out, path, item);
      addLinks(out, entry.text, item);
    } else if (entry.kind === "handoff") {
      const item = { who: entry.from, at: entry.at, key: entry.message };
      for (const path of entry.files ?? []) addPath(out, path, item);
    }
  }
  return newestFirst(out);
}

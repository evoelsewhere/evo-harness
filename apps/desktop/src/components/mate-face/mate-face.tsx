// A mate's face (docs/features/evo-mates/spec.md, FR-33; ux.md 6): an
// open-bot-avatar character from Evo's own definitions on a round plate in
// the mate's hue. A small face (lists, rows) is a static SVG at rest and
// mounts the animated avatar only while the mate works or the face is
// hovered. A large `live` face (56 px and up: the greeting, the mate panel)
// idles all the time — breathing, blinking, eyes on the pointer — wears the
// fluffy finish unless the person chose flat, and reacts when clicked.
// Reduced motion keeps every face still.

import * as React from "react";
import { renderAvatarSvg, type AvatarState } from "open-bot-avatar";
import { mountAvatar, type MountedAvatar } from "open-bot-avatar/dom";
import { useTheme } from "@/components/theme-provider";
import { cn } from "@/lib/utils";
import { faceById } from "./faces";

/** A mate's face as its profile stores it. */
export interface MateAvatar {
  definition?: string;
  hue?: number;
  material?: "flat" | "fluffy";
  /** A picture the person chose instead of a face. */
  picture?: string;
}

/** What a mate is doing, in the roster's words (ux.md 4). */
export type MateMood = "idle" | "thinking" | "working" | "queued" | "waiting" | "error" | "done";

export function faceStateOf(mood: MateMood | undefined): AvatarState {
  switch (mood) {
    case "thinking":
      return "thinking";
    case "working":
      return "working";
    case "waiting":
      return "waiting";
    case "error":
      return "blocked";
    case "done":
      return "done";
    default:
      return "idle";
  }
}

/** From this size a live face idles, follows the pointer, wears fur and reacts to a click. */
export const LARGE_FACE = 56;

/** How long a click's reaction (the engine's `done`, happy) lasts. */
const REACTION_MS = 1600;

function reducedMotion(): boolean {
  return typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function hslToHex(h: number, s: number, l: number): string {
  const a = s * Math.min(l, 1 - l);
  const f = (n: number) => {
    const k = (n + h / 30) % 12;
    const c = l - a * Math.max(-1, Math.min(k - 3, 9 - k, 1));
    return Math.round(c * 255)
      .toString(16)
      .padStart(2, "0");
  };
  return `#${f(0)}${f(8)}${f(4)}`;
}

/** The body colour and the plate behind it, for a hue, in each theme. */
export function faceColors(hue: number, dark: boolean): { body: string; plate: string } {
  const h = ((hue % 360) + 360) % 360;
  return dark
    ? { body: hslToHex(h, 0.62, 0.62), plate: hslToHex(h, 0.28, 0.2) }
    : { body: hslToHex(h, 0.68, 0.52), plate: hslToHex(h, 0.7, 0.93) };
}

export function MateFace({
  avatar,
  size = 36,
  mood,
  live = false,
  label,
  className,
  plate: withPlate = true,
}: {
  avatar: MateAvatar | null | undefined;
  /** A round plate in the mate's colour behind the face; lists show the face bare. */
  plate?: boolean;
  size?: number;
  mood?: MateMood;
  /** Animate: the face moves while working, and follows the pointer when hovered. */
  live?: boolean;
  label?: string;
  className?: string;
}) {
  const { resolved } = useTheme();
  const { body, plate } = faceColors(avatar?.hue ?? 210, resolved === "dark");
  const definition = faceById(avatar?.definition);
  const large = size >= LARGE_FACE;
  const host = React.useRef<HTMLDivElement>(null);
  const mounted = React.useRef<MountedAvatar | null>(null);
  const [hovered, setHovered] = React.useState(false);
  const [reacting, setReacting] = React.useState(false);
  // A small face mounts the engine only while hovered; a picture never does.
  const animated = !avatar?.picture && (live || (hovered && !reducedMotion()));
  const busy = mood === "working" || mood === "thinking" || mood === "done";
  // A large face idles all the time; a small one moves while it has a reason to (ux.md 4).
  const moving = animated && (large || busy || hovered);
  const state = reacting ? "done" : faceStateOf(mood);
  const feeling = reacting ? "happy" : "neutral";
  // Fur only shows on a large live face; small ones stay flat.
  const material = large && live ? (avatar?.material ?? "fluffy") : "flat";

  React.useEffect(() => {
    if (!reacting) return;
    const timer = setTimeout(() => setReacting(false), REACTION_MS);
    return () => clearTimeout(timer);
  }, [reacting]);

  React.useEffect(() => {
    if (!animated || !host.current) return;
    mounted.current = mountAvatar(host.current, {
      definition,
      color: body,
      state,
      mood: feeling,
      material,
      still: !moving,
      followPointer: moving,
      label: "",
    });
    return () => {
      mounted.current?.destroy();
      mounted.current = null;
    };
    // Mounted once per face; options follow below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [animated, definition.id]);

  React.useEffect(() => {
    mounted.current?.update({ color: body, state, mood: feeling, material, still: !moving, followPointer: moving });
  }, [body, state, feeling, material, moving]);

  const svg = React.useMemo(
    () =>
      animated
        ? ""
        : // The face's own name is not the mate's: the plate carries the label.
          renderAvatarSvg(definition, { color: body, state, size: withPlate ? Math.round(size * 0.78) : size }).replace(
            /<title>[\s\S]*?<\/title>/g,
            "",
          ),
    [animated, definition, body, state, size, withPlate],
  );

  const inner = withPlate ? Math.round(size * 0.78) : size;
  return (
    <div
      role="img"
      aria-label={label}
      className={cn("relative inline-flex shrink-0 items-center justify-center overflow-hidden rounded-full", className)}
      style={{ width: size, height: size, background: withPlate ? plate : undefined }}
      onPointerEnter={() => setHovered(true)}
      onPointerLeave={() => setHovered(false)}
      // A large face reacts to a click (ux.md 6); the click still reaches whatever holds it.
      onClick={large && live && !avatar?.picture ? () => setReacting(true) : undefined}
    >
      {avatar?.picture ? (
        <img src={avatar.picture} alt="" className="size-full object-cover" draggable={false} />
      ) : animated ? (
        // Keys keep the two apart: the engine's destroy() empties its own host,
        // which must not be the element that now holds the SVG.
        <div key="live" ref={host} style={{ width: inner, height: inner }} />
      ) : (
        // A static SVG drawn by the avatar engine from Evo's own definition.
        <div key="still" style={{ width: inner, height: inner }} dangerouslySetInnerHTML={{ __html: svg }} />
      )}
    </div>
  );
}

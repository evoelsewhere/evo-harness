import * as React from "react";
import { renderAvatarSvg, type AvatarDefinition, type AvatarState } from "open-bot-avatar";
import { mountAvatar, type MountedAvatar } from "open-bot-avatar/dom";
import { faceById } from "@/components/mate-face/faces";
import { useTheme } from "@/components/theme-provider";
import { cn } from "@/lib/utils";
import { accentColors, useAppearanceStore } from "@/stores/appearance-store";
import { agentFace } from "./agent-icon";

// Evo's own face (docs/features/subagents-and-nested-sessions/spec.md, FR-26):
// the `general` agent's face (Pebble) in the person's accent colour, so the
// main agent looks like its subagents and follows Settings → Appearance.
//
// - `hero`: always moving, eyes on the pointer, fluffy, smiles when clicked
//   (the new chat screen).
// - `live`: moving in its `state` (a running turn, a waiting panel).
// - `still`: a static SVG that comes alive while hovered (lists).
//
// The engine's `blocked` state turns the body into a "!"; it is drawn in the
// error colour so a failed turn still reads as one.
//
// The new chat screen also shows two helpers beside Evo (`face`, `color`,
// `turn`), and a click on any of the three makes all smile (`cheer`).
//
// Reduced motion keeps every face still (the engine's `system` default, and
// no hover mounts).

export type EvoFaceMode = "hero" | "live" | "still";

/** `blocked` turns the body into a "!": it takes the error colour (DESIGN.md status red), not the accent. */
const ERROR_COLOR = "#e5484d";

/** How long a click's smile (the engine's `done`, happy) lasts. */
const REACTION_MS = 1600;

function reducedMotion(): boolean {
  return typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** The accent colour for the current theme, as the hex the engine takes. */
export function useEvoColor(): string {
  const { resolved } = useTheme();
  const accent = useAppearanceStore((s) => s.accent);
  const customAccent = useAppearanceStore((s) => s.customAccent);
  const colors = accentColors({ accent, customAccent });
  return resolved === "dark" ? colors.dark : colors.light;
}

const statics = new Map<string, string>();

function staticSvg(face: AvatarDefinition, color: string, state: AvatarState): string {
  const key = `${face.id}|${face.eyes.scale}|${color}|${state}`;
  let svg = statics.get(key);
  if (!svg) {
    svg = renderAvatarSvg(face, { color, state })
      .replace(/<title>[\s\S]*?<\/title>/g, "")
      .replace(/^<svg /, '<svg style="width:100%;height:100%;display:block" ');
    statics.set(key, svg);
  }
  return svg;
}

export function EvoFace({
  size,
  mode = "still",
  state = "idle",
  lookAt,
  label,
  className,
  face,
  color: tint,
  turn,
  cheer = 0,
  cheerDelay = 0,
  onCheer,
}: {
  /** Pixels. Under 32 the face is drawn as an icon: larger eyes, filling its box. */
  size: number;
  /** Another face than Evo's own (Pebble): a helper's, by its id in `mate-face/faces`. */
  face?: string;
  /** Its colour instead of the accent. */
  color?: string;
  /** Turned left or right (radians, + toward the right), e.g. toward the face beside it. */
  turn?: number;
  /** Smile whenever this number changes, after `cheerDelay` ms (one click cheers a group). */
  cheer?: number;
  cheerDelay?: number;
  /** A hero's click: cheer the group instead of smiling alone. */
  onCheer?: () => void;
  mode?: EvoFaceMode;
  state?: AvatarState;
  /** A fixed look (-1..1, x right, y down), e.g. down at a panel's buttons. */
  lookAt?: { x: number; y: number };
  /** Accessible name; without one the face is decorative. */
  label?: string;
  className?: string;
}) {
  const accent = useEvoColor();
  const color = state === "blocked" ? ERROR_COLOR : (tint ?? accent);
  const icon = size < 32;
  const definition = React.useMemo(() => (face ? faceById(face) : icon ? agentFace("general") : faceById("pebble")), [face, icon]);
  const view = turn ? { yaw: turn, pitch: 0 } : undefined;
  const host = React.useRef<HTMLDivElement>(null);
  const mounted = React.useRef<MountedAvatar | null>(null);
  const [hovered, setHovered] = React.useState(false);
  const [reacting, setReacting] = React.useState(false);
  const hero = mode === "hero";
  const animated = mode !== "still" || (hovered && !reducedMotion());
  const shown: AvatarState = reacting ? "done" : state;
  const mood = reacting ? "happy" : "neutral";
  const follow = !lookAt && (hero || hovered);
  const material = hero ? "fluffy" : "flat";
  const look = lookAt ?? null;

  React.useEffect(() => {
    if (!reacting) return;
    const timer = setTimeout(() => setReacting(false), REACTION_MS);
    return () => clearTimeout(timer);
  }, [reacting]);

  // A cheer of the group: smile in turn.
  React.useEffect(() => {
    if (!cheer) return;
    const timer = setTimeout(() => setReacting(true), cheerDelay);
    return () => clearTimeout(timer);
  }, [cheer, cheerDelay]);

  React.useEffect(() => {
    if (!animated || !host.current) return;
    mounted.current = mountAvatar(host.current, {
      definition,
      color,
      state: shown,
      mood,
      material,
      followPointer: follow,
      lookAt: look,
      view,
      label: "",
    });
    return () => {
      mounted.current?.destroy();
      mounted.current = null;
    };
    // Mounted once per face; options follow below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [animated, definition]);

  React.useEffect(() => {
    mounted.current?.update({ color, state: shown, mood, material, followPointer: follow, lookAt: look });
    // `look` is compared by value.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [color, shown, mood, material, follow, look?.x, look?.y]);

  return (
    <span
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      data-evo-face={mode}
      className={cn("relative inline-block shrink-0", className)}
      style={{ width: size, height: size }}
      onPointerEnter={() => setHovered(true)}
      onPointerLeave={() => setHovered(false)}
      onClick={hero ? () => (onCheer ? onCheer() : setReacting(true)) : undefined}
    >
      {/* An icon-size face fills its box like the icons beside it (agent-icon.tsx). Keys keep the
          engine's host apart from the SVG's element: its destroy() empties the host. */}
      {animated ? (
        <span key="live" ref={host} className={cn("absolute", icon ? "-inset-[12%]" : "inset-0")} />
      ) : (
        <span
          key="still"
          className={cn("absolute", icon ? "-inset-[12%]" : "inset-0")}
          dangerouslySetInnerHTML={{ __html: staticSvg(definition, color, state) }}
        />
      )}
    </span>
  );
}

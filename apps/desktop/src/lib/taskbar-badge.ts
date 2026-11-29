// A number on a window's taskbar or dock icon, shared by Evo Harness (what
// waits for the person; docs/features/notifications/spec.md, FR-15) and Evo
// Mates (unread places; evo-mates-messaging FR-16). macOS and Linux take the
// number; Windows takes an overlay picture, drawn here (a red circle with the
// number) and handed to the shell as RGBA pixels (`mates/badge.rs`).

import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { inTauri } from "@/lib/platform";

/** The overlay's side, as the shell expects it (`mates/badge.rs`). */
const SIDE = 32;

/** "9+" past nine. */
export function badgeText(count: number): string {
  return count > 9 ? "9+" : String(count);
}

function overlay(count: number): number[] | null {
  try {
    const canvas = document.createElement("canvas");
    canvas.width = SIDE;
    canvas.height = SIDE;
    const g = canvas.getContext("2d");
    if (!g) return null;
    g.fillStyle = "#e5484d";
    g.beginPath();
    g.arc(SIDE / 2, SIDE / 2, SIDE / 2, 0, Math.PI * 2);
    g.fill();
    g.fillStyle = "#ffffff";
    g.font = `600 ${count > 9 ? 15 : 19}px Geist, system-ui, sans-serif`;
    g.textAlign = "center";
    g.textBaseline = "middle";
    g.fillText(badgeText(count), SIDE / 2, SIDE / 2 + 1);
    return Array.from(g.getImageData(0, 0, SIDE, SIDE).data);
  } catch {
    return null;
  }
}

/** Show `count` on this window's icon; none at 0. */
export function setTaskbarBadge(count: number) {
  if (!inTauri) return;
  let label: string;
  try {
    label = getCurrentWindow().label;
  } catch {
    return;
  }
  void invoke("mates_set_badge", { window: label, count, rgba: count > 0 ? overlay(count) : null }).catch(() => undefined);
}

import { describe, expect, test } from "bun:test";
import type { Turn } from "@/features/chat";
import type { ChannelEntry } from "@/lib/mates";
import { linksIn, sharedOfEntries, sharedOfTurns } from "./shared-media";

// docs/features/evo-mates-team-work/spec.md (FR-15, FR-16).
const DAY = 86_400_000;

function turn(id: string, at: number, prompt: string, parts: Turn["parts"], images?: string[]): Turn {
  return { id, entryId: `e-${id}`, prompt, images, parts, status: "done", startedAt: at, endedAt: at + 1000, meta: {} } as Turn;
}

describe("shared in this conversation", () => {
  test("links: outside code, once, without a closing full stop", () => {
    expect(linksIn("See https://a.example/x. And `https://b.example` and https://a.example/x again")).toEqual(["https://a.example/x"]);
  });

  test("a picture sent last week is in Photos; files and links both ways", () => {
    const weekAgo = Date.now() - 7 * DAY;
    const sent = { kind: "tool", key: "t", name: "send_file", phase: "done", details: { externalToolResult: { isError: false, structuredContent: { files: [{ path: "C:/w/report.pdf", name: "report.pdf", size: 900 }] } } } };
    const turns = [
      turn("1", weekAgo, "Here is the mock\nhttps://design.example/board\n@C:/me/mock.png", [{ kind: "text", key: "x", text: "Thanks, sources: https://docs.example/a" }] as Turn["parts"], ["data:image/png;base64,AA"]),
      turn("2", Date.now(), "<evo-mates-heartbeat/>", [sent] as unknown as Turn["parts"]),
    ];
    const shared = sharedOfTurns(turns, "w");
    expect(shared.photos.map((p) => p.name)).toEqual(["Picture", "mock.png"]);
    expect(shared.photos[0]!.key).toBe("e-1:prompt");
    expect(shared.files).toEqual([expect.objectContaining({ name: "report.pdf", who: "w", size: 900, key: "e-2:reply:0" })]);
    expect(shared.links.map((l) => [l.who, l.name])).toEqual([
      ["w", "docs.example/a"],
      ["you", "design.example/board"],
    ]);
  });

  test("a channel's lines, shares and hand-offs, newest first", () => {
    const entries: ChannelEntry[] = [
      { kind: "message", id: "l1", author: "person", text: "Plan https://plan.example\n@C:/p/brief.docx", at: 1 },
      { kind: "share", id: "s1", by: "k", name: "Kai", from: "#research", text: "Paper", files: ["C:/k/chart.png"], at: 3 },
      { kind: "handoff", message: "l1", handoff: "tells", from: "m", fromName: "Mo", to: "l", toName: "Lin", text: "Shot", files: ["C:/m/shot.png"], at: 2 },
    ];
    const shared = sharedOfEntries(entries);
    expect(shared.photos.map((p) => [p.name, p.who])).toEqual([
      ["chart.png", "k"],
      ["shot.png", "m"],
    ]);
    expect(shared.files.map((f) => f.name)).toEqual(["brief.docx"]);
    expect(shared.links.map((l) => l.src)).toEqual(["https://plan.example"]);
  });
});

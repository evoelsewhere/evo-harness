// A search or page read the model maker ran itself shows as Evo's own web row
// (docs/features/web-search-and-fetch/spec.md, FR-11, FR-13).
import { describe, expect, test } from "bun:test";
import { transcriptFromMessages, type ToolPart } from "./transcript";

const assistant = (content: unknown[]) => ({
  role: "assistant",
  content,
  api: "anthropic-messages",
  provider: "anthropic",
  model: "claude-x",
  usage: { input: 1, output: 1, cacheRead: 0, cacheWrite: 0, totalTokens: 2, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
  stopReason: "stop",
  timestamp: 2,
});

describe("provider-run web tools", () => {
  test("a provider search is a finished web_search row with its sources", () => {
    const state = transcriptFromMessages([
      { role: "user", content: "news?", timestamp: 1 },
      assistant([
        {
          type: "serverTool",
          id: "srvtoolu_1",
          name: "web_search",
          input: { query: "rust 2026" },
          sources: [{ url: "https://example.com/a", title: "A" }],
          raw: [{ type: "server_tool_use" }],
        },
        { type: "text", text: "Found it." },
      ]),
    ] as any);
    const parts = state.turns[0].parts;
    const tool = parts.find((p) => p.kind === "tool") as ToolPart;
    expect(tool.name).toBe("web_search");
    expect(tool.phase).toBe("done");
    expect(tool.args).toEqual({ query: "rust 2026" });
    expect(tool.details?.results).toEqual([{ title: "A", url: "https://example.com/a", snippet: "" }]);
    // In the order the model produced them: the search, then the answer.
    expect(parts.map((p) => p.kind)).toEqual(["tool", "text"]);
  });

  test("a failed provider read is an error row", () => {
    const state = transcriptFromMessages([
      { role: "user", content: "read it", timestamp: 1 },
      assistant([{ type: "serverTool", id: "f1", name: "web_fetch", input: { url: "https://x.dev" }, error: "url_not_accessible" }]),
    ] as any);
    const tool = state.turns[0].parts.find((p) => p.kind === "tool") as ToolPart;
    expect(tool.name).toBe("web_fetch");
    expect(tool.phase).toBe("error");
    expect(tool.output).toContain("url_not_accessible");
  });
});

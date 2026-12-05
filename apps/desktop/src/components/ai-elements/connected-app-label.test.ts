// The transcript line of a Connected apps call (docs/features/connected-apps/spec.md, FR-19).
import { describe, expect, test } from "bun:test";
import { type ToolPart } from "@/features/chat/transcript";
import { connectedAppLabel, connectorCall, toolHeader, type AppNamer } from "./tool-labels";
import { connectorApp } from "@/lib/connected-apps";

const part = (name: string, args: unknown, phase: ToolPart["phase"] = "done"): ToolPart => ({
  kind: "tool",
  key: "call:k1",
  callId: "k1",
  name,
  args: args as any,
  argsText: "",
  phase,
  output: "",
  details: null,
  startedAt: 0,
  endedAt: 10,
});

describe("connected apps labels", () => {
  test("an app tool reads as Called <service> · <tool> (<account>)", () => {
    const args = { tools: [{ tool_slug: "GMAIL_SEND_EMAIL", connected_account_id: "work", arguments: { to: "a@example.com" } }] };
    expect(toolHeader(part("mcp__connected_apps__COMPOSIO_MULTI_EXECUTE_TOOL", args), false).label).toBe("Called Gmail · GMAIL_SEND_EMAIL (work)");
    expect(connectedAppLabel("COMPOSIO_MULTI_EXECUTE_TOOL", args, "running")).toBe("Calling Gmail · GMAIL_SEND_EMAIL (work)");
    const two = { tools: [{ tool_slug: "GITHUB_LIST_ISSUES" }, { tool_slug: "GITHUB_GET_REPO" }] };
    expect(connectedAppLabel("COMPOSIO_MULTI_EXECUTE_TOOL", two, "done")).toBe("Called Github · GITHUB_LIST_ISSUES +1");
  });

  test("through the search pair and for the meta-tools", () => {
    const args = { name: "mcp__connected_apps__COMPOSIO_MULTI_EXECUTE_TOOL", arguments: { tools: [{ tool_slug: "SLACK_POST_MESSAGE", account: "team" }] } };
    expect(toolHeader(part("mcp_call_tool", args), false).label).toBe("Called Slack · SLACK_POST_MESSAGE (team)");
    expect(connectedAppLabel("COMPOSIO_SEARCH_TOOLS", { queries: [{ use_case: "read my mail" }] }, "done")).toBe("Searched connected apps · read my mail");
    expect(connectedAppLabel("COMPOSIO_MANAGE_CONNECTIONS", { toolkits: ["notion"] }, "done")).toBe("Asked to connect · Notion");
    expect(connectedAppLabel("COMPOSIO_GET_TOOL_SCHEMAS", {}, "error")).toBe("Failed connected apps · get tool schemas");
  });

  test("other connectors keep their line", () => {
    expect(toolHeader(part("mcp__github__create_issue", {}), false).label).toBe("Called github · create_issue");
  });

  test("a connector reads by its app's name when one is known", () => {
    const names: AppNamer = (server, toolkit) => (server === "official_github" ? "GitHub" : toolkit === "gmail" ? "Gmail (Google)" : undefined);
    expect(toolHeader(part("mcp__official_github__create_issue", {}), false, names).label).toBe("Called GitHub · create_issue");
    expect(toolHeader(part("mcp__db__query", {}), false, names).label).toBe("Called db · query");
    const args = { tools: [{ tool_slug: "GMAIL_SEND_EMAIL" }] };
    expect(toolHeader(part("mcp__connected_apps__COMPOSIO_MULTI_EXECUTE_TOOL", args), false, names).label).toBe("Called Gmail (Google) · GMAIL_SEND_EMAIL");
  });

  test("the app is known while the call still streams", () => {
    const streaming = (name: string, argsText: string): ToolPart => ({ ...part(name, undefined, "preparing"), argsText });
    expect(connectorCall(streaming("mcp_call_tool", '{"name": "mcp__git'))).toBeUndefined();
    expect(toolHeader(streaming("mcp_call_tool", '{"name": "mcp__git'), true).label).toBe("Calling a connector");
    expect(connectorCall(streaming("mcp_call_tool", '{"name": "mcp__github__create_iss'))?.server).toBe("github");
    const multi = streaming("mcp__connected_apps__COMPOSIO_MULTI_EXECUTE_TOOL", '{"tools": [{"tool_slug": "GMAIL_SE');
    expect(connectorCall(multi)?.toolkit).toBe("gmail");
    expect(toolHeader(multi, true).label).toBe("Calling Gmail · GMAIL_SE");
    expect(connectorCall(streaming("mcp__connected_apps__COMPOSIO_MULTI_EXECUTE_TOOL", '{"tools": [{"tool_slug": "GMA'))?.toolkit).toBeUndefined();
  });

  test("the app behind a server", () => {
    const known = {
      builtins: [{ card: { id: "microsoft365", name: "Microsoft 365", logoSlug: "microsoft" } }] as any,
      providers: { official: [{ id: "github", name: "GitHub", composio: ["github"] }], zapier: {} } as any,
      toolkits: [{ slug: "googlecalendar", name: "Google Calendar" }] as any,
    };
    expect(connectorApp("official_github", undefined, known)).toEqual({ name: "GitHub", logo: "github" });
    expect(connectorApp("microsoft365", undefined, known)).toEqual({ name: "Microsoft 365", logo: "microsoft" });
    expect(connectorApp("zapier", undefined, known)).toEqual({ name: "Zapier", logo: "zapier" });
    expect(connectorApp("connected_apps", "googlecalendar", known)).toEqual({ name: "Google Calendar", logo: "googlecalendar" });
    expect(connectorApp("connected_apps", "gmail", known)).toEqual({ name: "Gmail", logo: "gmail" });
    expect(connectorApp("GitHub", undefined, known)).toEqual({ name: "GitHub", logo: "github" });
    expect(connectorApp("db", undefined, known)).toBeUndefined();
  });
});

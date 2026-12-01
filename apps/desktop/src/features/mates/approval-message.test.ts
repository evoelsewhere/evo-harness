// docs/features/evo-mates/spec.md (FR-12): a mate asks for approval in its own
// voice, with the action from Evo's request beside it.
import { describe, expect, test } from "bun:test";
import type { PermissionRequest } from "@/features/chat/transcript";
import { approvalWords } from "./approval-message";

const request = (approval?: PermissionRequest["approval"], title = "Run a command?"): PermissionRequest => ({
  requestId: "r",
  title,
  options: [{ title: "Allow" }, { title: "Deny" }],
  kind: "permission",
  approval,
});

describe("an approval in a mate's words", () => {
  test("says what it needs to do, in the first person", () => {
    expect(approvalWords(request({ kind: "command", tool: "bash" }))).toBe("I need to run a command:");
    expect(approvalWords(request({ kind: "edit", tool: "edit" }))).toBe("I need to change a file:");
  });

  test("names a helper and a script when the call came from one", () => {
    expect(approvalWords(request({ kind: "command", tool: "bash", agent: "explore-2" }))).toBe("My helper explore-2 needs to run a command:");
    expect(approvalWords(request({ kind: "command", tool: "bash", origin: "code" }))).toBe("I need to run a command from a script I wrote:");
  });

  test("an older prompt keeps its own title", () => {
    expect(approvalWords(request(undefined, "Open this link?"))).toBe("Open this link?");
  });
});

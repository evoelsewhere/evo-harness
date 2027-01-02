import { describe, expect, test } from "bun:test";
import { approvalKey, type ApprovalKeyPress } from "./approval-panel";

// docs/features/approval-modes/spec.md (FR-6): Enter allows once, Esc denies,
// but only for a key meant for the prompt.
const press = (key: string, more: Partial<ApprovalKeyPress> = {}): ApprovalKeyPress => ({
  key,
  modified: false,
  focus: "nowhere",
  activePane: true,
  ...more,
});

describe("keys of an approval prompt", () => {
  test("Enter allows and Esc denies with the focus in the panel or nowhere", () => {
    for (const focus of ["nowhere", "panel"] as const) {
      expect(approvalKey(press("Enter", { focus }))).toBe("allow");
      expect(approvalKey(press("Escape", { focus }))).toBe("deny");
    }
  });

  test("a focused button keeps its key: Enter on Deny does not allow", () => {
    expect(approvalKey(press("Enter", { focus: "button" }))).toBeUndefined();
    expect(approvalKey(press("Escape", { focus: "button" }))).toBeUndefined();
  });

  test("typing elsewhere (a commit message, a rename, another composer) answers nothing", () => {
    expect(approvalKey(press("Enter", { focus: "elsewhere" }))).toBeUndefined();
    expect(approvalKey(press("Escape", { focus: "elsewhere" }))).toBeUndefined();
  });

  test("only the active pane's prompt answers", () => {
    expect(approvalKey(press("Enter", { activePane: false }))).toBeUndefined();
    expect(approvalKey(press("Escape", { activePane: false }))).toBeUndefined();
  });

  test("a key with a modifier, and any other key, answers nothing", () => {
    expect(approvalKey(press("Enter", { modified: true }))).toBeUndefined();
    expect(approvalKey(press("Escape", { modified: true }))).toBeUndefined();
    expect(approvalKey(press("a"))).toBeUndefined();
  });
});

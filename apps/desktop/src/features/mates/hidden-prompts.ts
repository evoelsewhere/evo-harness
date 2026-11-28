// Prompts the person did not type: a heartbeat (evo-mates FR-64) and a new
// mate's greeting (FR-34). A conversation hides them, and search never
// lists them (docs/features/evo-mates-team-work/spec.md, FR-4). The shell's
// search (`src-tauri/src/mates/search.rs`, `HIDDEN_PROMPTS`) reads this
// file in a test, so the two lists stay one.

export const HIDDEN_PROMPT_TAGS = ["<evo-mates-heartbeat", "<evo-mates-hello>"] as const;

/** Whether `prompt` is one the person did not type. */
export function isHiddenPrompt(prompt: string): boolean {
  const start = prompt.trimStart();
  return HIDDEN_PROMPT_TAGS.some((tag) => start.startsWith(tag));
}

/** A mate's reply that says nothing (`NOTHING_TO_SAY`, FR-66). */
export function isSilent(text: string): boolean {
  return text.trim().replace(/^[.`*]+|[.`*]+$/g, "").toUpperCase() === "NOTHING_TO_SAY";
}

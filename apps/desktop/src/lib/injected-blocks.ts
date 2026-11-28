// What the app adds to a prompt the person typed, never their words: a
// context hook's `<hook-context>` block (crates/evo-engine/src/hooks.rs; a
// mate's recent-work brief rides in it, evo-mates FR-50) and the note on a
// browser tab included from the side panel (src-tauri/src/webbridge/panel.rs,
// `TAB_NOTE`). Wherever the person's prompt is shown or reused (a restored
// chat, quotes, forwards, shares, Saved, search, the "Started from" card)
// these go. The shell's search (`src-tauri/src/mates/search.rs`,
// `INJECTED_BLOCKS`) reads this file in a test, so the lists stay one.

export const INJECTED_BLOCKS = ["hook-context"] as const;

/** The start of the note on an included browser tab. */
export const TAB_NOTE_START = "[The person included a tab of their own browser: ";

/** `text` without the blocks and notes the app added to it. */
export function stripInjected(text: string): string {
  let out = text;
  for (const tag of INJECTED_BLOCKS) out = out.replace(new RegExp(`\\s*<${tag}>[\\s\\S]*?</${tag}>`, "g"), "");
  const note = out.lastIndexOf(`\n\n${TAB_NOTE_START}`);
  if (note >= 0 && out.trimEnd().endsWith("read it with the browser tools.]")) out = out.slice(0, note);
  return out.trimEnd();
}

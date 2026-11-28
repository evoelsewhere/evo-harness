// A reaction that answers a mate's question (docs/features/evo-mates-
// messaging/spec.md, FR-19 – FR-21): 👍 "Yes, go ahead.", 👎 "No, don't.",
// ❓ "I'm not sure; explain more."; the other reactions stay information.
// In a channel the coordinator decides whether the line is still an open
// question; in a mate's own conversation the window does.

import type { ReactionKind } from "@/lib/mates";
import { emojiOf, excerpt, REACTIONS } from "./message-markup";

const ANSWERS: Partial<Record<ReactionKind, string>> = {
  like: "Yes, go ahead.",
  dislike: "No, don't.",
  question: "I'm not sure; explain more.",
};

/** What a reaction answers to a question, or `null` for information only. */
export function reactionAnswer(kind: ReactionKind): string | null {
  return ANSWERS[kind] ?? null;
}

/** Offers that wait on the person without a "?" (e2e re-run 2, #1); the engine has the same list. */
const OFFERS = ["if you'd like", "if you would like", "if you want", "shall i", "should i", "want me to", "would you like", "let me know if", "bạn có muốn", "có cần", "nhé?", "nếu bạn muốn"];

/** Whether `text` asks something: a sentence ending in "?", or an offer, outside code. */
export function asksSomething(text: string): boolean {
  const prose = text.replace(/```[\s\S]*?```/g, " ").replace(/`[^`]*`/g, " ");
  const lower = prose.toLowerCase().replace(/[\u2018\u2019]/g, "'");
  return /\?(\s|$|["')\]*_])/.test(prose) || OFFERS.some((offer) => lower.includes(offer));
}

/**
 * What the person's answer by reaction shows: "👍 Yes, go ahead." without
 * the quote and the note that are there for the mate (e2e re-run 2, #2);
 * `null` when `text` is not one.
 */
export function answerDisplay(text: string): string | null {
  const match = /^\(reacted (\S+) to your question: "[\s\S]*"\)\s*([\s\S]*)$/.exec(text.trim());
  return match ? `${match[1]} ${match[2]}`.trim() : null;
}

/** Several numbered questions (FR-72): a reaction cannot answer them. */
export function numberedQuestions(text: string): boolean {
  const numbered = text.split("\n").filter((l) => /^\s*\d+[.)]\s/.test(l)).length;
  return numbered >= 2 && text.includes("?");
}

/** The person's answer by reaction in a mate's own conversation, as sent. */
export function answerPrompt(kind: ReactionKind, question: string): string {
  return `<evo-mates-answer reaction="${kind}"/>\n(reacted ${emojiOf(kind)} to your question: "${excerpt(question, 120)}") ${reactionAnswer(kind) ?? ""}`.trim();
}

/** A channel message that answers line `line` by reaction (the coordinator builds the words). */
export function channelAnswerPrompt(line: string, kind: ReactionKind): string {
  return `<evo-mates-reaction line="${line.replace(/"/g, "")}" reaction="${kind}"/>`;
}

const ANSWER_MARK = /^<evo-mates-answer reaction="([a-z]+)"\s*\/>\n?/i;

/** The reaction an answer came from, and its words. */
export function parseAnswer(prompt: string): { kind: ReactionKind | null; text: string } {
  const match = ANSWER_MARK.exec(prompt);
  if (!match) return { kind: null, text: prompt };
  return { kind: match[1] as ReactionKind, text: prompt.slice(match[0].length) };
}

/** The hover bar's reactions, with 👍 and 👎 first on a question (FR-21). */
export function reactionsFor(question: boolean): typeof REACTIONS {
  if (!question) return REACTIONS;
  const first = REACTIONS.filter((r) => r.kind === "like" || r.kind === "dislike");
  return [...first, ...REACTIONS.filter((r) => r.kind !== "like" && r.kind !== "dislike")];
}

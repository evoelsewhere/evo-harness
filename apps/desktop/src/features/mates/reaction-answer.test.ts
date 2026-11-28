import { describe, expect, test } from "bun:test";
import { answerDisplay, answerPrompt, asksSomething, channelAnswerPrompt, numberedQuestions, parseAnswer, reactionAnswer, reactionsFor } from "./reaction-answer";

// docs/features/evo-mates-messaging/spec.md (FR-19 – FR-21).
describe("a reaction answers a question", () => {
  test("👍 👎 ❓ answer; the others stay information", () => {
    expect(reactionAnswer("like")).toBe("Yes, go ahead.");
    expect(reactionAnswer("dislike")).toBe("No, don't.");
    expect(reactionAnswer("question")).toBe("I'm not sure; explain more.");
    expect(reactionAnswer("heart")).toBeNull();
    expect(reactionAnswer("laugh")).toBeNull();
    expect(reactionAnswer("emphasis")).toBeNull();
  });

  test("questions, and numbered ones that want a reply", () => {
    expect(asksSomething("Shall I ship it?")).toBe(true);
    expect(asksSomething("Done. Want the notes too? I can.")).toBe(true);
    expect(asksSomething("Done, see `a?b`.")).toBe(false);
    // Offers wait on the person too (e2e re-run 2, #1).
    expect(asksSomething("I can turn this into a checklist file if you'd like.")).toBe(true);
    expect(asksSomething("I can turn this into a checklist file if you\u2019d like.")).toBe(true);
    expect(asksSomething("Want me to book it")).toBe(true);
    expect(asksSomething("Mình gửi file luôn nhé?")).toBe(true);
    expect(asksSomething("Here is the plan.")).toBe(false);
    expect(numberedQuestions("Two things:\n1. Ship Friday?\n2. Tag it 4.14?")).toBe(true);
    expect(numberedQuestions("1. Done\n2. Done")).toBe(false);
  });

  test("the answer as sent and read back", () => {
    const prompt = answerPrompt("like", "Shall I ship it?");
    expect(prompt).toBe('<evo-mates-answer reaction="like"/>\n(reacted 👍 to your question: "Shall I ship it?") Yes, go ahead.');
    expect(parseAnswer(prompt)).toEqual({ kind: "like", text: '(reacted 👍 to your question: "Shall I ship it?") Yes, go ahead.' });
    expect(parseAnswer("plain").kind).toBeNull();
    expect(channelAnswerPrompt("r-1", "dislike")).toBe('<evo-mates-reaction line="r-1" reaction="dislike"/>');
    // The bubble shows the answer only (e2e re-run 2, #2).
    expect(answerDisplay('(reacted 👍 to your question: "Shall I (really) ship it?") Yes, go ahead.')).toBe("👍 Yes, go ahead.");
    expect(answerDisplay("plain words")).toBeNull();
  });

  test("👍 and 👎 come first on a question", () => {
    expect(reactionsFor(true).slice(0, 2).map((r) => r.kind)).toEqual(["like", "dislike"]);
    expect(reactionsFor(false)[0].kind).toBe("heart");
  });
});

import { describe, expect, test } from "bun:test";
import { mateMood, moodWord, seenNow, useMatesStore } from "./mates-store";
import { useEngineStore } from "./engine-store";
import { useSessionStore } from "./session-store";
import { matesApi, type Channel, type Mate } from "@/lib/mates";

// docs/features/evo-mates/spec.md (FR-6, FR-32); found playing a daily user
// and an offline one (qa-2026-11-28, B6, F4).
describe("a mate's state", () => {
  test("a last turn that failed reads Couldn't reply", () => {
    expect(mateMood(undefined, false, false, true)).toBe("error");
    expect(moodWord(mateMood(undefined, false, false, true))).toBe("Couldn't reply");
  });

  test("work and waiting win over an earlier failure", () => {
    expect(mateMood("working", false, false, true)).toBe("working");
    expect(mateMood("waiting", false, false, true)).toBe("waiting");
    expect(mateMood(undefined, true, false, true)).toBe("working");
  });
});

describe("a reply the person is looking at", () => {
  test("is read when its conversation is shown in a focused window", () => {
    expect(seenNow({ chat: "c", shown: "c", unread: true, focused: true })).toBe(true);
  });

  test("stays unread elsewhere or while the window is in the background", () => {
    expect(seenNow({ chat: "c", shown: "d", unread: true, focused: true })).toBe(false);
    expect(seenNow({ chat: "c", shown: "c", unread: true, focused: false })).toBe(false);
    expect(seenNow({ chat: "c", shown: "c", unread: true, focused: false, visible: false })).toBe(false);
    // On screen beside another window: seen (e2e finding 3).
    expect(seenNow({ chat: "c", shown: "c", unread: true, focused: false, visible: true })).toBe(true);
    expect(seenNow({ chat: "c", shown: "c", unread: false, focused: true })).toBe(false);
  });
});

// Product owner e2e (evo-mates-team-work): a channel made a moment ago is not
// in the chat list yet; opening it reads the list first, then selects it.
describe("opening a new channel", () => {
  test("reads the chat list when it lacks the channel's chat", async () => {
    const calls: string[] = [];
    const channel = { id: "ch-new", chatId: "chat-new", name: "Writer & Analyst", members: [] } as unknown as Channel;
    useMatesStore.setState({ channels: [channel] });
    useSessionStore.setState({
      sessions: [],
      archived: [],
      load: async () => {
        calls.push("load");
        useSessionStore.setState({ sessions: [{ id: "chat-new" }] as never });
      },
    } as never);
    useEngineStore.setState({
      selectSession: async (id: string) => {
        calls.push(`select ${id} known=${useSessionStore.getState().sessions.some((s) => s.id === id)}`);
      },
      request: async () => ({ entries: [] }),
    } as never);
    await useMatesStore.getState().openChannel("ch-new");
    expect(calls).toEqual(["load", "select chat-new known=true"]);
  });
});

// Found in the app (2026-12-01): a mate made just before a channel greeted
// in the channel, its hidden greeting shown raw. The greeting names the
// mate's chat, whatever is open once its engine is set up.
describe("a new mate's greeting", () => {
  test("goes to the mate's own chat even when the person opened another meanwhile", async () => {
    const mate = { id: "mate-new", chatId: "matechat-new", name: "Tester" } as unknown as Mate;
    const create = matesApi.create;
    matesApi.create = async () => mate;
    const sent: { text: string; chat?: string }[] = [];
    useMatesStore.setState({ mates: [] });
    useSessionStore.setState({ load: async () => undefined, sessions: [{ id: mate.chatId }] } as never);
    useEngineStore.setState({
      activeId: null,
      selectSession: async (id: string) => useEngineStore.setState({ activeId: id }),
      wakeEngine: async () => true,
      // While it sets up, the person opens a channel.
      whenSetUp: async () => useEngineStore.setState({ activeId: "channelchat-other" }),
      sendPrompt: async (text: string, _images?: unknown, chat?: string) => {
        sent.push({ text, chat: chat ?? useEngineStore.getState().activeId ?? undefined });
      },
    } as never);
    try {
      await useMatesStore.getState().create({ name: "Tester" });
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(sent).toHaveLength(1);
      expect(sent[0].chat).toBe(mate.chatId);
    } finally {
      matesApi.create = create;
    }
  });
});

// Messages that wait for a run, against a fake shell and engine.
import { afterAll, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";

class MemoryStorage {
  private data = new Map<string, string>();
  getItem = (key: string) => this.data.get(key) ?? null;
  setItem = (key: string, value: string) => void this.data.set(key, value);
  removeItem = (key: string) => void this.data.delete(key);
  clear = () => this.data.clear();
}
for (const name of ["localStorage", "sessionStorage"]) {
  Object.defineProperty(globalThis, name, { value: new MemoryStorage(), configurable: true, writable: true });
}

const { useEngineStore } = await import("./engine-store");

type Sent = { type: string; id: string; [key: string]: any };
/** The text and pictures of a `prompt` or `queue_message`. */
const content = (command: Sent) => {
  const blocks: any[] = command.contentBlocks ?? [{ type: "text", text: command.message }];
  return {
    text: blocks.filter((b) => b.type === "text").map((b) => b.text).join("\n"),
    images: blocks.filter((b) => b.type === "image").map((b) => b.data as string),
  };
};

/** One chat's engine: what it was sent, and its queue. */
class FakeEngine {
  sent: Sent[] = [];
  queue: { entryId: string; text: string; images: string[] }[] = [];
  /** A run that Stop can end. */
  running = true;
  /** Commands it answers with an error. */
  refuses = new Set<string>();

  answer(command: Sent): unknown {
    switch (command.type) {
      case "queue_message": {
        const entry = { entryId: `q${this.sent.length}`, ...content(command) };
        this.queue.push(entry);
        return { entryId: entry.entryId };
      }
      case "clear_queue":
        return { steering: this.queue.splice(0).map((m) => m.text), followUp: [] };
      case "abort": {
        // As the engine does: with no run there is nothing to stop, and the queue stays.
        const images = (m: { images: string[] }) => m.images.map((data) => ({ mediaType: "image/png", data }));
        const reclaimed = this.running ? this.queue.splice(0) : [];
        return { aborted: true, steer: reclaimed.map((m) => ({ text: m.text, images: images(m) })), followUp: [] };
      }
      case "cancel_queued": {
        const at = this.queue.findIndex((m) => m.entryId === command.entryId);
        if (at !== -1) this.queue.splice(at, 1);
        return { outcome: at === -1 ? "alreadyconsumed" : "cancelled" };
      }
      default:
        return {};
    }
  }

  prompts = () => this.sent.filter((m) => m.type === "prompt").map((m) => content(m).text);
}

let engines: Record<string, FakeEngine> = {};
/** The engine process whose lines count (engine/client.ts). */
let generation = 1;
const settled = () => new Promise((resolve) => setTimeout(resolve, 5));
/** What `chat`'s engine says on its own. */
const says = async (chat: string, message: object) => {
  await emit("engine://message", { chat, generation, message });
  await settled();
};
const store = () => useEngineStore.getState();
const queued = (chat: string) => (store().runtimes[chat].transcript.queued ?? []).map((item) => item.text);

beforeAll(async () => {
  // Installed after the import: the app's modules ask as they load whether they run in a window.
  const frame = (run: () => void) => setTimeout(run, 0);
  Object.assign(globalThis, {
    window: { crypto, dispatchEvent: () => true },
    document: { visibilityState: "hidden", hasFocus: () => false },
    requestAnimationFrame: frame,
    cancelAnimationFrame: clearTimeout,
  });
  mockIPC(
    (command, args: any) => {
      if (command === "engine_send") {
        const engine = engines[args.chat];
        const message = args.message as Sent;
        engine.sent.push(message);
        const reply = engine.refuses.has(message.type)
          ? { type: "response", id: message.id, command: message.type, success: false, error: "refused" }
          : { type: "response", id: message.id, command: message.type, success: true, data: engine.answer(message) };
        queueMicrotask(() => void emit("engine://message", { chat: args.chat, generation, message: reply }));
        return null;
      }
      if (command === "settings_all") return {};
      return /_list$|_running$/.test(command) ? [] : null;
    },
    { shouldMockEvents: true },
  );
  await store().connect();
});
afterAll(() => {
  for (const name of ["window", "document", "requestAnimationFrame", "cancelAnimationFrame"]) Reflect.deleteProperty(globalThis, name);
});

beforeEach(() => {
  engines = { a: new FakeEngine(), b: new FakeEngine() };
  const runtime = (chatId: string) => ({ chatId, status: "ready" as const, state: {}, transcript: { turns: [], busy: false }, lastActive: 0, restore: false });
  // From the start: other test files replace actions of this store.
  useEngineStore.setState({ ...useEngineStore.getInitialState(), activeId: "a", runtimes: { a: runtime("a"), b: runtime("b") }, ...runtime("a") });
});

describe("Compact session", () => {
  for (const [how, gone] of [
    ["stops", () => emit("engine://exit", { chat: "a", generation, code: 1 })],
    ["is replaced", () => emit("engine://state", { chat: "a", generation: ++generation, status: "starting", reason: "settings" })],
  ] as const) {
    test(`ends when the engine ${how}`, async () => {
      let done = false;
      void store().compact().then(() => (done = true));
      await settled();
      expect(store().compactingChats.a).toBe(true);
      await gone();
      await settled();
      expect(store().compactingChats.a).toBe(false);
      expect(done).toBe(true);
    });
  }
});

describe("messages left in the queue when a run ends", () => {
  /** `texts` wait for `a`'s run. */
  const waiting = async (...texts: string[]) => {
    await store().sendPrompt("first");
    for (const text of texts) await store().queueMessage(text, [], "steer");
  };
  const breakOff = async () => {
    await says("a", { type: "agent_settled", outcome: "failed", error: "overloaded" });
    await store().resendQueued();
    await settled();
  };

  test("are sent once, as one turn", async () => {
    await waiting("one", "two");
    await breakOff();
    expect(queued("a")).toEqual([]);
    expect(engines.a.prompts()).toEqual(["first", "one\n\ntwo"]);

    // The next run ends too: nothing is left to send.
    await breakOff();
    expect(engines.a.prompts()).toEqual(["first", "one\n\ntwo"]);
  });

  test("the agent had read after all are not sent again", async () => {
    await waiting("one", "two");
    engines.a.queue.shift();
    await breakOff();
    expect(queued("a")).toEqual([]);
    expect(engines.a.prompts()).toEqual(["first", "two"]);
  });

  test("stay in the list while the engine does not give them back", async () => {
    await waiting("one");
    engines.a.refuses.add("clear_queue");
    await breakOff();
    expect(queued("a")).toEqual(["one"]);
    expect(engines.a.prompts()).toEqual(["first"]);
  });

  test("of a pane without the focus leave the focused chat's alone", async () => {
    await waiting("for a");
    await store().sendPrompt("other", [], "b");
    useEngineStore.setState({ activeId: "b" });
    await store().queueMessage("for b", [], "steer");
    useEngineStore.setState({ activeId: "a" });
    await says("b", { type: "agent_settled", outcome: "completed" });
    await store().resendQueued("b");
    await settled();
    expect(engines.b.prompts()).toEqual(["other", "for b"]);
    expect(queued("b")).toEqual([]);
    expect(engines.a.prompts()).toEqual(["first"]);
    expect(queued("a")).toEqual(["for a"]);
  });
});

describe("between a run's last line and its settlement", () => {
  /** `a`'s run is over for the agent; the engine still takes the checkpoint. */
  const settling = async () => {
    await store().sendPrompt("first");
    await says("a", { type: "agent_end", messages: [] });
  };
  const settle = () => says("a", { type: "agent_settled", outcome: "completed", checkpoint: { id: "c-1", files: [] } });

  test("the chat is busy: a message waits and is sent once the engine is free", async () => {
    await settling();
    expect(store().transcript.busy).toBe(true);
    await store().queueMessage("second", [], "steer");
    await settle();
    expect(queued("a")).toEqual([]);
    expect(engines.a.prompts()).toEqual(["first", "second"]);
    // The checkpoint belongs to the turn that settled.
    expect(store().transcript.turns.map((turn) => turn.checkpoint?.id)).toEqual(["c-1", undefined]);
  });

  test("a stop gives back what waits: the engine has no run to stop any more", async () => {
    await settling();
    engines.a.running = false;
    await store().queueMessage("second", [], "steer");
    expect(await store().abort()).toEqual([{ text: "second", images: [] }]);
    await settle();
    expect(engines.a.prompts()).toEqual(["first"]);
  });
});

describe("a message whose chat is left while it is prepared", () => {
  test("waits in its own chat", async () => {
    await store().queueMessage("for b", [], "steer", "b");
    expect(queued("b")).toEqual(["for b"]);
    expect(engines.a.queue).toEqual([]);
  });

  test("an edit is sent in the chat it rewound", async () => {
    const turn = { id: "t1", entryId: "e1", parentId: null, prompt: "old", parts: [], status: "done" as const, startedAt: 1, meta: {} };
    const a = { ...store().runtimes.a, transcript: { turns: [turn], busy: false } };
    useEngineStore.setState({ runtimes: { ...store().runtimes, a }, transcript: a.transcript });
    const edit = store().editMessage("t1", "new");
    store().focusPane("b");
    await edit;
    expect(engines.a.sent.map((m) => m.type)).toContain("navigate");
    expect(engines.a.prompts()).toEqual(["new"]);
    expect(engines.b.prompts()).toEqual([]);
  });
});

describe("pictures of a waiting message", () => {
  const picture = (data: string) => ({ data, mimeType: "image/png" });

  test("come back with Stop, also of a message with only a picture", async () => {
    await store().sendPrompt("first");
    await store().queueMessage("look", [picture("AAAA")], "steer");
    await store().queueMessage("", [picture("BBBB")], "steer");
    expect(await store().abort()).toEqual([
      { text: "look", images: [picture("AAAA")] },
      { text: "", images: [picture("BBBB")] },
    ]);
  });

  test("come back with Stop while the run settles", async () => {
    await store().sendPrompt("first");
    engines.a.running = false;
    await store().queueMessage("", [picture("BBBB")], "steer");
    expect(await store().abort()).toEqual([{ text: "", images: [picture("BBBB")] }]);
  });

  test("are sent with their message when the run ends before it is read", async () => {
    await store().sendPrompt("first");
    await store().queueMessage("look", [picture("AAAA")], "steer");
    await store().queueMessage("", [picture("BBBB")], "steer");
    await says("a", { type: "agent_settled", outcome: "completed" });
    const last = engines.a.sent.filter((m) => m.type === "prompt").at(-1)!;
    expect(content(last)).toEqual({ text: "look", images: ["AAAA"] });
    expect(engines.a.queue).toMatchObject([{ text: "", images: ["BBBB"] }]);
    expect(store().transcript.queued).toMatchObject([{ text: "", images: ["data:image/png;base64,BBBB"] }]);
  });
});

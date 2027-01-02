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
/** One chat's engine: what it was sent, and its queue. */
class FakeEngine {
  sent: Sent[] = [];
  queue: { entryId: string; text: string }[] = [];
  /** Commands it answers with an error. */
  refuses = new Set<string>();

  answer(command: Sent): unknown {
    switch (command.type) {
      case "queue_message": {
        const entry = { entryId: `q${this.sent.length}`, text: command.message };
        this.queue.push(entry);
        return { entryId: entry.entryId };
      }
      case "clear_queue":
        return { steering: this.queue.splice(0).map((m) => m.text), followUp: [] };
      case "cancel_queued": {
        const at = this.queue.findIndex((m) => m.entryId === command.entryId);
        if (at !== -1) this.queue.splice(at, 1);
        return { outcome: at === -1 ? "alreadyconsumed" : "cancelled" };
      }
      default:
        return {};
    }
  }

  prompts = () => this.sent.filter((m) => m.type === "prompt").map((m) => m.message);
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
});

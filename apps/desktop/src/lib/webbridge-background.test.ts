// Evo Webbridge's service worker (extensions/evo-webbridge/background), against
// a fake browser: its tab groups (docs/features/browser-bridge/spec.md, FR-6 – FR-8)
// and the site permission set in the side panel (FR-12).
import { afterAll, beforeEach, expect, test } from "bun:test";

const later = <T,>(value: T) => new Promise<T>((resolve) => setTimeout(() => resolve(value), 1));
const event = () => {
  const listeners: ((...args: any[]) => unknown)[] = [];
  return { addListener: (listener: (...args: any[]) => unknown) => listeners.push(listener), fire: (...args: any[]) => Promise.all(listeners.map((run) => run(...args))) };
};

let session: Record<string, any> = {};
let tabs = new Map<number, { id: number; groupId: number; windowId: number; url: string }>();
let nextTab = 1;
let nextGroup = 100;
const toEvo: any[] = [];
const fromEvo = event();
const groupRemoved = event();
const fromPanel = event();
const nothing = async () => ({});

(globalThis as any).chrome = {
  storage: {
    session: {
      get: (key: string) => later(structuredClone({ [key]: session[key] })),
      set: (values: object) => later(void Object.assign(session, structuredClone(values))),
    },
    local: { get: () => later({ profile: "p1" }), set: () => later(undefined) },
  },
  action: { setBadgeText: nothing, setBadgeBackgroundColor: nothing },
  debugger: { onEvent: event(), onDetach: event() },
  runtime: {
    onConnect: event(),
    onStartup: event(),
    onMessage: fromPanel,
    sendMessage: nothing,
    getManifest: () => ({ version: "1" }),
    connectNative: () => ({ onMessage: fromEvo, onDisconnect: event(), postMessage: (message: any) => toEvo.push(message) }),
  },
  windows: { getLastFocused: () => later({ id: 1 }) },
  tabs: {
    onCreated: event(),
    onUpdated: event(),
    onRemoved: event(),
    get: (id: number) => later(tabs.get(id)),
    query: ({ groupId, active }: { groupId?: number; active?: boolean }) =>
      later(active ? [{ url: "https://example.com/page" }] : [...tabs.values()].filter((tab) => tab.groupId === groupId)),
    create: ({ url }: { url: string }) => {
      const tab = { id: nextTab++, groupId: -1, windowId: 1, url };
      tabs.set(tab.id, tab);
      return later(tab);
    },
    group: async ({ tabIds, groupId = nextGroup++ }: { tabIds: number[]; groupId?: number }) => {
      for (const id of tabIds) tabs.get(id)!.groupId = groupId;
      return later(groupId);
    },
  },
  tabGroups: {
    onRemoved: groupRemoved,
    get: (id: number) => later({ id, windowId: 1 }),
    update: () => later(undefined),
  },
};
const extension = "../../../../extensions/evo-webbridge/background";
const { connect, status } = await import(`${extension}/port.js`);
const { isEvoTab } = await import(`${extension}/groups.js`);
await connect();
await import(`${extension}/main.js`);
afterAll(() => void Reflect.deleteProperty(globalThis, "chrome"));

beforeEach(() => {
  session = {};
  tabs = new Map();
  toEvo.length = 0;
});

const open = (id: number, chat: string) => fromEvo.fire({ t: "open", id, url: "https://example.com", group: { chat, title: chat } });
const opened = () => toEvo.filter((message) => message.t === "result").map((message) => message.value.tab as number);

test("tabs opened at the same time for two chats both stay Evo's", async () => {
  await Promise.all([open(1, "a"), open(2, "b")]);
  expect(Object.keys(session.groups).sort()).toEqual(["a", "b"]);
  for (const tab of opened()) expect(await isEvoTab(tab)).toBe(true);
});

test("tabs opened at the same time for one chat share its group", async () => {
  await Promise.all([open(1, "a"), open(2, "a")]);
  expect(new Set([...tabs.values()].map((tab) => tab.groupId)).size).toBe(1);
  for (const tab of opened()) expect(await isEvoTab(tab)).toBe(true);
});

test("a group closed while another is made is forgotten, and the new one kept", async () => {
  await open(1, "a");
  const old = session.groups.a;
  await Promise.all([open(2, "b"), groupRemoved.fire({ id: old })]);
  expect(Object.keys(session.groups)).toEqual(["b"]);
});

/** What the side panel asks the worker; its answer. */
const panel = (request: object) => new Promise<any>((resolve) => void fromPanel.fire(request, {}, resolve));
const permission = async () => (await panel({ type: "site-info" })).permission;
const block = () => panel({ type: "set-site", site: "https://example.com", permission: "block" });

test("a site permission Evo does not get is refused, and the kept one stays", async () => {
  status.state = "evo-not-running";
  expect(await block()).toBe(false);
  expect(await permission()).toBe("ask");
});

test("a site permission sent to Evo is kept", async () => {
  status.state = "connected";
  expect(await block()).toBe(true);
  expect(toEvo).toEqual([{ t: "site", site: "https://example.com", permission: "block" }]);
  expect(await permission()).toBe("block");
});

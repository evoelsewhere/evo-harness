// Edits in the Files tool are saved or asked about, never dropped.
import { afterAll, beforeEach, describe, expect, test } from "bun:test";
import { history, undoDepth } from "@codemirror/commands";
import { EditorState } from "@codemirror/state";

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

/** A disk of one file, as the shell's file commands see it. */
const disk = { text: "old", mtime: 1, writes: [] as string[], onRead: () => {} };
const shell = async (command: string, args: { text?: string; expectedMtime?: number | null }) => {
  await Promise.resolve();
  if (command === "fs_read_file") {
    disk.onRead();
    return { kind: "text", text: disk.text, size: disk.text.length, mtime: disk.mtime, lossy: false };
  }
  if (command === "fs_stat") return { exists: true, dir: false, size: disk.text.length, mtime: disk.mtime };
  if (command === "fs_write_file") {
    if (args.expectedMtime != null && args.expectedMtime !== disk.mtime) throw new Error("conflict: changed");
    disk.text = args.text!;
    disk.writes.push(args.text!);
    return ++disk.mtime;
  }
  return null;
};

const { useFilesStore } = await import("../../stores/files-store");
const { saveEdits, unsavedAfterAutoSave } = await import("./close-files");
const { openingState } = await import("./code-editor");

const PATH = "/w/a.ts";
const file = () => useFilesStore.getState().files[PATH];
const open = (change: object = {}) =>
  useFilesStore.setState({
    autoSave: true,
    tabs: [PATH],
    active: PATH,
    files: {
      [PATH]: {
        path: PATH,
        content: { kind: "text", text: "old", size: 3, mtime: 1, lossy: false },
        loading: false,
        dirty: true,
        saving: false,
        conflict: false,
        revision: 1,
        ...change,
      },
    },
  });

beforeEach(() => {
  Object.defineProperty(globalThis, "window", {
    value: { __TAURI_INTERNALS__: { invoke: shell } },
    configurable: true,
    writable: true,
  });
  Object.assign(disk, { text: "old", mtime: 1, writes: [], onRead: () => {} });
  open();
});

afterAll(() => void Reflect.deleteProperty(globalThis, "window"));

describe("closing a file with unsaved edits", () => {
  test("Auto save on: the edits are saved first", async () => {
    expect(await unsavedAfterAutoSave([PATH], () => "typed")).toEqual([]);
    expect(disk.text).toBe("typed");
  });

  test("Auto save off: nothing is saved, the person is asked", async () => {
    useFilesStore.setState({ autoSave: false });
    expect(await unsavedAfterAutoSave([PATH], () => "typed")).toEqual([PATH]);
    expect(disk.writes).toEqual([]);
  });

  test("a file changed on disk is asked about, not overwritten", async () => {
    disk.mtime = 7;
    expect(await unsavedAfterAutoSave([PATH], () => "typed")).toEqual([PATH]);
    expect(file().conflict).toBe(true);
    expect(disk.text).toBe("old");
  });

  test("text typed during the save is saved too", async () => {
    let reads = 0;
    expect(await unsavedAfterAutoSave([PATH], () => (++reads === 1 ? "ty" : "typed"))).toEqual([]);
    expect(disk.writes).toEqual(["ty", "typed"]);
  });

  test("a save already running is not taken for a change by someone else", async () => {
    const running = useFilesStore.getState().save(PATH, "ty");
    expect(await saveEdits(PATH, () => "typed")).toBe(true);
    expect(await running).toBe(true);
    expect(disk.writes).toEqual(["ty", "typed"]);
  });
});

describe("unsaved edits of an open file", () => {
  test("coming back to the file keeps them, and their undo history", () => {
    const kept = EditorState.create({ extensions: [history()] }).update({ changes: { from: 0, insert: "typed" } }).state;
    const state = openingState(kept, "old", true, [history()]);
    expect(state.doc.toString()).toBe("typed");
    expect(undoDepth(state)).toBe(1);
    // Without unsaved edits, the text on disk wins.
    expect(openingState(kept, "new", false, []).doc.toString()).toBe("new");
  });

  test("opening it again after a failed save does not reload it", async () => {
    open({ error: "disk full" });
    await useFilesStore.getState().open(PATH);
    expect(file().dirty).toBe(true);
    expect(file().revision).toBe(1);
  });

  test("typing while a changed file is being read is a conflict, not lost", async () => {
    open({ dirty: false });
    Object.assign(disk, { text: "new", mtime: 2, onRead: () => useFilesStore.getState().markDirty(PATH, true) });
    await useFilesStore.getState().checkDisk(PATH);
    expect(file()).toMatchObject({ dirty: true, conflict: true, revision: 1 });
  });
});

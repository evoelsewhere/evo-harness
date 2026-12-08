import { describe, expect, test } from "bun:test";
import { deferredStorage, flushDeferredStorage } from "./deferred-storage";

function memory() {
  const map = new Map<string, string>();
  const writes: string[] = [];
  return {
    map,
    writes,
    storage: {
      getItem: (key: string) => map.get(key) ?? null,
      setItem: (key: string, value: string) => {
        writes.push(value);
        map.set(key, value);
      },
      removeItem: (key: string) => void map.delete(key),
    },
  };
}

describe("deferredStorage", () => {
  test("a save waits, reads see it at once, and a flush writes only the last value", () => {
    const target = memory();
    const storage = deferredStorage(() => target.storage)();
    storage.setItem("k", "1");
    storage.setItem("k", "2");
    expect(target.writes).toEqual([]);
    expect(storage.getItem("k")).toBe("2");
    flushDeferredStorage();
    expect(target.writes).toEqual(["2"]);
    expect(target.map.get("k")).toBe("2");
  });

  test("an unchanged value is not written again", () => {
    const target = memory();
    const storage = deferredStorage(() => target.storage)();
    storage.setItem("k", "same");
    flushDeferredStorage();
    storage.setItem("k", "same");
    flushDeferredStorage();
    expect(target.writes).toEqual(["same"]);
  });

  test("a removal waits too", () => {
    const target = memory();
    target.map.set("k", "old");
    const storage = deferredStorage(() => target.storage)();
    storage.removeItem("k");
    expect(storage.getItem("k")).toBeNull();
    expect(target.map.has("k")).toBe(true);
    flushDeferredStorage();
    expect(target.map.has("k")).toBe(false);
  });
});

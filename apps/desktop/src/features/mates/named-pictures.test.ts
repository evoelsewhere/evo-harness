// docs/features/evo-mates/spec.md (FR-82): a picture a mate's reply names by
// path shows under the reply, unless the turn sent it already.
import { describe, expect, test } from "bun:test";
import type { Turn } from "@/features/chat/transcript";
import { namedPictures } from "./thread-rows";

const turn = (text: string) => ({ parts: [{ kind: "text", key: "t", text }] }) as unknown as Pick<Turn, "parts">;

describe("pictures a reply names", () => {
  test("a saved picture named by path", () => {
    expect(namedPictures(turn("I saved a full moon at images/full-moon.jpg (1280×591, 136 KB)."), [])).toEqual(["images/full-moon.jpg"]);
  });

  test("only pictures, once each", () => {
    expect(namedPictures(turn("See `chart.png`, the report.pdf and chart.png again."), [])).toEqual(["chart.png"]);
  });

  test("not one the turn sent already", () => {
    const sent = [{ path: String.raw`C:\Users\me\images\full-moon.jpg`, name: "full-moon.jpg", size: 1 }];
    expect(namedPictures(turn("Saved at images/full-moon.jpg."), sent)).toEqual([]);
  });

  test("a reply that names no file has none", () => {
    expect(namedPictures(turn("The moon is full tonight."), [])).toEqual([]);
  });
});

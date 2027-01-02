import { expect, test } from "bun:test";
import { releaseAttachment, sentImageAttachment } from "./composer-input";

test("a picture taken back from the queue is an attachment again", async () => {
  const file = sentImageAttachment({ data: btoa("\x89PNG\x00\xff"), mimeType: "image/png" });
  expect(file.kind).toBe("image");
  expect(file.name).toMatch(/^Picture \d+\.png$/);
  expect(file.blob?.type).toBe("image/png");
  expect([...new Uint8Array(await file.blob!.arrayBuffer())]).toEqual([0x89, 0x50, 0x4e, 0x47, 0, 0xff]);
  releaseAttachment(file);
});

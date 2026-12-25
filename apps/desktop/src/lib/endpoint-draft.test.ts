import { describe, expect, test } from "bun:test";
import type { ProviderRow } from "@/engine/protocol";
import { addModels, draftOf, formOf, isChanged, newHeader, newModel, parseLimit, problemWith } from "./endpoint-draft";

const row = {
  id: "my-server",
  label: "My server",
  baseUrl: "http://localhost:8000/v1",
  api: "openai-responses",
  source: "own",
  endpoint: { hasKey: true, headers: ["X-Team"], models: [{ id: "big", contextWindow: 32000, reasoning: true, efforts: ["low"] }] },
} as unknown as ProviderRow;

const ready = () => ({ ...formOf(), name: "Mine", baseUrl: "http://localhost:8000/v1", models: [{ ...newModel(), id: "a" }] });

describe("endpoint form", () => {
  test("limits are read as people write them", () => {
    expect(["128000", "128 000", "128k", "1M", "1.5k", "", "  "].map(parseLimit)).toEqual([128000, 128000, 128000, 1000000, 1500, undefined, undefined]);
    expect(["0", "-1", "many", "1.5", "12kb"].map(parseLimit)).toEqual([null, null, null, null, null]);
  });

  test("saved secrets are neither shown nor sent, and are kept", () => {
    const form = formOf(row);
    expect(form.apiKey).toBe("");
    expect(form.headers[0]).toMatchObject({ name: "X-Team", value: "", saved: true });
    const draft = draftOf(form);
    expect("apiKey" in draft).toBe(false);
    expect(draft.headers).toEqual([{ name: "X-Team" }]);
    expect(problemWith(form, "save")).toBeUndefined();
  });

  test("a key is replaced, removed or left alone", () => {
    expect(draftOf({ ...formOf(row), apiKey: " k " }).apiKey).toBe("k");
    expect(draftOf({ ...formOf(row), removeKey: true }).apiKey).toBe("");
  });

  test("a form that was not touched has nothing to save", () => {
    const form = formOf(row);
    expect(isChanged(form, row)).toBe(false);
    expect(isChanged({ ...form, headers: [...form.headers, newHeader()], models: [...form.models, newModel()] }, row)).toBe(false);
    expect(isChanged({ ...form, name: "Other" }, row)).toBe(true);
    expect(isChanged({ ...form, headers: [{ ...form.headers[0], value: "new" }] }, row)).toBe(true);
    expect(isChanged(formOf())).toBe(true);
  });

  test("it says what is missing, and asks less for finding models", () => {
    expect(problemWith(formOf(), "find")).toContain("address");
    expect(problemWith({ ...ready(), name: "" }, "save")).toContain("name");
    expect(problemWith({ ...ready(), name: "" }, "test")).toBeUndefined();
    expect(problemWith({ ...ready(), models: [newModel()] }, "test")).toContain("model");
    expect(problemWith({ ...ready(), models: [] }, "find")).toBeUndefined();
    expect(problemWith({ ...ready(), headers: [{ ...newHeader(), name: "X" }] }, "find")).toContain("X");
    expect(problemWith({ ...ready(), headers: [{ ...newHeader(), value: "v" }] }, "find")).toContain("name");
    expect(problemWith({ ...ready(), models: [{ ...newModel(), id: "a", maxTokens: "lots" }] }, "save")).toContain("numbers");
  });

  test("found models join the list and typed ones keep their facts", () => {
    const form = addModels(
      { ...ready(), models: [{ ...newModel(), id: "a", contextWindow: "5k" }, newModel()] },
      [{ id: "A", contextWindow: 9 }, { id: "b", name: "B", contextWindow: 64000, vision: true, reasoning: true, efforts: ["high"] }],
    );
    expect(draftOf(form).models).toEqual([
      { id: "a", contextWindow: 5000, vision: false, reasoning: false },
      { id: "b", name: "B", contextWindow: 64000, vision: true, reasoning: true, efforts: ["high"] },
    ]);
  });
});

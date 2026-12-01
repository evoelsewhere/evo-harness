// docs/features/code-mode/spec.md (FR-23): a tool's own exposure wins over
// its connector's; the default is "code"; unknown values are dropped.
import { describe, expect, test } from "bun:test";
import { exposureMap, exposureOf, hasOwnExposure, withExposure } from "./connector-exposure";

describe("connector exposure", () => {
  test("a tool's own entry, then its connector's, then code", () => {
    const map = exposureMap({ gh: "deferred", "gh/create": "direct", db: "nonsense" });
    expect(map).toEqual({ gh: "deferred", "gh/create": "direct" });
    expect(exposureOf(map, "gh", "create")).toBe("direct");
    expect(exposureOf(map, "gh", "list")).toBe("deferred");
    expect(exposureOf(map, "gh")).toBe("deferred");
    expect(exposureOf(map, "db", "q")).toBe("code");
    expect(hasOwnExposure(map, "gh", "create")).toBe(true);
    expect(hasOwnExposure(map, "gh", "list")).toBe(false);
  });

  test("setting and clearing an entry", () => {
    const map = withExposure({}, "gh", "hidden");
    expect(map).toEqual({ gh: "hidden" });
    expect(withExposure(withExposure(map, "gh/x", "direct"), "gh/x", null)).toEqual({ gh: "hidden" });
    expect(exposureMap(null)).toEqual({});
  });
});

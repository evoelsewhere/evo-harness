// The API a `run_code` program sees (docs/features/code-mode/spec.md, FR-5,
// FR-6, FR-8). Runs before the program, over the only two host functions:
// __evo_call(name, argsJson) -> Promise<replyJson> and __evo_log(stream, text).
// The host sets __evo_catalog (the tools the program may call) first.
"use strict";
(() => {
  const hostCall = globalThis.__evo_call;
  const hostLog = globalThis.__evo_log;
  const hostExit = globalThis.__evo_exit;
  const catalog = Array.isArray(globalThis.__evo_catalog) ? globalThis.__evo_catalog : [];
  const spaces = Array.isArray(globalThis.__evo_namespaces) ? globalThis.__evo_namespaces : [];
  delete globalThis.__evo_call;
  delete globalThis.__evo_log;
  delete globalThis.__evo_exit;
  delete globalThis.__evo_catalog;
  delete globalThis.__evo_namespaces;

  const names = new Set(catalog.map((tool) => tool.name));
  // FR-25: a tool is called by its identifier, each character that cannot be
  // in one replaced by `_`; its own name works too.
  const identifier = (name) => {
    let id = String(name).replace(/[^A-Za-z0-9_$]/g, "_");
    if (id === "" || /^[0-9]/.test(id)) id = `_${id}`;
    return id;
  };
  const byName = new Map();
  for (const tool of catalog) {
    tool.id = identifier(tool.name);
    if (!byName.has(tool.name)) byName.set(tool.name, tool);
    if (!byName.has(tool.id)) byName.set(tool.id, tool);
  }
  const realName = (name) => {
    const tool = byName.get(String(name));
    return tool ? tool.name : String(name);
  };
  const show = (value) => {
    if (typeof value === "string") return value;
    if (value instanceof Error) return value.stack || String(value);
    try {
      const text = JSON.stringify(value);
      return text === undefined ? String(value) : text;
    } catch {
      return String(value);
    }
  };
  const print = (stream) => (...values) => hostLog(stream, values.map(show).join(" "));
  globalThis.console = Object.freeze({
    log: print(1),
    info: print(1),
    debug: print(1),
    warn: print(2),
    error: print(2),
  });

  // ── Output (FR-28) ────────────────────────────────────────────────────────
  /** Add a text item: strings as they are, other values as JSON. */
  globalThis.text = (value) => hostLog(3, show(value));
  const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
  const NOT_AN_IMAGE =
    "image() takes a base64 data: URL, { image_url } or an image block; remote URLs are not supported";
  const imageBlock = (value) => {
    let url = null;
    if (typeof value === "string") url = value;
    else if (value && typeof value === "object") {
      if (value.type === "image" && typeof value.data === "string" && typeof value.mimeType === "string") {
        return { data: value.data, mimeType: value.mimeType };
      }
      const given = value.image_url;
      if (typeof given === "string") url = given;
      else if (given && typeof given.url === "string") url = given.url;
    }
    const match = url === null ? null : /^data:([^;,]+);base64,([\s\S]*)$/.exec(url);
    if (!match) throw new TypeError(NOT_AN_IMAGE);
    return { data: match[2], mimeType: match[1] };
  };
  /** Add an image: a base64 data: URL, { image_url } or { type: "image", data, mimeType }. */
  globalThis.image = (value) => {
    const block = imageBlock(value);
    if (!IMAGE_TYPES.includes(block.mimeType)) {
      throw new TypeError(`image() supports PNG, JPEG, GIF and WebP images, not ${block.mimeType}`);
    }
    hostLog(4, JSON.stringify(block));
  };
  /** End the program successfully now. */
  globalThis.exit = () => hostExit();

  // ── Models (FR-32) ────────────────────────────────────────────────────────
  // Image generation through code-only tools; at most four calls at once,
  // the rest wait their turn. Provider errors come back as results.
  let modelCalls = 0;
  const modelQueue = [];
  const modelSlot = () =>
    modelCalls < 4 ? (modelCalls++, Promise.resolve()) : new Promise((resolve) => modelQueue.push(resolve));
  const modelDone = () => {
    const next = modelQueue.shift();
    if (next) next();
    else modelCalls--;
  };
  const modelCall = async (name, args) => {
    const site = callSite();
    await modelSlot();
    try {
      const reply = await raw(name, args);
      if (!reply.ok || !("value" in reply)) throw new ToolError(name, reply.text, reply, site);
      return reply.value;
    } finally {
      modelDone();
    }
  };
  const modelType = (type) => {
    if (type !== "chat" && type !== "image") throw new TypeError('models: the type is "chat" or "image"');
  };
  const listModels = (type, provider, available) => {
    modelType(type);
    const args = { type, available };
    if (provider !== undefined) args.provider = String(provider);
    return modelCall("model_list", args);
  };
  globalThis.models = Object.freeze({
    getModelsOfType: (type, provider) => listModels(type, provider, false),
    getAvailableOfType: (type, provider) => listModels(type, provider, true),
    getModelOfType: async (type, provider, id) => (await listModels(type, provider, false)).find((model) => model.id === id),
    generateImages: async (model, context, options) => {
      if (!model || typeof model.provider !== "string" || typeof model.id !== "string") {
        throw new TypeError("models.generateImages() takes a model with provider and id");
      }
      const args = { provider: model.provider, id: model.id, context: context || { input: [] } };
      if (options !== undefined) args.options = options;
      return modelCall("model_generate_images", args);
    },
  });

  // ── Stored values (FR-31) ─────────────────────────────────────────────────
  // The values of this chat's branch, as JSON text by key; writes go back to
  // the engine, which saves them when the program succeeds.
  const stored = new Map(Object.entries(globalThis.__evo_store || {}));
  delete globalThis.__evo_store;
  const MAX_VALUE = 256 * 1024;
  const MAX_TOTAL = 1024 * 1024;
  const STORE_HINT =
    "store() is for small state such as IDs or summaries. Show images with image(), keep large data in variables, or write it to a file with a tool.";
  globalThis.store = (key, value) => {
    if (typeof key !== "string") throw new TypeError("store() key must be a string");
    const named = `store(${JSON.stringify(key)})`;
    if (value === undefined) {
      stored.delete(key);
      hostLog(5, JSON.stringify([key, null]));
      return;
    }
    let text;
    try {
      text = JSON.stringify(value);
    } catch {
      text = undefined;
    }
    if (typeof text !== "string") throw new TypeError(`${named} value is not JSON-serializable`);
    if (text.length > MAX_VALUE) {
      throw new RangeError(`${named} value has ${text.length} characters of JSON, more than the limit of ${MAX_VALUE}. ${STORE_HINT}`);
    }
    let total = text.length;
    for (const [other, kept] of stored) if (other !== key) total += kept.length;
    if (total > MAX_TOTAL) {
      throw new RangeError(
        `store is full: stored values would exceed ${MAX_TOTAL} characters of JSON. Delete keys with store(key, undefined). ${STORE_HINT}`,
      );
    }
    stored.set(key, text);
    hostLog(5, JSON.stringify([key, text]));
  };
  /** A copy of a stored value, or undefined. */
  globalThis.load = (key) => {
    const text = stored.get(String(key));
    return text === undefined ? undefined : JSON.parse(text);
  };

  /** A tool call that failed, was blocked or was declined. Its stack is
   * where the program made the call: QuickJS keeps no frames across await. */
  class ToolError extends Error {
    constructor(tool, message, reply, site) {
      super(message);
      this.name = "ToolError";
      this.tool = tool;
      this.reply = reply;
      if (site) this.stack = `ToolError: ${message}\n${site}`;
    }
  }
  globalThis.ToolError = ToolError;
  /** The caller's frames, taken while the call is still synchronous. */
  const callSite = () => {
    const stack = new Error().stack || "";
    return stack
      .split("\n")
      .filter((line) => line.includes("code.js"))
      .join("\n");
  };

  async function raw(name, args) {
    if (args === undefined) args = {};
    if (args === null || typeof args !== "object" || Array.isArray(args)) {
      throw new TypeError(`${name}: arguments must be an object`);
    }
    return JSON.parse(await hostCall(String(name), JSON.stringify(args)));
  }

  // A call resolves to its tool's structured value when it has one (FR-27),
  // also when that value says the call failed (a non-zero exit, a
  // connector's isError); otherwise to its text, or rejects.
  function invoke(name, args) {
    const site = callSite();
    return raw(name, args).then((reply) => {
      if ("value" in reply && (reply.ok || reply.resolves)) return reply.value;
      if (!reply.ok) throw new ToolError(name, reply.text, reply, site);
      return reply.text;
    });
  }

  const list = () => catalog.map(({ name, description }) => ({ name, description }));
  const describe = (name) => {
    const tool = catalog.find((entry) => entry.name === name);
    if (!tool) throw new Error(`No tool named ${name} in this chat`);
    return tool;
  };
  globalThis.tools = new Proxy(Object.freeze(Object.create(null)), {
    get(_, prop) {
      if (prop === "list") return list;
      if (prop === "describe") return describe;
      if (prop === "call") return (name, args) => invoke(realName(name), args);
      if (typeof prop !== "string" || prop === "then") return undefined;
      return (args) => invoke(realName(prop), args);
    },
  });

  // ── Discovery (FR-26) ─────────────────────────────────────────────────────
  const sample = (tool) => tool.sample || tool.description || "";
  globalThis.ALL_TOOLS = Object.freeze(
    catalog.map((tool) => Object.freeze({ name: tool.id, description: sample(tool) })),
  );
  globalThis.describeTool = async (name) => {
    const tool = byName.get(String(name));
    return tool ? sample(tool) : undefined;
  };
  // A namespace answers to its name, its identifier, and both without `mcp__`.
  const spaceKeys = (name) => {
    const bare = name.replace(/^mcp__/, "");
    return [name, identifier(name), bare, identifier(bare)];
  };
  const spaceNames = [...new Set([...spaces.map((s) => s.name), ...catalog.map((t) => t.namespace).filter(Boolean)])];
  const findSpace = (name) => spaceNames.find((space) => spaceKeys(space).includes(String(name)));
  globalThis.describeNamespace = async (name) => {
    const space = findSpace(name);
    if (!space) return undefined;
    const about = spaces.find((s) => s.name === space) || {};
    const found = { name: space };
    if (about.description) found.description = about.description;
    if (about.instructions) found.instructions = about.instructions;
    found.tools = catalog.filter((tool) => tool.namespace === space).map((tool) => tool.id);
    return found;
  };

  // BM25 as pi's tool search ranks: k1 1.2, b 0.75; name terms weigh 3,
  // namespace terms 0.5; a whole local name in the query adds the query's
  // IDFs; an exact name first, then the most query terms covered, then score.
  const STOP = new Set(
    "a an and are as at be by for from in into is it its of on or that the this to with".split(" "),
  );
  const stem = (word) => {
    if (word.length > 5 && word.endsWith("ing")) return word.slice(0, -3);
    if (word.length > 4 && word.endsWith("ed")) return word.slice(0, -2);
    if (word.length > 4 && word.endsWith("es")) return word.slice(0, -2);
    if (word.length > 3 && word.endsWith("s") && !word.endsWith("ss")) return word.slice(0, -1);
    return word;
  };
  const words = (text) =>
    String(text || "")
      .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
      .toLowerCase()
      .split(/[^a-z0-9]+/)
      .filter((word) => word && !STOP.has(word))
      .map(stem);
  const localName = (tool) => (tool.namespace ? tool.name.slice(tool.namespace.length).replace(/^_+/, "") : tool.name);
  const schemaText = (tool) => {
    const properties = (tool.parameters && tool.parameters.properties) || {};
    return Object.entries(properties)
      .map(([key, field]) => `${key} ${(field && field.description) || ""}`)
      .join(" ");
  };
  let index = null;
  const buildIndex = () => {
    const docs = catalog.map((tool) => {
      const about = spaces.find((s) => s.name === tool.namespace) || {};
      return {
        tool,
        local: localName(tool),
        fields: [
          words(localName(tool)),
          words(`${tool.description || ""} ${schemaText(tool)}`),
          tool.namespace ? words(`${tool.namespace.replace(/^mcp__/, "")} ${about.description || ""} ${about.instructions || ""}`) : [],
        ],
      };
    });
    const averages = [0, 1, 2].map((f) => docs.reduce((sum, doc) => sum + doc.fields[f].length, 0) / Math.max(docs.length, 1) || 1);
    const frequency = new Map();
    for (const doc of docs) {
      for (const term of new Set(doc.fields.flat())) frequency.set(term, (frequency.get(term) || 0) + 1);
    }
    return { docs, averages, frequency };
  };
  globalThis.searchTools = async (query, options) => {
    const { limit = 8, namespace } = options || {};
    if (!Number.isInteger(limit) || limit < 1) throw new TypeError("searchTools() limit must be a positive integer");
    index = index || buildIndex();
    const terms = [...new Set(words(query))];
    const asked = String(query || "").trim().toLowerCase();
    const space = namespace === undefined ? undefined : findSpace(namespace);
    if (namespace !== undefined && !space) return [];
    const total = index.docs.length;
    const idf = (term) => {
      const df = index.frequency.get(term) || 0;
      return Math.log(1 + (total - df + 0.5) / (df + 0.5));
    };
    const weights = [3, 1, 0.5];
    const ranked = [];
    for (const doc of index.docs) {
      if (space && doc.tool.namespace !== space) continue;
      let score = 0;
      let covered = 0;
      for (const term of terms) {
        let hit = 0;
        doc.fields.forEach((field, f) => {
          const tf = field.filter((word) => word === term).length;
          if (!tf) return;
          const norm = (tf * 2.2) / (tf + 1.2 * (0.25 + (0.75 * field.length) / index.averages[f]));
          hit += weights[f] * norm;
        });
        if (hit > 0) {
          covered += 1;
          score += idf(term) * hit;
        }
      }
      const local = words(doc.local);
      if (local.length && local.every((word) => terms.includes(word))) {
        score += terms.reduce((sum, term) => sum + idf(term), 0);
      }
      const exact = [doc.tool.name, doc.tool.id, doc.local].some((name) => name.toLowerCase() === asked) ? 1 : 0;
      if (exact || covered) ranked.push({ doc, exact, covered, score });
    }
    ranked.sort(
      (a, b) => b.exact - a.exact || b.covered - a.covered || b.score - a.score || a.doc.tool.name.localeCompare(b.doc.tool.name),
    );
    return ranked.slice(0, limit).map(({ doc }) => ({ name: doc.tool.id, description: sample(doc.tool) }));
  };

  // ── Shell commands ────────────────────────────────────────────────────────
  const shell = names.has("bash") ? "bash" : names.has("powershell") ? "powershell" : null;
  const quote = (value) => {
    const text = String(value);
    if (shell === "powershell") return `'${text.replace(/'/g, "''")}'`;
    if (text !== "" && /^[A-Za-z0-9_\/.,:=@%+-]+$/.test(text)) return text;
    return `'${text.replace(/'/g, `'\\''`)}'`;
  };
  const exitCode = (reply) => {
    if (reply.ok) return 0;
    const match = /Command exited with code (-?\d+)\s*$/.exec(reply.text);
    return match ? Number(match[1]) : null;
  };
  const withoutStatus = (text) =>
    text.replace(/(\n\n)?Command exited with code -?\d+\s*$/, "").replace(/^\(no output\)$/, "");

  /** A shell command; it starts at once and is awaited like a promise of its text. */
  class Command {
    constructor(command, options) {
      if (!shell) throw new Error("This chat has no shell tool (bash or powershell).");
      this.command = command;
      this.site = callSite();
      const args = { command };
      if (options && options.timeout !== undefined) args.timeout = options.timeout;
      this.run = raw(shell, args);
    }
    async nothrow() {
      const reply = await this.run;
      return {
        exitCode: exitCode(reply),
        output: withoutStatus(reply.text),
        ok: reply.ok,
        // The shell tool cut its output: what is here is not all of it.
        truncated: Boolean(reply.details && reply.details.truncation && reply.details.truncation.truncated),
      };
    }
    async text() {
      const reply = await this.run;
      if (!reply.ok) throw new ToolError(shell, reply.text, reply, this.site);
      return withoutStatus(reply.text);
    }
    async json() {
      return JSON.parse(await this.text());
    }
    async lines() {
      return (await this.text()).split(/\r?\n/).filter((line) => line.length > 0);
    }
    then(resolve, reject) {
      return this.text().then(resolve, reject);
    }
    catch(reject) {
      return this.text().catch(reject);
    }
    finally(done) {
      return this.text().finally(done);
    }
  }

  const tag = (options) => (strings, ...values) => {
    if (!Array.isArray(strings) || !strings.raw) return new Command(String(strings), options);
    let command = strings[0];
    values.forEach((value, i) => {
      command += (Array.isArray(value) ? value.map(quote).join(" ") : quote(value)) + strings[i + 1];
    });
    return new Command(command, options);
  };
  const $ = tag(undefined);
  /** `$.timeout(600)\`npm test\``: the shell tool's timeout, in seconds. */
  $.timeout = (seconds) => tag({ timeout: seconds });
  $.shell = shell;
  globalThis.$ = $;

  /** Files under `dir` (relative paths, sorted), optionally ending in `ext`: one shell call. */
  globalThis.files = async (dir = ".", ext) => {
    const listing =
      shell === "powershell"
        ? await new Command(`Get-ChildItem -Recurse -File -Path ${quote(dir)} | Resolve-Path -Relative`)
        : await new Command(`find ${quote(dir)} -type f`);
    return listing
      .split(/\r?\n/)
      .filter(Boolean)
      .map((path) => path.replace(/\\/g, "/").replace(/^\.\//, ""))
      .filter((path) => !ext || path.endsWith(ext))
      .sort();
  };

  // ── File shortcuts: each is exactly one ordinary tool call ───────────────
  // read(path) gives the whole file. The read tool cuts a file at one page
  // (2000 lines or 50 KB) and ends the text with a "Use offset=N to continue"
  // notice; handing that back as the file would let write(path, await read(path))
  // save a cut file. So read on, page by page, and join the pages. A file that
  // cannot be read whole rejects. With offset or limit the program asked for a
  // range, and gets what the tool answers (FR-6).
  const MAX_PAGES = 64;
  const NOTICE = /\n\n\[[^\]\n]*Use offset=(\d+) to continue\.\]$/;
  async function readWhole(path, options) {
    const site = callSite();
    const fail = (message) => {
      throw new ToolError("read", message, null, site);
    };
    const pages = [];
    let offset = 1;
    for (let page = 1; page <= MAX_PAGES; page++) {
      const args = offset === 1 ? { ...options, path } : { ...options, path, offset };
      const reply = await raw("read", args);
      if (!reply.ok) throw new ToolError("read", reply.text, reply, site);
      const cut = reply.details && reply.details.truncation;
      if (cut && cut.first_line_exceeds_limit) {
        fail(
          `${path} cannot be read whole: line ${offset} is longer than one page of the read tool. ` +
            `Use $\`sed -n\` or read(path, { offset, limit }) for the rest.`,
        );
      }
      const next = cut && cut.truncated ? NOTICE.exec(reply.text) : null;
      if (!next) {
        pages.push(reply.text);
        return pages.join("\n");
      }
      pages.push(reply.text.slice(0, next.index));
      const following = Number(next[1]);
      if (!(following > offset)) fail(`${path} cannot be read whole: the read tool did not advance past line ${offset}.`);
      offset = following;
    }
    return fail(
      `${path} cannot be read whole: it is longer than ${MAX_PAGES} pages of the read tool. ` +
        `Read a range with read(path, { offset, limit }) or search it with $\`rg\`.`,
    );
  }
  globalThis.read = (path, options) => {
    const given = options || {};
    if (given.offset !== undefined || given.limit !== undefined) return invoke("read", { ...given, path });
    return readWhole(path, given);
  };
  globalThis.write = (path, content) => invoke("write", { path, content: String(content) });
  globalThis.edit = (path, oldText, newText) =>
    invoke("edit", {
      path,
      edits: Array.isArray(oldText) ? oldText : [{ oldText, newText }],
    });
  const needs = (tool, hint) => {
    if (!names.has(tool)) throw new Error(`${tool} is not a tool in this chat; ${hint}`);
  };
  globalThis.grep = (pattern, options) => {
    needs("grep", "use $`rg ...` instead");
    return invoke("grep", { ...(options || {}), pattern });
  };
  globalThis.glob = (pattern, options) => {
    needs("find", "use $`rg --files ...` instead");
    return invoke("find", { ...(options || {}), pattern });
  };
})();

//! What the agent is told about `run_code`, laid out as pi's codemode does
//! (docs/features/code-mode/spec.md, FR-18, FR-24, FR-25; pi's
//! `packages/coding-agent/src/extensions/codemode/tool.ts`): the intro and the
//! globals, then `Nested tools:` with one section per tool a program can call
//! that the model has no direct declaration of. A section is the tool's
//! description and a TypeScript declaration generated from its JSON Schema.
//! Sections share a token budget; what does not fit is found with
//! `searchTools()`. A tool the model does have gets a line saying what a
//! program's call to it resolves to.

use evo_ai::types::Tool;
use serde_json::{Map, Value};

use crate::tools::info::callable_from_code;

/// The intro and the globals: what a program is and what it has.
pub const DESCRIPTION: &str = "\
Run JavaScript that calls other tools, to do a whole multi-step task in one call and return a \
short summary: find, read, change, run the check and collect what your answer needs in the same \
program. The `code` is raw JavaScript (not JSON, no code fence), run as an async function body \
in a QuickJS sandbox: top-level `await` and `return` work. No Node, file system, network, or \
timers.
- `await tools.<name>({ ...args })` resolves to a string, or an object if the tool's declaration \
says so, and rejects with an Error on failure. A tool whose declaration returns an object \
resolves on failure too when it returned that object; check its fields. Calls still running when \
the script ends are cancelled. Up to 8 run at once (`Promise.all`).
- Optional first line: `// @options: {\"max_output_tokens\": 10000, \"timeout_ms\": 60000}`
- `text(value)`, `image(dataUrlOrImageBlock)`, `console.log(...)`, and top-level `return` add \
output; `exit()` ends the script. With several text items, each starts with a `==> text N/M <==` \
line, and `console` lines follow the other output in one `<console_output>` block. `image()` \
also saves the image to a temp file and the result names its path.
- `ALL_TOOLS`, `await searchTools(query, { limit?, namespace? })`, `await describeTool(name)`, \
`await describeNamespace(name)`: find unlisted tools, such as MCP tools.
- Shortcuts: $`cmd ${value}` runs the shell (values quoted; throws on a non-zero exit; .text() \
.lines() .json() .nothrow()); read(path) gives a whole file; write(path, text); edit(path, \
oldText, newText); files(dir, ext?) lists files.
Decide in code instead of printing samples to look at first. Example: const changed = []; for \
(const f of await files(\"src\", \".js\")) { const t = await read(f); if (t.includes(\"old\")) { \
await edit(f, \"old\", \"new\"); changed.push(f); } } return { changed, check: await $`sh \
scripts/check.sh`.nothrow() };
Calls are checked like direct calls (approvals, hooks, sandbox). Time limit: 10 min unless \
`timeout_ms` sets another.";

/// The same, with what holds in this build.
fn intro() -> String {
    if cfg!(feature = "full") {
        return DESCRIPTION.to_owned();
    }
    DESCRIPTION.replace(
        "(approvals, hooks, sandbox). Time limit: 10 min unless `timeout_ms` sets another.",
        "(hooks, limits, sandbox). A command's long output is cut: read its `full_output_path` \
         for all of it. Limits: 10 min, or up to 30 with `timeout_ms`; 30 s of computing; 500 \
         calls; 25000 output tokens.",
    )
}

/// The globals line for `store` / `load` (FR-31).
pub const STORE_LINE: &str =
    "- `store(key, value)` and `load(key)` keep JSON values across run_code calls.";

/// The globals line for `models` (FR-32).
pub const MODELS_LINE: &str = "- `models`: image generation. `await models.getAvailableOfType(\"image\")` \
lists the image models you can use; `await models.generateImages(model, { input: [{ type: \"text\", \
text }] }, { aspectRatio?, size? })` gives `{ output, stopReason, errorMessage? }`; show each image \
block of `output` with image().";

/// The declarations' token budget when the person has not set one (FR-25).
pub const DEFAULT_INLINE_BUDGET: usize = 3000;
/// Pi counts a token as four characters.
const CHARS_PER_TOKEN: usize = 4;

/// Nesting past this depth is `unknown`; it also ends `$ref` cycles.
const MAX_DEPTH: usize = 6;
/// A doc comment's most characters.
const DOC_CHARS: usize = 160;
/// An object whose fields have no docs stays on one line up to this width.
const INLINE_WIDTH: usize = 72;

/// A group of tools, such as one MCP server (FR-25, FR-26).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Namespace {
    pub name: String,
    pub description: Option<String>,
    pub instructions: Option<String>,
}

/// The namespace a tool belongs to: `mcp__<server>` for a connector tool.
pub fn namespace_of(name: &str) -> Option<String> {
    let rest = name.strip_prefix("mcp__")?;
    let server = rest.split("__").next().filter(|s| !s.is_empty())?;
    rest.contains("__").then(|| format!("mcp__{server}"))
}

/// A tool's name as a JavaScript identifier: each character that cannot be
/// in one becomes `_` (FR-25, pi's `toCodemodeIdentifier`).
pub fn identifier(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// What a program's call to the tool resolves to, as a TypeScript type
/// (FR-27).
pub fn returns(name: &str) -> &'static str {
    match name {
        "bash" | "powershell" => {
            "{ output: string; truncated: boolean; full_output_path?: string; full_output_error?: string; exit_code: number; wall_time_seconds: number }"
        }
        "read" => "string | { type: \"image\"; data: string; mimeType: string; note: string }",
        _ if name.starts_with("mcp__") => {
            "{ content: ({ type: \"text\"; text: string } | { type: \"image\"; data: string; mimeType: string })[]; structuredContent?: { [key: string]: unknown }; isError: boolean }"
        }
        _ => "string",
    }
}

/// The same, as pi's `describeOutput` says it in a sentence.
fn resolves_to(name: &str) -> &'static str {
    match name {
        "bash" | "powershell" => {
            "`{ output, truncated, full_output_path?, full_output_error?, exit_code, wall_time_seconds }`"
        }
        "read" => "a string, or `{ type: \"image\", data, mimeType, note }` for an image",
        _ if name.starts_with("mcp__") => "`{ content, structuredContent?, isError }`",
        _ => "a string",
    }
}

/// The line appended to a declared tool's description in the `on` style
/// (FR-24).
pub fn note(name: &str) -> String {
    format!(
        "\n\nCodemode: `tools.{}(args)` resolves to {}.",
        identifier(name),
        resolves_to(name)
    )
}

/// `declare const tools: { … }` with a method per tool a program may call;
/// empty when there is none.
pub fn render(tools: &[&Tool]) -> String {
    let methods: String = tools
        .iter()
        .filter(|tool| callable_from_code(&tool.name))
        .map(|tool| method(tool, true))
        .collect();
    if methods.is_empty() {
        String::new()
    } else {
        format!("declare const tools: {{\n{methods}}};")
    }
}

/// One tool's method: its doc comment (when `doc`) and signature.
fn method(tool: &Tool, doc: bool) -> String {
    let mut out = String::new();
    if doc {
        push_doc(&mut out, 1, &tool.description);
    }
    out.push_str(&format!(
        "  {}({}): Promise<{}>;\n",
        identifier(&tool.name),
        arguments(&tool.parameters.0),
        returns(&tool.name)
    ));
    out
}

/// What `describeTool()` gives and a section shows: the description, then
/// the declaration (pi's `renderToolSample`).
pub fn sample(tool: &Tool) -> String {
    format!(
        "{}\n\ncodemode tool declaration:\n```ts\ndeclare const tools: {{\n{}}};\n```",
        tool.description.trim(),
        method(tool, false)
    )
}

/// A tool's section in the description.
pub fn section(tool: &Tool) -> String {
    let id = identifier(&tool.name);
    let heading = if id == tool.name {
        format!("### `{id}`")
    } else {
        format!("### `{id}` (`{}`)", tool.name)
    };
    format!("{heading}\n{}", sample(tool))
}

/// A namespace (`None`: tools without one) and its tools' `(name, section)`.
type Group = (Option<String>, Vec<(String, String)>);

/// The whole description: [`DESCRIPTION`] with `extra` global lines, then
/// the sections of `listed` within `budget` tokens (`None`: all of them),
/// grouped by namespace (FR-25).
pub fn description(
    listed: &[&Tool],
    namespaces: &[Namespace],
    budget: Option<usize>,
    extra: &[&str],
) -> String {
    let mut intro = intro();
    for line in extra {
        let at = intro.find("\n- Shortcuts:").unwrap_or(intro.len());
        intro.insert_str(at, &format!("\n{line}"));
    }
    let mut tools: Vec<&Tool> = listed
        .iter()
        .copied()
        .filter(|tool| callable_from_code(&tool.name))
        .collect();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    tools.dedup_by(|a, b| a.name == b.name);
    if tools.is_empty() {
        return intro;
    }
    // Groups: tools without a namespace first, then namespaces by name.
    let mut groups: Vec<Group> = Vec::new();
    for tool in &tools {
        let space = namespace_of(&tool.name);
        let at = match groups.iter().position(|(name, _)| *name == space) {
            Some(at) => at,
            None => {
                groups.push((space.clone(), Vec::new()));
                groups.len() - 1
            }
        };
        groups[at].1.push((tool.name.clone(), section(tool)));
    }
    groups.sort_by(|a, b| match (&a.0, &b.0) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, _) => std::cmp::Ordering::Less,
        (_, None) => std::cmp::Ordering::Greater,
        (Some(a), Some(b)) => a.cmp(b),
    });
    // Pi's `selectCatalog`: groups take turns placing their cheapest
    // remaining section; a group whose next one does not fit stops.
    let cost = |text: &str| text.chars().count().div_ceil(CHARS_PER_TOKEN);
    let mut placed: Vec<Vec<bool>> = groups.iter().map(|(_, s)| vec![false; s.len()]).collect();
    if let Some(mut left) = budget {
        let mut open: Vec<bool> = vec![true; groups.len()];
        while open.iter().any(|o| *o) {
            for (at, (_, sections)) in groups.iter().enumerate() {
                if !open[at] {
                    continue;
                }
                let next = sections
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !placed[at][*i])
                    .min_by_key(|(_, (_, text))| cost(text));
                match next {
                    Some((i, (_, text))) if cost(text) <= left => {
                        left -= cost(text);
                        placed[at][i] = true;
                    }
                    _ => open[at] = false,
                }
            }
        }
    } else {
        placed = groups.iter().map(|(_, s)| vec![true; s.len()]).collect();
    }
    let mut parts = vec![intro, "Nested tools:".to_owned()];
    for (at, (space, sections)) in groups.iter().enumerate() {
        let shown = placed[at].iter().filter(|p| **p).count();
        if let Some(space) = space {
            let mut heading = format!("## {space}");
            if shown == 0 {
                heading.push_str(" (tools not listed)");
            } else if shown < sections.len() {
                heading.push_str(" (some tools not listed)");
            }
            let about = namespaces
                .iter()
                .find(|n| &n.name == space)
                .and_then(|n| n.description.clone())
                .filter(|d| !d.trim().is_empty());
            if let Some(about) = about {
                heading.push_str(&format!("\n{}", about.trim()));
            }
            parts.push(heading);
        }
        for (i, (_, text)) in sections.iter().enumerate() {
            if placed[at][i] {
                parts.push(text.clone());
            }
        }
    }
    if parts.len() == 2 {
        parts.pop();
    }
    parts.join("\n\n")
}

/// The description for a session whose listed tools are `tools`, with the
/// default budget (FR-25).
pub fn description_with(tools: &[&Tool]) -> String {
    description(tools, &[], Some(DEFAULT_INLINE_BUDGET), &[])
}

/// `args: {…}`, `args?: {…}` when every field is optional, or nothing for a
/// tool without fields.
fn arguments(schema: &Value) -> String {
    let has_fields = schema["properties"]
        .as_object()
        .is_some_and(|properties| !properties.is_empty());
    let open = !matches!(
        schema.get("additionalProperties"),
        None | Some(Value::Bool(false))
    );
    if !has_fields && !open {
        return String::new();
    }
    let optional = if required(schema).is_empty() { "?" } else { "" };
    let ty = Renderer { root: schema }.object(schema, 1, 0);
    format!("args{optional}: {ty}")
}

/// Turns schemas into TypeScript types; `root` is the tool's whole schema,
/// which `$ref`s point into.
struct Renderer<'a> {
    root: &'a Value,
}

impl Renderer<'_> {
    /// The type of `schema`, written at `indent` (two spaces each).
    fn ty(&self, schema: &Value, indent: usize, depth: usize) -> String {
        if depth > MAX_DEPTH {
            return "unknown".into();
        }
        let Some(map) = schema.as_object() else {
            return if schema == &Value::Bool(false) {
                "never"
            } else {
                "unknown"
            }
            .into();
        };
        let ty = self.base(map, schema, indent, depth);
        if map.get("nullable") == Some(&Value::Bool(true)) {
            union(vec![ty, "null".into()])
        } else {
            ty
        }
    }

    fn base(
        &self,
        map: &Map<String, Value>,
        schema: &Value,
        indent: usize,
        depth: usize,
    ) -> String {
        if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
            return match self.resolve(reference) {
                Some(target) => self.ty(target, indent, depth + 1),
                None => "unknown".into(),
            };
        }
        if let Some(value) = map.get("const") {
            return literal(value);
        }
        if let Some(values) = map.get("enum").and_then(Value::as_array) {
            return union(values.iter().map(literal).collect());
        }
        // Branches that only list required fields say nothing about the type.
        for keyword in ["anyOf", "oneOf"] {
            if let Some(branches) = map.get(keyword).and_then(Value::as_array) {
                let ty = union(
                    branches
                        .iter()
                        .map(|branch| self.ty(branch, indent, depth + 1))
                        .collect(),
                );
                if ty != "unknown" {
                    return ty;
                }
            }
        }
        if let Some(parts) = map.get("allOf").and_then(Value::as_array) {
            let parts: Vec<String> = parts
                .iter()
                .map(|part| self.ty(part, indent, depth + 1))
                .filter(|ty| ty != "unknown")
                .collect();
            if !parts.is_empty() {
                return parts
                    .iter()
                    .map(|part| parenthesized(part))
                    .collect::<Vec<_>>()
                    .join(" & ");
            }
        }
        match map.get("type") {
            Some(Value::String(name)) => self.named(name, map, schema, indent, depth),
            Some(Value::Array(names)) => union(
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|name| self.named(name, map, schema, indent, depth))
                    .collect(),
            ),
            _ if map.contains_key("properties") || map.contains_key("additionalProperties") => {
                self.object(schema, indent, depth)
            }
            _ if map.contains_key("items") || map.contains_key("prefixItems") => {
                self.array(map, indent, depth)
            }
            _ => "unknown".into(),
        }
    }

    /// The type for one JSON Schema `type` name.
    fn named(
        &self,
        name: &str,
        map: &Map<String, Value>,
        schema: &Value,
        indent: usize,
        depth: usize,
    ) -> String {
        match name {
            "string" => "string".into(),
            "number" | "integer" => "number".into(),
            "boolean" => "boolean".into(),
            "null" => "null".into(),
            "array" => self.array(map, indent, depth),
            "object" => self.object(schema, indent, depth),
            _ => "unknown".into(),
        }
    }

    /// `T[]`, or a tuple for `prefixItems` or a list of `items`.
    fn array(&self, map: &Map<String, Value>, indent: usize, depth: usize) -> String {
        let tuple = map
            .get("prefixItems")
            .or_else(|| map.get("items").filter(|items| items.is_array()))
            .and_then(Value::as_array);
        if let Some(items) = tuple {
            let items: Vec<String> = items
                .iter()
                .map(|item| self.ty(item, indent, depth + 1))
                .collect();
            return format!("[{}]", items.join(", "));
        }
        match map.get("items") {
            Some(items) => format!("{}[]", parenthesized(&self.ty(items, indent, depth + 1))),
            None => "unknown[]".into(),
        }
    }

    /// A type literal: one field per property, `?` unless required, and an
    /// index signature for `additionalProperties`.
    fn object(&self, schema: &Value, indent: usize, depth: usize) -> String {
        let required = required(schema);
        let mut fields: Vec<(String, String)> = Vec::new();
        for (name, property) in schema["properties"].as_object().into_iter().flatten() {
            let optional = if required.contains(&name.as_str()) {
                ""
            } else {
                "?"
            };
            let ty = self.ty(property, indent + 1, depth + 1);
            let doc = property["description"]
                .as_str()
                .map(summary)
                .unwrap_or_default();
            fields.push((doc, format!("{}{optional}: {ty}", key(name))));
        }
        let rest = match schema.get("additionalProperties") {
            Some(Value::Bool(true)) => Some("unknown".to_owned()),
            Some(extra @ Value::Object(_)) => Some(self.ty(extra, indent + 1, depth + 1)),
            None if fields.is_empty() => Some("unknown".to_owned()),
            _ => None,
        };
        if let Some(ty) = rest {
            fields.push((String::new(), format!("[key: string]: {ty}")));
        }
        if fields.is_empty() {
            return "{}".into();
        }
        if fields
            .iter()
            .all(|(doc, line)| doc.is_empty() && !line.contains('\n'))
        {
            let lines: Vec<&str> = fields.iter().map(|(_, line)| line.as_str()).collect();
            let inline = format!("{{ {} }}", lines.join("; "));
            if inline.chars().count() <= INLINE_WIDTH {
                return inline;
            }
        }
        let pad = "  ".repeat(indent + 1);
        let mut out = String::from("{\n");
        for (doc, line) in &fields {
            if !doc.is_empty() {
                out.push_str(&format!("{pad}/** {doc} */\n"));
            }
            out.push_str(&format!("{pad}{line};\n"));
        }
        out.push_str(&"  ".repeat(indent));
        out.push('}');
        out
    }

    /// The schema a local `$ref` (`#/$defs/Name`, `#/definitions/Name`)
    /// points to.
    fn resolve(&self, reference: &str) -> Option<&Value> {
        let pointer = reference.strip_prefix('#')?;
        self.root.pointer(pointer)
    }
}

/// The names in the schema's `required` list.
fn required(schema: &Value) -> Vec<&str> {
    schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// `a | b` with repeats dropped; anything joined with `unknown` is `unknown`.
fn union(parts: Vec<String>) -> String {
    let mut seen: Vec<String> = Vec::new();
    for part in parts {
        if part == "unknown" {
            return part;
        }
        if !seen.contains(&part) {
            seen.push(part);
        }
    }
    if seen.is_empty() {
        "unknown".into()
    } else {
        seen.join(" | ")
    }
}

/// `(a | b)` when a union or intersection is an array element or part of an
/// intersection.
fn parenthesized(ty: &str) -> String {
    let mut depth = 0i32;
    let mut quoted = false;
    let mut escaped = false;
    let mut joined = false;
    for c in ty.chars() {
        if quoted {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => depth -= 1,
            '|' | '&' if depth == 0 => joined = true,
            _ => {}
        }
    }
    if joined {
        format!("({ty})")
    } else {
        ty.to_owned()
    }
}

/// A `const` or `enum` value as a TypeScript literal type.
fn literal(value: &Value) -> String {
    match value {
        Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null => value.to_string(),
        _ => "unknown".into(),
    }
}

/// A field or method name, quoted when it is not an identifier.
fn key(name: &str) -> String {
    let mut chars = name.chars();
    let identifier = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if identifier {
        name.to_owned()
    } else {
        Value::String(name.to_owned()).to_string()
    }
}

/// `/** … */` at `indent` with the first sentence of `text`, if any.
fn push_doc(out: &mut String, indent: usize, text: &str) {
    let doc = summary(text);
    if !doc.is_empty() {
        out.push_str(&format!("{}/** {doc} */\n", "  ".repeat(indent)));
    }
}

/// The first sentence of the first paragraph, on one line, at most
/// [`DOC_CHARS`] characters, safe inside a block comment.
fn summary(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let paragraph = text
        .split("\n\n")
        .map(str::trim)
        .find(|part| !part.is_empty())
        .unwrap_or("");
    let line = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
    let sentence = first_sentence(&line);
    let mut doc: String = sentence.chars().take(DOC_CHARS).collect();
    if sentence.chars().count() > DOC_CHARS {
        doc = format!("{}…", doc.trim_end());
    }
    doc.replace("*/", "*\\/")
}

/// Up to the first `.`, `!` or `?` followed by a space and a capital letter,
/// not counting abbreviations such as "e.g.".
fn first_sentence(line: &str) -> &str {
    let bytes = line.as_bytes();
    for (at, c) in line.char_indices() {
        if !matches!(c, '.' | '!' | '?') {
            continue;
        }
        let next_is_capital = bytes.get(at + 1) == Some(&b' ')
            && bytes.get(at + 2).is_some_and(u8::is_ascii_uppercase);
        if !next_is_capital {
            continue;
        }
        let word = line[..at].rsplit(' ').next().unwrap_or("");
        if ["e.g", "i.e", "etc", "vs"].contains(&word.to_ascii_lowercase().as_str()) {
            continue;
        }
        return &line[..=at];
    }
    line
}

/// The most bytes the declarations of the engine's own tools may take.
#[cfg(test)]
const DECLARATIONS_BUDGET: usize = 8_000;

#[cfg(test)]
mod tests {
    use super::*;
    use evo_ai::types::Schema;
    use serde_json::json;

    fn tool(name: &str, description: &str, parameters: Value) -> Tool {
        Tool {
            name: name.into(),
            description: description.into(),
            parameters: Schema::new(parameters),
            constrained_sampling: None,
        }
    }

    // FR-18: each JSON Schema form becomes its TypeScript type.
    #[test]
    fn each_schema_form_becomes_its_typescript_type() {
        let edit = tool(
            "edit_many",
            "Edit files in place. Each edit replaces text.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File to change. Relative to the project." },
                    "edits": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": { "oldText": { "type": "string" }, "newText": { "type": "string" } },
                            "required": ["oldText", "newText"]
                        }
                    },
                    "mode": { "enum": ["replace", "append"] },
                    "count": { "type": "integer" },
                    "dry": { "type": "boolean", "default": false },
                    "tags": { "type": ["string", "null"] },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "pair": { "type": "array", "prefixItems": [{ "type": "string" }, { "type": "number" }] },
                    "either": { "anyOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" } }] },
                    "level": { "const": 2 },
                    "any": {}
                },
                "required": ["path", "edits"]
            }),
        );
        assert_eq!(
            render(&[&edit]),
            "declare const tools: {
  /** Edit files in place. */
  edit_many(args: {
    /** File to change. */
    path: string;
    edits: { oldText: string; newText: string }[];
    mode?: \"replace\" | \"append\";
    count?: number;
    dry?: boolean;
    tags?: string | null;
    env?: { [key: string]: string };
    pair?: [string, number];
    either?: string | string[];
    level?: 2;
    any?: unknown;
  }): Promise<string>;
};"
        );
    }

    // FR-18, FR-12: quoted names, no or optional arguments, excluded tools.
    #[test]
    fn names_and_arguments_follow_the_tool() {
        let issue = tool(
            "mcp__gh__create-issue",
            "Create an issue",
            json!({ "type": "object", "properties": { "title": { "type": "string" } }, "required": ["title"] }),
        );
        let docs = tool("docs", "", json!({ "type": "object" }));
        let find = tool(
            "find",
            "Find files.\n\nMore text.",
            json!({ "type": "object", "properties": { "pattern": { "type": "string" } } }),
        );
        let ask = tool("ask_user", "Ask.", json!({ "type": "object" }));
        assert_eq!(
            render(&[&issue, &docs, &find, &ask]),
            format!(
                "declare const tools: {{
  /** Create an issue */
  mcp__gh__create_issue(args: {{ title: string }}): Promise<{}>;
  docs(): Promise<string>;",
                returns("mcp__gh__create-issue")
            ) + "
  /** Find files. */
  find(args?: { pattern?: string }): Promise<string>;
};"
        );
        assert_eq!(render(&[&ask]), "");
    }

    // `anyOf` branches that only list required fields leave the object as is.
    #[test]
    fn required_only_branches_keep_the_object() {
        let pick = tool(
            "pick",
            "",
            json!({
                "type": "object",
                "properties": { "a": { "type": "string" }, "b": { "type": "string" } },
                "anyOf": [{ "required": ["a"] }, { "required": ["b"] }]
            }),
        );
        assert!(render(&[&pick])
            .contains("  pick(args?: { a?: string; b?: string }): Promise<string>;\n"));
    }

    // FR-25: pi's layout: the intro, `Nested tools:`, a section per tool.
    #[test]
    fn the_description_lists_sections_after_the_intro() {
        let read = tool(
            "read",
            "Read a file.",
            json!({ "type": "object", "properties": { "path": { "type": "string" } }, "required": ["path"] }),
        );
        let text = description_with(&[&read]);
        assert_eq!(
            text,
            format!(
                "{DESCRIPTION}\n\nNested tools:\n\n### `read`\nRead a file.\n\ncodemode tool declaration:\n```ts\n\
                 declare const tools: {{\n  read(args: {{ path: string }}): Promise<{}>;\n}};\n```",
                returns("read")
            )
        );
        // Nothing listed: the intro alone. It rides on every request.
        assert_eq!(description_with(&[]), DESCRIPTION);
        assert!(DESCRIPTION.len() < 3_200, "{}", DESCRIPTION.len());
        // Extra globals go before the shortcuts.
        let with_store = description(&[], &[], None, &[STORE_LINE]);
        assert!(with_store.contains(&format!("{STORE_LINE}\n- Shortcuts:")));
    }

    // FR-25: groups take turns placing their cheapest section within the
    // budget; namespaces say what was left out; the order of the tools does
    // not change the text.
    #[test]
    fn the_budget_is_shared_by_groups_and_namespaces_say_what_is_missing() {
        let schema = json!({ "type": "object" });
        let a = tool("a", "Short.", schema.clone());
        let b = tool("b", &"Long. ".repeat(200), schema.clone());
        let x = tool("mcp__gh__x", "Short.", schema.clone());
        let y = tool("mcp__gh__y", &"Long. ".repeat(200), schema.clone());
        let z = tool("mcp__db__z", "Short.", schema);
        let spaces = [Namespace {
            name: "mcp__gh".into(),
            description: Some("GitHub issues and pull requests".into()),
            instructions: None,
        }];
        let text = description(&[&y, &a, &x, &b, &z], &spaces, Some(200), &[]);
        let nested = &text[text.find("Nested tools:").unwrap()..];
        assert!(nested.contains("### `a`"), "{nested}");
        assert!(!nested.contains("### `b`"));
        assert!(
            nested.contains("## mcp__db\n\n### `mcp__db__z`"),
            "{nested}"
        );
        assert!(nested.contains(
            "## mcp__gh (some tools not listed)\nGitHub issues and pull requests\n\n### `mcp__gh__x`"
        ));
        assert!(!nested.contains("mcp__gh__y"));
        // Tools without a namespace come first, then namespaces by name.
        assert!(nested.find("### `a`") < nested.find("## mcp__db"));
        assert!(nested.find("## mcp__db") < nested.find("## mcp__gh"));
        assert_eq!(
            text,
            description(&[&a, &b, &x, &y, &z], &spaces, Some(200), &[])
        );
        // 0 lists only the namespaces.
        let none = description(&[&a, &x], &spaces, Some(0), &[]);
        assert!(
            none.ends_with(
                "Nested tools:\n\n## mcp__gh (tools not listed)\nGitHub issues and pull requests"
            ),
            "{none}"
        );
        // No budget lists everything.
        assert!(description(&[&a, &b, &y], &[], None, &[]).contains("### `mcp__gh__y`"));
    }

    // FR-25: identifiers, namespaces and the `on` note.
    #[test]
    fn names_become_identifiers_and_notes() {
        assert_eq!(
            identifier("mcp__dev-radius__search"),
            "mcp__dev_radius__search"
        );
        assert_eq!(identifier("9lives.v2"), "_9lives_v2");
        assert_eq!(
            namespace_of("mcp__dev-radius__search").as_deref(),
            Some("mcp__dev-radius")
        );
        assert_eq!(namespace_of("read"), None);
        assert_eq!(namespace_of("mcp__alone"), None);
        assert_eq!(
            note("bash"),
            "\n\nCodemode: `tools.bash(args)` resolves to `{ output, truncated, full_output_path?, full_output_error?, exit_code, wall_time_seconds }`."
        );
        assert_eq!(
            note("edit"),
            "\n\nCodemode: `tools.edit(args)` resolves to a string."
        );
        let section = section(&tool("mcp__a-b__c", "Do it.", json!({ "type": "object" })));
        assert!(
            section.starts_with(
                "### `mcp__a_b__c` (`mcp__a-b__c`)\nDo it.\n\ncodemode tool declaration:\n"
            ),
            "{section}"
        );
    }

    // The declarations for the engine's real tools ride on every request next
    // to the direct tools, so their size is held to a budget (plan section 5).
    #[tokio::test]
    async fn the_real_tool_set_stays_within_the_budget() {
        let env = std::sync::Arc::new(evo_tools::OsExecutionEnv::with_cwd(".".into()));
        let ctx = evo_tools::ExecutionToolContext::new(env.clone(), Some(env));
        let cell: crate::tools::agent::HarnessCell = Default::default();
        let registered = crate::tools::register_all(&ctx, &cell);
        let schemas: Vec<&Tool> = registered.iter().map(|(_, t)| t.tool.schema()).collect();
        let text = render(&schemas);
        eprintln!("{text}\n-- {} tools, {} bytes", schemas.len(), text.len());
        assert!(text.contains("  read(args: {"), "{text}");
        assert!(!text.contains("ask_user("), "{text}");
        assert!(text.len() <= DECLARATIONS_BUDGET, "{} bytes", text.len());
    }

    fn ty(schema: Value) -> String {
        Renderer { root: &schema }.ty(&schema, 1, 0)
    }

    // FR-18: forms the tool test above does not reach.
    #[test]
    fn unions_intersections_and_nullable_types() {
        assert_eq!(
            ty(json!({ "type": "string", "nullable": true })),
            "string | null"
        );
        assert_eq!(
            ty(json!({ "allOf": [
                { "type": "object", "properties": { "a": { "type": "string" } }, "required": ["a"] },
                { "type": "object", "properties": { "b": { "type": "number" } } }
            ] })),
            "{ a: string } & { b?: number }"
        );
        assert_eq!(
            ty(json!({ "type": "array", "items": { "enum": ["a", "b"] } })),
            "(\"a\" | \"b\")[]"
        );
        // A `|` inside a string literal is not a union.
        assert_eq!(
            ty(json!({ "type": "array", "items": { "const": "x | y" } })),
            "\"x | y\"[]"
        );
        assert_eq!(
            ty(json!({ "type": "array", "items": [{ "type": "boolean" }] })),
            "[boolean]"
        );
        assert_eq!(ty(json!({ "type": "array" })), "unknown[]");
        assert_eq!(
            ty(json!({ "anyOf": [{ "type": "string" }, {}] })),
            "unknown"
        );
        assert_eq!(
            ty(json!({ "enum": ["a", 1, true, null] })),
            "\"a\" | 1 | true | null"
        );
        assert_eq!(
            ty(json!({ "type": "object", "additionalProperties": true })),
            "{ [key: string]: unknown }"
        );
        assert_eq!(
            ty(json!({ "type": "object", "additionalProperties": false })),
            "{}"
        );
        assert_eq!(
            ty(
                json!({ "type": "object", "properties": { "a-b": { "type": "string" } }, "required": ["a-b"] })
            ),
            "{ \"a-b\": string }"
        );
    }

    // `$ref`s resolve inside the tool's schema; a cycle ends in `unknown`.
    #[test]
    fn references_resolve_and_cycles_end() {
        let schema = json!({
            "type": "object",
            "$defs": {
                "Node": {
                    "type": "object",
                    "properties": { "name": { "type": "string" }, "child": { "$ref": "#/$defs/Node" } }
                }
            },
            "properties": {
                "root": { "$ref": "#/$defs/Node" },
                "missing": { "$ref": "#/$defs/Nope" },
                "old": { "$ref": "#/definitions/Old" }
            },
            "definitions": { "Old": { "type": "integer" } },
            "required": ["root"]
        });
        let text = Renderer { root: &schema }.object(&schema, 1, 0);
        assert!(text.contains("name?: string"), "{text}");
        assert!(text.contains("child?: unknown"), "{text}");
        assert!(text.contains("missing?: unknown"), "{text}");
        assert!(text.contains("old?: number"), "{text}");
        assert!(text.contains("root: {"), "{text}");
    }

    // Doc comments: the first sentence of the first paragraph, cut and safe.
    #[test]
    fn docs_keep_the_first_sentence() {
        assert_eq!(
            summary("Read a file, e.g. Foo. Then more."),
            "Read a file, e.g. Foo."
        );
        assert_eq!(
            summary("  Multi\n line   text.\n\nSecond paragraph."),
            "Multi line text."
        );
        assert_eq!(summary("Version 1.2 is out. Next"), "Version 1.2 is out.");
        assert_eq!(summary("Ends */ here. More"), "Ends *\\/ here.");
        assert_eq!(summary(""), "");
        let long = "word ".repeat(60);
        let doc = summary(&long);
        assert!(doc.ends_with('…'), "{doc}");
        assert!(doc.chars().count() <= DOC_CHARS + 1, "{doc}");
    }
}

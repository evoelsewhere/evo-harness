// Set C of the code mode benchmark (docs/features/code-mode/spec.md, SC-1,
// FR-23 – FR-26; tasks.md T69): one connector with 100 tools, as the desktop
// gives a chat's MCP tools, over a small issue tracker held in memory. The
// runner plays the app: it configures the tools and answers each call.
//
// With code mode off every tool is declared to the model, as the engine
// gets them without the desktop's connector search. With it on they are
// exposed "code" with the connector as namespace, so the model is told
// about none of them and reaches them from run_code with searchTools().

export interface TrackerIssue {
  id: number;
  project: string;
  title: string;
  kind: "bug" | "feature" | "chore";
  status: "open" | "closed";
  assignee: string;
  labels: string[];
  comments: string[];
  created: string;
  links: number[];
}

/** A tracker: issues, and the calls a run made. */
export class Tracker {
  issues: TrackerIssue[];
  calls: string[] = [];

  constructor() {
    const people = ["kim", "lee", "ana", "omar", "zoe"];
    const projects = ["alpha", "beta", "gamma"];
    const kinds: TrackerIssue["kind"][] = ["bug", "feature", "chore"];
    this.issues = Array.from({ length: 60 }, (_, i) => {
      const id = i + 1;
      return {
        id,
        project: projects[i % 3],
        title: `Issue ${id}: ${["login fails", "slow search", "add export", "update deps", "crash on save"][i % 5]}`,
        kind: kinds[(i * 7) % 3],
        status: i % 4 === 0 ? "closed" : "open",
        assignee: people[(i * 3) % 5],
        labels: [...(i % 5 === 1 ? ["stale"] : []), ...(i % 6 === 0 ? ["ui"] : [])],
        comments: Array.from({ length: (i * 5) % 17 }, (_, c) => `comment ${c + 1}`),
        created: `2026-0${1 + (i % 6)}-${String(1 + (i % 27)).padStart(2, "0")}`,
        links: i % 7 === 0 ? [((i + 3) % 60) + 1, ((i + 11) % 60) + 1] : [],
      };
    });
    // One person clearly has the most open bugs (task most-open-bugs).
    for (const issue of this.issues) if (issue.kind === "bug" && issue.id % 4 === 2) issue.assignee = "ana";
  }

  private summary(issue: TrackerIssue) {
    const { comments, links, ...rest } = issue;
    return { ...rest, commentCount: comments.length };
  }

  /** The tool's answer: `{content, structuredContent?, isError?}`. */
  handle(tool: string, args: Record<string, any>): { content: { type: "text"; text: string }[]; structuredContent?: object; isError?: boolean } {
    this.calls.push(tool);
    const ok = (value: object) => ({ content: [{ type: "text" as const, text: JSON.stringify(value) }], structuredContent: value });
    const fail = (text: string) => ({ content: [{ type: "text" as const, text }], isError: true });
    const find = (id: unknown) => this.issues.find((issue) => issue.id === Number(id));
    switch (tool) {
      case "list_projects":
        return ok({ projects: ["alpha", "beta", "gamma"] });
      case "list_issues": {
        const found = this.issues.filter(
          (issue) =>
            (!args.project || issue.project === args.project) &&
            (!args.status || issue.status === args.status) &&
            (!args.label || issue.labels.includes(args.label)) &&
            (!args.kind || issue.kind === args.kind) &&
            (!args.assignee || issue.assignee === args.assignee) &&
            (!args.created_after || issue.created >= args.created_after) &&
            (!args.created_before || issue.created < args.created_before),
        );
        return ok({ issues: found.map((issue) => this.summary(issue)) });
      }
      case "get_issue": {
        const issue = find(args.id);
        return issue ? ok({ ...issue }) : fail(`no issue ${args.id}`);
      }
      case "close_issue": {
        const issue = find(args.id);
        if (!issue) return fail(`no issue ${args.id}`);
        issue.status = "closed";
        return ok({ id: issue.id, status: "closed" });
      }
      case "update_issue": {
        const issue = find(args.id);
        if (!issue) return fail(`no issue ${args.id}`);
        if (typeof args.assignee === "string") issue.assignee = args.assignee;
        if (typeof args.title === "string") issue.title = args.title;
        return ok(this.summary(issue));
      }
      case "add_label": {
        const issue = find(args.id);
        if (!issue) return fail(`no issue ${args.id}`);
        if (!issue.labels.includes(args.label)) issue.labels.push(String(args.label));
        return ok({ id: issue.id, labels: issue.labels });
      }
      case "add_comment": {
        const issue = find(args.id);
        if (!issue) return fail(`no issue ${args.id}`);
        issue.comments.push(String(args.body ?? ""));
        return ok({ id: issue.id, comments: issue.comments.length });
      }
      default:
        return ok({ ok: true, tool, note: "This tool has nothing to do in this tracker." });
    }
  }
}

const string = (description: string) => ({ type: "string", description });
const number = (description: string) => ({ type: "number", description });

const REAL: { name: string; description: string; properties: Record<string, object>; required?: string[] }[] = [
  { name: "list_projects", description: "List the tracker's projects.", properties: {} },
  {
    name: "list_issues",
    description: "List issues, filtered. Each has id, project, title, kind, status, assignee, labels, commentCount and created (YYYY-MM-DD).",
    properties: {
      project: string("Project name"),
      status: { enum: ["open", "closed"] },
      label: string("Only issues with this label"),
      kind: { enum: ["bug", "feature", "chore"] },
      assignee: string("Only issues assigned to this person"),
      created_after: string("Created on or after this date (YYYY-MM-DD)"),
      created_before: string("Created before this date (YYYY-MM-DD)"),
    },
  },
  { name: "get_issue", description: "Get one issue with its comments and linked issue ids.", properties: { id: number("Issue id") }, required: ["id"] },
  { name: "close_issue", description: "Close an issue.", properties: { id: number("Issue id") }, required: ["id"] },
  {
    name: "update_issue",
    description: "Change an issue's assignee or title.",
    properties: { id: number("Issue id"), assignee: string("New assignee"), title: string("New title") },
    required: ["id"],
  },
  { name: "add_label", description: "Add a label to an issue.", properties: { id: number("Issue id"), label: string("Label") }, required: ["id", "label"] },
  { name: "add_comment", description: "Add a comment to an issue.", properties: { id: number("Issue id"), body: string("Comment text") }, required: ["id", "body"] },
];

/** 93 more tools of a large tracker, which none of the tasks needs. */
const OTHER_VERBS = ["archive", "export", "import", "watch", "unwatch", "pin", "unpin", "lock", "unlock", "transfer", "mirror", "audit", "snapshot", "restore"];
const OTHER_NOUNS = ["board", "milestone", "sprint", "webhook", "release", "wiki_page", "team", "workflow"];

/** The 100 tools, as the app defines them for the engine. */
export function trackerTools(codeMode: boolean): object[] {
  const tools = REAL.map((tool) => ({
    name: tool.name,
    description: tool.description,
    inputSchema: { type: "object", properties: tool.properties, ...(tool.required ? { required: tool.required } : {}) },
  }));
  outer: for (const verb of OTHER_VERBS) {
    for (const noun of OTHER_NOUNS) {
      if (tools.length === 100) break outer;
      tools.push({
        name: `${verb}_${noun}`,
        description: `${verb[0].toUpperCase()}${verb.slice(1).replace("_", " ")} a ${noun.replace("_", " ")} of the tracker. Use it for ${noun.replace("_", " ")} administration only.`,
        inputSchema: { type: "object", properties: { id: string(`The ${noun.replace("_", " ")}'s id`), note: string("Why") }, required: ["id"] },
      });
    }
  }
  return tools.map((tool) => ({
    ...tool,
    name: `mcp__tracker__${tool.name}`,
    description: `[tracker] ${tool.description}`,
    ...(codeMode
      ? { exposure: "code", namespace: { name: "mcp__tracker", description: "An issue tracker: projects, issues, labels, comments" } }
      : {}),
  }));
}

export interface TrackerTask {
  id: string;
  prompt: string;
  /** Whether the tracker, and the answer, show it done. */
  check(before: Tracker, after: Tracker, answer: string): boolean;
}

const open = (t: Tracker, f: (issue: TrackerIssue) => boolean) => t.issues.filter((issue) => issue.status === "open" && f(issue));

export const TASKS_C: TrackerTask[] = [
  {
    id: "close-stale",
    prompt: "In the issue tracker, close every open issue labelled 'stale' in project alpha. Then tell me how many you closed.",
    check: (before, after, answer) => {
      const target = open(before, (i) => i.project === "alpha" && i.labels.includes("stale")).map((i) => i.id);
      return (
        target.length > 0 &&
        target.every((id) => after.issues.find((i) => i.id === id)!.status === "closed") &&
        after.issues.filter((i) => i.status === "closed").length === before.issues.filter((i) => i.status === "closed").length + target.length &&
        answer.includes(String(target.length))
      );
    },
  },
  {
    id: "most-open-bugs",
    prompt: "In the issue tracker, which assignee has the most open bugs across all projects? Answer with just their name and the count.",
    check: (before, _after, answer) => {
      const counts = new Map<string, number>();
      for (const issue of open(before, (i) => i.kind === "bug")) counts.set(issue.assignee, (counts.get(issue.assignee) ?? 0) + 1);
      const [name, count] = [...counts].sort((a, b) => b[1] - a[1])[0];
      return answer.toLowerCase().includes(name) && answer.includes(String(count));
    },
  },
  {
    id: "reassign",
    prompt: "In the issue tracker, reassign every open issue in project beta that is assigned to kim to lee.",
    check: (before, after) => {
      const target = open(before, (i) => i.project === "beta" && i.assignee === "kim").map((i) => i.id);
      return target.length > 0 && target.every((id) => after.issues.find((i) => i.id === id)!.assignee === "lee");
    },
  },
  {
    id: "label-busy-bugs",
    prompt: "In the issue tracker, add the label 'p1' to every open bug that has more than 10 comments.",
    check: (before, after) => {
      const target = open(before, (i) => i.kind === "bug" && i.comments.length > 10).map((i) => i.id);
      const labelled = after.issues.filter((i) => i.labels.includes("p1")).map((i) => i.id);
      return target.length > 0 && target.length === labelled.length && target.every((id) => labelled.includes(id));
    },
  },
  {
    id: "linked-summary",
    prompt: "In the issue tracker, add a comment to issue 8 that lists the titles of the issues it links to, one per line.",
    check: (before, after) => {
      const links = before.issues.find((i) => i.id === 8)!.links;
      const comment = after.issues.find((i) => i.id === 8)!.comments.at(-1) ?? "";
      return links.length > 0 && links.every((id) => comment.includes(before.issues.find((i) => i.id === id)!.title));
    },
  },
  {
    id: "march-gamma",
    prompt: "In the issue tracker, how many issues in project gamma were created in March 2026? Answer with the number.",
    check: (before, _after, answer) => {
      const count = before.issues.filter((i) => i.project === "gamma" && i.created.startsWith("2026-03")).length;
      return new RegExp(`\\b${count}\\b`).test(answer);
    },
  },
];

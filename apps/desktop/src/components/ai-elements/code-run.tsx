import { BracesIcon } from "lucide-react";
import { CodeBlock, CodeBlockContent, CodeBlockHeader, CodeBlockLine, CodeBlockTitle } from "@/components/ui/code-block";
import {
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceDescription,
  TraceIcon,
  TraceLine,
  TraceTitle,
} from "@/components/ui/trace";
import { type ToolPart } from "@/features/chat/transcript";
import { codeCalls, codeRunMeta, codeRunOutput, codeRunSummary } from "./code-run-model";
import { Tool } from "./tool";

// A `run_code` call as one Code row (docs/features/code-mode/spec.md, FR-15):
// what the program was for, its status, calls and time; open, the code and
// each call it made as its usual card, then what it returned.

function TextBlock({ title, text, destructive }: { title: string; text: string; destructive?: boolean }) {
  return (
    <CodeBlock size="sm" variant={destructive ? "destructive" : "default"}>
      <CodeBlockHeader>
        <CodeBlockTitle className="font-mono">{title}</CodeBlockTitle>
      </CodeBlockHeader>
      <CodeBlockContent wrap className="max-h-64" data-selectable>
        {text}
      </CodeBlockContent>
    </CodeBlock>
  );
}

/**
 * What a finished run returned (FR-28): its output, the images it showed,
 * its console lines and its error, each apart. An earlier run's text shows
 * whole, as Result or Error.
 */
export function CodeRunResult({ part, failed }: { part: ToolPart; failed: boolean }) {
  const shown = codeRunOutput(part.output);
  const split = shown.output !== part.output;
  return (
    <>
      {shown.output && <TextBlock title={!split && failed ? "Error" : "Result"} text={shown.output} destructive={!split && failed} />}
      {part.images?.map((src, index) => (
        <img key={index} src={src} alt="Image from code" className="max-h-96 w-auto self-start rounded-md ring-1 ring-border" />
      ))}
      {shown.console && <TextBlock title="Console" text={shown.console} />}
      {shown.error && <TextBlock title="Error" text={shown.error} destructive />}
    </>
  );
}

export function CodeRun({ part, streaming, lineOnly }: { part: ToolPart; streaming: boolean; lineOnly?: boolean }) {
  const summary = codeRunSummary(part);
  const live = summary.status === "running" && streaming;
  const failed = summary.status === "failed" || summary.status === "interrupted" || summary.status === "stopped";
  const title = summary.description || (summary.status === "running" ? "Running code" : "Ran code");
  const meta = codeRunMeta(summary);
  const line = (
    <TraceLine status={live ? "running" : failed ? "error" : undefined}>
      <TraceIcon>
        <BracesIcon />
      </TraceIcon>
      <TraceTitle>{title}</TraceTitle>
      <TraceDescription className="text-xs">{meta ? `Code · ${meta}` : "Code"}</TraceDescription>
    </TraceLine>
  );
  if (lineOnly || part.phase === "preparing") return line;
  const calls = codeCalls(part);
  return (
    <TraceCollapsible defaultOpen={summary.status === "failed" || summary.status === "stopped" ? true : undefined}>
      <TraceCollapsibleTrigger>{line}</TraceCollapsibleTrigger>
      <TraceCollapsibleContent>
        <div className="flex flex-col gap-2">
          {summary.code && (
            <CodeBlock size="sm">
              <CodeBlockHeader>
                <CodeBlockTitle className="font-mono">code.js</CodeBlockTitle>
              </CodeBlockHeader>
              <CodeBlockContent className="max-h-72" data-selectable>
                {summary.code.split("\n").map((text, index) => (
                  <CodeBlockLine key={index}>{text}</CodeBlockLine>
                ))}
              </CodeBlockContent>
            </CodeBlock>
          )}
          {calls.length > 0 && (
            <div className="flex flex-col gap-0.5 border-l pl-3" aria-label="Calls from code">
              {calls.map((call) => (
                <Tool key={call.key} part={call} streaming={live && call.phase === "running"} />
              ))}
            </div>
          )}
          {summary.status !== "running" && <CodeRunResult part={part} failed={failed} />}
        </div>
      </TraceCollapsibleContent>
    </TraceCollapsible>
  );
}

import * as React from "react";
import { FlaskConicalIcon } from "lucide-react";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { db, log } from "@/lib/db";
import { inTauri } from "@/lib/platform";
import { SettingsGroup, SettingsHeader, SettingsRow } from "../settings-controls";

// Settings → Experimental: features that may change or go away
// (docs/features/code-mode/spec.md, FR-1, FR-2, FR-24, FR-25). Saved in the
// app settings; the shell starts every chat's engine with them and passes a
// change to the running engines (src-tauri/src/engine.rs,
// src-tauri/src/supervisor/settings.rs).

/** Code mode: the agent may run a JavaScript program that calls its tools. */
const CODE_MODE = "experimental.codeMode";
/** `on`: next to the tools; `only`: the tools a program can call are reached only through code. */
const CODE_MODE_STYLE = "experimental.codeModeStyle";
/** The tokens the tool declarations in `run_code`'s description may take. */
const CODE_INLINE_BUDGET = "experimental.codeInlineBudget";
const DEFAULT_BUDGET = 3000;

export function ExperimentalSettings() {
  const [codeMode, setCodeMode] = React.useState(false);
  const [style, setStyle] = React.useState<"on" | "only">("on");
  const [budget, setBudget] = React.useState(String(DEFAULT_BUDGET));

  React.useEffect(() => {
    if (!inTauri) return;
    void db
      .settings()
      .then((all) => {
        setCodeMode(all[CODE_MODE] === true);
        setStyle(all[CODE_MODE_STYLE] === "only" ? "only" : "on");
        if (typeof all[CODE_INLINE_BUDGET] === "number") setBudget(String(all[CODE_INLINE_BUDGET]));
      })
      .catch((error) => log("warn", "ui", `could not read the experimental settings: ${String(error)}`));
  }, []);

  const saveCodeMode = (on: boolean) => {
    setCodeMode(on);
    void db.setSetting(CODE_MODE, on).catch((error) => {
      setCodeMode(!on);
      log("error", "ui", `could not save code mode: ${String(error)}`);
    });
  };

  const saveStyle = (next: "on" | "only") => {
    const before = style;
    setStyle(next);
    void db.setSetting(CODE_MODE_STYLE, next).catch((error) => {
      setStyle(before);
      log("error", "ui", `could not save the code mode style: ${String(error)}`);
    });
  };

  const saveBudget = () => {
    const tokens = Number(budget);
    if (!Number.isInteger(tokens) || tokens < 0) {
      setBudget(String(DEFAULT_BUDGET));
      return;
    }
    void db.setSetting(CODE_INLINE_BUDGET, tokens).catch((error) => log("error", "ui", `could not save the declaration budget: ${String(error)}`));
  };

  return (
    <div className="flex flex-col gap-8">
      <SettingsHeader
        icon={FlaskConicalIcon}
        title="Experimental"
        description="Features that are still being tried out. They may change or be removed in a later version."
      />
      <SettingsGroup title="Agent">
        <SettingsRow
          labelId="experimental-code-mode"
          label="Code mode"
          description="The agent can write a short program that calls its tools, runs them in parallel and returns only what it needs. Each call still asks for approval as your approval mode says, and hooks and the sandbox still apply. Applies from the next message in every chat."
          control={<Switch aria-labelledby="experimental-code-mode" checked={codeMode} onCheckedChange={saveCodeMode} />}
        />
        {codeMode && (
          <>
            <SettingsRow
              labelId="experimental-code-mode-style"
              label="Code mode style"
              description="Next to tools: the agent keeps its usual tools and can also run code. Code only: the tools a program can call are reached only through code; tools that need you stay as they are."
              control={
                <Select value={style} onValueChange={(value) => value && saveStyle(value as "on" | "only")}>
                  <SelectTrigger aria-labelledby="experimental-code-mode-style" className="w-40">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent alignItemWithTrigger={false}>
                    <SelectItem value="on">Next to tools</SelectItem>
                    <SelectItem value="only">Code only</SelectItem>
                  </SelectContent>
                </Select>
              }
            />
            <SettingsRow
              labelId="experimental-code-budget"
              label="Declaration budget"
              description="How many tokens the tool declarations in the code tool's description may take. Tools past it are found by the program with searchTools(). 0 lists only connector names."
              control={
                <Input
                  aria-labelledby="experimental-code-budget"
                  className="w-24 text-right"
                  inputMode="numeric"
                  value={budget}
                  onChange={(event) => setBudget(event.target.value.replace(/[^0-9]/g, ""))}
                  onBlur={saveBudget}
                  onKeyDown={(event) => event.key === "Enter" && saveBudget()}
                />
              }
            />
          </>
        )}
      </SettingsGroup>
    </div>
  );
}

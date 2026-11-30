import * as React from "react";
import { FolderIcon, FolderOpenIcon, GitBranchIcon } from "lucide-react";
import { agentColor } from "@/components/icons/agent-icon";
import { EvoFace } from "@/components/icons/evo-face";
import { useTheme } from "@/components/theme-provider";
import { git } from "@/lib/git";
import { inTauri } from "@/lib/platform";
import { usePaneChat, usePaneEngine } from "@/stores/engine-store";
import { useSessionStore } from "@/stores/session-store";

/** Where a new chat works: its folder and, in a repository, the branch and changes. */
export interface ChatPlace {
  workspace: string | null;
  repo: { branch: string | null; changed: number } | null;
}

/** The new chat's folder and repository, read while the empty screen shows. */
export function useChatPlace(active: boolean): ChatPlace {
  // The chat of this pane (split view) and its folder.
  const chat = usePaneChat();
  const workspace = useSessionStore((s) => s.workspaceOf(chat));
  const cwd = usePaneEngine((s) => s.cwd);
  const [repo, setRepo] = React.useState<ChatPlace["repo"]>(null);
  React.useEffect(() => {
    setRepo(null);
    if (!active || !workspace || !cwd || !inTauri) return;
    let live = true;
    git
      .status(cwd)
      .then((status) => live && setRepo(status ? { branch: status.branch, changed: status.files.length } : null))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [active, workspace, cwd]);
  return { workspace: workspace?.name ?? null, repo };
}

/**
 * Evo between two of its helpers, Scout (`explore`) and Quill (`plan`), in
 * their own hues and smaller; all three alive, and a click
 * on any makes them smile one after another (subagents FR-26).
 */
function EvoTrio() {
  const dark = useTheme().resolved === "dark";
  const [cheer, setCheer] = React.useState(0);
  const onCheer = () => setCheer((n) => n + 1);
  return (
    <div role="img" aria-label="Evo, with Scout and Quill" className="flex items-end justify-center">
      <EvoFace
        size={54}
        mode="hero"
        face="scout"
        color={agentColor("explore", false, dark)}
        cheer={cheer}
        cheerDelay={140}
        onCheer={onCheer}
        className="-mr-1 mb-1"
      />
      <EvoFace size={76} mode="hero" cheer={cheer} onCheer={onCheer} className="z-10" />
      <EvoFace
        size={54}
        mode="hero"
        face="quill"
        color={agentColor("plan", false, dark)}
        cheer={cheer}
        cheerDelay={280}
        onCheer={onCheer}
        className="-ml-1 mb-1"
      />
    </div>
  );
}

/**
 * First screen of a chat, above the centred composer: Evo's face (alive:
 * it follows the pointer and smiles when clicked; subagents FR-26) and the
 * question, then where the agent works (folder, branch) right over the field.
 */
export function ChatEmpty({ place }: { place: ChatPlace }) {
  return (
    <div className="mx-auto flex w-full max-w-(--chat-width) min-w-0 flex-col px-6">
      <div className="flex flex-col items-center gap-3">
        <EvoTrio />
        <h1 className="max-w-full truncate text-2xl font-semibold tracking-tight">What should we work on?</h1>
      </div>

      <div className="mt-9 mb-2 flex min-w-0 items-center gap-4 px-1.5 text-xs text-muted-foreground">
        {place.workspace ? (
          <span className="inline-flex min-w-0 items-center gap-1.5">
            <FolderOpenIcon className="size-3.5 shrink-0" />
            <span className="truncate">{place.workspace}</span>
          </span>
        ) : (
          <span className="inline-flex min-w-0 items-center gap-1.5" title="Open a folder from the header to work on a project">
            <FolderIcon className="size-3.5 shrink-0" />
            <span className="truncate">No folder</span>
          </span>
        )}
        {place.repo?.branch && (
          <span className="inline-flex min-w-0 items-center gap-1.5">
            <GitBranchIcon className="size-3.5 shrink-0" />
            <span className="truncate">{place.repo.branch}</span>
            {place.repo.changed > 0 && <span className="shrink-0 tabular-nums">· {place.repo.changed} changed</span>}
          </span>
        )}
      </div>
    </div>
  );
}

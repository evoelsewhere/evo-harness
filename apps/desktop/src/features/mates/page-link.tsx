// A link in Evo Mates' words to one of its own Settings or Customize pages
// (docs/features/evo-mates/spec.md, FR-86): a mate's settings are changed in
// Evo Mates, never by switching to Evo Harness.

import type * as React from "react";
import { useUiStore, type CustomizeSection, type SettingsSection } from "@/stores/ui-store";

export function PageLink({
  settings,
  customize,
  children,
}: {
  settings?: SettingsSection;
  customize?: CustomizeSection;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={() => {
        const ui = useUiStore.getState();
        if (settings) ui.openSettings(settings);
        else ui.openCustomize(customize);
      }}
      className="font-medium text-brand underline-offset-2 hover:underline"
    >
      {children}
    </button>
  );
}

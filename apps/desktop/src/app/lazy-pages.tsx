import * as React from "react";
import { useUiStore } from "@/stores/ui-store";

// Pages and the settings dialog load the first time they open, not with the window.
const SettingsDialog = React.lazy(() =>
  import("@/features/settings/settings-view").then((m) => ({ default: m.SettingsDialog })),
);
export const CustomizePage = React.lazy(() =>
  import("@/features/customize/customize-page").then((m) => ({ default: m.CustomizePage })),
);
export const SchedulerPage = React.lazy(() =>
  import("@/features/scheduler/scheduler-page").then((m) => ({ default: m.SchedulerPage })),
);
export const UsagePage = React.lazy(() =>
  import("@/features/usage/usage-page").then((m) => ({ default: m.UsagePage })),
);

/** Settings, mounted from its first opening on (so it can animate closed). */
export function LazySettings() {
  const open = useUiStore((s) => s.settingsOpen);
  const [opened, setOpened] = React.useState(open);
  if (open && !opened) setOpened(true);
  if (!opened) return null;
  return (
    <React.Suspense fallback={null}>
      <SettingsDialog />
    </React.Suspense>
  );
}

// Connected apps (docs/features/connected-apps/spec.md): the parts Customize →
// Connectors is built from, Evo Mates' page, the key card and a mate's grants.
import { useConnectedAppsStore } from "@/stores/connected-apps-store";
import { useUiStore } from "@/stores/ui-store";

export { AppsCatalogue, CatalogueSearch, ConnectDialog, ServiceDetail, ServiceTile, serviceLine, statusTone, UnavailableNotice, useConnectedServices } from "./apps-parts";
export { ComposioNote, KeyCard } from "./key-card";
export { MateConnectedApps } from "./mate-apps";
export { ProvidersPanel } from "./providers-panel";
export { OfficialBadge, OfficialHeader, serverTone, useServer, ZapierCard, ZapierHeader } from "./official-parts";
export { BuiltinHeader, EvoOfficialBadge, useBuiltins } from "./builtin-parts";

/** Open Customize → Connectors on a connected-apps view. */
export function openConnectorsAt(view: "apps:browse" | "apps:settings" | `builtin:${string}`) {
  useConnectedAppsStore.getState().setFocus(view);
  useUiStore.getState().openCustomize("connectors");
}

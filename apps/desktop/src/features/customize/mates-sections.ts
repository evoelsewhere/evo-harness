import type { CustomizeSection } from "@/stores/ui-store";

/** The sections Evo Mates shows: those about mates (connected-apps FR-3). Its own module, so the Mates window can name them without loading the page. */
export const MATES_SECTIONS: CustomizeSection[] = ["instructions", "skills", "connectors", "plugins"];

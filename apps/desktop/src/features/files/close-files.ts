// Closing and leaving open files without losing edits: with Auto save on they
// are saved first. What could not be saved, and every edit with it off, is the
// person's to decide (files-panel.tsx asks).

import { useFilesStore } from "@/stores/files-store";

/** The text now in the editor of `path`, shown or not (`editorText`). */
type TextOf = (path: string) => string | undefined;

/** Save the editor's text of `path`. Typing during the save keeps the file dirty. */
export async function saveEdits(path: string, textOf: TextOf, force = false): Promise<boolean> {
  const { save, markDirty } = useFilesStore.getState();
  const text = textOf(path);
  if (text === undefined) return false;
  const ok = await save(path, text, force);
  if (ok && textOf(path) === text) markDirty(path, false);
  return ok;
}

/** Save what Auto save would have saved in `paths`; the files that still hold unsaved edits. */
export async function unsavedAfterAutoSave(paths: string[], textOf: TextOf): Promise<string[]> {
  const file = (path: string) => useFilesStore.getState().files[path];
  if (useFilesStore.getState().autoSave) {
    for (const path of paths) {
      while (file(path)?.dirty && !file(path).conflict && (await saveEdits(path, textOf)));
    }
  }
  return paths.filter((path) => file(path)?.dirty);
}

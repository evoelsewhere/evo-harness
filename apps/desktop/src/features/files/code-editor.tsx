// The Files tool's editor: CodeMirror 6 with the app's colours, the language
// picked from the file name, search, changed-line markers against HEAD
// (git-gutter.ts), and an editor state kept per file (undo history and
// selection survive switching tabs).

import * as React from "react";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { bracketMatching, foldGutter, indentOnInput, LanguageDescription, syntaxHighlighting } from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { highlightSelectionMatches, search, searchKeymap } from "@codemirror/search";
import { Compartment, EditorSelection, EditorState, StateEffect, StateField, type Extension } from "@codemirror/state";
import {
  Decoration,
  EditorView,
  crosshairCursor,
  drawSelection,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightSpecialChars,
  keymap,
  lineNumbers,
  rectangularSelection,
  type DecorationSet,
} from "@codemirror/view";
import { highlight, theme } from "@/lib/codemirror-style";
import { hasMod, isMac } from "@/lib/platform";
import { gitGutter, setGitBase } from "./git-gutter";

/** A line marked after "open at line", fading after a moment. */
const markLine = StateEffect.define<number | null>();
const markedLine = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(marks, tr) {
    marks = marks.map(tr.changes);
    for (const effect of tr.effects) {
      if (!effect.is(markLine)) continue;
      if (effect.value === null) return Decoration.none;
      const line = tr.state.doc.line(Math.min(Math.max(1, effect.value), tr.state.doc.lines));
      return Decoration.set([Decoration.line({ class: "cm-revealed-line" }).range(line.from)]);
    }
    return marks;
  },
  provide: (field) => EditorView.decorations.from(field),
});

const states = new Map<string, EditorState>();
/** Forget a closed file's editor state. */
export const dropEditorState = (path: string) => states.delete(path);
/** The text in `path`'s editor, unsaved edits included, whether or not it shows. */
export const editorText = (path: string) => states.get(path)?.doc.toString();

/**
 * The state the editor of a file starts with: the kept one while it holds
 * unsaved edits or still matches the disk, else a fresh one. A kept state gets
 * the new editor's `extensions`: its own belong to an editor that is gone.
 */
export function openingState(kept: EditorState | undefined, text: string, dirty: boolean, extensions: Extension[]): EditorState {
  if (!kept || (!dirty && kept.doc.toString() !== text)) return EditorState.create({ doc: text, extensions });
  return kept.update({ effects: StateEffect.reconfigure.of(extensions) }).state;
}

interface Props {
  path: string;
  text: string;
  /** Bumped when `text` was (re)loaded from disk. */
  revision: number;
  readOnly: boolean;
  /** The file has unsaved edits: they are kept when its editor shows again. */
  dirty: boolean;
  onChange(text: string, dirty: boolean): void;
  onSave(text: string): void;
  /** 1-based line to scroll to and mark. */
  revealLine?: number | null;
  revealNonce?: number;
  onCursor?(line: number, column: number): void;
  /** The file's text at HEAD for the change markers; `null` draws none. */
  gitBase?: string | null;
}

export function CodeEditor({
  path,
  text,
  revision,
  readOnly,
  dirty,
  onChange,
  onSave,
  revealLine,
  revealNonce,
  onCursor,
  gitBase = null,
}: Props) {
  const host = React.useRef<HTMLDivElement>(null);
  const view = React.useRef<EditorView | null>(null);
  const language = React.useRef(new Compartment());
  const editable = React.useRef(new Compartment());
  const saved = React.useRef(text);
  const loadedRevision = React.useRef(revision);
  const callbacks = React.useRef({ onChange, onSave, onCursor });
  callbacks.current = { onChange, onSave, onCursor };

  const extensions = React.useCallback(
    (): Extension[] => [
      lineNumbers(),
      gitGutter(),
      foldGutter(),
      highlightActiveLineGutter(),
      highlightSpecialChars(),
      history(),
      drawSelection(),
      EditorState.allowMultipleSelections.of(true),
      indentOnInput(),
      bracketMatching(),
      rectangularSelection(),
      crosshairCursor(),
      highlightActiveLine(),
      highlightSelectionMatches(),
      search({ top: false }),
      syntaxHighlighting(highlight),
      markedLine,
      theme,
      keymap.of([
        { key: "Mod-s", preventDefault: true, run: (v) => (callbacks.current.onSave(v.state.doc.toString()), true) },
        ...searchKeymap,
        ...defaultKeymap,
        ...historyKeymap,
        indentWithTab,
      ]),
      language.current.of([]),
      editable.current.of([EditorState.readOnly.of(readOnly), EditorView.editable.of(!readOnly)]),
      EditorView.updateListener.of((update) => {
        if (update.docChanged) {
          states.set(path, update.state);
          const doc = update.state.doc.toString();
          callbacks.current.onChange(doc, doc !== saved.current);
        }
        if (update.selectionSet || update.docChanged) {
          const head = update.state.selection.main.head;
          const line = update.state.doc.lineAt(head);
          callbacks.current.onCursor?.(line.number, head - line.from + 1);
        }
      }),
    ],
    // `readOnly` is reconfigured below; the rest never changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  );

  // One view per mounted file; its state is kept when another file shows.
  React.useLayoutEffect(() => {
    if (!host.current) return;
    const state = openingState(states.get(path), text, dirty, extensions());
    states.set(path, state);
    saved.current = text;
    loadedRevision.current = revision;
    const editor = new EditorView({ state, parent: host.current });
    view.current = editor;
    // Syntax: the language for this file name, loaded on demand.
    const description = LanguageDescription.matchFilename(languages, path.split(/[\\/]/).pop() ?? path);
    if (description) {
      void description.load().then((support) => {
        if (view.current === editor) editor.dispatch({ effects: language.current.reconfigure(support) });
      });
    }
    return () => {
      // Not for a file that was closed.
      if (states.has(path)) states.set(path, editor.state);
      editor.destroy();
      view.current = null;
    };
    // Recreate only for another file.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path]);

  // Reloaded from disk (or saved): take the text as the new saved version.
  React.useEffect(() => {
    const editor = view.current;
    saved.current = text;
    if (!editor || revision === loadedRevision.current) return;
    loadedRevision.current = revision;
    const current = editor.state.doc.toString();
    if (current === text) return;
    const head = Math.min(editor.state.selection.main.head, text.length);
    editor.dispatch({
      changes: { from: 0, to: editor.state.doc.length, insert: text },
      selection: EditorSelection.cursor(head),
    });
    callbacks.current.onChange(text, false);
  }, [text, revision]);

  // HEAD text (re)read: markers follow it; the editor diffs as you type.
  React.useEffect(() => {
    view.current?.dispatch({ effects: setGitBase.of(gitBase) });
  }, [gitBase, path]);

  React.useEffect(() => {
    view.current?.dispatch({
      effects: editable.current.reconfigure([EditorState.readOnly.of(readOnly), EditorView.editable.of(!readOnly)]),
    });
  }, [readOnly]);

  // Open at line: scroll it to the middle, put the cursor there and mark it briefly.
  React.useEffect(() => {
    const editor = view.current;
    if (!editor || !revealLine) return;
    const line = editor.state.doc.line(Math.min(Math.max(1, revealLine), editor.state.doc.lines));
    editor.dispatch({
      selection: EditorSelection.cursor(line.from),
      effects: [EditorView.scrollIntoView(line.from, { y: "center" }), markLine.of(revealLine)],
    });
    editor.focus();
    const timer = setTimeout(() => {
      if (view.current === editor) editor.dispatch({ effects: markLine.of(null) });
    }, 1600);
    return () => clearTimeout(timer);
  }, [revealLine, revealNonce]);

  return (
    <div
      ref={host}
      className="h-full min-h-0 overflow-hidden"
      onKeyDown={(event) => {
        // Editing keys stay in the editor; the app keeps its own shortcuts.
        if (!hasMod(event) || event.altKey) return;
        const key = event.key.toLowerCase();
        const appKey = ["p", "j", ",", "n", "o", "=", "+", "-", "0", "`", ";", "tab"].includes(key);
        if (!appKey || (isMac && key === "`")) event.stopPropagation();
      }}
    />
  );
}

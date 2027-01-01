import { PathApi, type TElement } from "platejs";
import type { PlateEditor } from "platejs/react";
import type { Mention } from "@/lib/composer";
import { linesOf, mailNode } from "./content";

/** A selection never ends inside a chip, nothing could be typed there */
export function leaveChip(editor: PlateEditor) {
  const chip = editor.api.void();
  if (chip) editor.tf.select(editor.api.start(PathApi.next(chip[1])));
}

/** Where the caret was, or behind everything */
export const placeCaret = (editor: PlateEditor) => {
  if (!editor.selection) editor.tf.select(editor.api.end([]));
};

export function insertText(editor: PlateEditor, text: string) {
  placeCaret(editor);
  if (editor.api.isExpanded()) editor.tf.deleteFragment();
  linesOf(text).forEach((line, i) => {
    if (i > 0) editor.tf.insertBreak();
    if (line) editor.tf.insertText(line);
  });
}

export function insertMails(editor: PlateEditor, mails: Mention[]) {
  placeCaret(editor);
  // no space behind it, one Backspace has to be enough
  editor.tf.insertNodes(mails.map(mailNode), { select: true });
  leaveChip(editor);
}

/** Selects from right before the chip to right after it */
export function selectChip(editor: PlateEditor, chip: TElement) {
  const path = editor.api.findPath(chip);
  if (!path) return;
  editor.tf.select({
    anchor: editor.api.end(PathApi.previous(path)!)!,
    focus: editor.api.start(PathApi.next(path))!,
  });
  editor.tf.focus();
}

export function removeChip(editor: PlateEditor, chip: TElement) {
  const at = editor.api.findPath(chip);
  // the caret stays where it is
  if (at) editor.tf.removeNodes({ at });
  editor.tf.focus();
}

export function chipToText(editor: PlateEditor, chip: TElement, text: string) {
  selectChip(editor, chip);
  insertText(editor, text);
}

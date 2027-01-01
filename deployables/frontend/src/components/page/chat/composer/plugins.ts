import type { Descendant } from "platejs";
import { createPlatePlugin } from "platejs/react";
import { MailChip, PasteChip } from "./chips";
import {
  copiedChips,
  isLong,
  MAIL,
  PASTE,
  pasteNode,
  toPlainText,
} from "./content";
import { insertText, leaveChip, placeCaret } from "./editor";

const chipPlugin = (key: string) =>
  createPlatePlugin({
    key,
    // not selectable, so the arrow keys step over it at once
    node: {
      isElement: true,
      isInline: true,
      isVoid: true,
      isSelectable: false,
    },
  });

const ClipboardPlugin = createPlatePlugin({
  key: "composerClipboard",
}).overrideEditor(({ editor, tf: { setFragmentData } }) => ({
  transforms: {
    // also gets what is dropped
    insertData(data) {
      placeCaret(editor);
      const chips = copiedChips(data);
      const text = data.getData("text/plain");
      if (chips) editor.tf.insertFragment(chips);
      else if (isLong(text))
        editor.tf.insertNodes(pasteNode(text), { select: true });
      else if (text) insertText(editor, text);
      leaveChip(editor);
    },
    setFragmentData(data, origin) {
      setFragmentData(data, origin);
      const copied = editor.api.fragment<Descendant>();
      data.setData("text/plain", toPlainText(copied));
    },
  },
}));

export const PLUGINS = [
  chipPlugin(MAIL).withComponent(MailChip),
  chipPlugin(PASTE).withComponent(PasteChip),
  ClipboardPlugin,
];

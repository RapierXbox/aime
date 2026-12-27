import { NodeApi, type Descendant, type TElement, type Value } from "platejs";
import type { NewPart } from "@/bindings";
import type { Mention } from "@/lib/composer";

/** Node types of the two chips, everything else in the box is text */
export const MAIL = "mail";
export const PASTE = "paste";

export type MailNode = TElement & Mention & { type: typeof MAIL };
// not `text`, the editor takes everything that has one for a text
export type PasteNode = TElement & { type: typeof PASTE; pasted: string };

// void nodes still need one empty text
const VOID = [{ text: "" }];

export const mailNode = (mail: Mention): MailNode => ({
  type: MAIL,
  account_id: mail.account_id,
  message_id: mail.message_id,
  subject: mail.subject,
  from: mail.from,
  children: VOID,
});

export const pasteNode = (text: string): PasteNode => ({
  type: PASTE,
  pasted: text,
  children: VOID,
});

const isMail = (node: unknown): node is MailNode =>
  isNode(node) &&
  node.type === MAIL &&
  [node.account_id, node.message_id, node.subject, node.from].every(
    (it) => typeof it === "string",
  );

const isPaste = (node: unknown): node is PasteNode =>
  isNode(node) && node.type === PASTE && typeof node.pasted === "string";

const isNode = (node: unknown): node is Record<string, unknown> =>
  typeof node === "object" && node !== null;

export const sameMail = (a: Mention, b: Mention) =>
  a.account_id === b.account_id && a.message_id === b.message_id;

/** The text is one block per line */
export const emptyValue = (): Value => [
  { type: "p", children: [{ text: "" }] },
];

export const linesOf = (text: string) => text.split(/\r\n|\r|\n/);

const MAX_LINES = 5;
const MAX_CHARS = 400;

/** Too long to read next to what is typed, so it becomes a chip */
export const isLong = (text: string) =>
  text.length > MAX_CHARS || linesOf(text.trimEnd()).length > MAX_LINES;

export function pasteLabel(text: string) {
  const lines = linesOf(text.trimEnd()).length;
  return lines > MAX_LINES
    ? `Pasted ${lines.toLocaleString("en-US")} lines`
    : `Pasted ${text.length.toLocaleString("en-US")} characters`;
}

const MAX_LABEL = 28;

export const shorten = (text: string) =>
  text.length > MAX_LABEL ? `${text.slice(0, MAX_LABEL - 1).trimEnd()}…` : text;

const inlinesOf = (value: Descendant[]): Descendant[] =>
  value.flatMap((block, i) => [
    ...(i > 0 ? [{ text: "\n" }] : []),
    ...((block as TElement).children ?? [block]),
  ]);

export const mailsOf = (value: Value): MailNode[] =>
  inlinesOf(value).filter(isMail);

const partOf = (node: Descendant): NewPart => {
  if (isMail(node))
    return {
      type: "Mail",
      account_id: node.account_id,
      message_id: node.message_id,
    };
  if (isPaste(node)) return { type: "Paste", text: node.pasted };
  return { type: "Text", text: NodeApi.string(node) };
};

/** What is sent, in the order it is written */
export function toParts(value: Value): NewPart[] {
  const merged = inlinesOf(value)
    .map(partOf)
    .reduce<NewPart[]>((parts, part) => {
      const last = parts.at(-1);
      return last?.type === "Text" && part.type === "Text"
        ? [...parts.slice(0, -1), { type: "Text", text: last.text + part.text }]
        : [...parts, part];
    }, []);
  return merged
    .map((part, i) => {
      if (part.type !== "Text") return part;
      const start = i === 0 ? part.text.trimStart() : part.text;
      return {
        ...part,
        text: i === merged.length - 1 ? start.trimEnd() : start,
      };
    })
    .filter((part) => part.type !== "Text" || part.text.trim() !== "");
}

/** What another app gets when something is copied out of the box */
export const toPlainText = (value: Descendant[]) =>
  inlinesOf(value)
    .map((node) =>
      isMail(node)
        ? node.subject
        : isPaste(node)
          ? node.pasted
          : NodeApi.string(node),
    )
    .join("");

/**
 * Chips that were copied from this box. Only read from the type that no other
 * page can write, and rebuilt, since other editors of the app copy the same way.
 */
export function copiedChips(data: DataTransfer): Value | null {
  const encoded = data.getData("application/x-slate-fragment");
  if (!encoded) return null;
  try {
    const blocks: unknown = JSON.parse(decodeURIComponent(atob(encoded)));
    if (!Array.isArray(blocks)) return null;
    const value = blocks.map((block: TElement) => ({
      type: "p",
      children: (block.children ?? [block]).map((node) =>
        isMail(node)
          ? mailNode(node)
          : isPaste(node)
            ? pasteNode(node.pasted)
            : { text: NodeApi.string(node) },
      ),
    }));
    const hasChip = value.some(({ children }) =>
      children.some((it) => isMail(it) || isPaste(it)),
    );
    return hasChip ? value : null;
  } catch {
    // not ours, the plain text is used
    return null;
  }
}

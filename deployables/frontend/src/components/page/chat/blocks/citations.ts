import type { MailRef } from "@/bindings";

const ONE = String.raw`\[\s*m\d+(?:\s*[,;]\s*m?\d+)*\s*\]`;
/** Any number of spaces would take quadratic time on a long row of them */
const SPACE = String.raw`[^\S\n]{0,8}`;
/** One or more in a row, with the space before them */
const RUN = new RegExp(String.raw`${SPACE}(${ONE}(?:${SPACE}${ONE})*)`, "gi");
const HALF = new RegExp(String.raw`${SPACE}\[(?:m[\dm,;\s]*)?$`, "i");
const CODE = /(```[\s\S]*?(?:```|$)|`[^`\n]*`)/;

const idsIn = (citations: string) => [
  ...new Set((citations.match(/\d+/g) ?? []).map(Number)),
];

/** The rest of a citation is still on its way, so its start is not shown yet */
export const withoutHalf = (text: string) => text.replace(HALF, "");

export const withoutCitations = (text: string) =>
  text
    .split(CODE)
    .map((it, i) => (i % 2 === 1 ? it : it.replace(RUN, "")))
    .join("");

/** What each cited mail is called in an answer: 1, 2, 3 as they come up */
export function numbersOf(
  texts: string[],
  mails: Record<number, MailRef>,
): Map<number, number> {
  const cited = texts
    .flatMap((text) => text.split(CODE).filter((_, i) => i % 2 === 0))
    .flatMap((prose) => [...prose.matchAll(RUN)])
    .flatMap(([, citations]) => idsIn(citations))
    .filter((n) => mails[n]);
  return new Map([...new Set(cited)].map((n, i) => [n, i + 1]));
}

/** As much of hast as is needed here */
export type Node = {
  type: string;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: Node[];
};

const text = (value: string): Node[] =>
  value === "" ? [] : [{ type: "text", value }];

/** A line must not break between a word and its citation */
const glued = (children: Node[]): Node => ({
  type: "element",
  tagName: "span",
  properties: { className: ["whitespace-nowrap"] },
  children,
});

const cite = (n: number): Node => ({
  type: "element",
  tagName: "cite",
  properties: { dataMail: String(n) },
  children: [],
});

function cited(value: string): Node[] {
  const nodes: Node[] = [];
  let rest = 0;
  for (const match of value.matchAll(RUN)) {
    const before = value.slice(rest, match.index);
    const word = before.match(/\S{0,30}$/)?.[0] ?? "";
    const end = match.index + match[0].length;
    const mark = value.slice(end).match(/^[.,;:!?)]*/)?.[0] ?? "";
    nodes.push(
      ...text(before.slice(0, before.length - word.length)),
      glued([...text(word), ...idsIn(match[1]).map(cite), ...text(mark)]),
    );
    rest = end + mark.length;
  }
  return rest === 0 ? text(value) : [...nodes, ...text(value.slice(rest))];
}

const LITERAL = ["code", "pre", "a"];

function mark(node: Node) {
  node.children = node.children?.flatMap((child) => {
    if (child.type === "text") return cited(child.value ?? "");
    if (!LITERAL.includes(child.tagName ?? "")) mark(child);
    return [child];
  });
}

/** Rehype step that turns [m3] into `<cite data-mail="3">` */
export const rehypeCitations = () => mark;

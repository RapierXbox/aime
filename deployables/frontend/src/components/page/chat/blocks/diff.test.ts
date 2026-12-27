import { describe, expect, it } from "vitest";
import { diffWords } from "./diff";

const read = (before: string, after: string) =>
  diffWords(before, after)
    .map(
      ({ kind, text }) =>
        ({ same: text, del: `-${text}-`, ins: `+${text}+` })[kind],
    )
    .join("|");

describe("diffWords", () => {
  it.each([
    ["same text", "same text", "same text"],
    ["", "new text", "+new text+"],
    ["old text", "", "-old text-"],
    ["Hi Lena, yes", "Hi Lena, no", "Hi Lena, |-yes-|+no+"],
    [
      "we take it now ok",
      "we buy them now ok",
      "we |-take it-|+buy them+| now ok",
    ],
    ["one two", "one new two", "one |+new +|two"],
  ])("%j to %j", (before, after, expected) => {
    expect(read(before, after)).toBe(expected);
  });

  it("keeps both texts whole, however long they are", () => {
    const words = (word: string) =>
      Array.from({ length: 2500 }, (_, i) => `${word}${i}`).join(" ");
    const pieces = diffWords(`Hi ${words("a")} bye`, `Hi ${words("b")} bye`);
    const side = (kind: string) =>
      pieces
        .filter((it) => it.kind !== kind)
        .map((it) => it.text)
        .join("");
    expect(side("ins")).toBe(`Hi ${words("a")} bye`);
    expect(side("del")).toBe(`Hi ${words("b")} bye`);
  });
});

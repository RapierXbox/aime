import { describe, expect, it } from "vitest";
import { isLong, mailNode, pasteLabel, pasteNode, toParts } from "./content";
import { mentionQuery } from "./mentions";

const mail = mailNode({
  account_id: "1",
  message_id: "a",
  subject: "Rent",
  from: "Oskar",
});

describe("toParts", () => {
  it("keeps the order, merges text and lines, drops empty text", () => {
    expect(
      toParts([
        { type: "p", children: [{ text: "  Is " }, mail, { text: " paid?" }] },
        { type: "p", children: [{ text: "" }] },
        {
          type: "p",
          children: [{ text: "See " }, pasteNode("a\nb"), { text: " " }],
        },
      ]),
    ).toEqual([
      { type: "Text", text: "Is " },
      { type: "Mail", account_id: "1", message_id: "a" },
      { type: "Text", text: " paid?\n\nSee " },
      { type: "Paste", text: "a\nb" },
    ]);
    expect(toParts([{ type: "p", children: [{ text: " " }] }])).toEqual([]);
  });
});

describe("paste", () => {
  it("is long from 6 lines or 401 characters on", () => {
    expect(isLong("a\n".repeat(5))).toBe(false);
    expect(isLong("a\n".repeat(6))).toBe(true);
    expect(isLong("a".repeat(400))).toBe(false);
    expect(pasteLabel("a\n".repeat(34))).toBe("Pasted 34 lines");
    expect(pasteLabel("a".repeat(2300))).toBe("Pasted 2,300 characters");
  });
});

describe("mentionQuery", () => {
  it.each([
    ["@", ""],
    ["about @rent os", "rent os"],
    ["me@example.com", null],
    ["at @ 5pm", null],
    ["no", null],
  ])("%j -> %j", (before, query) => expect(mentionQuery(before)).toBe(query));
});

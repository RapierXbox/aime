// @vitest-environment jsdom
import { expect, it } from "vitest";
import { decodeSnippet, sentDate } from "./mailFormat";

it("shows a snippet as text", () => {
  expect(decodeSnippet("Tom &amp; Jerry&#39;s &lt;b&gt;")).toBe(
    "Tom & Jerry's <b>",
  );
});

it("falls back to the arrival time for a broken date header", () => {
  const received = Date.UTC(2020, 0, 2, 12);
  expect(sentDate("yesterday-ish", String(received))?.getTime()).toBe(received);
  expect(sentDate("Fri, 3 Jan 2020 12:00:00 +0000")?.getUTCDate()).toBe(3);
  expect(sentDate("yesterday-ish")).toBeNull();
});

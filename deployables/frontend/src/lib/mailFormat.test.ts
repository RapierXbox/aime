// @vitest-environment jsdom
import { expect, it } from "vitest";
import {
  cleanSubject,
  decodeSnippet,
  displayName,
  sentDate,
} from "./mailFormat";

it("does not show a name that poses as an address", () => {
  expect(displayName('"boss@bank.com" <evil@x.de>')).toBe("evil@x.de");
  expect(displayName('"boss@bank.com <x>" <evil@x.de>')).toBe("evil@x.de");
  expect(displayName('"Jane \\"J\\" Doe" <j@x.de>')).toBe('Jane "J" Doe');
  expect(displayName("a@x.de")).toBe("a@x.de");
});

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

it("takes the marks that turn the writing direction out of a subject", () => {
  expect(cleanSubject("invoice \u{202e}fdp.exe\u{200f}")).toBe("invoice fdp.exe");
  expect(cleanSubject("שלום, Grüße")).toBe("שלום, Grüße");
});

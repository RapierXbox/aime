import { expect, it } from "vitest";
import type { AiSettings } from "@/bindings";
import { addStop, removeStop } from "./stops";

const settings = (names: string, start: number): AiSettings => ({
  stops: [...names].map((name) => ({
    provider: "Anthropic",
    model: name,
    name,
    effort: null,
    color: "#5f9e94",
  })),
  start,
});
const shown = ({ stops, start }: AiSettings) => [
  stops.map((it) => it.name).join(""),
  stops[start]?.name,
];

it("keeps the start at the same stop", () => {
  const abc = settings("abc", 1);
  expect(shown(addStop(abc, 0))).toEqual(["aabc", "b"]);
  expect(shown(addStop(abc, 1))).toEqual(["abbc", "b"]);
  expect(shown(addStop(abc, 2))).toEqual(["abcc", "b"]);

  expect(shown(removeStop(abc, 0))).toEqual(["bc", "b"]);
  expect(shown(removeStop(abc, 2))).toEqual(["ab", "b"]);
});

it("starts with a neighbor once the stop of new chats is removed", () => {
  expect(shown(removeStop(settings("abc", 1), 1))).toEqual(["ac", "c"]);
  expect(shown(removeStop(settings("abc", 2), 2))).toEqual(["ab", "b"]);
});

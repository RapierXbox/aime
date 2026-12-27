import { describe, expect, it } from "vitest";
import type { ChatMessage, ChatSummary } from "@/bindings";
import { applyChatEvent } from "./chats";

const summary = (id: string, updated_at: number): ChatSummary => ({
  id,
  title: id,
  mode: "Ask",
  status: "Idle",
  mails: [],
  open_drafts: 0,
  updated_at,
});
const message = (seq: number, created_at: number, rev: number) =>
  ({
    seq,
    created_at,
    rev,
    role: "Assistant",
    parts: [],
  }) as unknown as ChatMessage;
const empty = {
  chats: null,
  contents: { a: { messages: [], mails: {}, loaded: false } },
};
const say = (it: ChatMessage) =>
  ({ type: "Message", chat_id: "a", message: it }) as const;

describe("chat events", () => {
  it("keeps the newest version of a message, also when a step is done again", () => {
    const events = [
      message(1, 5, 1),
      message(0, 1, 1),
      message(1, 5, 3),
      message(1, 5, 2),
    ];
    const state = events.map(say).reduce(applyChatEvent, empty);
    expect(state.contents.a.messages.map((it) => [it.seq, it.rev])).toEqual([
      [0, 1],
      [1, 3],
    ]);

    const again = applyChatEvent(state, say(message(1, 9, 0)));
    expect(again.contents.a.messages[1].created_at).toBe(9);
    expect(
      applyChatEvent(again, say(message(1, 5, 4))).contents.a.messages[1]
        .created_at,
    ).toBe(9);
  });

  it("sorts chats by their last change and forgets deleted ones", () => {
    const state = [summary("a", 1), summary("b", 2), summary("a", 3)]
      .map((chat) => ({ type: "Changed", chat }) as const)
      .reduce(applyChatEvent, empty);
    expect(state.chats?.map((it) => it.id)).toEqual(["a", "b"]);
    const after = applyChatEvent(state, { type: "Deleted", chat_id: "a" });
    expect(after.chats?.map((it) => it.id)).toEqual(["b"]);
    expect(after.contents).toEqual({});
  });

  it("ignores messages of chats nobody opened", () => {
    const event = {
      type: "Message",
      chat_id: "x",
      message: message(0, 1, 1),
    } as const;
    expect(applyChatEvent(empty, event)).toBe(empty);
  });
});

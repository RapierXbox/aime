import { describe, expect, it } from "vitest";
import { layoutOf, paneWidth } from "./pane";

describe("layoutOf", () => {
  const layout = (panelOpen: boolean, chatOpen: boolean, chatFull = false) => {
    const { middle, chat } = layoutOf({
      listOpen: true,
      panelOpen,
      chatOpen,
      chatFull,
    });
    return { middle, chat };
  };

  it("shows the middle alone without a chat, even if nothing is open", () => {
    const alone = { middle: true, chat: "hidden" };
    expect(layout(true, false)).toEqual(alone);
    expect(layout(false, false)).toEqual(alone);
    expect(layout(true, false, true)).toEqual(alone);
  });

  it("puts the chat beside an open mail until the mail is hidden", () => {
    expect(layout(true, true)).toEqual({ middle: true, chat: "beside" });
    expect(layout(true, true, true)).toEqual({ middle: false, chat: "full" });
  });

  it("gives the chat all the space when no mail is open", () => {
    expect(layout(false, true)).toEqual({ middle: false, chat: "full" });
  });
});

it("keeps a pane between its limits and leaves room for the middle", () => {
  expect(paneWidth("chat", 500.4, 800)).toBe(500);
  expect(paneWidth("chat", 2000, 5000)).toBe(900);
  expect(paneWidth("chat", 700, 600)).toBe(600);
  // no room at all, the window scrolls then
  expect(paneWidth("chat", 700, 100)).toBe(372);
});

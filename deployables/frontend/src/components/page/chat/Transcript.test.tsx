import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  commands,
  type ChatMessage,
  type ChatStatus,
  type ChatSummary,
  type Draft,
  type DraftFields,
  type Part,
  type ToolState,
  type View,
} from "@/bindings";
import { useChatStore } from "@/lib/chats";
import { useDraftStore } from "@/lib/DraftStore";
import { useNavigationStore } from "@/lib/NavigationStore";
import Transcript from "./Transcript";

vi.mock("@/bindings", () => ({
  commands: {
    aiSettings: vi.fn(),
    answerApproval: vi.fn(),
    answerProposal: vi.fn(),
    continueChat: vi.fn(),
    getDraft: vi.fn(),
    saveDraft: vi.fn(),
    sendChatMessage: vi.fn(),
  },
}));
vi.stubGlobal(
  "ResizeObserver",
  class {
    observe() {}
    unobserve() {}
    disconnect() {}
  },
);
Element.prototype.scrollTo = () => {};

const model = {
  provider: "Anthropic",
  model: "sonnet",
  effort: "High",
} as const;
const ok = <T,>(data: T) => ({ status: "ok" as const, data });

const fields: DraftFields = {
  to: "Lena <lena@example.com>",
  cc: "",
  bcc: "",
  subject: "Quote",
  body_text: "We take it.",
  body_html: "<p>We take it.</p>",
  quote_html: "<p>before</p>",
};
const draft = (over: Partial<Draft> = {}) =>
  ({
    id: "d",
    account_id: "1",
    fields,
    revision: 1,
    status: "Local",
    ...over,
  }) as Draft;

const user = (seq: number, ...parts: Part[]): ChatMessage => ({
  seq,
  rev: 1,
  role: "User",
  parts,
  model: null,
  problem: null,
  created_at: seq,
});
const step = (seq: number, ...parts: Part[]): ChatMessage => ({
  ...user(seq, ...parts),
  role: "Assistant",
  model,
});
const text = (it: string): Part => ({ type: "Text", text: it });
const call = (
  name: string,
  state: ToolState,
  view: View | null = null,
  input = "{}",
): Part => ({ type: "Tool", id: "call", name, input, state, view });

const mails = {
  1: {
    n: 1,
    account_id: "1",
    message_id: "m",
    subject: "Offer",
    from: "Lena <lena@example.com>",
    date: 0,
  },
};
const set = (status: ChatStatus, messages: ChatMessage[]) =>
  useChatStore.setState({
    chats: [
      { id: "c", status, mode: "Ask", mails: [] } as unknown as ChatSummary,
    ],
    contents: {
      c: {
        messages,
        mails,
        loaded: true,
      },
    },
  });

const show = (status: ChatStatus, ...messages: ChatMessage[]) => {
  set(status, messages);
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <Transcript chatId="c" />
    </QueryClientProvider>,
  ).container;
};
const button = (name: string) =>
  screen.getByRole<HTMLButtonElement>("button", { name });

beforeEach(() => {
  vi.resetAllMocks();
  useNavigationStore.setState({ chat: { id: "c" }, rightPanel: null });
  useDraftStore.setState({ buffers: {} });
  vi.mocked(commands.aiSettings).mockResolvedValue(
    ok({
      stops: [{ ...model, name: "Sonnet 5.6", color: "#5f9e94" }],
      start: 0,
    }) as never,
  );
  vi.mocked(commands.getDraft).mockResolvedValue(ok(draft()));
});
afterEach(cleanup);

describe("Transcript", () => {
  it("reads all steps up to the next message as one answer", async () => {
    show(
      "Idle",
      user(0, text("What about "), { type: "Mail", n: 1 }),
      step(
        1,
        call("read_mail", { type: "Done" }, { type: "Read", mails: [1] }),
      ),
      step(2, text("It ends on Friday [m1].")),
    );
    button("Offer");
    button("Read 1 mail");
    button("Mail 1: Offer");
    expect(await screen.findAllByText("Sonnet 5.6, high")).toHaveLength(1);
  });

  it("says that it goes on only while nothing else does", () => {
    const reading = (state: ToolState) =>
      step(1, call("read_mail", state, null, '{"mails":["m1","m2"]}'));
    show("Working", user(0, text("Hi")));
    screen.getByText("Working");
    act(() =>
      set("Working", [user(0, text("Hi")), reading({ type: "Running" })]),
    );
    screen.getByText("Reading 2 mails");
    expect(screen.queryByText("Working")).toBeNull();
    act(() => set("Working", [user(0, text("Hi")), reading({ type: "Done" })]));
    screen.getByText("Read 2 mails");
    screen.getByText("Working");
  });

  it("leaves finished answers alone while the next one is written", () => {
    const read = vi.fn(() => [text("Old answer")]);
    const old = Object.defineProperty(step(1), "parts", { get: read });
    const before = [user(0, text("Hi")), old, user(2, text("And now"))];
    show("Working", ...before, step(3, text("One")));
    screen.getByText("Old answer");
    const reads = read.mock.calls.length;
    act(() => set("Working", [...before, step(3, text("One two"))]));
    expect(read).toHaveBeenCalledTimes(reads);
  });

  it("shows the whole mail before it is sent and sends only on a click", async () => {
    vi.mocked(commands.answerApproval).mockResolvedValue(ok(null));
    const container = show(
      "NeedsApproval",
      user(0, text("Send it")),
      step(
        1,
        call(
          "send_draft",
          { type: "NeedsApproval", reason: null },
          {
            type: "Send",
            draft_id: "d",
            from: "me@example.com",
            fields: { ...fields, bcc: "boss@example.com" },
          },
        ),
      ),
    );
    for (const it of [
      "me@example.com",
      "Lena <lena@example.com>",
      "boss@example.com",
      "Quote",
      "We take it.",
    ])
      screen.getByText(it);
    // the model picks the mail, so it has to be seen
    expect(screen.getByTitle("Message content").getAttribute("srcdoc")).toMatch(
      "<p>before</p>",
    );
    expect(container.contains(document.activeElement)).toBe(false);
    fireEvent.click(button("Send"));
    expect(button("Send").disabled).toBe(true);
    expect(button("Deny").disabled).toBe(true);
    await waitFor(() =>
      expect(commands.answerApproval).toHaveBeenCalledExactlyOnceWith(
        "c",
        "call",
        true,
      ),
    );
    await waitFor(() => expect(button("Send").disabled).toBe(false));
  });

  it("sends a picked direction once and only from the end of the chat", async () => {
    const directions = step(
      1,
      call(
        "suggest_directions",
        { type: "Done" },
        {
          type: "Directions",
          directions: [
            { title: "Accept", detail: "Say yes" },
            { title: "Wait", detail: "" },
          ],
        },
      ),
    );
    vi.mocked(commands.sendChatMessage).mockResolvedValue(
      ok({ id: "c" } as ChatSummary),
    );
    show("Idle", user(0, text("Hi")), directions);
    const accept = await screen.findByRole("button", { name: /Accept/ });
    await waitFor(() => expect(accept).toHaveProperty("disabled", false));
    fireEvent.click(accept);
    await waitFor(() =>
      expect(commands.sendChatMessage).toHaveBeenCalledWith(
        "c",
        [{ type: "Picked", text: "Accept: Say yes" }],
        model,
        "Ask",
        false,
      ),
    );
    act(() =>
      set("Idle", [
        user(0, text("Hi")),
        directions,
        user(2, { type: "Picked", text: "Accept: Say yes" }),
      ]),
    );
    expect(screen.queryByRole("button", { name: /Accept|Wait/ })).toBeNull();
    screen.getByText("Picked");
  });

  it("saves what was typed before a suggestion replaces it", async () => {
    const typed = { ...fields, body_text: "We take it today." };
    const suggested = { ...fields, body_text: "We take it on Friday." };
    useDraftStore.getState().adopt(draft());
    useDraftStore.getState().change("d", typed);
    const order: string[] = [];
    vi.mocked(commands.saveDraft).mockImplementation(async () => {
      order.push("save");
      return ok(draft({ fields: typed, revision: 2 }));
    });
    vi.mocked(commands.answerProposal).mockImplementation(async () => {
      order.push("answer");
      vi.mocked(commands.getDraft).mockResolvedValue(
        ok(draft({ fields: suggested, revision: 3 })),
      );
      return ok(null);
    });
    const container = show(
      "Idle",
      user(0, text("Shorter")),
      step(
        1,
        call(
          "edit_draft",
          { type: "Done" },
          {
            type: "Proposal",
            account_id: "1",
            draft_id: "d",
            fields: suggested,
            accepted: null,
          },
        ),
      ),
    );
    expect(container.querySelector("del")?.textContent).toBe("today.");
    expect(container.querySelector("ins")?.textContent).toBe("on Friday.");
    await waitFor(() => expect(button("Use this").disabled).toBe(false));
    fireEvent.click(button("Use this"));
    await waitFor(() =>
      expect(useDraftStore.getState().buffers.d.fields).toEqual(suggested),
    );
    expect(order).toEqual(["save", "answer"]);
  });

  it("says why it stopped and goes on with the chosen model", async () => {
    vi.mocked(commands.continueChat).mockResolvedValue({
      status: "error",
      error: { kind: "ChatBusy" },
    });
    show("Idle", user(0, text("Hi")), {
      ...step(1),
      problem: { kind: "KeyMissing" },
    });
    fireEvent.click(button("Open settings"));
    expect(useNavigationStore.getState().settings).toBe("models");
    await waitFor(() => expect(button("Try again").disabled).toBe(false));
    fireEvent.click(button("Try again"));
    await screen.findByText(/still working/);
    expect(commands.continueChat).toHaveBeenCalledWith("c", model, false);
  });
});

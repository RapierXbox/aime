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
import type { PlateEditor } from "platejs/react";
import { commands, type ChatSummary, type Message } from "@/bindings";
import { useChatStore } from "@/lib/chats";
import { mentionMail, sendMessage, useComposerStore } from "@/lib/composer";
import { useNavigationStore } from "@/lib/NavigationStore";
import { qk } from "@/lib/queryKeys";
import Composer from "./Composer";

vi.mock("@/bindings", () => ({
  commands: {
    aiSettings: vi.fn(),
    aiProviders: vi.fn(),
    aiModels: vi.fn(),
    sendChatMessage: vi.fn(),
    stopChat: vi.fn(),
    getChat: vi.fn(),
  },
}));
let editor: PlateEditor;
vi.mock("platejs/react", async (orig) => {
  const m = await orig<typeof import("platejs/react")>();
  return {
    ...m,
    usePlateEditor: (...args: Parameters<typeof m.usePlateEditor>) =>
      (editor = m.usePlateEditor(...args)!),
  };
});
// jsdom has none of these
vi.stubGlobal(
  "ResizeObserver",
  class {
    observe() {}
    unobserve() {}
    disconnect() {}
  },
);
Range.prototype.getBoundingClientRect = () => new DOMRect();
Object.defineProperty(HTMLElement.prototype, "isContentEditable", {
  get(this: HTMLElement) {
    return (
      this.closest("[contenteditable]")?.getAttribute("contenteditable") ===
      "true"
    );
  },
});

const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const stop = {
  provider: "Anthropic",
  model: "sonnet",
  name: "Sonnet",
  effort: null,
  color: "#4c8fbd",
};
const chat = (id: string, status: ChatSummary["status"]) =>
  ({ id, mode: "Ask", status, mails: [], updated_at: 0 }) as never;
const message = (id: string, subject: string) =>
  ({
    provider_msg_id: id,
    subject,
    from_addr: "Oskar <o@example.com>",
    date_header: null,
    internal_date: "1",
  }) as Message;

const client = new QueryClient();
const show = async (chatId: string | null) => {
  useNavigationStore.setState({ chat: { id: chatId } });
  render(
    <QueryClientProvider client={client}>
      <Composer chatId={chatId} />
    </QueryClientProvider>,
  );
  await screen.findByRole("button", { name: "Model: Sonnet" });
  await waitFor(() => expect(document.activeElement).toBe(box()));
};
const box = () => screen.getByLabelText("Message");
const type = (text: string) => act(async () => editor.tf.insertText(text));
const paste = (text: string) =>
  act(async () => {
    fireEvent.paste(box(), {
      clipboardData: {
        getData: (it: string) => (it === "text/plain" ? text : ""),
        types: ["text/plain"],
        files: [],
      },
    });
  });

beforeEach(() => {
  vi.mocked(commands.aiSettings).mockResolvedValue(
    ok({ stops: [stop], start: 0 }),
  );
  vi.mocked(commands.aiProviders).mockResolvedValue(
    ok([
      {
        id: "Anthropic",
        kind: "Anthropic" as const,
        name: "Anthropic",
        base_url: null,
        has_key: true,
        local: false,
      },
    ]),
  );
  vi.mocked(commands.sendChatMessage).mockReset();
  useChatStore.setState({ chats: [], contents: {} });
  useComposerStore.setState({
    waiting: [],
    picked: {},
    newMode: "Ask",
    shared: {},
    sends: {},
  });
});
afterEach(cleanup);

// what is typed outlives the box, so every test has a chat of its own
describe("Composer", () => {
  it("makes a chip of a long paste, one Backspace removes it", async () => {
    await show("c1");
    await type("See ");
    await paste("line\n".repeat(34));
    expect(screen.getByText("Pasted 34 lines")).toBeTruthy();
    await act(async () => {
      fireEvent.keyDown(box(), { key: "Backspace", keyCode: 8, which: 8 });
    });
    expect(screen.queryByText("Pasted 34 lines")).toBeNull();
    expect(editor.api.string([])).toBe("See ");
  });

  it("keeps a chip that is cut and pasted again", async () => {
    const copied = new Map<string, string>();
    const clipboardData = {
      getData: (it: string) => copied.get(it) ?? "",
      setData: (it: string, text: string) => copied.set(it, text),
      types: [],
      files: [],
    };
    await show("c6");
    await paste("line\n".repeat(6));
    await act(async () => editor.tf.select([]));
    await act(async () => {
      fireEvent.cut(box(), { clipboardData });
    });
    expect(screen.queryByText("Pasted 6 lines")).toBeNull();
    // another app gets what was really pasted
    expect(copied.get("text/plain")).toBe("line\n".repeat(6));
    await act(async () => {
      fireEvent.paste(box(), { clipboardData });
    });
    expect(screen.getByText("Pasted 6 lines")).toBeTruthy();
  });

  it("turns a chip back into its text", async () => {
    await show("c2");
    await paste("x".repeat(500));
    fireEvent.click(
      screen.getByRole("button", { name: "Pasted 500 characters" }),
    );
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Insert as text" }));
    });
    expect(editor.api.string([])).toBe("x".repeat(500));
  });

  it("does not send while an input method composes, then keeps the text of a failed message", async () => {
    vi.mocked(commands.sendChatMessage)
      .mockResolvedValueOnce({
        status: "error",
        error: { kind: "Unreachable" },
      })
      .mockResolvedValue(ok(chat("c3", "Working")));
    await show("c3");
    await type("Hello");
    fireEvent.keyDown(box(), { key: "Enter", isComposing: true });
    fireEvent.keyDown(box(), { key: "Enter", keyCode: 229 });
    expect(commands.sendChatMessage).not.toHaveBeenCalled();

    fireEvent.keyDown(box(), { key: "Enter" });
    expect((await screen.findByRole("alert")).textContent).toContain(
      "No answer from the model",
    );
    expect(box().textContent).toContain("Hello");

    // the keyboard is back in the box
    await waitFor(() => expect(document.activeElement).toBe(box()));
    fireEvent.keyDown(box(), { key: "Enter" });
    await waitFor(() => expect(box().textContent).not.toContain("Hello"));
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(commands.sendChatMessage).toHaveBeenCalledTimes(2);
    expect(commands.sendChatMessage).toHaveBeenLastCalledWith(
      "c3",
      [{ type: "Text", text: "Hello" }],
      { provider: "Anthropic", model: "sonnet", effort: null },
      "Ask",
      false,
    );
  });

  it("keeps the text when its chat is left while it is sent", async () => {
    let fail = () => {};
    vi.mocked(commands.sendChatMessage).mockReturnValue(
      new Promise((resolve) => {
        const error = { kind: "Unreachable" as const };
        fail = () => resolve({ status: "error", error });
      }),
    );
    await show("c9");
    await type("Hello");
    fireEvent.keyDown(box(), { key: "Enter" });
    cleanup();
    await show("c10");
    cleanup();
    useNavigationStore.setState({ chat: { id: "c9" } });
    render(
      <QueryClientProvider client={client}>
        <Composer chatId="c9" />
      </QueryClientProvider>,
    );
    expect(box().textContent).toContain("Hello");
    expect(box().getAttribute("aria-busy")).toBe("true");
    await waitFor(() => expect(commands.sendChatMessage).toHaveBeenCalled());
    await act(async () => fail());
    await screen.findByText(/No answer from the model/);
    expect(box().textContent).toContain("Hello");
    expect(box().getAttribute("aria-busy")).toBe("false");
  });

  it("asks before another provider gets the chat", async () => {
    vi.mocked(commands.sendChatMessage).mockResolvedValue(
      ok(chat("c7", "Working")),
    );
    const model = { provider: "Ollama", model: "qwen", effort: null };
    const content = { messages: [{ seq: 1, model }], mails: {}, loaded: true };
    useChatStore.setState({ contents: { c7: content as never } });
    useComposerStore.setState({ picked: { c7: stop } });
    await show("c7");
    await type("Thanks");
    await screen.findByText(/Anthropic would get all of it/);
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(commands.sendChatMessage).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Share the chat" }));
    expect(screen.queryByText(/would get all of it/)).toBeNull();
    fireEvent.keyDown(box(), { key: "Enter" });
    await waitFor(() =>
      expect(vi.mocked(commands.sendChatMessage).mock.lastCall?.[4]).toBe(true),
    );
    // for this one message, the chat can go somewhere else and come back
    await screen.findByText(/would get all of it/);
  });

  it("takes what was typed along when a starter begins the chat", async () => {
    vi.mocked(commands.sendChatMessage).mockResolvedValue(
      ok(chat("c8", "Working")),
    );
    vi.mocked(commands.getChat).mockResolvedValue(
      ok({ summary: chat("c8", "Working"), mails: [], messages: [] }),
    );
    await show(null);
    await type("only from Lena");
    await act(() =>
      sendMessage([{ type: "Text", text: "What is new?" }], stop),
    );
    cleanup();
    await show("c8");
    expect(box().textContent).toContain("only from Lena");
    cleanup();
    await show(null);
    expect(box().textContent).not.toContain("only from Lena");
  });

  it("only offers to stop while the chat works", async () => {
    vi.mocked(commands.stopChat).mockResolvedValue(ok(null));
    useChatStore.setState({ chats: [chat("c4", "Working")] });
    await show("c4");
    await type("Next");
    fireEvent.keyDown(box(), { key: "Enter" });
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(commands.stopChat).toHaveBeenCalledWith("c4"));
    expect(commands.sendChatMessage).not.toHaveBeenCalled();
    expect(box().textContent).toContain("Next");
  });

  it("mentions a mail with @ and by shift-click, but only once", async () => {
    client.setQueryData(qk.inbox("INBOX", "1"), {
      pages: [
        {
          messages: [message("a", "Rent"), message("b", "Party")],
          next_page_param: null,
        },
      ],
      pageParams: [null],
    });
    await show("c5");
    await type("@ren");
    expect(screen.getAllByRole("option")).toHaveLength(1);
    await act(async () => {
      fireEvent.keyDown(box(), { key: "Enter" });
    });
    expect(screen.queryByRole("listbox")).toBeNull();
    await type("@par");
    expect(screen.getAllByRole("option")).toHaveLength(1);
    fireEvent.keyDown(box(), { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
    const rent = {
      account_id: "1",
      message_id: "a",
      subject: "Rent",
      from: "",
    };
    await act(async () => mentionMail(rent));
    await act(async () =>
      mentionMail({ ...rent, message_id: "b", subject: "Party" }),
    );
    expect(screen.getAllByText("Rent")).toHaveLength(1);
    expect(screen.getByText("Party")).toBeTruthy();
    await act(async () => {
      fireEvent.keyDown(box(), { key: "Backspace", keyCode: 8, which: 8 });
    });
    const chipOf = (name: string) => screen.queryByLabelText(`Remove ${name}`);
    expect(chipOf("Party")).toBeNull();

    // a click selects the chip, the next mail does not replace it
    await act(async () => {
      fireEvent.click(screen.getByText("Rent"));
    });
    await act(async () =>
      mentionMail({ ...rent, message_id: "b", subject: "Party" }),
    );
    expect(chipOf("Rent")).toBeTruthy();
    expect(chipOf("Party")).toBeTruthy();
    await type(" thanks");
    expect(editor.api.string([])).toBe(" thanks@par");
    // the X only takes its own chip, and does not select the next one
    fireEvent.click(chipOf("Rent")!);
    await type("!");
    expect(chipOf("Rent")).toBeNull();
    expect(chipOf("Party")).toBeTruthy();
    expect(editor.api.string([])).toBe(" thanks!@par");
  });
});

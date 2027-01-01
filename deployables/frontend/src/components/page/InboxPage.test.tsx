import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { commands, type Message } from "@/bindings";
import { useComposerStore } from "@/lib/composer";
import { useNavigationStore } from "@/lib/NavigationStore";
import { useSyncStore } from "@/lib/SyncStore";
import InboxPage from "./InboxPage";

vi.mock("@/bindings", () => ({ commands: { listMessages: vi.fn() } }));
// jsdom has neither
vi.stubGlobal("IntersectionObserver", class {
  observe() {}
  disconnect() {}
});
Element.prototype.scrollIntoView = () => {};

const message = (id: string) =>
  ({
    provider_msg_id: id,
    label_ids: [],
    subject: id,
    from_addr: "a@example.com",
    date_header: null,
    snippet: "",
    contents: [],
  }) as unknown as Message;

const page = (messages: Message[]) => ({
  status: "ok" as const,
  data: { messages, next_page_param: null },
});

// generous, the first render is slow on a busy machine
configure({ asyncUtilTimeout: 4000 });

const show = () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <InboxPage accountId="1" inboxId="INBOX" />
    </QueryClientProvider>,
  );
  return client;
};

const open = () => {
  const panel = useNavigationStore.getState().rightPanel;
  return panel?.view === "email" ? panel.message.provider_msg_id : null;
};

describe("InboxPage", () => {
  beforeEach(() => {
    useNavigationStore.setState({ rightPanel: null });
    vi.mocked(commands.listMessages).mockReset();
  });
  afterEach(cleanup);

  it("says that it is loading, then that the mailbox is empty", async () => {
    vi.mocked(commands.listMessages).mockResolvedValue(page([]));
    show();
    expect(screen.getByRole("status").textContent).toContain("Loading mail");
    await screen.findByText(/No mail here/);
  });

  it("offers a retry when the list cannot be loaded", async () => {
    vi.mocked(commands.listMessages)
      .mockResolvedValueOnce({ status: "error", error: "EmailNetworkError" })
      .mockResolvedValue(page([message("first")]));
    show();
    fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
    await screen.findByText("first");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("reloads the list on retry after a refresh failed", async () => {
    vi.mocked(commands.listMessages)
      .mockResolvedValueOnce(page([message("first")]))
      .mockResolvedValueOnce({ status: "error", error: "EmailNetworkError" })
      .mockResolvedValue(page([message("second"), message("first")]));
    const client = show();
    await screen.findByText("first");
    await act(() => client.invalidateQueries());
    fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
    await screen.findByText("second");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows mails as they come in while a sync runs", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    useSyncStore.setState({
      byAccount: {
        "1": { status: "syncing", progress: 0, statusMessage: null },
      },
    });
    vi.mocked(commands.listMessages)
      .mockResolvedValueOnce(page([]))
      .mockResolvedValue(page([message("first")]));
    show();
    await act(() => vi.advanceTimersByTimeAsync(6000));
    await screen.findByText("first");
    expect(screen.queryByText(/No mail here/)).toBeNull();
    // and no more once it has ended
    act(() => useSyncStore.setState({ byAccount: {} }));
    const calls = vi.mocked(commands.listMessages).mock.calls.length;
    await act(() => vi.advanceTimersByTimeAsync(20000));
    expect(commands.listMessages).toHaveBeenCalledTimes(calls);
    vi.useRealTimers();
  });

  it("waits longer after a slow reload", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    useSyncStore.setState({
      byAccount: {
        "1": { status: "syncing", progress: 0, statusMessage: null },
      },
    });
    vi.mocked(commands.listMessages).mockImplementation(
      () =>
        new Promise((done) =>
          setTimeout(() => done(page([message("first")])), 2000),
        ),
    );
    show();
    // the first load, then a reload from 5 to 7 s. the next one is 18 s after that
    await act(() => vi.advanceTimersByTimeAsync(20000));
    expect(commands.listMessages).toHaveBeenCalledTimes(2);
    await act(() => vi.advanceTimersByTimeAsync(8000));
    expect(commands.listMessages).toHaveBeenCalledTimes(3);
    useSyncStore.setState({ byAccount: {} });
    vi.useRealTimers();
  });

  it("mentions a mail in a chat on shift-click instead of opening it", async () => {
    vi.mocked(commands.listMessages).mockResolvedValue(page([message("first")]));
    show();
    fireEvent.click(await screen.findByText("first"), { shiftKey: true });
    expect(useComposerStore.getState().waiting).toEqual([
      { account_id: "1", message_id: "first", subject: "first", from: "a@example.com" },
    ]);
    expect(useNavigationStore.getState().chat).toEqual({ id: null });
    // opening waits for the drafts first, so give it the chance to happen
    await act(async () => {});
    expect(open()).toBeNull();
  });

  it("opens mails with the arrow keys and stops at both ends", async () => {
    vi.mocked(commands.listMessages).mockResolvedValue(page([message("first"), message("second")]));
    show();
    await screen.findByText("second");
    const list = screen.getByRole("group", { name: /Messages/ });
    for (const [key, expected] of [
      ["ArrowDown", "first"],
      ["ArrowDown", "second"],
      ["ArrowDown", "second"],
      ["ArrowUp", "first"],
      ["ArrowUp", "first"],
    ]) {
      fireEvent.keyDown(list, { key });
      await waitFor(() => expect(open()).toBe(expected));
    }
  });
});

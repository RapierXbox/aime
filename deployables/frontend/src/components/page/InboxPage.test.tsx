import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { commands, type Message } from "@/bindings";
import { useNavigationStore } from "@/lib/NavigationStore";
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

const show = () =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <InboxPage accountId="1" inboxId="INBOX" />
    </QueryClientProvider>,
  );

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

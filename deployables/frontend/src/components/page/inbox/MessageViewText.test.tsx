import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { commands, type Message } from "@/bindings";
import { MessageView } from "./MessageView";

vi.mock("@/bindings", () => ({ commands: { getMessage: vi.fn() } }));
afterEach(cleanup);

const show = (internal_date: string | null) => {
  const message = {
    provider_msg_id: "m",
    contents: [],
    label_ids: [],
    internal_date,
    date_header: null,
    subject: "s",
  } as unknown as Message;
  vi.mocked(commands.getMessage).mockResolvedValue({
    status: "ok",
    data: message,
  });
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MessageView accountId="1" message={message} />
    </QueryClientProvider>,
  );
};

it("says that a downloaded mail has no text", async () => {
  show("1700000000000");
  expect(await screen.findByText("This message has no text.")).toBeTruthy();
});

it("says that a mail is not downloaded yet", async () => {
  show(null);
  expect(await screen.findByText(/not downloaded yet/)).toBeTruthy();
});

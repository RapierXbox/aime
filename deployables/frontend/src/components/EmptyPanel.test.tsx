import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { commands } from "@/bindings";
import { useNavigationStore } from "@/lib/NavigationStore";
import { qk } from "@/lib/queryKeys";
import { useSyncStore } from "@/lib/SyncStore";
import AddGoogleAccount from "./AddGoogleAccount";
import EmptyPanel from "./EmptyPanel";

vi.mock("@/bindings", () => ({
  commands: {
    emailListAccounts: vi.fn(),
    registerGmailAccount: vi.fn(),
  },
}));

const ok = <T,>(data: T) => ({ status: "ok", data }) as const;
const sync = vi.fn();

const show = () =>
  render(
    <QueryClientProvider
      client={
        new QueryClient({ defaultOptions: { queries: { retry: false } } })
      }
    >
      <EmptyPanel />
    </QueryClientProvider>,
  );
const signIn = async () =>
  fireEvent.click(
    (await screen.findAllByAltText("Sign in with Google"))[0].closest(
      "button",
    )!,
  );

beforeEach(() => {
  vi.clearAllMocks();
  useSyncStore.setState({ sync });
  useNavigationStore.setState({ inbox: null });
  vi.mocked(commands.emailListAccounts).mockResolvedValue(ok([]));
});
afterEach(cleanup);

it("syncs and opens the inbox of a newly added account", async () => {
  vi.mocked(commands.registerGmailAccount).mockResolvedValue(ok(null));
  show();
  await screen.findByText("Welcome to AiMe");
  vi.mocked(commands.emailListAccounts).mockResolvedValue(
    ok([{ id: "1", name: "me@example.com", signed_out: false }]),
  );
  await signIn();
  expect(await screen.findByText("Select an email to view it")).toBeTruthy();
  expect(sync).toHaveBeenCalledExactlyOnceWith("1");
  expect(useNavigationStore.getState().inbox).toEqual({
    accountId: "1",
    inboxId: "INBOX",
  });
});

it("syncs only the account that was signed in again, not one still signed out", async () => {
  const account = (id: string, signed_out: boolean) => ({
    id,
    name: `${id}@example.com`,
    signed_out,
  });
  const client = new QueryClient();
  client.setQueryData(qk.accounts, [account("1", true), account("2", true)]);
  vi.mocked(commands.registerGmailAccount).mockResolvedValue(ok(null));
  vi.mocked(commands.emailListAccounts).mockResolvedValue(
    ok([account("1", true), account("2", false)]),
  );
  render(
    <QueryClientProvider client={client}>
      <AddGoogleAccount />
    </QueryClientProvider>,
  );
  await signIn();
  await vi.waitFor(() =>
    expect(useNavigationStore.getState().inbox?.accountId).toBe("2"),
  );
  expect(sync).toHaveBeenCalledExactlyOnceWith("2");
});

it("says why adding an account failed", async () => {
  vi.mocked(commands.registerGmailAccount).mockResolvedValue({
    status: "error",
    error: "EmailAuthorizationRequired",
  });
  show();
  await signIn();
  expect((await screen.findByRole("alert")).textContent).toMatch(/allow it/);
  expect(sync).not.toHaveBeenCalled();
});

it("offers a retry when the accounts cannot be loaded", async () => {
  vi.mocked(commands.emailListAccounts).mockResolvedValueOnce({
    status: "error",
    error: { Sqlx: "PoolTimedOut" },
  });
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
  expect(await screen.findByText("Welcome to AiMe")).toBeTruthy();
});

import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Activity } from "react";
import {
  focusManager,
  onlineManager,
  QueryClient,
  QueryClientProvider,
} from "@tanstack/react-query";
import { commands, events, type SearchHit, type SearchIndex } from "@/bindings";
import AimeSession from "@/components/AimeSession";
import { useAuthStore } from "@/lib/AuthStore";
import { useNavigationStore } from "@/lib/NavigationStore";
import SearchPage from "./SearchPage";
import SearchSection from "./settings/SearchSection";

vi.mock("@/bindings", () => ({
  commands: {
    aimeAuth: vi.fn(),
    searchIndex: vi.fn(),
    searchSetEnabled: vi.fn(),
    searchResume: vi.fn(),
    searchMail: vi.fn(),
  },
  events: {
    aimeAuth: { listen: vi.fn(async () => () => {}) },
    searchIndex: { listen: vi.fn(async () => () => {}) },
    backupActivity: { listen: vi.fn(async () => () => {}) },
  },
}));

const ok = <T,>(data: T) => ({ status: "ok", data }) as const;

const ready: SearchIndex = {
  enabled: true,
  indexed: 1200,
  total: 1200,
  state: { kind: "Idle" },
};

const hit = (id: string, subject: string): SearchHit => ({
  account_id: "1",
  message: {
    provider_msg_id: id,
    label_ids: [],
    subject,
    from_addr: '"Jane Doe" <jane@example.com>',
    internal_date: Date.UTC(2020, 0, 2),
  } as unknown as SearchHit["message"],
});

const Search = () => {
  const query = useNavigationStore((it) => it.search);
  return <SearchPage query={query ?? ""} />;
};

const show = (page: React.ReactNode) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <AimeSession />
      {page}
    </QueryClientProvider>,
  );

const click = async (name: string) =>
  fireEvent.click(await screen.findByRole("button", { name }));

const search = async (query: string) => {
  const input = await screen.findByLabelText("Search mail");
  fireEvent.change(input, { target: { value: query } });
  await click("Search");
};

/** what the rust side sends when the index changes */
const indexChanges = (index: SearchIndex) =>
  act(() =>
    vi.mocked(events.searchIndex.listen).mock.lastCall![0]({
      payload: index,
    } as never),
  );

beforeEach(() => {
  vi.clearAllMocks();
  useAuthStore.setState({ status: "loggedIn" });
  useNavigationStore.setState({ search: "", settings: null, rightPanel: null });
  vi.mocked(commands.aimeAuth).mockResolvedValue(
    ok({ status: "LoggedIn", email: "me@example.com" }),
  );
  vi.mocked(commands.searchIndex).mockResolvedValue(ok(ready));
  vi.mocked(commands.searchSetEnabled).mockResolvedValue(ok(null));
  vi.mocked(commands.searchResume).mockResolvedValue(ok(null));
});
afterEach(cleanup);

it("says what is sent before it can be turned on", async () => {
  vi.mocked(commands.searchIndex).mockResolvedValue(
    ok({ ...ready, enabled: false, indexed: 0 }),
  );
  show(<SearchSection />);
  expect(await screen.findByText(/nothing is sent/)).toBeTruthy();
  expect(screen.getByText(/uses your credits/)).toBeTruthy();
  expect(commands.searchSetEnabled).not.toHaveBeenCalled();

  await click("Turn on");
  expect(commands.searchSetEnabled).toHaveBeenCalledWith(true);
  indexChanges({ ...ready, indexed: 64, state: { kind: "Running" } });
  expect(await screen.findByText(/64 of .* indexing the rest/)).toBeTruthy();

  await click("Turn off");
  expect(commands.searchSetEnabled).toHaveBeenLastCalledWith(false);
});

it("says why indexing stopped and continues on request", async () => {
  vi.mocked(commands.searchIndex).mockResolvedValue(
    ok({
      ...ready,
      indexed: 64,
      state: {
        kind: "Stopped",
        error: { kind: "OutOfCredits" },
        retry_in_secs: null,
      },
    }),
  );
  show(<SearchSection />);
  expect((await screen.findByRole("alert")).textContent).toMatch(/no credits/);
  await click("Continue");
  expect(commands.searchResume).toHaveBeenCalledOnce();
  indexChanges(ready);
  await vi.waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
});

it("leads to the settings while it is off or logged out", async () => {
  useAuthStore.setState({ status: "loggedOut" });
  vi.mocked(commands.aimeAuth).mockResolvedValue(
    ok({ status: "LoggedOut", device_removed: false }),
  );
  show(<Search />);
  await click("Set up search");
  expect(useNavigationStore.getState().settings).toBe("search");
});

it("searches when submitted, not while typing, and opens a result", async () => {
  vi.mocked(commands.searchMail).mockResolvedValue(
    ok([hit("b", "Roof invoice"), hit("a", "Lunch")]),
  );
  show(<Search />);
  const input = await screen.findByLabelText("Search mail");
  fireEvent.change(input, { target: { value: "unpaid" } });
  expect(commands.searchMail).not.toHaveBeenCalled();
  await search("  unpaid bills ");
  expect(await screen.findByText("Roof invoice")).toBeTruthy();
  expect(commands.searchMail).toHaveBeenCalledExactlyOnceWith("unpaid bills");
  // in the order of the rust side
  expect(screen.getAllByText(/Roof|Lunch/).map((it) => it.textContent)).toEqual(
    ["Roof invoice", "Lunch"],
  );

  fireEvent.click(screen.getByText("Roof invoice"));
  await vi.waitFor(() =>
    expect(useNavigationStore.getState().rightPanel).toMatchObject({
      view: "email",
      accountId: "1",
      message: { provider_msg_id: "b" },
    }),
  );

  // the same search again asks again, also after another one
  await click("Search");
  await vi.waitFor(() => expect(commands.searchMail).toHaveBeenCalledTimes(2));
  await search("football");
  await vi.waitFor(() => expect(commands.searchMail).toHaveBeenCalledTimes(3));
  vi.mocked(commands.searchMail).mockResolvedValue(ok([hit("a", "Lunch")]));
  await search("unpaid bills");
  await vi.waitFor(() => expect(screen.queryByText("Roof invoice")).toBeNull());
  expect(await screen.findByText("Lunch")).toBeTruthy();
  expect(commands.searchMail).toHaveBeenCalledTimes(4);
});

it("shows a failed search and tries again", async () => {
  vi.mocked(commands.searchMail)
    .mockResolvedValueOnce({
      status: "error",
      error: { kind: "OutOfCredits" },
    })
    .mockResolvedValueOnce(ok([]));
  show(<Search />);
  await search("bills");
  expect((await screen.findByRole("alert")).textContent).toMatch(/no credits/);
  expect(commands.searchMail).toHaveBeenCalledOnce();
  await click("Retry");
  expect(await screen.findByText(/Nothing found/)).toBeTruthy();
});

it("says that the index is built again instead of finding nothing", async () => {
  vi.mocked(commands.searchMail)
    .mockImplementationOnce(async () => {
      // what the indexer does right after
      indexChanges({ ...ready, indexed: 0, state: { kind: "Running" } });
      return { status: "error", error: { kind: "IndexRebuilding" } };
    })
    .mockResolvedValueOnce(ok([hit("b", "Roof invoice")]));
  show(<Search />);
  await search("bills");
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /indexed again/,
  );
  expect(screen.getByText(/0 of .* indexing the rest/)).toBeTruthy();
  expect(screen.queryByText(/Nothing found/)).toBeNull();

  indexChanges(ready);
  // the message about the new model is over, but nothing is searched without a click
  await screen.findByRole("button", { name: "Search again" });
  expect(screen.queryByRole("alert")).toBeNull();
  expect(commands.searchMail).toHaveBeenCalledTimes(1);
  await click("Search again");
  expect(await screen.findByText("Roof invoice")).toBeTruthy();
});

it("does not search a failed search again by itself", async () => {
  vi.mocked(commands.searchMail).mockResolvedValue({
    status: "error",
    error: { kind: "IndexRebuilding" },
  });
  const client = new QueryClient();
  const page = (mode: "visible" | "hidden") => (
    <QueryClientProvider client={client}>
      <AimeSession />
      <Activity mode={mode}>
        <Search />
      </Activity>
    </QueryClientProvider>
  );
  const { rerender } = render(page("visible"));
  await search("bills");
  await screen.findByRole("alert");

  // the window comes back, the network too, the settings are opened and closed
  await act(async () => {
    focusManager.setFocused(false);
    focusManager.setFocused(true);
    onlineManager.setOnline(false);
    onlineManager.setOnline(true);
  });
  rerender(page("hidden"));
  await act(async () => rerender(page("visible")));
  focusManager.setFocused(undefined);
  expect(commands.searchMail).toHaveBeenCalledOnce();
});

it("does not call a half indexed mailbox empty", async () => {
  vi.mocked(commands.searchMail).mockResolvedValue(ok([]));
  show(<Search />);
  await screen.findByLabelText("Search mail");
  indexChanges({ ...ready, indexed: 7, state: { kind: "Running" } });
  await search("bills");
  expect(await screen.findByText(/Nothing found yet, only 7 of/)).toBeTruthy();

  indexChanges(ready);
  expect(
    await screen.findByRole("button", { name: "Search again" }),
  ).toBeTruthy();
});

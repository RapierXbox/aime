import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { commands, type BackupStatus } from "@/bindings";
import { useAuthStore } from "@/lib/AuthStore";
import { askAfterLogOut, requestLogOut, useLogOutStore } from "@/lib/logOut";
import LogOutDialog from "./LogOutDialog";

vi.mock("@/bindings", () => ({
  commands: {
    aimeAuth: vi.fn(),
    aimeLogOut: vi.fn(),
    aimeLogOutEverywhere: vi.fn(),
    backupStatus: vi.fn(),
    backupRemoveLocal: vi.fn(),
  },
  events: { aimeAuth: { listen: vi.fn(async () => () => {}) } },
}));

const ok = <T,>(data: T) => ({ status: "ok", data }) as const;
const copy = {
  name: "replaced-1.sqlite",
  kind: "Replaced" as const,
  created_at: 1,
  size_bytes: 1,
};
const setStatus = (status: Partial<BackupStatus>) =>
  vi
    .mocked(commands.backupStatus)
    .mockResolvedValue(
      ok({
        enabled: true,
        unclaimed: false,
        activity: { kind: "Idle" },
        copies: [],
        ...status,
      }),
    );
const click = async (name: string) =>
  fireEvent.click(await screen.findByRole("button", { name }));

beforeEach(async () => {
  vi.clearAllMocks();
  useLogOutStore.setState({ question: null });
  useAuthStore.setState({ status: "loggedIn", email: "me@example.com" });
  vi.mocked(commands.aimeAuth).mockResolvedValue(
    ok({ status: "LoggedOut", device_removed: false }),
  );
  vi.mocked(commands.aimeLogOut).mockResolvedValue(
    ok({ device_removed: true }),
  );
  vi.mocked(commands.backupRemoveLocal).mockResolvedValue(ok(null));
  setStatus({});
  render(
    <QueryClientProvider client={new QueryClient()}>
      <LogOutDialog />
    </QueryClientProvider>,
  );
});
afterEach(cleanup);

it("logs out without asking when nothing would stay behind", async () => {
  setStatus({ enabled: false });
  await requestLogOut("device");
  expect(commands.aimeLogOut).toHaveBeenCalled();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("keeps the key and the copies unless asked to remove them", async () => {
  setStatus({ copies: [copy, { ...copy, name: "replaced-2.sqlite" }] });
  await requestLogOut("device");
  const dialog = await screen.findByRole("dialog");
  expect(dialog.textContent).toContain("2 copies of your mail");
  expect(commands.aimeLogOut).not.toHaveBeenCalled();

  await click("Log out");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(commands.aimeLogOut).toHaveBeenCalled();
  expect(commands.backupRemoveLocal).not.toHaveBeenCalled();
});

it("warns about the 12 words before removing", async () => {
  await requestLogOut("device");
  expect(screen.queryByText(/12 words/)).toBeNull();
  fireEvent.click(await screen.findByRole("checkbox"));
  expect(screen.getByRole("alert").textContent).toContain("12 words");

  await click("Log out and remove");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(commands.backupRemoveLocal).toHaveBeenCalled();
});

it("does not log out a second time when only the removal failed", async () => {
  vi.mocked(commands.backupRemoveLocal).mockResolvedValueOnce({
    status: "error",
    error: { kind: "Disk" },
  });
  await requestLogOut("device");
  fireEvent.click(await screen.findByRole("checkbox"));
  await click("Log out and remove");
  await click("Try again");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(commands.aimeLogOut).toHaveBeenCalledTimes(1);
  expect(commands.backupRemoveLocal).toHaveBeenCalledTimes(2);
});

it("removes and says what failed when the login is gone anyway", async () => {
  vi.mocked(commands.aimeLogOutEverywhere).mockResolvedValue({
    status: "error",
    error: { kind: "Keyring" },
  });
  await requestLogOut("everywhere");
  fireEvent.click(await screen.findByRole("checkbox"));
  await click("Log out and remove");
  await screen.findByText(/You are logged out/);
  expect(commands.backupRemoveLocal).toHaveBeenCalled();
});

it("stays logged in and removes nothing when the logout fails", async () => {
  vi.mocked(commands.aimeAuth).mockResolvedValue(
    ok({ status: "LoggedIn", email: "me@example.com" }),
  );
  vi.mocked(commands.aimeLogOutEverywhere).mockResolvedValue({
    status: "error",
    error: { kind: "Unreachable" },
  });
  await requestLogOut("everywhere");
  fireEvent.click(await screen.findByRole("checkbox"));
  await click("Log out and remove");
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(2));
  expect(commands.backupRemoveLocal).not.toHaveBeenCalled();
});

it("says what is still here when removing fails", async () => {
  vi.mocked(commands.backupRemoveLocal).mockResolvedValue({
    status: "error",
    error: { kind: "Disk" },
  });
  await requestLogOut("device");
  fireEvent.click(await screen.findByRole("checkbox"));
  await click("Log out and remove");
  await screen.findByText(/still keeps the key for your backups/);
});

it("cannot be closed while it runs", async () => {
  vi.mocked(commands.aimeLogOut).mockReturnValue(new Promise(() => {}));
  await requestLogOut("device");
  await click("Log out");
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "Log out" }).hasAttribute("disabled"),
    ).toBe(true),
  );
  fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
  expect(screen.queryByRole("dialog")).not.toBeNull();
});

it("changes nothing when cancelled", async () => {
  await requestLogOut("everywhere");
  await click("Cancel");
  expect(commands.aimeLogOutEverywhere).not.toHaveBeenCalled();
  expect(commands.aimeLogOut).not.toHaveBeenCalled();
});

it("says that something may be left when it cannot be checked", async () => {
  vi.mocked(commands.backupStatus).mockResolvedValue({
    status: "error",
    error: { kind: "Keyring" },
  });
  await requestLogOut("device");
  const dialog = await screen.findByRole("dialog");
  expect(dialog.textContent).toContain("may be left");
  expect(screen.queryByRole("checkbox")).toBeNull();
  expect(commands.aimeLogOut).not.toHaveBeenCalled();
  await click("Log out");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(commands.aimeLogOut).toHaveBeenCalled();
});

it("asks after the account was deleted and removes only on a yes", async () => {
  await askAfterLogOut("deleted");
  await screen.findByText("Your account was deleted");
  const remove = screen.getByRole("button", { name: "Remove" });
  expect(remove.hasAttribute("disabled")).toBe(true);
  fireEvent.click(screen.getByRole("checkbox"));
  expect(screen.getByRole("alert").textContent).toContain(
    "deleted with the account",
  );
  await click("Remove");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(commands.backupRemoveLocal).toHaveBeenCalled();
  expect(commands.aimeLogOut).not.toHaveBeenCalled();
});

it("keeps everything when told so after the device was removed", async () => {
  await askAfterLogOut("removed");
  await screen.findByText(/This device was removed/);
  await click("Keep");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(commands.backupRemoveLocal).not.toHaveBeenCalled();
});

it("does not ask afterwards when nothing is left", async () => {
  setStatus({ enabled: false, unclaimed: true });
  await askAfterLogOut("removed");
  expect(screen.queryByRole("dialog")).toBeNull();
});

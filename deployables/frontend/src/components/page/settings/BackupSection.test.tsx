import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  commands,
  events,
  type Backup,
  type BackupActivity,
  type BackupStatus,
} from "@/bindings";
import AimeSession from "@/components/AimeSession";
import { useAuthStore } from "@/lib/AuthStore";
import BackupSection from "./BackupSection";

vi.mock("@/bindings", () => ({
  commands: {
    aimeAuth: vi.fn(),
    backupStatus: vi.fn(),
    backupNewKey: vi.fn(),
    backupKeepNewKey: vi.fn(),
    backupEnterKey: vi.fn(),
    backupForgetKey: vi.fn(),
    backupClaimKey: vi.fn(),
    backupForgetOldKey: vi.fn(),
    backupList: vi.fn(),
    backupCreate: vi.fn(),
    backupRestore: vi.fn(),
    backupDelete: vi.fn(),
    backupUseCopy: vi.fn(),
    backupDeleteCopy: vi.fn(),
  },
  events: {
    aimeAuth: { listen: vi.fn(async () => () => {}) },
    searchIndex: { listen: vi.fn(async () => () => {}) },
    backupActivity: { listen: vi.fn(async () => () => {}) },
  },
}));

const ok = <T,>(data: T) => ({ status: "ok", data }) as const;
const WORDS = Array.from({ length: 12 }, (_, i) => `word${i + 1}`);

const click = async (name: string) =>
  fireEvent.click(await screen.findByRole("button", { name }));

const setStatus = (status: Partial<BackupStatus>) =>
  vi
    .mocked(commands.backupStatus)
    .mockResolvedValue(
      ok({
        enabled: false,
        unclaimed: false,
        activity: { kind: "Idle" },
        copies: [],
        ...status,
      }),
    );
const setBackups = (...backups: Partial<Backup>[]) =>
  vi.mocked(commands.backupList).mockResolvedValue(
    ok({
      backups: backups.map((backup, i) => ({
        id: i + 1,
        created_at: 1_700_000_000 + i,
        size_bytes: 2_500_000,
        problem: null,
        ...backup,
      })),
      storage_used_bytes: 2_500_000 * backups.length,
      storage_limit_bytes: 5 * 2 ** 30,
    }),
  );

const report = (activity: BackupActivity) =>
  act(async () => {
    const listener = vi.mocked(events.backupActivity.listen).mock.calls[0][0];
    listener({ event: "backup-activity", id: 0, payload: activity });
  });

const show = () =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <AimeSession />
      <BackupSection />
    </QueryClientProvider>,
  );

beforeEach(() => {
  vi.clearAllMocks();
  useAuthStore.setState({ status: "loggedIn", email: "me@example.com" });
  vi.mocked(commands.aimeAuth).mockResolvedValue(
    ok({ status: "LoggedIn", email: "me@example.com" }),
  );
  setStatus({});
  setBackups();
});
afterEach(cleanup);

it("is off, and says what a lost key means before a key is made", async () => {
  show();
  expect(await screen.findByText(/off and nothing is sent/)).toBeTruthy();
  expect(
    screen.getByText(/If you lose the key, the backups are lost/),
  ).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Back up now" })).toBeNull();
  expect(commands.backupNewKey).not.toHaveBeenCalled();
});

it("shows a new key once and uses it only after it was written down", async () => {
  vi.mocked(commands.backupNewKey).mockResolvedValue(
    ok({ words: WORDS, qr_code: "<svg/>" }),
  );
  vi.mocked(commands.backupKeepNewKey).mockImplementation(async () => {
    setStatus({ enabled: true });
    return ok(null);
  });
  show();
  await click("Turn on with a new key");
  await screen.findByRole("img", { name: /QR code/ });
  expect(screen.getAllByRole("listitem").map((it) => it.textContent)).toEqual(
    WORDS.map((word, i) => `${i + 1}. ${word}`),
  );

  await click("Turn on");
  expect(commands.backupKeepNewKey).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("checkbox"));
  await click("Turn on");
  await screen.findByRole("button", { name: "Back up now" });
  expect(screen.queryByText("word1")).toBeNull();
});

it("forgets a new key that was not kept", async () => {
  vi.mocked(commands.backupNewKey).mockResolvedValue(
    ok({ words: WORDS, qr_code: "<svg/>" }),
  );
  show();
  await click("Turn on with a new key");
  await screen.findByText("word1");
  await click("Cancel");
  await screen.findByRole("button", { name: "Turn on with a new key" });
  expect(screen.queryByText("word1")).toBeNull();
  expect(commands.backupKeepNewKey).not.toHaveBeenCalled();
});

it("says when an entered key is the wrong one", async () => {
  setBackups({ problem: "NoKey" });
  vi.mocked(commands.backupEnterKey).mockResolvedValue({
    status: "error",
    error: { kind: "WrongBackupKey" },
  });
  show();
  expect(await screen.findByText(/enter its key to restore it/)).toBeTruthy();
  await click("I have a key");
  fireEvent.change(screen.getByLabelText(/12 words/), {
    target: { value: "some other words" },
  });
  await click("Turn on");
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /does not fit the backups/,
  );
  expect(commands.backupEnterKey).toHaveBeenCalledExactlyOnceWith(
    "some other words",
  );
});

it("follows a backup from the start to the new list", async () => {
  setStatus({ enabled: true });
  show();
  await screen.findByText("There are no backups yet.");
  await click("Back up now");
  expect(commands.backupCreate).toHaveBeenCalledOnce();

  await report({ kind: "Running", step: "Uploading", percent: 40 });
  const progress = await screen.findByRole("progressbar", {
    name: "Uploading",
  });
  expect(progress.getAttribute("aria-valuenow")).toBe("40");
  const button = screen.getByRole("button", { name: "Back up now" });
  expect((button as HTMLButtonElement).disabled).toBe(true);

  setBackups({});
  await report({ kind: "Idle" });
  await screen.findByRole("button", { name: "Download" });
  expect(screen.queryByRole("progressbar")).toBeNull();
});

it("says why a backup did not work", async () => {
  setStatus({ enabled: true });
  show();
  await screen.findByText("There are no backups yet.");
  for (const [error, message] of [
    [{ kind: "OutOfCredits" }, /no credits/],
    [{ kind: "BackupLimit" }, /Delete an old one first/],
    [{ kind: "AccountFull" }, /Delete an older backup, then back up again/],
    [{ kind: "BackupTooBig" }, /larger than the aime server allows/],
    [{ kind: "ServerFull" }, /no space left/],
    [{ kind: "RateLimited", retry_after_secs: 30 }, /in 30s/],
    [{ kind: "Unreachable" }, /internet connection/],
  ] as const) {
    setStatus({ enabled: true, activity: { kind: "Failed", error } });
    await report({ kind: "Failed", error });
    expect((await screen.findByText(message)).getAttribute("role")).toBe(
      "alert",
    );
  }
  expect(screen.getByText(/are as they were/)).toBeTruthy();
});

it("offers only backups that this device can open", async () => {
  setStatus({ enabled: true });
  setBackups({}, { problem: "OtherKey" }, { problem: "TooNew" });
  show();
  await screen.findByText(/made with another key/);
  expect(screen.getByText(/needs a newer version/)).toBeTruthy();
  expect(screen.getAllByRole("button", { name: "Download" })).toHaveLength(1);
  expect(screen.getAllByRole("button", { name: "Delete" })).toHaveLength(3);

  await click("Download");
  expect(commands.backupRestore).toHaveBeenCalledExactlyOnceWith(1);
});

it("asks another question before the only usable backup is deleted", async () => {
  setStatus({ enabled: true });
  setBackups({}, { problem: "OtherKey" });
  show();
  const [only, other] = await screen.findAllByRole("button", {
    name: "Delete",
  });
  expect(screen.getByText(/4[.,]8 MB of 5 GB used/)).toBeTruthy();

  fireEvent.click(other);
  expect(screen.queryByText(/the only backup/)).toBeNull();
  fireEvent.click(only);
  expect(screen.getByText(/the only backup/)).toBeTruthy();
  expect(commands.backupDelete).not.toHaveBeenCalled();
});

it("shows the space without a limit when there is none", async () => {
  vi.mocked(commands.backupList).mockResolvedValue(
    ok({
      backups: [
        { id: 1, created_at: 1, size_bytes: 1_500_000_000, problem: null },
      ],
      storage_used_bytes: 1_500_000_000,
      storage_limit_bytes: null,
    }),
  );
  show();
  expect(await screen.findByText(/1[.,]4 GB in total/)).toBeTruthy();
});

it("restores a downloaded backup only after asking", async () => {
  vi.mocked(commands.backupUseCopy).mockResolvedValue(ok(null));
  setStatus({
    enabled: true,
    copies: [
      {
        name: "downloaded-5.sqlite",
        kind: "Downloaded",
        created_at: 5,
        size_bytes: 1,
      },
      {
        name: "replaced-3.sqlite",
        kind: "Replaced",
        created_at: 3,
        size_bytes: 1,
      },
    ],
  });
  show();
  const entry = (await screen.findByText(/^Backup from/)).closest("li")!;
  const button = () => within(entry).getByRole("button", { name: "Restore" });
  fireEvent.click(button());
  expect(commands.backupUseCopy).not.toHaveBeenCalled();
  expect(
    within(entry).getByText(/What you have now is kept here/),
  ).toBeTruthy();
  fireEvent.click(button());
  await vi.waitFor(() =>
    expect(commands.backupUseCopy).toHaveBeenCalledExactlyOnceWith(
      "downloaded-5.sqlite",
    ),
  );
  expect(screen.getByRole("button", { name: "Go back" })).toBeTruthy();
});

it("deletes a backup and turns off only after asking", async () => {
  setStatus({ enabled: true });
  setBackups({});
  vi.mocked(commands.backupDelete).mockResolvedValue(ok(null));
  vi.mocked(commands.backupForgetKey).mockResolvedValue(ok(null));
  show();
  await click("Delete");
  expect(commands.backupDelete).not.toHaveBeenCalled();
  setBackups();
  await click("Delete");
  await screen.findByText("There are no backups yet.");
  expect(commands.backupDelete).toHaveBeenCalledExactlyOnceWith(1);

  await click("Turn off");
  expect(commands.backupForgetKey).not.toHaveBeenCalled();
  expect(screen.getByText(/You need the 12 words/)).toBeTruthy();
  setStatus({});
  await click("Turn off");
  await screen.findByText(/off and nothing is sent/);
});

it("keeps the mail from before a restore in reach without a login", async () => {
  useAuthStore.setState({ status: "loading" });
  vi.mocked(commands.aimeAuth).mockResolvedValue(
    ok({ status: "LoggedOut", device_removed: false }),
  );
  setStatus({
    copies: [
      {
        name: "replaced-3.sqlite",
        kind: "Replaced",
        created_at: 3,
        size_bytes: 1,
      },
    ],
  });
  show();
  expect(await screen.findByRole("button", { name: "Go back" })).toBeTruthy();
  expect(await screen.findByLabelText("Password")).toBeTruthy();
  expect(commands.backupList).not.toHaveBeenCalled();
});

it("uses a key from before only when told to", async () => {
  setStatus({ unclaimed: true });
  vi.mocked(commands.backupClaimKey).mockImplementation(async () => {
    setStatus({ enabled: true });
    return ok(null);
  });
  show();
  await screen.findByText(/backup key from before/);
  expect(commands.backupClaimKey).not.toHaveBeenCalled();
  await click("Use it for this account");
  await screen.findByRole("button", { name: "Back up now" });
});

it("says so before the only backup is deleted, also without its key", async () => {
  setBackups({ problem: "NoKey" });
  show();
  await click("Delete");
  expect(
    await screen.findByText(/only backup of your account/),
  ).toBeTruthy();
});

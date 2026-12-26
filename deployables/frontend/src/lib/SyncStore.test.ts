import { expect, it, vi } from "vitest";
import { commands, type Job } from "@/bindings";
import { showSyncJob, syncErrorMessage, useSyncStore } from "./SyncStore";

vi.mock("@/bindings", () => ({ commands: { emailSync: vi.fn() } }));
vi.mock("./DraftStore", () => ({ syncDraftAccount: () => Promise.resolve() }));

it("explains why a sync failed", () => {
  expect(syncErrorMessage({ GmailApiErr: "RateLimited" })).toMatch(/rate limit/);
  expect(syncErrorMessage({ GmailApiErr: "HttpError" })).toMatch(/internet/);
  expect(syncErrorMessage({ GmailApiErr: { Failure: 403 } })).toMatch(/Reconnect/);
  expect(syncErrorMessage({ GmailApiErr: { Failure: 503 } })).toMatch(/HTTP 503/);
  expect(syncErrorMessage("AccountNotFound")).toMatch(/unexpectedly/);
});

it("keeps a running sync visible when the timer of the previous one ends", async () => {
  vi.useFakeTimers();
  const status = () => useSyncStore.getState().byAccount["1"].status;
  const { sync } = useSyncStore.getState();

  vi.mocked(commands.emailSync).mockResolvedValueOnce({ status: "ok", data: null });
  sync("1");
  await vi.advanceTimersByTimeAsync(1000);
  expect(status()).toBe("ok");

  vi.mocked(commands.emailSync).mockReturnValueOnce(new Promise(() => {}));
  sync("1");
  await vi.advanceTimersByTimeAsync(10_000);
  expect(status()).toBe("syncing");
  vi.useRealTimers();
});

it("shows job updates only on the account that is syncing", () => {
  const job = (account_id: string, step: string | null, completed?: number) =>
    ({
      account_id,
      status: {
        type: "Running",
        step,
        progress: completed === undefined ? null : { completed, total: 4 },
      },
    }) as Job;
  const syncing = { status: "syncing", progress: null, statusMessage: null } as const;
  const done = { status: "ok", progress: 1, statusMessage: "synced" } as const;
  useSyncStore.setState({ byAccount: { "1": syncing, "2": done } });
  const state = () => useSyncStore.getState().byAccount;

  showSyncJob(job("1", null));
  expect(state()["1"].progress).toBe(0);
  showSyncJob(job("1", "Loading Emails", 2));
  showSyncJob(job("1", "Updating Labels"));
  expect(state()["1"]).toMatchObject({ progress: 0.5, statusMessage: "Updating Labels" });

  showSyncJob(job("2", "late", 1));
  expect(state()["2"]).toEqual(done);
});

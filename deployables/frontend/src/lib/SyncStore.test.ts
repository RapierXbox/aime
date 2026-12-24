import { expect, it, vi } from "vitest";
import { commands } from "@/bindings";
import { syncErrorMessage, useSyncStore } from "./SyncStore";

vi.mock("@/bindings", () => ({ commands: { emailSync: vi.fn() } }));
vi.mock("@tauri-apps/api/core", () => ({ Channel: class {} }));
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

import { expect, it, vi } from "vitest";
import { syncErrorMessage } from "./SyncStore";

vi.mock("@/bindings", () => ({ commands: {} }));

it("explains why a sync failed", () => {
  expect(syncErrorMessage({ GmailApiErr: "RateLimited" })).toMatch(/rate limit/);
  expect(syncErrorMessage({ GmailApiErr: "HttpError" })).toMatch(/internet/);
  expect(syncErrorMessage({ GmailApiErr: { Failure: 403 } })).toMatch(/Reconnect/);
  expect(syncErrorMessage({ GmailApiErr: { Failure: 503 } })).toMatch(/HTTP 503/);
  expect(syncErrorMessage("AccountNotFound")).toMatch(/unexpectedly/);
});

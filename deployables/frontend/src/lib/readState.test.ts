import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands } from "@/bindings";
import { MARK_READ_DELAY_MS, markReadAfterDelay, setRead } from "./readState";

vi.mock("@/bindings", () => ({
  commands: { setMessageRead: vi.fn(async () => ({ status: "ok" })) },
}));

const send = vi.mocked(commands.setMessageRead);

describe("markReadAfterDelay", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    send.mockClear();
  });

  it("marks as read after the delay, not before", () => {
    markReadAfterDelay("1", "m");
    vi.advanceTimersByTime(MARK_READ_DELAY_MS - 1);
    expect(send).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(send).toHaveBeenCalledWith("1", "m", true);
  });

  it("does nothing if the message is closed first", () => {
    markReadAfterDelay("1", "m")();
    vi.advanceTimersByTime(MARK_READ_DELAY_MS);
    expect(send).not.toHaveBeenCalled();
  });

  it("does not override a manual 'mark as unread'", async () => {
    markReadAfterDelay("1", "m");
    await setRead("1", "m", false);
    vi.advanceTimersByTime(MARK_READ_DELAY_MS);
    expect(send.mock.calls).toEqual([["1", "m", false]]);
  });
});

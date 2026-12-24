import { expect, it, vi } from "vitest";
import {
  aimeErrorMessage,
  formatCredits,
  isPasswordLongEnough,
  retryAfterSecs,
} from "./aime";

vi.mock("@/bindings", () => ({ commands: {} }));

it("explains why a call failed", () => {
  expect(aimeErrorMessage({ kind: "Unreachable" })).toMatch(/internet/);
  expect(aimeErrorMessage({ kind: "WrongPassword" })).toMatch(/Wrong/);
  expect(aimeErrorMessage({ kind: "Server", status: 502 })).toMatch(/HTTP 502/);
  expect(
    aimeErrorMessage({ kind: "Rejected", message: "invalid email" }),
  ).toMatch(/invalid email/);
  expect(aimeErrorMessage(new Error("boom"))).toMatch(/log/);
});

it("counts down the time to wait", () => {
  const error = { kind: "RateLimited", retry_after_secs: 10 };
  expect(retryAfterSecs(error)).toBe(10);
  expect(aimeErrorMessage(error, 4)).toMatch(/in 4s/);
  expect(aimeErrorMessage(error, 0)).toMatch(/now/);
  expect(retryAfterSecs({ kind: "WrongPassword" })).toBeNull();
});

it("counts password characters like the server", () => {
  expect(isPasswordLongEnough("12345678901")).toBe(false);
  expect(isPasswordLongEnough("123456789012")).toBe(true);
  // 6 characters, 12 utf-16 units
  expect(isPasswordLongEnough("🔑🔑🔑🔑🔑🔑")).toBe(false);
});

it("shows microcredits as credits", () => {
  expect(formatCredits(3_000_000)).toBe("3");
  expect(formatCredits(20)).toMatch(/^0[.,]00002$/);
  expect(formatCredits(-1_500_000)).toMatch(/^-1[.,]5$/);
});

import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import ErrorBoundary from "./ErrorBoundary";

afterEach(cleanup);

const Broken = (): never => {
  throw new Error("broken view");
};

it("shows the error instead of a blank window", () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  render(
    <ErrorBoundary>
      <Broken />
    </ErrorBoundary>,
  );
  expect(screen.getByRole("alert").textContent).toContain("broken view");
  expect(screen.getByRole("button", { name: "Reload" })).toBeTruthy();
});

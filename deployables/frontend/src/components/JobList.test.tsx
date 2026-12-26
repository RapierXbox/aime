import { afterEach, expect, test, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { Job } from "@/bindings";
import { toRows } from "@/lib/jobRows";
import { addLoadedJobs, addJob } from "@/lib/useJobs";
import { JobList } from "./JobList";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const job = (id: number, parent: number | null = null): Job => ({
  id,
  parent,
  account_id: null,
  kind: "Sync",
  title: `job ${id}`,
  status: { type: "Done", duration_ms: 1 },
  started_at: 0,
});

test("newest first, nested jobs below their parent, orphans at the top level", () => {
  const rows = toRows([job(1), job(2, 1), job(3, 2), job(4), job(5, 1), job(6, 99)]);
  expect(rows.map(({ id, depth }) => [id, depth])).toEqual([
    [6, 0],
    [4, 0],
    [1, 0],
    [5, 1],
    [2, 1],
    [3, 2],
  ]);
});

test("renders only the visible part of a full history", () => {
  // jsdom has no layout: the scroller is 300px high, a row 30px
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(300);
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(30);
  const { container } = render(<JobList />);
  act(() => addLoadedJobs(Array.from({ length: 65_536 }, (_, id) => job(id))));

  const items = screen.getAllByRole("listitem");
  expect(items.length).toBeGreaterThanOrEqual(10);
  expect(items.length).toBeLessThan(40);
  expect(items[0].textContent).toContain("job 65535");

  act(() => addJob({ ...job(65_535), status: { type: "Failed", error_msg: "offline", duration_ms: 1 } }));
  expect(items[0].textContent).toContain("offline");

  fireEvent.scroll(container.firstElementChild!, { target: { scrollTop: 29 * 30_000 } });
  expect(screen.getAllByRole("listitem").length).toBeLessThan(40);
  expect(screen.queryByText("job 65535")).toBeNull();
  expect(screen.getByText("job 35535")).toBeTruthy();
});

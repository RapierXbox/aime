import { beforeEach, expect, test } from "vitest";
import { JOB_HISTORY, type Job } from "@/bindings";
import { addLoadedJobs, addJob, useJobStore } from "./useJobs";

const job = (id: number, completed = 0) =>
  ({
    id,
    parent: null,
    status: {
      type: "Running",
      step: null,
      progress: { completed, total: 10 },
    },
  }) as Job;

const state = () => useJobStore.getState();
const done = (id: number) =>
  ({ ...job(id), status: { type: "Done", duration_ms: 1 } }) as Job;

beforeEach(() =>
  useJobStore.setState({ jobs: new Map(), rows: [], running: 0 }),
);

test("an update replaces the job without rebuilding the rows", () => {
  [job(1), job(2)].forEach(addJob);
  const { jobs, rows } = state();
  addJob(job(1, 7));
  expect(state().jobs).toBe(jobs);
  expect(state().rows).toBe(rows);
  expect([...jobs.values()]).toEqual([job(1, 7), job(2)]);
  expect(state().running).toBe(2);
  addJob(done(1));
  expect(state().running).toBe(1);
});

test("events are newer than the loaded jobs", () => {
  addJob(done(2));
  addLoadedJobs([job(1), job(2), job(3)]);
  expect([...state().jobs.values()]).toEqual([job(1), done(2), job(3)]);
  expect(state().rows.map((row) => row.id)).toEqual([3, 2, 1]);
  expect(state().running).toBe(2);
});

test("the oldest ended job is dropped above the limit, running ones stay", () => {
  addLoadedJobs(
    Array.from({ length: JOB_HISTORY }, (_, id) => (id === 0 ? job(id) : done(id))),
  );
  addJob(job(JOB_HISTORY));
  expect(state().jobs.size).toBe(JOB_HISTORY);
  expect(state().jobs.has(1)).toBe(false);

  addJob(job(0, 7));
  expect(state().rows.at(-1)?.id).toBe(0);
  expect(state().running).toBe(2);
});

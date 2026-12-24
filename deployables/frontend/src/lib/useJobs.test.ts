import { expect, test } from "vitest";
import type { Job } from "@/bindings";
import { mergeJob } from "./useJobs";

const job = (id: number, completed = 0) => ({ id, completed }) as Job;

test("a job replaces its older version and new ones stay in order", () => {
  const jobs = [job(3), job(1), job(4), job(3, 7)].reduce<Job[]>(mergeJob, []);
  expect(jobs).toEqual([job(1), job(3, 7), job(4)]);
});

import { useEffect, useState } from "react";
import { commands, events, type Job } from "@/bindings";

/** Same limit as `HISTORY` in jobs.rs. */
const HISTORY = 100;

/** Adds `job` or replaces its older version. Ids count up, so the list stays oldest first. */
export function mergeJob(jobs: Job[], job: Job): Job[] {
  const i = jobs.findLastIndex((j) => j.id <= job.id);
  if (jobs[i]?.id === job.id) return jobs.with(i, job);
  return jobs.toSpliced(i + 1, 0, job).slice(-HISTORY);
}

/** Running and recent background jobs of the Rust side, oldest first. */
export function useJobs(): Job[] {
  const [jobs, setJobs] = useState<Job[]>([]);

  useEffect(() => {
    // listen before loading, so nothing falls in between
    const listening = events.job.listen(({ payload }) =>
      setJobs((jobs) => mergeJob(jobs, payload)),
    );
    void listening
      .then(() => commands.listJobs())
      // jobs that already sent an event are newer than this list
      .then((loaded) => setJobs((newer) => newer.reduce(mergeJob, loaded)));
    return () => void listening.then((unlisten) => unlisten());
  }, []);

  return jobs;
}

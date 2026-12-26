import { create } from "zustand";
import { commands, events, JOB_HISTORY, type Job } from "@/bindings";
import { toRows, type JobRow } from "@/lib/jobRows";

type JobStore = {
  jobs: Map<number, Job>;
  rows: JobRow[];
  running: number;
};

const isRunning = (job: Job) => job.status.type === "Running";

const storeOf = (jobs: Map<number, Job>): JobStore => ({
  jobs,
  rows: toRows([...jobs.values()]),
  running: [...jobs.values()].filter(isRunning).length,
});

export const useJobStore = create<JobStore>()(() => storeOf(new Map()));

export function addJob(job: Job) {
  const { jobs, running } = useJobStore.getState();
  const old = jobs.get(job.id);
  if (old) {
    jobs.set(job.id, job);
    const change = Number(isRunning(job)) - Number(isRunning(old));
    useJobStore.setState({ running: running + change });
    return;
  }

  if (jobs.size >= JOB_HISTORY) {
    const oldestEnded = [...jobs.values()].find((job) => !isRunning(job));
    if (oldestEnded) jobs.delete(oldestEnded.id);
  }
  jobs.set(job.id, job);
  useJobStore.setState(storeOf(jobs));
}

export function addLoadedJobs(loaded: Job[]) {
  const { jobs } = useJobStore.getState();
  const older = loaded.map((job) => [job.id, job] as const);
  useJobStore.setState(storeOf(new Map([...older, ...jobs])));
}

export function subscribeJobs(): () => void {
  let stopped = false;
  useJobStore.setState(storeOf(new Map()));
  // listen before loading, so nothing falls in between
  const listening = events.job.listen(({ payload }) => {
    if (!stopped) addJob(payload);
  });
  void listening
    .then(() => commands.subscribeJobs())
    .then((loaded) => {
      if (!stopped) addLoadedJobs(loaded);
    });
  return () => {
    stopped = true;
    void listening.then((unlisten) => unlisten());
  };
}

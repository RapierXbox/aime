import type { Job } from "@/bindings";

export type JobRow = { id: number; depth: number };

/** Newest job first, each followed by the jobs it started. Expects `jobs` oldest first. */
export function toRows(jobs: Job[]): JobRow[] {
  const ids = new Set(jobs.map((job) => job.id));
  const byParent = new Map<number | null, Job[]>();
  for (const job of jobs) {
    // a job outlives its parent in the list, show it at the top then
    const parent = job.parent !== null && ids.has(job.parent) ? job.parent : null;
    const siblings = byParent.get(parent);
    if (siblings) siblings.push(job);
    else byParent.set(parent, [job]);
  }

  const rows: JobRow[] = [];
  // the last one is taken first, so the newest
  const open = (byParent.get(null) ?? []).map(({ id }) => ({ id, depth: 0 }));
  for (let row = open.pop(); row; row = open.pop()) {
    rows.push(row);
    for (const { id } of byParent.get(row.id) ?? [])
      open.push({ id, depth: row.depth + 1 });
  }
  return rows;
}

import { useEffect, useState } from "react";
import {
  Bot,
  Boxes,
  Check,
  CircleSlash,
  Download,
  FileText,
  Loader,
  RefreshCw,
  X,
  type LucideIcon,
} from "lucide-react";
import type { Job, JobStatus } from "@/bindings";
import { cn } from "@/lib/utils";

/** Icons per job kind. A kind without one still shows up, with its name. */
const kindIcons: Record<string, LucideIcon> = {
  sync: RefreshCw,
  backfill: Download,
  embedding: Boxes,
  summary: FileText,
  agent: Bot,
};

const statusIcons: Record<JobStatus, { icon: LucideIcon; className: string }> =
  {
    Running: { icon: Loader, className: "animate-spin text-primary" },
    Done: { icon: Check, className: "text-muted-foreground" },
    Failed: { icon: X, className: "text-destructive" },
    Cancelled: { icon: CircleSlash, className: "text-muted-foreground" },
  };

function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
  return `${Math.floor(ms / 60_000)} min ${Math.floor((ms % 60_000) / 1000)} s`;
}

/** Newest job first, each followed by the jobs it started. */
export function JobList({ jobs }: { jobs: Job[] }) {
  const now = useNow(jobs.some((job) => job.status === "Running"));
  const ids = new Set(jobs.map((job) => job.id));

  const rows = (parent: number | null, depth: number): React.ReactNode[] =>
    jobs
      // a job outlives its parent in the list, show it at the top then
      .filter((job) =>
        parent === null
          ? job.parent === null || !ids.has(job.parent)
          : job.parent === parent,
      )
      .reverse()
      .flatMap((job) => [
        <JobRow key={job.id} job={job} depth={depth} now={now} />,
        ...rows(job.id, depth + 1),
      ]);

  if (jobs.length === 0)
    return (
      <p className="px-3 py-2 text-xs text-muted-foreground">
        No jobs yet. Syncs and other background work appear here.
      </p>
    );
  return <ul>{rows(null, 0)}</ul>;
}

function JobRow({ job, depth, now }: { job: Job; depth: number; now: number }) {
  const status = statusIcons[job.status];
  const KindIcon = kindIcons[job.kind];
  const running = job.status === "Running";
  const elapsed = job.duration_ms ?? Math.max(0, now - job.started_at);

  return (
    <li
      className="relative border-b border-border py-1.5 pr-3 text-xs"
      style={{ paddingLeft: `${0.75 + depth * 1.25}rem` }}
    >
      <div className="flex items-center gap-2">
        <status.icon
          className={cn("size-3.5 shrink-0", status.className)}
          aria-label={job.status}
        />
        <span className={cn("truncate", { "font-medium": running })}>
          {job.title}
        </span>
        <span className="ml-auto flex shrink-0 items-center gap-2 text-xxs text-muted-foreground tabular-nums">
          {job.total !== null && running && (
            <span>
              {job.completed} / {job.total}
            </span>
          )}
          <span>{formatDuration(elapsed)}</span>
          {KindIcon ? (
            <KindIcon className="size-3" aria-label={job.kind} />
          ) : (
            <span>{job.kind}</span>
          )}
        </span>
      </div>
      {job.message && (running || job.status === "Failed") && (
        <p
          className={cn(
            "pl-5.5 text-xxs text-muted-foreground",
            job.status === "Failed" && "text-destructive",
          )}
        >
          {job.message}
        </p>
      )}
      {running && <JobProgress job={job} />}
    </li>
  );
}

/** Pulses while the amount of work is unknown. */
function JobProgress({ job: { title, completed, total } }: { job: Job }) {
  return (
    <div
      role="progressbar"
      aria-label={title}
      aria-valuenow={total === null ? undefined : completed}
      aria-valuemax={total ?? undefined}
      className="absolute inset-x-0 bottom-0 h-0.75 bg-muted"
    >
      <div
        className={cn("h-full origin-left bg-primary transition-transform", {
          "animate-pulse opacity-50": total === null,
        })}
        style={{
          transform: `scaleX(${total === null ? 1 : Math.min(1, completed / (total || 1))})`,
        }}
      />
    </div>
  );
}

/** Current time, updated while `active`. */
function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(() => setNow(Date.now()), 200);
    return () => clearInterval(timer);
  }, [active]);
  return now;
}

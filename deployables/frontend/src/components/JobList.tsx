import { useCallback, useEffect, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Check,
  CircleSlash,
  Download,
  Loader,
  RefreshCw,
  Sparkles,
  X,
  type LucideIcon,
} from "lucide-react";
import type { Fraction, JobKind, JobStatus } from "@/bindings";
import type { JobRow } from "@/lib/jobRows";
import { useJobStore } from "@/lib/useJobs";
import { cn } from "@/lib/utils";

const kindIcons: Record<JobKind, LucideIcon> = {
  Agent: Sparkles,
  Sync: RefreshCw,
  Backfill: Download,
};

const statusIcons: Record<
  JobStatus["type"],
  { icon: LucideIcon; className: string }
> = {
  Running: { icon: Loader, className: "animate-spin text-primary" },
  Done: { icon: Check, className: "text-muted-foreground" },
  Failed: { icon: X, className: "text-destructive" },
  Cancelled: { icon: CircleSlash, className: "text-muted-foreground" },
};

function formatDuration (ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
  return `${Math.floor(ms / 60_000)} min ${Math.floor((ms % 60_000) / 1000)} s`;
}

export function JobList () {
  const rows = useJobStore(s => s.rows);
  const scroller = useRef<HTMLDivElement>(null);
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scroller.current,
    // height without a message, the real one is measured
    estimateSize: () => 29,
    // measured heights stay with their job when new ones appear above
    getItemKey: useCallback((i: number) => rows[i].id, [rows]),
    overscan: 10,
  });

  return (
    <div ref={scroller} className='min-h-0 flex-1 overflow-y-auto select-text'>
      {rows.length === 0 && (
        <p className='px-3 py-2 text-xs text-muted-foreground'>
          No jobs yet. Syncs and other background work appear here.
        </p>
      )}
      <ul className='relative' style={{ height: virtualizer.getTotalSize() }}>
        {virtualizer.getVirtualItems().map(({ key, index, start }) => (
          <li
            key={key}
            ref={virtualizer.measureElement}
            data-index={index}
            aria-setsize={rows.length}
            aria-posinset={index + 1}
            className='absolute inset-x-0 top-0'
            style={{ transform: `translateY(${start}px)` }}
          >
            <JobRow {...rows[index]} />
          </li>
        ))}
      </ul>
    </div>
  );
}

function JobRow ({ id, depth }: JobRow) {
  const job = useJobStore(s => s.jobs.get(id));
  // dropped from the history, the list is about to remove this row
  if (!job) return null;
  const { status } = job;
  const statusIcon = statusIcons[status.type];
  const KindIcon = kindIcons[job.kind];
  const running = status.type === "Running";
  const failed = status.type === "Failed";
  const message = running ? status.step : failed ? status.error_msg : null;

  return (
    <div
      className='relative border-b border-border py-1.5 pr-3 text-xs'
      style={{ paddingLeft: `${0.75 + depth * 1.25}rem` }}
    >
      <div className='flex items-center gap-2'>
        <statusIcon.icon
          className={cn("size-3.5 shrink-0", statusIcon.className)}
          aria-label={status.type}
        />
        <span className={cn("truncate", { "font-medium": running })}>
          {job.title}
        </span>
        <span className='ml-auto flex shrink-0 items-center gap-2 text-xxs text-muted-foreground tabular-nums'>
          {running && status.progress && (
            <span>
              {status.progress.completed} / {status.progress.total}
            </span>
          )}
          {running ? (
            <Elapsed since={job.started_at} />
          ) : (
            <span>{formatDuration(status.duration_ms)}</span>
          )}
          <KindIcon className='size-3' aria-label={job.kind} />
        </span>
      </div>
      {message && (
        <p
          className={cn(
            "pl-5.5 text-xxs text-muted-foreground",
            failed && "text-destructive",
          )}
        >
          {message}
        </p>
      )}
      {running && <JobProgress title={job.title} progress={status.progress} />}
    </div>
  );
}

/** Pulses while the amount of work is unknown. */
function JobProgress ({
  title,
  progress,
}: {
  title: string;
  progress: Fraction | null;
}) {
  return (
    <div
      role='progressbar'
      aria-label={title}
      aria-valuenow={progress?.completed}
      aria-valuemax={progress?.total}
      className='absolute inset-x-0 bottom-0 h-0.75 bg-muted'
    >
      <div
        className={cn("h-full origin-left bg-primary transition-transform", {
          "animate-pulse opacity-50": !progress,
        })}
        style={{
          transform: `scaleX(${
            progress
              ? Math.min(1, progress.completed / (progress.total || 1))
              : 1
          })`,
        }}
      />
    </div>
  );
}

/** Ticks on its own, so the rest of the list doesn't render again. */
function Elapsed ({ since }: { since: number }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 200);
    return () => clearInterval(timer);
  }, []);
  return <span>{formatDuration(Math.max(0, now - since))}</span>;
}

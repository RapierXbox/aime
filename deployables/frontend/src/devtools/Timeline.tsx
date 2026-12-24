import { useEffect, useMemo, useState } from "react";
import { Pause, Play, SkipForward } from "lucide-react";
import { cn } from "@/lib/utils";
import type { TimelineEntry } from "./api";
import { Button, Select } from "./controls";

const HOUR = 60 * 60 * 1000;
const DAY = 24 * HOUR;
const BARS = 80;
const UPCOMING = 6;

const steps = [
  { label: "+1 h", ms: HOUR },
  { label: "+1 day", ms: DAY },
  { label: "+1 week", ms: 7 * DAY },
];
const speeds = [
  { label: "1 h / s", value: HOUR },
  { label: "6 h / s", value: 6 * HOUR },
  { label: "1 day / s", value: DAY },
  { label: "1 week / s", value: 7 * DAY },
];

const longDate = new Intl.DateTimeFormat("en-GB", {
  weekday: "short",
  day: "numeric",
  month: "short",
  year: "numeric",
});
const shortDate = new Intl.DateTimeFormat("en-GB", {
  day: "2-digit",
  month: "short",
});
const clockTime = new Intl.DateTimeFormat("en-GB", { timeStyle: "short" });

/** Moves the simulated time and shows what arrives next. */
export function Timeline({
  entries,
  clock,
  onChange,
}: {
  /** oldest first */
  entries: TimelineEntry[];
  clock: number;
  onChange: (clock: number) => void;
}) {
  // position while dragging, applied on release
  const [dragged, setDragged] = useState<number | null>(null);
  const [playing, setPlaying] = useState(false);
  const [speed, setSpeed] = useState(6 * HOUR);

  const first = entries[0].time;
  const last = entries[entries.length - 1].time;
  const shown = dragged ?? clock;
  const ended = clock >= last;

  const upcomingAt = entries.findIndex((e) => e.time > shown);
  const arrived = upcomingAt === -1 ? entries.length : upcomingAt;
  const upcoming = entries.slice(arrived, arrived + UPCOMING);
  const nextIncoming = entries.slice(arrived).find((e) => !e.sent);

  const goTo = (time: number) =>
    onChange(Math.min(last, Math.max(first, Math.round(time))));

  useEffect(() => {
    if (!playing || ended) return;
    const timer = setTimeout(
      () => onChange(Math.min(last, clock + speed)),
      1000,
    );
    return () => clearTimeout(timer);
  }, [playing, ended, clock, speed, last, onChange]);

  const release = () => {
    if (dragged !== null) goTo(dragged);
    setDragged(null);
  };

  return (
    <section>
      <div className="flex items-end justify-between px-3 pt-3">
        <div>
          <p className="font-heading text-xl leading-tight tabular-nums">
            {longDate.format(shown)}
          </p>
          <p className="text-xs text-muted-foreground tabular-nums">
            {clockTime.format(shown)}
          </p>
        </div>
        <p className="text-xs text-muted-foreground tabular-nums">
          {arrived.toLocaleString("en")} of{" "}
          {entries.length.toLocaleString("en")} mails
        </p>
      </div>

      <div className="relative mx-3 mt-3 h-16">
        <Histogram
          entries={entries}
          position={(shown - first) / (last - first || 1)}
        />
        <input
          type="range"
          aria-label="Simulated time"
          aria-valuetext={longDate.format(shown)}
          min={first}
          max={last}
          step={HOUR}
          value={shown}
          onChange={(e) => setDragged(e.target.valueAsNumber)}
          onPointerUp={release}
          onKeyUp={release}
          onBlur={release}
          className="absolute inset-0 size-full cursor-ew-resize appearance-none bg-transparent outline-none focus-visible:ring-1 focus-visible:ring-ring [&::-webkit-slider-thumb]:h-16 [&::-webkit-slider-thumb]:w-0.5 [&::-webkit-slider-thumb]:appearance-none [&::-webkit-slider-thumb]:bg-foreground"
        />
      </div>
      <div className="mx-3 mt-1 flex justify-between text-xxs text-muted-foreground tabular-nums">
        <span>{new Date(first).getFullYear()}</span>
        <span>{new Date(last).getFullYear()}</span>
      </div>

      <div className="mt-2 flex divide-x divide-border border-y border-border">
        <Button
          onClick={() => setPlaying(!playing)}
          disabled={ended}
          aria-label={playing ? "Pause" : "Play"}
        >
          {playing && !ended ? <Pause /> : <Play />}
        </Button>
        <Select
          aria-label="Speed"
          value={speed}
          onChange={(e) => setSpeed(Number(e.target.value))}
        >
          {speeds.map(({ label, value }) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </Select>
        {steps.map(({ label, ms }) => (
          <Button
            key={label}
            className="flex-1"
            disabled={ended}
            onClick={() => goTo(clock + ms)}
          >
            {label}
          </Button>
        ))}
        <Button
          className="flex-1"
          disabled={!nextIncoming}
          onClick={() => nextIncoming && goTo(nextIncoming.time)}
        >
          <SkipForward /> Next received
        </Button>
      </div>

      <ul>
        {upcoming.map((entry) => (
          <li key={entry.id} className="border-b border-border">
            <button
              type="button"
              title="Advance to this mail"
              onClick={() => goTo(entry.time)}
              className="flex w-full items-baseline gap-2 px-3 py-1 text-left text-xs hover:bg-muted"
            >
              <span className="w-20 shrink-0 text-xxs text-muted-foreground tabular-nums">
                {shortDate.format(entry.time)} {clockTime.format(entry.time)}
              </span>
              <span
                className={cn("w-28 shrink-0 truncate", {
                  "text-muted-foreground": entry.sent,
                })}
              >
                {entry.sent ? "Sent" : entry.from.replace(/ <.*/, "")}
              </span>
              <span className="truncate text-muted-foreground">
                {entry.subject || "(no subject)"}
              </span>
            </button>
          </li>
        ))}
        {upcoming.length === 0 && (
          <li className="border-b border-border px-3 py-2 text-xs text-muted-foreground">
            This was the last mail. Drag the timeline back to replay.
          </li>
        )}
      </ul>
    </section>
  );
}

/** Mail volume over time; the part up to `position` (0 to 1) has arrived. */
function Histogram({
  entries,
  position,
}: {
  entries: TimelineEntry[];
  position: number;
}) {
  const heights = useMemo(() => {
    const first = entries[0].time;
    const span = entries[entries.length - 1].time - first || 1;
    const counts = new Array<number>(BARS).fill(0);
    for (const { time } of entries)
      counts[Math.min(BARS - 1, Math.floor(((time - first) / span) * BARS))]++;
    const max = Math.max(...counts);
    return counts.map((n) => (n === 0 ? 0 : Math.max(3, (n / max) * 100)));
  }, [entries]);

  return (
    <div className="flex h-full items-end gap-px" aria-hidden>
      {heights.map((height, i) => (
        <div
          key={i}
          className={cn(
            "flex-1",
            i / BARS <= position ? "bg-primary" : "bg-border",
          )}
          style={{ height: `${height}%` }}
        />
      ))}
    </div>
  );
}

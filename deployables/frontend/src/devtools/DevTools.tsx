import { useEffect } from "react";
import { RotateCcw } from "lucide-react";
import { JobList } from "@/components/JobList";
import { subscribeJobs, useJobStore } from "@/lib/useJobs";
import { cn } from "@/lib/utils";
import type { Fault } from "./api";
import { Button, SectionTitle, Select } from "./controls";
import { Timeline } from "./Timeline";
import { syncApp, useMock } from "./useMock";

const faults: { value: Fault; label: string; title: string }[] = [
  { value: "none", label: "Normal", title: "Gmail answers normally" },
  { value: "offline", label: "Offline", title: "The connection drops" },
  { value: "rateLimit", label: "429", title: "Rate limit reached" },
  { value: "serverError", label: "503", title: "Gmail is down" },
  { value: "auth", label: "401", title: "Access was revoked" },
];

const network = [
  {
    key: "latencyMs",
    label: "Response delay",
    title: "Wait before every request",
    options: { 0: "No delay", 100: "+100 ms", 500: "+500 ms", 2000: "+2 s" },
  },
  {
    key: "kbps",
    label: "Line speed",
    title: "All requests share this line",
    options: {
      0: "Full speed",
      10000: "10 Mbit/s",
      1000: "1 Mbit/s",
      100: "100 kbit/s",
    },
  },
  {
    key: "packetLoss",
    label: "Packet loss",
    title: "Lost packets cost time, repeated loss breaks the connection",
    options: { 0: "No loss", 5: "5% loss", 20: "20% loss", 50: "50% loss" },
  },
] as const;

/** "allen-p" -> "Allen P" */
const displayName = (person: string) =>
  person.replace(
    /(^|-)(\w)/g,
    (_, dash: string, c: string) => (dash ? " " : "") + c.toUpperCase(),
  );

/** Mailbox, timeline and network of the Gmail mock. */
function MockControls() {
  const mock = useMock();
  const { state } = mock;

  return (
    <>
      {mock.error && (
        <p
          role="alert"
          className="border-b border-border px-3 py-2 text-xs text-destructive select-text"
        >
          {mock.error.message}
        </p>
      )}

      {state && !state.installed && (
        <div className="border-b border-border px-3 py-3 text-xs select-text">
          <p>The Enron mail set is missing. Download it once (423 MB):</p>
          <code className="mt-2 block bg-muted px-2 py-1">
            task dev:mock:download-mails
          </code>
          <Button className="mt-2 border" onClick={() => location.reload()}>
            Check again
          </Button>
        </div>
      )}

      {state?.installed && (
        <>
          <div className="flex shrink-0 divide-x divide-border border-b border-border">
            <Select
              aria-label="Mailbox"
              className="h-8 flex-1 font-medium"
              disabled={mock.loading || mock.connecting}
              value={state.person ?? ""}
              onChange={(e) => mock.connect(e.target.value)}
            >
              <option value="" disabled>
                {mock.loading ? "Reading the mail set…" : "Choose a mailbox"}
              </option>
              {mock.people.map(({ name, files }) => (
                <option key={name} value={name}>
                  {displayName(name)} ({files.toLocaleString("en")} files)
                </option>
              ))}
            </Select>
            <Button
              className="h-8"
              disabled={!state.person || mock.connecting}
              title="Delete the local copy of this mailbox and sync it again"
              onClick={() => state.person && mock.connect(state.person)}
            >
              <RotateCcw className={cn({ "animate-spin": mock.connecting })} />
              Reset
            </Button>
          </div>

          {mock.timeline.length > 0 && (
            <Timeline
              key={state.person}
              entries={mock.timeline}
              clock={state.clock}
              onChange={(clock) => mock.patch({ clock })}
            />
          )}

          <SectionTitle>Gmail</SectionTitle>
          <div
            role="radiogroup"
            aria-label="Gmail answers"
            className="flex shrink-0 divide-x divide-border border-b border-border"
          >
            {faults.map(({ value, label, title }) => (
              <Button
                key={value}
                role="radio"
                aria-checked={state.fault === value}
                title={title}
                className={cn("flex-1", {
                  "bg-accent font-medium": state.fault === value,
                  "text-destructive": state.fault === value && value !== "none",
                })}
                onClick={() => mock.patch({ fault: value })}
              >
                {label}
              </Button>
            ))}
          </div>
          <div className="flex shrink-0 divide-x divide-border border-b border-border">
            {network.map(({ key, label, title, options }) => (
              <Select
                key={key}
                aria-label={label}
                title={title}
                className={cn("flex-1", {
                  "font-medium text-destructive": state[key] !== 0,
                })}
                value={state[key]}
                onChange={(e) => mock.patch({ [key]: Number(e.target.value) })}
              >
                {Object.entries(options).map(([value, text]) => (
                  <option key={value} value={value}>
                    {text}
                  </option>
                ))}
              </Select>
            ))}
          </div>
          <div className="flex shrink-0 divide-x divide-border border-b border-border">
            <label className="flex h-7 flex-1 items-center gap-2 px-3 text-xs hover:bg-muted">
              <input
                type="checkbox"
                className="accent-primary"
                checked={mock.autoSync}
                onChange={(e) => mock.setAutoSync(e.target.checked)}
              />
              Sync on changes
            </label>
            <Button
              disabled={!state.email}
              onClick={() => state.email && void syncApp(state.email)}
            >
              Sync now
            </Button>
            <Button
              title="Gmail forgets its history, so the next sync is a full one"
              onClick={() => mock.patch({ expireHistory: true })}
            >
              Expire history
            </Button>
          </div>
        </>
      )}
    </>
  );
}

export function DevTools() {
  const running = useJobStore((s) => s.running);
  useEffect(subscribeJobs, []);

  return (
    <main className="flex h-full flex-col select-none">
      {/* set by tauri.mock.conf.json */}
      {import.meta.env.MODE === "mock" && <MockControls />}

      <SectionTitle>
        Jobs
        {running > 0 && (
          <span className="ml-auto font-normal text-muted-foreground">
            {running} running
          </span>
        )}
      </SectionTitle>
      <JobList />
    </main>
  );
}

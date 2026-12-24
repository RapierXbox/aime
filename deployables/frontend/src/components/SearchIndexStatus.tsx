import { Progress as ProgressBar } from "radix-ui";
import { commands, type SearchIndex } from "@/bindings";
import AimeErrorText from "@/components/AimeErrorText";
import { Button } from "@/components/ui/button";
import { unwrap } from "@/lib/drafts";
import { useAimeAction } from "@/lib/useAimeAction";

/** What can be found so far and why it does not go on */
export default function SearchIndexStatus({ index }: { index: SearchIndex }) {
  const { indexed, total, state } = index;
  const resume = useAimeAction(() => unwrap(commands.searchResume()));

  return (
    <div className="flex flex-col gap-1.5">
      <span className="text-xs text-muted-foreground">
        {indexed.toLocaleString()} of {total.toLocaleString()} mails can be
        found
        {state.kind === "Running" && ", indexing the rest…"}
      </span>
      {indexed < total && (
        <ProgressBar.Root
          value={indexed}
          max={total}
          aria-label="Indexed mails"
          className="w-full h-1.5 bg-muted overflow-hidden rounded-full"
        >
          <ProgressBar.Indicator
            className="h-full bg-primary transition-transform rounded-full"
            style={{
              transform: `translateX(-${100 - (indexed / total) * 100}%)`,
            }}
          />
        </ProgressBar.Root>
      )}
      {state.kind === "Stopped" && (
        <div className="flex items-center gap-3">
          <div className="flex-1">
            <AimeErrorText
              error={state.error}
              waitSecs={state.retry_in_secs ?? 0}
            />
            <p className="text-xs text-muted-foreground">
              {state.retry_in_secs === null
                ? "Indexing stopped. What is done is kept."
                : "Indexing paused, it goes on by itself."}
            </p>
          </div>
          <Button
            variant="outline"
            size="sm"
            disabled={resume.disabled}
            onClick={resume.run}
          >
            Continue
          </Button>
        </div>
      )}
    </div>
  );
}

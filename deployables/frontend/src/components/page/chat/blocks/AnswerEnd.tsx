import type { AiError, ModelChoice } from "@/bindings";
import CopyButton from "@/components/CopyButton";
import { Button } from "@/components/ui/button";
import { continueChat, useCurrentStop } from "@/lib/composer";
import { aiErrorMessage, EFFORT_NAMES, useAiSettings } from "@/lib/models";
import { useNavigationStore } from "@/lib/NavigationStore";
import { cn } from "@/lib/utils";
import { useChatView } from "./context";
import { useAction } from "./useAction";

/** What wrote the answer, and its text to take along */
export function AnswerFooter({
  model,
  text,
}: {
  model: ModelChoice | null;
  text: string;
}) {
  const stops = useAiSettings().data?.stops ?? [];
  const same = stops.filter(
    (it) => it.provider === model?.provider && it.model === model.model,
  );
  const stop = same.find((it) => it.effort === model?.effort) ?? same[0];
  if (!model && !text) return null;
  return (
    <div className="flex min-h-6 items-center gap-2 text-xs text-muted-foreground">
      {model && (
        <>
          <span
            aria-hidden
            className="size-2 shrink-0"
            style={{ background: stop?.color ?? "var(--ai-dot)" }}
          />
          <span className="min-w-0 truncate">
            {stop?.name ?? model.model}
            {model.effort && `, ${EFFORT_NAMES[model.effort]}`}
          </span>
        </>
      )}
      {text && <CopyButton text={text} />}
    </div>
  );
}

const IN_SETTINGS: AiError["kind"][] = [
  "KeyMissing",
  "KeyRefused",
  "NoProvider",
  "LiteRtMissing",
  "LoggedOut",
  "PlanNotEligible",
];
/** Ended early, but nothing is wrong with what is there */
const UNFINISHED: AiError["kind"][] = [
  "Stopped",
  "Interrupted",
  "TooManySteps",
  "CutOff",
];

/** Why the chat did not go on by itself, and how it can */
export function Problem({ problem }: { problem: AiError }) {
  const { chatId } = useChatView();
  const stop = useCurrentStop();
  const openSettings = useNavigationStore((it) => it.openSettings);
  const { busy, error, run } = useAction();
  const quiet = problem.kind === "Stopped";
  return (
    <div className="text-xs">
      <div className="flex flex-wrap items-center gap-2">
        <p
          role={quiet ? "status" : "alert"}
          className={cn(
            "min-w-0 wrap-anywhere",
            quiet ? "text-muted-foreground" : "text-destructive",
          )}
        >
          {aiErrorMessage(problem)}
        </p>
        {IN_SETTINGS.includes(problem.kind) && (
          <Button
            variant="outline"
            size="xs"
            className="rounded-none"
            onClick={() => openSettings("models")}
          >
            Open settings
          </Button>
        )}
        <Button
          variant="outline"
          size="xs"
          className="rounded-none"
          disabled={busy || !stop}
          onClick={() => stop && void run(() => continueChat(chatId, stop))}
        >
          {UNFINISHED.includes(problem.kind) ? "Continue" : "Try again"}
        </Button>
      </div>
      {error && (
        <p role="alert" className="mt-1.5 text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

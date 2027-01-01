import { useQuery } from "@tanstack/react-query";
import type { ModelStop, Provider } from "@/bindings";
import { Button } from "@/components/ui/button";
import { EFFORT_NAMES, modelsQuery } from "@/lib/models";
import { cn } from "@/lib/utils";
import AiErrorText from "./AiErrorText";

/** Everything about a stop besides its model */
export default function StopEditor({
  stop,
  isStart,
  providers,
  onChange,
  onStart,
}: {
  stop: ModelStop;
  isStart: boolean;
  providers: Provider[];
  onChange: (change: Partial<ModelStop>) => void;
  onStart: () => void;
}) {
  const provider = providers.find((it) => it.id === stop.provider);
  const models = useQuery({
    ...modelsQuery(stop.provider),
    enabled: !!provider,
  });
  const model = models.data?.find((it) => it.id === stop.model);
  const gone = !provider || (models.data && !model);
  // the chosen one is there even if the models did not load
  const efforts = model?.efforts ?? (stop.effort ? [stop.effort] : []);

  return (
    <div className="mt-3.5 flex flex-col gap-2.5 text-sm">
      {gone && (
        <AiErrorText
          error={{ kind: provider ? "ModelNotFound" : "NoProvider" }}
        />
      )}
      {efforts.length > 0 && (
        <div className="flex items-center gap-3.5">
          <span className="w-11 text-muted-foreground">Effort</span>
          <div
            role="group"
            aria-label="Effort"
            className="flex flex-wrap divide-x divide-border border border-border"
          >
            {efforts.map((effort) => (
              <button
                key={effort}
                type="button"
                aria-pressed={effort === stop.effort}
                className={cn(
                  "h-7.5 cursor-pointer px-2.5 first-letter:uppercase focus-visible:outline-2 focus-visible:outline-ai-dot",
                  effort === stop.effort
                    ? "bg-accent font-medium"
                    : "text-muted-foreground hover:bg-muted",
                )}
                onClick={() => onChange({ effort })}
              >
                {EFFORT_NAMES[effort]}
              </button>
            ))}
          </div>
        </div>
      )}
      <div className="flex items-center gap-3.5">
        <label className="flex cursor-pointer items-center gap-3.5">
          <span className="w-11 text-muted-foreground">Color</span>
          <input
            type="color"
            className="h-6 w-7.5 cursor-pointer border border-border bg-transparent p-0"
            value={stop.color}
            onChange={(e) => onChange({ color: e.target.value })}
          />
        </label>
        <Button
          variant="outline"
          className="ml-auto"
          aria-pressed={isStart}
          disabled={isStart}
          onClick={onStart}
        >
          {isStart ? "New chats start here" : "Start new chats here"}
        </Button>
      </div>
    </div>
  );
}

import { SlidersHorizontal } from "lucide-react";
import type { AiSettings, Provider } from "@/bindings";
import ModelMenu from "@/components/ModelMenu";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import {
  startEffort,
  STOP_COLORS,
  useAiSettings,
  useProviders,
} from "@/lib/models";
import AiErrorText from "./ai-models/AiErrorText";
import StopSlider from "./ai-models/StopSlider";
import { useStops } from "./ai-models/useStops";
import WhereModelsRun from "./ai-models/WhereModelsRun";

const NewChats: React.FC<{ saved: AiSettings; providers: Provider[] }> = ({
  saved,
  providers,
}) => {
  const { settings, change, error } = useStops(saved);

  return (
    <div className="flex flex-col gap-5">
      <div className="space-y-1.5">
        <h2 className="flex items-center gap-2 font-heading text-lg font-medium">
          <SlidersHorizontal className="size-4" /> Chat slider
        </h2>
        <p className="text-sm text-muted-foreground">
          {settings.stops.length
            ? "Select a stop to edit its model. The ring marks the default for new chats."
            : "Choose the first model for new chats."}
        </p>
      </div>
      {settings.stops.length > 0 ? (
        <StopSlider
          settings={settings}
          providers={providers}
          onChange={change}
        />
      ) : (
        <div className="border border-border">
          <ModelMenu
            providers={providers}
            stops={[]}
            current={null}
            className="max-h-55"
            onPick={(provider, model) =>
              change({
                stops: [
                  {
                    provider: provider.id,
                    model: model.id,
                    name: model.name,
                    effort: startEffort(model),
                    color: STOP_COLORS[0],
                  },
                ],
                start: 0,
              })
            }
          />
        </div>
      )}
      <AiErrorText error={error} />
    </div>
  );
};

const ModelsSection: React.FC = () => {
  const providers = useProviders();
  const settings = useAiSettings();
  const failed = [providers, settings].filter((it) => it.error);

  return (
    <section className="flex w-full flex-col gap-6 [&_button]:rounded-none [&_input]:rounded-none">
      <h1 className="font-heading text-2xl font-medium">Models</h1>
      {providers.data && settings.data ? (
        <>
          <WhereModelsRun
            providers={providers.data}
            stops={settings.data.stops}
          />
          {providers.data.length > 0 && (
            <NewChats saved={settings.data} providers={providers.data} />
          )}
        </>
      ) : failed.length > 0 ? (
        <div className="flex items-center gap-3">
          <AiErrorText error={failed[0].error} />
          <Button
            variant="outline"
            size="sm"
            onClick={() => failed.forEach((it) => void it.refetch())}
          >
            Retry
          </Button>
        </div>
      ) : (
        <Skeleton className="h-16 w-full" />
      )}
    </section>
  );
};

export default ModelsSection;

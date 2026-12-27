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

  if (providers.length === 0)
    return (
      <p className="text-sm text-muted-foreground">
        To chat about your mail, choose where the model for it runs.
      </p>
    );
  return (
    <>
      <p className="text-sm text-muted-foreground">
        The slider that every chat has. New chats start at the stop with the
        ring.
      </p>
      {settings.stops.length > 0 ? (
        <StopSlider
          settings={settings}
          providers={providers}
          onChange={change}
        />
      ) : (
        <div className="flex flex-col gap-3">
          <span className="text-sm">Choose the first model.</span>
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
        </div>
      )}
      <AiErrorText error={error} />
      <div className="mt-2 border-t border-border" />
    </>
  );
};

const ModelsSection: React.FC = () => {
  const providers = useProviders();
  const settings = useAiSettings();
  const failed = [providers, settings].filter((it) => it.error);

  return (
    <section className="flex w-full flex-col gap-3 [&_button]:rounded-none [&_input]:rounded-none">
      <span className="text-2xl font-heading">Models</span>
      {providers.data && settings.data ? (
        <>
          <NewChats saved={settings.data} providers={providers.data} />
          <WhereModelsRun
            providers={providers.data}
            stops={settings.data.stops}
          />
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

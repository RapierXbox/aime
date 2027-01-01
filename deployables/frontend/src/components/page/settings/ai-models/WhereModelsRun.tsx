import { Plus, Server } from "lucide-react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { ModelStop, Provider } from "@/bindings";
import {
  aiSettingsQuery,
  modelsQuery,
  suggestStops,
  useSaveAiSettings,
} from "@/lib/models";
import { qk } from "@/lib/queryKeys";
import { Button } from "@/components/ui/button";
import ProviderDialog, { FirstProvider } from "./ProviderDialog";
import AiErrorText from "./AiErrorText";
import ProviderRow from "./ProviderRow";

/** What follows once a provider is saved: check it, and fill a slider that is still empty */
function useFinishSetUp() {
  const client = useQueryClient();
  const saveSettings = useSaveAiSettings();
  const noStops = () =>
    client.getQueryData(aiSettingsQuery.queryKey)?.stops.length === 0;

  return useMutation({
    networkMode: "always",
    mutationFn: async (provider: Provider) => {
      const models = modelsQuery(provider.id);
      // a check that still runs asks with the old key or address
      await client.cancelQueries({ queryKey: models.queryKey });
      await client.invalidateQueries({ queryKey: qk.aiProviders });
      const works = await client.fetchQuery({ ...models, staleTime: 0 }).then(
        () => true,
        () => false, // its row says why
      );
      if (!works || !noStops()) return;
      const stops = await suggestStops(provider);
      if (stops.length > 0 && noStops())
        await saveSettings({
          stops,
          start: Math.floor((stops.length - 1) / 2),
        });
    },
  });
}

export default function WhereModelsRun({
  providers,
  stops,
}: {
  providers: Provider[];
  stops: ModelStop[];
}) {
  const finish = useFinishSetUp();
  const onSaved = (provider: Provider) => finish.mutate(provider);

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="flex items-center gap-2 font-heading text-lg font-medium">
          <Server className="size-4" />{" "}
          {providers.length ? "Providers" : "Add a provider"}
        </h2>
        {providers.length > 0 && (
          <ProviderDialog providers={providers} onSaved={onSaved}>
            <Button>
              <Plus /> Add provider
            </Button>
          </ProviderDialog>
        )}
      </div>
      {providers.length === 0 && (
        <>
          <p className="text-sm text-muted-foreground">
            Choose where to run models for your mail. Local models keep your
            mail on this device.
          </p>
          <FirstProvider onSaved={onSaved} />
        </>
      )}
      {providers.length > 0 && (
        <ul className="flex flex-col border-t border-border">
          {providers.map((provider) => (
            <ProviderRow
              key={provider.id}
              provider={provider}
              stops={stops.filter((it) => it.provider === provider.id).length}
              onSaved={onSaved}
            />
          ))}
        </ul>
      )}
      <AiErrorText error={finish.error} />
    </div>
  );
}

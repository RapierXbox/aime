import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { ModelStop, Provider } from "@/bindings";
import {
  aiSettingsQuery,
  modelsQuery,
  suggestStops,
  useSaveAiSettings,
} from "@/lib/models";
import { qk } from "@/lib/queryKeys";
import AddProvider from "./AddProvider";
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
      <span className="text-xl font-heading">Where models run</span>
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
      <AddProvider providers={providers} onSaved={onSaved} />
    </div>
  );
}

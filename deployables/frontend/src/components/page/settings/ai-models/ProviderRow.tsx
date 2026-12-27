import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Globe, Lock } from "lucide-react";
import {
  commands,
  type Model,
  type Provider,
  type ProviderKind,
} from "@/bindings";
import ConfirmButton from "@/components/ConfirmButton";
import { Button } from "@/components/ui/button";
import { unwrap } from "@/lib/drafts";
import { modelsQuery, routeOf } from "@/lib/models";
import { qk } from "@/lib/queryKeys";
import { useAimeAction } from "@/lib/useAimeAction";
import AiErrorText from "./AiErrorText";
import InstallHint from "./InstallHint";
import SetUp from "./SetUp";

/** What can be changed, nothing for those that are only on or off */
const CHANGE: Partial<Record<ProviderKind, string>> = {
  Anthropic: "Change key",
  OpenAi: "Change key",
  Google: "Change key",
  ChatGpt: "Log in again",
  Ollama: "Change",
  Custom: "Change",
};

const count = (n: number, noun: string) => `${n} ${noun}${n === 1 ? "" : "s"}`;

function worksText(models: Model[]) {
  const usable = models.filter((it) => it.tools).length;
  if (models.length === 0) return "Works, but there is no model yet.";
  if (usable === 0) return "Works, but none of the models can use tools.";
  return `Works, ${count(usable, "model")}`;
}

const removeQuestion = ({ has_key }: Provider, stops: number) =>
  [
    stops > 0 && `${count(stops, "stop")} of the slider will not be available.`,
    has_key && "The key or login is deleted.",
  ]
    .filter(Boolean)
    .join(" ") || "Remove it?";

export default function ProviderRow({
  provider,
  stops,
  onSaved,
}: {
  provider: Provider;
  /** how many stops of the slider use it */
  stops: number;
  onSaved: (provider: Provider) => void;
}) {
  const { id, kind } = provider;
  const { place, note } = routeOf(provider);
  const client = useQueryClient();
  const [changing, setChanging] = useState(false);
  // shows what is known, only the button asks the provider
  const models = useQuery({ ...modelsQuery(id), enabled: false });
  const remove = useAimeAction(async () => {
    await unwrap(commands.aiDeleteProvider(id));
    await client.invalidateQueries({ queryKey: qk.aiProviders });
    client.removeQueries({ queryKey: qk.aiModels(id) });
  });
  const Icon = provider.local ? Lock : Globe;
  const change = CHANGE[kind];

  return (
    <li
      aria-label={place}
      className="flex flex-col gap-2 border-b border-border py-3"
    >
      <div className="flex flex-wrap items-center gap-2">
        <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
        <div className="flex min-w-40 flex-1 flex-col">
          <span className="text-sm font-medium">{place}</span>
          <span className="text-xs text-muted-foreground">{note}</span>
        </div>
        <Button
          variant="outline"
          size="sm"
          disabled={models.isFetching}
          onClick={() => void models.refetch()}
        >
          Check
        </Button>
        {change && (
          <Button
            variant="outline"
            size="sm"
            aria-expanded={changing}
            onClick={() => setChanging(!changing)}
          >
            {change}
          </Button>
        )}
        <ConfirmButton
          label="Remove"
          question={removeQuestion(provider, stops)}
          disabled={remove.disabled}
          onConfirm={remove.run}
        />
      </div>
      <div aria-live="polite" className="text-xs text-muted-foreground">
        {models.isFetching
          ? "Checking…"
          : !models.error && models.data && worksText(models.data)}
      </div>
      {!models.isFetching && (
        <>
          <AiErrorText error={models.error} />
          {(models.error || models.data?.length === 0) && (
            <InstallHint kind={kind} />
          )}
        </>
      )}
      <AiErrorText error={remove.error} />
      {changing && (
        <SetUp
          kind={kind}
          provider={provider}
          onSaved={(saved) => {
            setChanging(false);
            onSaved(saved);
          }}
          onCancel={() => setChanging(false)}
        />
      )}
    </li>
  );
}

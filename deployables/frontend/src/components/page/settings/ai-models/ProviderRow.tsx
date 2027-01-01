import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Globe, Lock, Activity, Trash2, Pencil, LogIn } from "lucide-react";
import {
  commands,
  type Model,
  type Provider,
  type ProviderKind,
} from "@/bindings";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogDescription,
  DialogTrigger,
  DialogClose,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { unwrap } from "@/lib/drafts";
import { modelsQuery, routeOf } from "@/lib/models";
import { qk } from "@/lib/queryKeys";
import { useAimeAction } from "@/lib/useAimeAction";
import AiErrorText from "./AiErrorText";
import InstallHint from "./InstallHint";
import ProviderDialog from "./ProviderDialog";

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
    stops > 0 &&
      `${count(stops, "stop")} on the chat slider will become unavailable.`,
    has_key && "The key or login is deleted.",
  ]
    .filter(Boolean)
    .join(" ") || "You can add this provider again later.";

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
      className="flex flex-col gap-2 border-b border-border py-4"
    >
      <div className="flex flex-wrap items-center gap-2">
        <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
        <div className="flex min-w-40 flex-1 flex-col gap-1 wrap-anywhere">
          <span className="text-sm font-medium">{place}</span>
          <span className="text-xs text-muted-foreground">{note}</span>
        </div>
        <div className="ml-auto flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            disabled={models.isFetching}
            onClick={() => void models.refetch()}
          >
            <Activity /> Check
          </Button>
          {change && (
            <ProviderDialog provider={provider} onSaved={onSaved}>
              <Button variant="outline" size="sm">
                {kind === "ChatGpt" ? <LogIn /> : <Pencil />} {change}
              </Button>
            </ProviderDialog>
          )}
          <Dialog>
            <DialogTrigger asChild>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={`Remove ${place}`}
                title="Remove"
                disabled={remove.disabled}
              >
                <Trash2 />
              </Button>
            </DialogTrigger>
            <DialogContent className="rounded-none p-6 [&_button]:rounded-none">
              <DialogTitle className="pr-5 wrap-anywhere">
                Remove {place}?
              </DialogTitle>
              <DialogDescription>
                {removeQuestion(provider, stops)}
              </DialogDescription>
              <div className="flex justify-end gap-2">
                <DialogClose asChild>
                  <Button variant="ghost">Cancel</Button>
                </DialogClose>
                <DialogClose asChild>
                  <Button variant="destructive" onClick={remove.run}>
                    <Trash2 /> Remove
                  </Button>
                </DialogClose>
              </div>
            </DialogContent>
          </Dialog>
        </div>
      </div>
      <div
        aria-live="polite"
        className="pl-6 text-xs text-muted-foreground empty:hidden"
      >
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
    </li>
  );
}

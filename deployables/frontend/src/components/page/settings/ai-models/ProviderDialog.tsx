import { useState, type ReactElement } from "react";
import {
  ArrowLeft,
  ChevronRight,
  Cpu,
  KeyRound,
  Laptop,
  MessageSquare,
  Server,
  User,
} from "lucide-react";
import type { Provider, ProviderKind } from "@/bindings";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { PROVIDER_NAMES } from "@/lib/models";
import SetUp from "./SetUp";

const OFFERS = [
  { kind: "Anthropic", needs: "API key", icon: KeyRound },
  { kind: "OpenAi", needs: "API key", icon: KeyRound },
  { kind: "Google", needs: "API key", icon: KeyRound },
  { kind: "ChatGpt", needs: "ChatGPT plan", icon: MessageSquare },
  { kind: "Aime", needs: "aime account", icon: User },
  { kind: "Ollama", needs: "Local or remote", icon: Laptop },
  { kind: "LiteRt", needs: "On this device", icon: Cpu },
  { kind: "Custom", needs: "OpenAI-compatible API", icon: Server },
] as const;

type OnSaved = (provider: Provider) => void;

function choices(providers: Provider[]) {
  return OFFERS.filter(
    ({ kind }) =>
      kind === "Custom" || !providers.some((it) => it.kind === kind),
  );
}

function choiceButton(
  { kind, needs, icon: Icon }: (typeof OFFERS)[number],
  onClick?: () => void,
) {
  return (
    <button
      key={kind}
      aria-label={`${PROVIDER_NAMES[kind]}${kind === "ChatGpt" ? " Preview" : ""}, ${needs}`}
      type="button"
      className="flex items-center gap-3 border border-border p-3 text-left text-sm min-[500px]:last:odd:col-span-2 hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring"
      onClick={onClick}
    >
      <Icon className="size-4 shrink-0 text-muted-foreground" />
      <span className="flex flex-col gap-0.5">
        <span className="font-medium">
          {PROVIDER_NAMES[kind]}{" "}
          {kind === "ChatGpt" && (
            <span className="text-xs text-muted-foreground">Preview</span>
          )}
        </span>
        <span className="text-xs text-muted-foreground">{needs}</span>
      </span>
      <ChevronRight className="ml-auto size-4 shrink-0 text-muted-foreground" />
    </button>
  );
}

export function FirstProvider({ onSaved }: { onSaved: OnSaved }) {
  return (
    <div className="grid gap-2 min-[500px]:grid-cols-2">
      {OFFERS.map((offer) => (
        <ProviderDialog
          key={offer.kind}
          initialKind={offer.kind}
          onSaved={onSaved}
        >
          {choiceButton(offer)}
        </ProviderDialog>
      ))}
    </div>
  );
}

type Props = { children: ReactElement; onSaved: OnSaved } & (
  | { providers: Provider[]; provider?: never; initialKind?: never }
  | { provider: Provider; providers?: never; initialKind?: never }
  | { initialKind: ProviderKind; provider?: never; providers?: never }
);

export default function ProviderDialog({
  children,
  provider,
  providers,
  initialKind,
  onSaved,
}: Props) {
  const [open, setOpen] = useState(false);
  const [selected, setSelected] = useState<ProviderKind | null>(null);
  const kind = provider?.kind ?? initialKind ?? selected;
  const [busy, setBusy] = useState(false);
  const close = () => setOpen(false);

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (busy) return;
        if (next) setSelected(null);
        setOpen(next);
      }}
    >
      <DialogTrigger asChild>{children}</DialogTrigger>
      <DialogContent
        aria-describedby={undefined}
        showCloseButton={!busy}
        className="max-h-[90vh] grid-cols-1 gap-5 overflow-y-auto rounded-none border border-border p-6 sm:max-w-lg [&_button]:rounded-none [&_input]:rounded-none"
      >
        <div className="flex items-center gap-2 pr-6">
          {kind && providers && (
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label="Back to providers"
              disabled={busy}
              onClick={() => setSelected(null)}
            >
              <ArrowLeft />
            </Button>
          )}
          <DialogTitle className="text-lg wrap-anywhere">
            {provider
              ? `Edit ${provider.name}`
              : kind
                ? `Add ${PROVIDER_NAMES[kind]}`
                : "Add provider"}
          </DialogTitle>
        </div>
        {kind ? (
          <SetUp
            kind={kind}
            provider={provider}
            onBusyChange={setBusy}
            onSaved={(saved) => {
              close();
              onSaved(saved);
            }}
            onCancel={close}
          />
        ) : (
          providers && (
            <div className="grid gap-2 min-[500px]:grid-cols-2">
              {choices(providers).map((offer) =>
                choiceButton(offer, () => setSelected(offer.kind)),
              )}
            </div>
          )
        )}
      </DialogContent>
    </Dialog>
  );
}

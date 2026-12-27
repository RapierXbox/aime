import { useState } from "react";
import type { Provider, ProviderKind } from "@/bindings";
import { PROVIDER_NAMES } from "@/lib/models";
import SetUp from "./SetUp";

const OFFERS: { kind: ProviderKind; needs: string }[] = [
  { kind: "Anthropic", needs: "Your key" },
  { kind: "OpenAi", needs: "Your key" },
  { kind: "Google", needs: "Your key" },
  { kind: "ChatGpt", needs: "Your plan" },
  { kind: "Aime", needs: "Your aime account" },
  { kind: "Ollama", needs: "On this device" },
  { kind: "LiteRt", needs: "On this device" },
  { kind: "Custom", needs: "Any other server" },
];

/** All that is not set up yet. Of custom ones there can be many. */
export default function AddProvider({
  providers,
  onSaved,
}: {
  providers: Provider[];
  onSaved: (provider: Provider) => void;
}) {
  const [open, setOpen] = useState<ProviderKind | null>(null);
  const offers = OFFERS.filter(
    ({ kind }) =>
      kind === "Custom" || !providers.some((it) => it.kind === kind),
  );

  return (
    <div className="flex flex-col gap-3">
      <span className="text-sm font-medium">Add</span>
      <div className="grid grid-cols-2 pt-px pl-px sm:grid-cols-4">
        {offers.map(({ kind, needs }) => (
          <button
            key={kind}
            type="button"
            aria-expanded={open === kind}
            className="-mt-px -ml-px flex flex-col border border-border px-3 py-2.5 text-left hover:bg-muted focus-visible:z-10 focus-visible:outline-2 focus-visible:outline-ring aria-expanded:bg-muted"
            onClick={() => setOpen(open === kind ? null : kind)}
          >
            <span className="flex w-full items-center justify-between gap-2 text-sm font-medium">
              {PROVIDER_NAMES[kind]}
              {kind === "ChatGpt" && (
                <span className="bg-ai-soft px-1 text-xxs font-normal text-ai">
                  Preview
                </span>
              )}
            </span>
            <span className="text-xs text-muted-foreground">{needs}</span>
          </button>
        ))}
      </div>
      {open && (
        <SetUp
          // what was typed for one is not for the other
          key={open}
          kind={open}
          onSaved={(provider) => {
            setOpen(null);
            onSaved(provider);
          }}
          onCancel={() => setOpen(null)}
        />
      )}
    </div>
  );
}

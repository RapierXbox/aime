import type { ProviderKind } from "@/bindings";
import CopyText from "./CopyText";

const HINTS: Partial<
  Record<ProviderKind, { text: string; commands: string[] }>
> = {
  Ollama: {
    text: "Ollama has to run on that device and needs a model. To get one, enter this in a terminal:",
    commands: ["ollama pull qwen3.5:4b"],
  },
  LiteRt: {
    text: "Install LiteRT-LM and a model (3.5 GB download) in a terminal, then check again:",
    commands: [
      "uv tool install litert-lm",
      "litert-lm import --from-huggingface-repo litert-community/gemma-4-E4B-it-litert-lm gemma-4-E4B-it.litertlm gemma4-e4b",
    ],
  },
};

/** What to install for models on this device, nothing for other providers */
export default function InstallHint({ kind }: { kind: ProviderKind }) {
  const hint = HINTS[kind];
  if (!hint) return null;
  return (
    <div className="flex flex-col items-start gap-1.5 text-xs text-muted-foreground">
      <p>{hint.text}</p>
      {hint.commands.map((it) => (
        <CopyText text={it} key={it} />
      ))}
    </div>
  );
}

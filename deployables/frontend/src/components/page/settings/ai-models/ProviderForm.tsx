import { Check, LoaderCircle } from "lucide-react";
import { useState, type FormEvent, type ReactNode } from "react";
import { commands, type Provider, type ProviderKind } from "@/bindings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { unwrap } from "@/lib/drafts";
import { PROVIDER_NAMES } from "@/lib/models";
import { useAimeAction } from "@/lib/useAimeAction";
import AiErrorText from "./AiErrorText";
import CopyText from "./CopyText";
import InstallHint from "./InstallHint";

type Field = "optional" | "required";
type Form = { about: ReactNode; name?: Field; address?: Field; key?: Field };

const keyForm = (page: string): Form => ({
  about: (
    <>
      You pay the provider for what you use. Create a key at{" "}
      <CopyText text={page} />
    </>
  ),
  key: "required",
});

const FORMS: Record<Exclude<ProviderKind, "ChatGpt">, Form> = {
  Anthropic: keyForm("console.anthropic.com"),
  OpenAi: keyForm("platform.openai.com/api-keys"),
  Google: keyForm("aistudio.google.com/apikey"),
  Aime: {
    about:
      "Uses the credits of your aime account, without a key. The mail it reads goes through the aime server to the model.",
  },
  Ollama: {
    about:
      "Runs models on this device, or on another one if you enter its address. How good and how fast they are depends on the device.",
    address: "optional",
  },
  LiteRt: {
    about:
      "Runs models on this device with LiteRT-LM. How good and how fast they are depends on the device.",
  },
  Custom: {
    about:
      "Connect to an OpenAI-compatible server. Use HTTPS unless the server is on your local network.",
    name: "optional",
    address: "required",
    key: "optional",
  },
};

const originOf = (address: string) => {
  try {
    return new URL(address).origin;
  } catch {
    return null;
  }
};

const labelOf = (name: string, field: Field) =>
  field === "optional" ? `${name} (optional)` : name;

/** Adds a provider, or changes the one that is there */
export default function ProviderForm({
  kind,
  provider,
  onSaved,
  onCancel,
  onBusyChange,
}: {
  kind: Exclude<ProviderKind, "ChatGpt">;
  provider?: Provider;
  onSaved: (provider: Provider) => void;
  onCancel: () => void;
  onBusyChange: (busy: boolean) => void;
}) {
  const form = FORMS[kind];
  const [name, setName] = useState(provider?.name ?? "");
  const [address, setAddress] = useState(provider?.base_url ?? "");
  const [key, setKey] = useState("");
  const keyIsStored = !!provider?.has_key && form.key === "optional";
  const moved = originOf(address) !== originOf(provider?.base_url ?? "");

  const save = useAimeAction(async () => {
    onBusyChange(true);
    try {
      const saved = await unwrap(
        commands.aiSaveProvider({
          id: provider?.id ?? null,
          kind,
          name: form.name ? name.trim() : PROVIDER_NAMES[kind],
          base_url: address.trim() || null,
          key: key.trim() || null,
        }),
      );
      setKey("");
      onSaved(saved);
    } finally {
      onBusyChange(false);
    }
  });

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!save.disabled) save.run();
  };

  return (
    <form
      className="flex w-full flex-col gap-5 text-sm [&_input]:h-10"
      onSubmit={onSubmit}
    >
      <p className="text-muted-foreground">{form.about}</p>
      {kind === "Ollama" && <InstallHint kind={kind} />}
      {form.name && (
        <label className="flex flex-col gap-2">
          {labelOf("Name", form.name)}
          <Input
            autoComplete="off"
            autoFocus
            maxLength={60}
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
        </label>
      )}
      {form.address && (
        <label className="flex flex-col gap-2">
          {labelOf("Address", form.address)}
          <Input
            autoFocus={!form.name}
            required={form.address === "required"}
            autoComplete="off"
            autoCapitalize="off"
            spellCheck={false}
            placeholder={
              kind === "Ollama"
                ? "http://127.0.0.1:11434"
                : "https://example.com/v1"
            }
            value={address}
            onChange={(e) => setAddress(e.target.value)}
          />
          {kind === "Custom" && (
            <span className="text-xs text-muted-foreground">
              Most server addresses end in /v1.
            </span>
          )}
        </label>
      )}
      {form.key && (
        <label className="flex flex-col gap-2">
          {labelOf(provider ? "New key" : "Key", form.key)}
          <Input
            autoFocus={!form.address}
            type="password"
            required={form.key === "required"}
            autoComplete="off"
            value={key}
            onChange={(e) => setKey(e.target.value)}
          />
          <span className="text-xs text-muted-foreground">
            {!keyIsStored
              ? "Your system keyring stores the key. You won’t see it again here."
              : moved
                ? "The server changed. Enter its key again."
                : "Leave blank to keep your current key."}
          </span>
        </label>
      )}
      <AiErrorText error={save.error} />
      <div className="flex flex-row-reverse gap-2 border-t border-border pt-4">
        <Button type="submit" disabled={save.disabled}>
          {save.isPending ? (
            <LoaderCircle className="animate-spin" />
          ) : (
            <Check />
          )}
          {provider || form.key ? "Save" : `Use ${PROVIDER_NAMES[kind]}`}
        </Button>
        <Button
          type="button"
          variant="ghost"
          disabled={save.isPending}
          onClick={onCancel}
        >
          Cancel
        </Button>
      </div>
    </form>
  );
}

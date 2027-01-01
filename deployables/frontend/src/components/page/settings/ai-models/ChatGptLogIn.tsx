import { ExternalLink } from "lucide-react";
import { commands, type Provider } from "@/bindings";
import { Button } from "@/components/ui/button";
import { unwrap } from "@/lib/drafts";
import { useAimeAction } from "@/lib/useAimeAction";
import AiErrorText from "./AiErrorText";

const wasCancelled = (error: unknown) =>
  (error as { kind?: string } | null)?.kind === "Cancelled";

export default function ChatGptLogIn({
  onSaved,
  onCancel,
  onBusyChange,
}: {
  onSaved: (provider: Provider) => void;
  onCancel: () => void;
  onBusyChange: (busy: boolean) => void;
}) {
  const logIn = useAimeAction(async () => {
    onBusyChange(true);
    try {
      onSaved(await unwrap(commands.aiChatgptLogIn()));
    } finally {
      onBusyChange(false);
    }
  });
  const cancel = useAimeAction(() => unwrap(commands.aiChatgptCancel()));

  return (
    <div className="flex flex-col gap-3 text-sm">
      <p className="text-muted-foreground">
        Counts towards the usage of your ChatGPT plan, shared with ChatGPT and
        Codex. The mail it reads goes to OpenAI.
      </p>
      {logIn.isPending ? (
        <div className="flex items-center gap-3">
          <p role="status">Continue in your browser.</p>
          <Button
            variant="ghost"
            size="sm"
            disabled={cancel.disabled}
            onClick={cancel.run}
          >
            Cancel
          </Button>
        </div>
      ) : (
        <div className="flex flex-row-reverse gap-2 border-t border-border pt-4">
          <Button size="sm" disabled={logIn.disabled} onClick={logIn.run}>
            <ExternalLink /> Continue with ChatGPT
          </Button>
          <Button variant="ghost" size="sm" onClick={onCancel}>
            Cancel
          </Button>
        </div>
      )}
      <AiErrorText
        error={cancel.error ?? (wasCancelled(logIn.error) ? null : logIn.error)}
      />
    </div>
  );
}

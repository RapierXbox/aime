import { useState } from "react";
import { ChevronDown } from "lucide-react";
import { commands, type PermissionMode } from "@/bindings";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useChatStore } from "@/lib/chats";
import { useComposerStore } from "@/lib/composer";
import { unwrap } from "@/lib/drafts";
import { aiErrorMessage } from "@/lib/models";

const MODES: { mode: PermissionMode; name: string; detail: string }[] = [
  {
    mode: "ReadOnly",
    name: "Read only",
    detail: "Reads and answers. Changes nothing.",
  },
  {
    mode: "Ask",
    name: "Ask",
    detail:
      "Asks before it changes or sends anything. Drafts are written without asking.",
  },
  {
    mode: "Auto",
    name: "Auto",
    detail:
      "A second check by the model allows clear requests that can be undone. Sending always asks, and so do models on this device. The check can be wrong.",
  },
];

/** What the chat may do on its own. An error takes a line of its own in the row it is in. */
export default function PermissionPicker({
  chatId,
}: {
  chatId: string | null;
}) {
  const saved = useChatStore(
    (it) => it.chats?.find((chat) => chat.id === chatId)?.mode,
  );
  const newMode = useComposerStore((it) => it.newMode);
  const mode = (chatId && saved) || newMode;
  const [error, setError] = useState<string | null>(null);

  const change = async (to: PermissionMode) => {
    setError(null);
    if (chatId === null) return useComposerStore.setState({ newMode: to });
    try {
      await unwrap(commands.setChatMode(chatId, to));
    } catch (e) {
      setError(aiErrorMessage(e));
    }
  };

  const name = MODES.find((it) => it.mode === mode)?.name;
  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger
          aria-label={`Permission: ${name}`}
          className="flex h-8 shrink-0 items-center gap-1 px-1.5 text-xs text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset aria-expanded:bg-muted"
        >
          {name}
          <ChevronDown aria-hidden className="size-3.5" />
        </DropdownMenuTrigger>
        <DropdownMenuContent
          side="top"
          className="w-72 rounded-none shadow-none motion-reduce:animate-none!"
        >
          <DropdownMenuRadioGroup
            value={mode}
            onValueChange={(it) => void change(it as PermissionMode)}
          >
            {MODES.map((it) => (
              <DropdownMenuRadioItem
                key={it.mode}
                value={it.mode}
                className="rounded-none"
              >
                <span>
                  <span className="block font-medium">{it.name}</span>
                  <span className="block text-xs text-muted-foreground">
                    {it.detail}
                  </span>
                </span>
              </DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
        </DropdownMenuContent>
      </DropdownMenu>
      {error && (
        <p
          role="alert"
          className="order-last basis-full px-1.5 pb-1 text-xs text-destructive"
        >
          {error}
        </p>
      )}
    </>
  );
}

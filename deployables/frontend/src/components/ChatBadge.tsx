import { MessageSquare } from "lucide-react";
import type { Message } from "@/bindings";
import { chatsByMail, keyOf, useChatStore } from "@/lib/chats";
import { useNavigationStore } from "@/lib/NavigationStore";
import { cn } from "@/lib/utils";

const labelOf = (count: number, usedHere: boolean) => {
  if (!usedHere) return `Used in ${count} ${count === 1 ? "chat" : "chats"}`;
  return count === 1
    ? "Used in this chat"
    : `Used in this chat and ${count - 1} more`;
};

/** How many chats used a mail. Opens the newest of them beside the mail. */
export default function ChatBadge({
  accountId,
  message,
  className,
}: {
  accountId: string;
  message: Message;
  className?: string;
}) {
  const chats = useChatStore(
    (it) =>
      it.chats &&
      chatsByMail(it.chats).get(keyOf(accountId, message.provider_msg_id)),
  );
  const usedHere = useNavigationStore(
    (it) => chats?.some((chat) => chat.id === it.chat?.id) ?? false,
  );
  if (!chats) return null;

  const label = labelOf(chats.length, usedHere);
  return (
    <button
      type="button"
      data-slot="chat-badge"
      aria-label={label}
      title={label}
      className={cn(
        "flex h-5 shrink-0 cursor-pointer items-center gap-1 px-1 text-xs font-medium text-ai hover:bg-ai-soft",
        { "bg-ai-soft": usedHere },
        className,
      )}
      onClick={(e) => {
        // the row below opens the mail without the chat
        e.stopPropagation();
        useNavigationStore.setState({ chat: { id: chats[0].id } });
        void useNavigationStore
          .getState()
          .selectEmail(accountId, message)
          .catch(() => {});
      }}
    >
      <MessageSquare
        aria-hidden
        className={cn("size-3", { "fill-current": usedHere })}
      />
      {chats.length}
    </button>
  );
}

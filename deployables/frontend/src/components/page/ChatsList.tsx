import { useState } from "react";
import { Mail } from "lucide-react";
import {
  commands,
  type ChatStatus,
  type ChatSummary,
  type MailRef,
} from "@/bindings";
import { RowMenu, RowMenuItem, RowMenuLabel } from "@/components/RowMenu";
import { Button } from "@/components/ui/button";
import { useChatStore } from "@/lib/chats";
import { unwrap } from "@/lib/drafts";
import { formatDateHeader } from "@/lib/mailFormat";
import { aiErrorMessage } from "@/lib/models";
import { useNavigationStore } from "@/lib/NavigationStore";
import { cn } from "@/lib/utils";
import { senderOf, subjectOf } from "./chat/blocks/mailText";
import { openMailError } from "./chat/blocks/useAction";

const GROUPS: { label: string; status: ChatStatus }[] = [
  { label: "Needs you", status: "NeedsApproval" },
  { label: "Working", status: "Working" },
  { label: "Earlier", status: "Idle" },
];

const MAILS_SHOWN = 3;

export default function ChatsList() {
  const chats = useChatStore((it) => it.chats);
  const openChat = useNavigationStore((it) => it.openChat);
  const openMail = useNavigationStore((it) => it.openMail);
  const newChat = useNavigationStore((it) => it.newChat);
  const [error, setError] = useState<string | null>(null);

  if (chats === null)
    return (
      <p role="status" className="p-3 text-sm text-muted-foreground">
        Loading chats…
      </p>
    );

  if (chats.length === 0)
    return (
      <div className="flex flex-col items-start gap-3 p-3">
        <p className="text-sm text-muted-foreground">
          Chats about your mail are kept here.
        </p>
        <Button
          variant="outline"
          size="sm"
          className="rounded-none"
          onClick={newChat}
        >
          New chat
        </Button>
      </div>
    );

  const open = (chat: ChatSummary) => {
    setError(null);
    openChat(chat).catch((e) => setError(openMailError(e)));
  };
  const openBeside = (chat: ChatSummary, mail: MailRef) => {
    setError(null);
    useNavigationStore.setState({ chat: { id: chat.id } });
    openMail(mail.account_id, mail.message_id).catch((e) =>
      setError(openMailError(e)),
    );
  };
  const remove = async (chat: ChatSummary) => {
    setError(null);
    try {
      await unwrap(commands.deleteChat(chat.id));
      const navigation = useNavigationStore.getState();
      if (navigation.chat?.id === chat.id) navigation.closeChat();
    } catch (e) {
      setError(aiErrorMessage(e));
    }
  };

  return (
    <div className="min-w-0 flex-1 overflow-y-auto">
      {error && (
        <p role="alert" className="px-3 pt-2 text-xs text-destructive">
          {error}
        </p>
      )}
      {GROUPS.map(({ label, status }) => {
        const rows = chats.filter((it) => it.status === status);
        if (rows.length === 0) return null;
        return (
          <section key={status} aria-label={label}>
            <h2 className="px-3 pt-3 pb-1 text-xs text-muted-foreground">
              {label}
            </h2>
            <ul>
              {rows.map((chat) => (
                <ChatRow
                  key={chat.id}
                  chat={chat}
                  onOpen={() => open(chat)}
                  onOpenMail={(mail) => openBeside(chat, mail)}
                  onDelete={() => void remove(chat)}
                />
              ))}
            </ul>
          </section>
        );
      })}
    </div>
  );
}

function ChatRow({
  chat,
  onOpen,
  onOpenMail,
  onDelete,
}: {
  chat: ChatSummary;
  onOpen: () => void;
  onOpenMail: (mail: MailRef) => void;
  onDelete: () => void;
}) {
  const active = useNavigationStore((it) => it.chat?.id === chat.id);

  return (
    <RowMenu items={<DeleteItem onDelete={onDelete} />}>
      <li className="border-b border-border">
        <button
          type="button"
          aria-current={active}
          className={cn(
            "flex w-full cursor-pointer items-center gap-2 px-3 py-2 text-left outline-none hover:bg-muted focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset",
            { "bg-sidebar-accent hover:bg-sidebar-accent": active },
          )}
          onClick={onOpen}
        >
          {chat.status === "Working" && (
            <span
              aria-hidden
              className="size-[7px] shrink-0 animate-pulse bg-ai-dot motion-reduce:animate-none"
            />
          )}
          <span className="min-w-0 truncate text-sm font-semibold">
            {chat.title}
          </span>
          <span className="ml-auto flex shrink-0 gap-2 text-xs text-muted-foreground">
            {chat.status === "Idle" && chat.open_drafts > 0 && (
              <span className="text-ai">Draft ready</span>
            )}
            {formatDateHeader(new Date(chat.updated_at))}
          </span>
        </button>
        {chat.mails.length > 0 && (
          <ul className="pb-1.5">
            {chat.mails.slice(0, MAILS_SHOWN).map((mail) => (
              <li key={mail.n}>
                <button
                  type="button"
                  className="flex h-7 w-full cursor-pointer items-center gap-1.5 pr-3 pl-4 text-left text-xs outline-none hover:bg-muted focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset"
                  onClick={() => onOpenMail(mail)}
                >
                  <span
                    aria-hidden
                    className="-mt-3.5 h-3.5 w-[9px] shrink-0 border-b border-l border-ai-dot"
                  />
                  <Mail
                    aria-hidden
                    className="size-3 shrink-0 text-muted-foreground"
                  />
                  <span className="min-w-0 truncate">
                    <span className="mr-1.5 font-medium">{senderOf(mail)}</span>
                    <span className="text-muted-foreground">
                      {subjectOf(mail)}
                    </span>
                  </span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </li>
    </RowMenu>
  );
}

/** Asks once more in place. The question moves the item down, so a double click does not confirm. */
function DeleteItem({ onDelete }: { onDelete: () => void }) {
  const [asking, setAsking] = useState(false);
  return (
    <>
      {asking && (
        <RowMenuLabel>Delete this chat? Its drafts stay.</RowMenuLabel>
      )}
      <RowMenuItem
        className="text-destructive"
        onSelect={(e) => {
          if (asking) return onDelete();
          e.preventDefault();
          setAsking(true);
        }}
      >
        {asking ? "Delete for good" : "Delete chat"}
      </RowMenuItem>
    </>
  );
}

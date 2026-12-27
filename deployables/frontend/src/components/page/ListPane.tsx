import { Activity, type ReactNode } from "react";
import { Mail, MessageSquare, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useChatStore } from "@/lib/chats";
import { useNavigationStore } from "@/lib/NavigationStore";
import { cn } from "@/lib/utils";
import ChatsList from "./ChatsList";
import DraftsPage from "./drafts/DraftsPage";
import InboxPage from "./InboxPage";
import SearchPage from "./SearchPage";

/** The left list, either mail or chats */
export default function ListPane() {
  const list = useNavigationStore((it) => it.list);
  const setList = useNavigationStore((it) => it.setList);
  const newChat = useNavigationStore((it) => it.newChat);
  const waiting = useChatStore(
    (it) =>
      it.chats?.filter((chat) => chat.status === "NeedsApproval").length ?? 0,
  );

  return (
    <section
      aria-label="Mail and chats"
      className="flex min-w-0 flex-1 flex-col"
    >
      <div className="@container flex h-9 shrink-0 border-b border-border">
        <Tab active={list === "mail"} onClick={() => setList("mail")}>
          <Mail aria-hidden className="size-4" />
          Mail
        </Tab>
        <Tab active={list === "chats"} onClick={() => setList("chats")}>
          <MessageSquare aria-hidden className="size-4" />
          Chats
          <span aria-live="polite" className="text-xs font-medium text-ai">
            {waiting > 0 && (
              <>
                {waiting}
                <span className="sr-only @min-[18rem]:not-sr-only">
                  {waiting === 1 ? " needs you" : " need you"}
                </span>
              </>
            )}
          </span>
        </Tab>
        <Button
          variant="ghost"
          className="ml-auto h-full w-9 rounded-none px-0 text-muted-foreground"
          aria-label="New chat"
          title="New chat"
          onClick={newChat}
        >
          <Plus />
        </Button>
      </div>
      <div className="flex min-h-0 flex-1">
        {/* hidden and not removed, so the list is where it was on the way back */}
        <Activity mode={list === "mail" ? "visible" : "hidden"}>
          <MailList />
        </Activity>
        {list === "chats" && <ChatsList />}
      </div>
    </section>
  );
}

const Tab = ({
  active,
  onClick,
  children,
}: {
  active: boolean;
  onClick: () => void;
  children: ReactNode;
}) => (
  <button
    type="button"
    aria-pressed={active}
    className={cn(
      "flex cursor-pointer items-center gap-1.5 border-b-2 px-2 text-sm whitespace-nowrap outline-none select-none focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset @min-[18rem]:px-3",
      active
        ? "border-ai font-medium"
        : "border-transparent text-muted-foreground hover:text-foreground",
    )}
    onClick={onClick}
  >
    {children}
  </button>
);

function MailList() {
  const search = useNavigationStore((it) => it.search);
  const inbox = useNavigationStore((it) => it.inbox);

  // the inbox stays selected during a search, but is not shown
  if (search !== null) return <SearchPage query={search} />;
  if (!inbox)
    return (
      <p className="p-3 text-sm text-muted-foreground">
        Choose a mailbox to see its mail.
      </p>
    );
  // key forces a remount when switching inbox, so no state leaks across them
  if (inbox.inboxId === "DRAFT")
    return <DraftsPage key={inbox.accountId} accountId={inbox.accountId} />;
  return (
    <InboxPage
      key={`${inbox.accountId}:${inbox.inboxId}`}
      accountId={inbox.accountId}
      inboxId={inbox.inboxId}
    />
  );
}

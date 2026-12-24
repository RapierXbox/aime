import { commands, type MailBox, type Message } from "@/bindings";
import { qk } from "@/lib/queryKeys";
import { useInfiniteQuery } from "@tanstack/react-query";
import React from "react";
import { cn } from "@/lib/utils";
import { useNavigationStore } from "@/lib/NavigationStore";
import {
  accountSyncState,
  syncErrorMessage,
  useSyncStore,
} from "@/lib/SyncStore";
import { setRead } from "@/lib/readState";
import { ContextMenu, Progress as ProgressBar } from "radix-ui";


const InboxPage: React.FC<{
  accountId: string;
  inboxId: MailBox;
}> = ({ accountId, inboxId }) => {
  const selectEmail = useNavigationStore((state) => state.selectEmail);
  const selectedId = useNavigationStore((state) =>
    state.rightPanel?.view === "email" && state.rightPanel.accountId === accountId
      ? state.rightPanel.message.provider_msg_id
      : null,
  );

  const fetchMessages = async ({ pageParam = 0 }) => {
    const res = await commands.listMessages(accountId, inboxId, pageParam);
    if (res.status === "ok") {
      return res.data;
    } else {
      throw res.error;
    }
  };

  // query the list of mail
  const q = useInfiniteQuery({
    queryKey: qk.inbox(inboxId, accountId),
    queryFn: fetchMessages,
    getNextPageParam: (lastPage) => {
      return lastPage.next_page_param;
    },

    initialPageParam: 0,
  });

  // load the next page once the bottom of the list scrolls into view
  const sentinel = React.useRef<HTMLDivElement>(null);
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = q;
  React.useEffect(() => {
    const el = sentinel.current;
    if (!el) return;
    const io = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting && hasNextPage && !isFetchingNextPage) {
        fetchNextPage();
      }
    });
    io.observe(el);
    return () => io.disconnect();
  }, [hasNextPage, isFetchingNextPage, fetchNextPage]);

  const [error, setError] = React.useState<string | null>(null);
  const changeRead = (msgId: string, read: boolean) => {
    setError(null);
    setRead(accountId, msgId, read).catch((e) => setError(syncErrorMessage(e)));
  };

  return (
    <div className="w-[20rem] flex flex-col min-h-0">
      <SyncProgress accountId={accountId} />
      {error && (
        <p role="alert" className="shrink-0 px-2 pt-2 text-xs text-destructive">
          {error}
        </p>
      )}
      <div className="flex-1 pt-2 divide-y divide-accent [overflow-y:overlay]">
        {q.data?.pages?.map((group, i) => (
          <React.Fragment key={i}>
            {group.messages.map((msg) => (
              <EmailPreview
                key={msg.provider_msg_id}
                message={msg}
                active={msg.provider_msg_id === selectedId}
                onSelect={() => void selectEmail(accountId, msg).catch(() => {})}
                onSetRead={(read) => changeRead(msg.provider_msg_id!, read)}
              />
            ))}
          </React.Fragment>
        ))}
        <div ref={sentinel} />
      </div>
    </div>
  );
};

// sync status strip above the list; renders nothing while idle
const SyncProgress: React.FC<{ accountId: string }> = ({ accountId }) => {
  const { progress, statusMessage } = useSyncStore((s) =>
    accountSyncState(s, accountId),
  );

  if (progress === null) return null;

  return (
    <div className="shrink-0 flex flex-col gap-1 px-2 pt-2">
      {statusMessage !== null && (
        <span className="text-xxs text-shimmer">{statusMessage}</span>
      )}
      <ProgressBar.Root
        value={progress * 100}
        className="w-full h-1 bg-muted overflow-hidden"
      >
        <ProgressBar.Indicator
          className="h-full bg-primary transition-transform"
          style={{ transform: `translateX(-${100 - progress * 100}%)` }}
        />
      </ProgressBar.Root>
    </div>
  );
};

// MM:HH for recent messages, DD.MM.YY for older ones
const formatDateHeader = (d: Date) =>
  Date.now() - d.getTime() < 864e5
    ? d.toLocaleTimeString("de-DE", { timeStyle: "short" })
    : d.toLocaleDateString("de-DE", { dateStyle: "short" });

// "Name" <a@b> | Name <a@b> | a@b
const displayName = (addr: string) =>
  addr.match(/^\s*"?(.*?)"?\s*<.*>\s*$/)?.[1] || addr;

const EmailPreview: React.FC<{
  message: Message;
  active: boolean;
  onSelect: () => void;
  onSetRead: (read: boolean) => void;
}> = ({ message, active, onSelect, onSetRead }) => {
  const unread = message.label_ids.includes("UNREAD");
  const parsed = message.date_header && new Date(message.date_header);

  // ponytail: fixed 72px row, h-18 (py-1 8 + text-sm 20 + text-xs 16 + 2x text-xxs 28).
  // Keep in sync with the type scale; lets a virtualizer use a plain estimateSize.
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger asChild>
        <div
          className={cn("px-2 py-1 h-18 overflow-hidden cursor-pointer", {
            "bg-sidebar-accent": active,
          })}
          onClick={onSelect}
        >
          <div className="flex items-center">
            {unread && (
              <span
                className="size-2 shrink-0 rounded-full bg-primary mr-2"
                title="Unread"
              >
                <span className="sr-only">Unread</span>
              </span>
            )}
            <p className="min-w-0 font-semibold text-sm line-clamp-1 select-none">
              {displayName(message.from_addr ?? "")}
            </p>
            <p className="shrink-0 text-xs ml-auto text-muted-foreground select-none">
              {parsed ? formatDateHeader(parsed) : ""}
            </p>
          </div>

          <p className="text-xs line-clamp-1 select-none">{message.subject}</p>
          <p className="text-xxs line-clamp-2 text-muted-foreground select-none">
            {message.snippet}
          </p>
        </div>
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Content className="z-50 min-w-40 border border-border bg-popover py-1 text-sm text-popover-foreground">
          <ContextMenu.Item
            className="cursor-pointer select-none px-3 py-1 outline-none data-highlighted:bg-accent"
            onSelect={() => onSetRead(unread)}
          >
            {unread ? "Mark as read" : "Mark as unread"}
          </ContextMenu.Item>
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
};

export default InboxPage;

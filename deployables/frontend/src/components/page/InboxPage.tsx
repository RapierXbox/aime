import { commands, type MailBox, type Message } from "@/bindings";
import { qk } from "@/lib/queryKeys";
import { useInfiniteQuery } from "@tanstack/react-query";
import React from "react";
import ChatBadge from "@/components/ChatBadge";
import { RowMenu, RowMenuItem } from "@/components/RowMenu";
import { Button } from "@/components/ui/button";
import { mentionMail, mentionOf } from "@/lib/composer";
import { cn } from "@/lib/utils";
import {
  cleanSubject,
  decodeSnippet,
  displayName,
  formatDateHeader,
  sentDate,
} from "@/lib/mailFormat";
import { useNavigationStore } from "@/lib/NavigationStore";
import {
  accountSyncState,
  syncErrorMessage,
  useSyncStore,
} from "@/lib/SyncStore";
import { setRead } from "@/lib/readState";
import { useRefreshWhileSyncing } from "@/lib/useRefreshWhileSyncing";
import { Progress as ProgressBar } from "radix-ui";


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

  const syncing = useRefreshWhileSyncing(accountId);

  // load the next page once the bottom of the list scrolls into view
  const sentinel = React.useRef<HTMLDivElement>(null);
  const { hasNextPage, isFetchingNextPage, fetchNextPage, isError } = q;
  React.useEffect(() => {
    const el = sentinel.current;
    if (!el) return;
    const io = new IntersectionObserver(([entry]) => {
      // after a failure only the retry button asks again
      if (entry.isIntersecting && hasNextPage && !isFetchingNextPage && !isError) {
        fetchNextPage();
      }
    });
    io.observe(el);
    return () => io.disconnect();
  }, [hasNextPage, isFetchingNextPage, fetchNextPage, isError]);

  // arrow up/down open the previous/next mail, so the list works without a mouse
  const list = React.useRef<HTMLDivElement>(null);
  const messages = q.data?.pages.flatMap((page) => page.messages) ?? [];
  const onKeyDown = (e: React.KeyboardEvent) => {
    const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    // the context menu handles its own arrow keys, they bubble here through its portal
    if (e.defaultPrevented) return;
    if (!step || e.altKey || e.ctrlKey || e.metaKey) return;
    e.preventDefault();
    const at = messages.findIndex((m) => m.provider_msg_id === selectedId);
    const next = at === -1 ? 0 : at + step;
    const message = messages[next];
    if (!message) return;
    void selectEmail(accountId, message).catch(() => {});
  };
  // the open row is the highlighted one, keep it in view
  React.useEffect(() => {
    list.current
      ?.querySelector(".bg-sidebar-accent")
      ?.scrollIntoView?.({ block: "nearest" });
  }, [selectedId]);

  const [error, setError] = React.useState<string | null>(null);
  const changeRead = (msgId: string, read: boolean) => {
    setError(null);
    setRead(accountId, msgId, read).catch((e) => setError(syncErrorMessage(e)));
  };

  return (
    <div ref={list} tabIndex={0} role="group" aria-label="Messages, use arrow up and down to open" onKeyDown={onKeyDown} className="min-w-0 flex-1 flex flex-col min-h-0 outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring">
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
                accountId={accountId}
                message={msg}
                active={msg.provider_msg_id === selectedId}
                onSelect={() => void selectEmail(accountId, msg).catch(() => {})}
                onAsk={() => mentionMail(mentionOf(accountId, msg))}
                onSetRead={(read) => changeRead(msg.provider_msg_id!, read)}
              />
            ))}
          </React.Fragment>
        ))}
        <ListStatus
          pending={q.isPending || isFetchingNextPage}
          failed={q.isError}
          // while a sync runs the strip above says what happens
          empty={q.isSuccess && messages.length === 0 && !syncing}
          onRetry={() => void (q.isFetchNextPageError ? fetchNextPage() : q.refetch())}
        />
        <div ref={sentinel} />
      </div>
    </div>
  );
};

// what the list shows besides rows: loading, a failure, or nothing to show
const ListStatus: React.FC<{
  pending: boolean;
  failed: boolean;
  empty: boolean;
  onRetry: () => void;
}> = ({ pending, failed, empty, onRetry }) => {
  if (failed)
    return (
      <div role="alert" className="flex items-center gap-2 px-2 py-2 text-xs text-destructive">
        Could not load mail
        <Button variant="outline" size="xs" className="rounded-none text-foreground" onClick={onRetry}>
          Try again
        </Button>
      </div>
    );
  if (!pending && !empty) return null;
  return (
    <p role="status" className="px-2 py-2 text-xs text-muted-foreground">
      {pending ? "Loading mail…" : "No mail here. Use the sync button to check for new mail."}
    </p>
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

const EmailPreview: React.FC<{
  accountId: string;
  message: Message;
  active: boolean;
  onSelect: () => void;
  onAsk: () => void;
  onSetRead: (read: boolean) => void;
}> = ({ accountId, message, active, onSelect, onAsk, onSetRead }) => {
  const unread = message.label_ids.includes("UNREAD");
  const parsed = sentDate(message.date_header, message.internal_date);

  // ponytail: fixed 72px row, h-18 (py-1 8 + text-sm 20 + text-xs 16 + 2x text-xxs 28).
  // Keep in sync with the type scale; lets a virtualizer use a plain estimateSize.
  return (
    <RowMenu
      items={
        <>
          <RowMenuItem onSelect={() => onSetRead(unread)}>
            {unread ? "Mark as read" : "Mark as unread"}
          </RowMenuItem>
          <RowMenuItem onSelect={onAsk}>Ask about this mail</RowMenuItem>
        </>
      }
    >
      <div
        className={cn("px-2 py-1 h-18 overflow-hidden cursor-pointer", {
          "bg-sidebar-accent": active,
        })}
        // shift would select the text up to here
        onMouseDown={(e) => e.shiftKey && e.preventDefault()}
        onClick={(e) => (e.shiftKey ? onAsk() : onSelect())}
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

        <p className="text-xs line-clamp-1 select-none">{cleanSubject(message.subject ?? "")}</p>
        <div className="flex items-end gap-2">
          <p className="min-w-0 flex-1 text-xxs line-clamp-2 text-muted-foreground select-none">
            {decodeSnippet(message.snippet ?? "")}
          </p>
          <ChatBadge accountId={accountId} message={message} />
        </div>
      </div>
    </RowMenu>
  );
};

export default InboxPage;

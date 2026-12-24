import { commands, type MailBox, type Message } from "@/bindings";
import { qk } from "@/lib/queryKeys";
import { useInfiniteQuery } from "@tanstack/react-query";
import React from "react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useNavigationStore } from "@/lib/NavigationStore";
import { accountSyncState, useSyncStore } from "@/lib/SyncStore";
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

  return (
    <div ref={list} tabIndex={0} role="group" aria-label="Messages, use arrow up and down to open" onKeyDown={onKeyDown} className="w-[20rem] flex flex-col min-h-0 outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring">
      <SyncProgress accountId={accountId} />
      <div className="flex-1 pt-2 divide-y divide-accent [overflow-y:overlay]">
        {q.data?.pages?.map((group, i) => (
          <React.Fragment key={i}>
            {group.messages.map((msg) => (
              <EmailPreview
                key={msg.provider_msg_id}
                message={msg}
                active={msg.provider_msg_id === selectedId}
                onSelect={() => void selectEmail(accountId, msg).catch(() => {})}
              />
            ))}
          </React.Fragment>
        ))}
        <ListStatus
          pending={q.isPending || isFetchingNextPage}
          failed={q.isError}
          empty={q.isSuccess && messages.length === 0}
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
}> = ({ message, active, onSelect }) => {
  const parsed = message.date_header && new Date(message.date_header);

  // ponytail: fixed 72px row, h-18 (py-1 8 + text-sm 20 + text-xs 16 + 2x text-xxs 28).
  // Keep in sync with the type scale; lets a virtualizer use a plain estimateSize.
  return (
    <div
      className={cn("px-2 py-1 h-18 overflow-hidden cursor-pointer", {
        "bg-sidebar-accent": active,
      })}
      onClick={onSelect}
    >
      <div className="flex items-center">
        {message.label_ids.includes("UNREAD") && (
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
  );
};

export default InboxPage;

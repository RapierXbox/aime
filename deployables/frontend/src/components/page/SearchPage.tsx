import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { AimeError, Message, SearchIndex } from "@/bindings";
import ChatBadge from "@/components/ChatBadge";
import { RowMenu, RowMenuItem } from "@/components/RowMenu";
import SearchIndexStatus from "@/components/SearchIndexStatus";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAuthStore } from "@/lib/AuthStore";
import { mentionMail, mentionOf } from "@/lib/composer";
import {
  cleanSubject,
  decodeSnippet,
  displayName,
  formatDateHeader,
} from "@/lib/mailFormat";
import { useNavigationStore } from "@/lib/NavigationStore";
import { qk } from "@/lib/queryKeys";
import { searchQuery, useSearchIndex } from "@/lib/search";
import { cn } from "@/lib/utils";
import QueryError from "./settings/QueryError";

const Result: React.FC<{
  accountId: string;
  message: Message;
  active: boolean;
  onSelect: () => void;
  onAsk: () => void;
}> = ({ accountId, message, active, onSelect, onAsk }) => (
  <RowMenu
    items={<RowMenuItem onSelect={onAsk}>Ask about this mail</RowMenuItem>}
  >
    <li className="group/result relative">
      <button
        type="button"
        className={cn("w-full px-2 py-1 text-left cursor-pointer", {
          "bg-sidebar-accent": active,
        })}
        // shift would select the text up to here
        onMouseDown={(e) => e.shiftKey && e.preventDefault()}
        onClick={(e) => (e.shiftKey ? onAsk() : onSelect())}
      >
        <span className="flex items-center gap-2">
          <span className="min-w-0 truncate text-sm font-semibold">
            {displayName(message.from_addr ?? "")}
          </span>
          <span className="ml-auto shrink-0 text-xs text-muted-foreground">
            {message.internal_date &&
              formatDateHeader(new Date(message.internal_date))}
          </span>
        </span>
        <span className="block truncate text-xs">{cleanSubject(message.subject ?? "")}</span>
        <span className="line-clamp-2 text-xxs text-muted-foreground group-has-data-[slot=chat-badge]/result:mr-9">
          {decodeSnippet(message.snippet ?? "")}
        </span>
      </button>
      {/* a button cannot be inside of another one */}
      <ChatBadge
        accountId={accountId}
        message={message}
        className="absolute right-2 bottom-1"
      />
    </li>
  </RowMenu>
);

const Results: React.FC<{ query: string; index: SearchIndex }> = ({
  query,
  index: { indexed, total, state },
}) => {
  const results = useQuery(searchQuery(query));
  // whether the shown result is from before all mail was indexed
  const busy = state.kind !== "Idle";
  const [wasBusy, setWasBusy] = useState(busy);
  if (results.isFetching && wasBusy) setWasBusy(false);
  else if (!results.isFetching && busy && !wasBusy) setWasBusy(true);
  const selectEmail = useNavigationStore((state) => state.selectEmail);
  const selected = useNavigationStore((state) =>
    state.rightPanel?.view === "email" ? state.rightPanel : null,
  );

  if (results.isFetching)
    return <p className="px-2 text-sm text-shimmer">Searching…</p>;
  const nothing = results.data?.length === 0;
  const rebuilding =
    (results.error as AimeError | null)?.kind === "IndexRebuilding";
  // searching costs credits, so it is up to the user to do it again
  if ((nothing || rebuilding) && wasBusy && !busy)
    return (
      <div className="px-2 flex flex-col items-start gap-2">
        <p role="status" className="text-sm text-muted-foreground">
          Indexing has finished since this search.
        </p>
        <Button
          variant="outline"
          size="sm"
          onClick={() => void results.refetch()}
        >
          Search again
        </Button>
      </div>
    );
  if (results.error)
    return (
      <div className="px-2">
        <QueryError query={results} />
      </div>
    );
  if (nothing)
    return (
      <p className="px-2 text-sm text-muted-foreground">
        {busy && indexed < total
          ? `Nothing found yet, only ${indexed} of ${total} mails are indexed.`
          : "Nothing found in the mails that are indexed."}
      </p>
    );
  return (
    <ul className="flex-1 divide-y divide-accent [overflow-y:overlay]">
      {results.data?.map(({ account_id, message }) => (
        <Result
          key={`${account_id}:${message.provider_msg_id}`}
          accountId={account_id}
          message={message}
          active={
            selected?.accountId === account_id &&
            selected.message.provider_msg_id === message.provider_msg_id
          }
          onSelect={() => void selectEmail(account_id, message).catch(() => {})}
          onAsk={() => mentionMail(mentionOf(account_id, message))}
        />
      ))}
    </ul>
  );
};

/** Searches when submitted and not while typing, since each search costs credits */
export default function SearchPage({ query }: { query: string }) {
  const [text, setText] = useState(query);
  const openSearch = useNavigationStore((state) => state.openSearch);
  const openSettings = useNavigationStore((state) => state.openSettings);
  const loggedIn = useAuthStore((state) => state.status === "loggedIn");
  const index = useSearchIndex();
  const queryClient = useQueryClient();

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    const next = text.trim();
    if (next === "") return;
    // mail came and went since the last time, so no cached results
    void queryClient.resetQueries({ queryKey: qk.aimeSearch(next) });
    openSearch(next);
  };

  if (!loggedIn || !index.data?.enabled)
    return (
      <div className="min-w-0 flex-1 flex flex-col items-start gap-3 p-4">
        <p className="text-sm text-muted-foreground">
          Search by meaning is off. It needs an aime account and has to be
          turned on first.
        </p>
        <Button size="sm" onClick={() => openSettings("search")}>
          Set up search
        </Button>
      </div>
    );

  const { indexed, total, state } = index.data;
  return (
    <div className="min-w-0 flex-1 flex flex-col gap-2 min-h-0">
      <form className="flex gap-2 px-2 pt-2" onSubmit={onSubmit}>
        <Input
          autoFocus
          type="search"
          aria-label="Search mail"
          placeholder="What is the mail about?"
          maxLength={500}
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
        <Button type="submit">Search</Button>
      </form>
      {(indexed < total || state.kind === "Stopped") && (
        <div className="px-2">
          <SearchIndexStatus index={index.data} />
        </div>
      )}
      {query !== "" && <Results key={query} query={query} index={index.data} />}
    </div>
  );
}

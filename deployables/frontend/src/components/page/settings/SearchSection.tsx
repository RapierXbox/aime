import { commands } from "@/bindings";
import AimeErrorText from "@/components/AimeErrorText";
import SearchIndexStatus from "@/components/SearchIndexStatus";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { unwrap } from "@/lib/drafts";
import { useSearchIndex } from "@/lib/search";
import { useAimeAction } from "@/lib/useAimeAction";
import AimeGate from "./AimeGate";
import QueryError from "./QueryError";

const MailSearch: React.FC = () => {
  const index = useSearchIndex();
  const enabled = index.data?.enabled ?? false;
  const toggle = useAimeAction(() =>
    unwrap(commands.searchSetEnabled(!enabled)),
  );

  if (!index.data)
    return index.error ? (
      <QueryError query={index} />
    ) : (
      <Skeleton className="h-16 w-full" />
    );

  return (
    <>
      <p className="text-sm text-muted-foreground">
        Finds mail by what it is about. For this, aime sends the sender, the
        subject and the first 2,000 characters of every mail except spam, trash
        and drafts to the aime server, sends your search and the 30 closest
        mails again each time you search, and uses your credits for both.
      </p>
      {enabled ? (
        <SearchIndexStatus index={index.data} />
      ) : (
        <span className="text-xs text-muted-foreground">
          The search is off and nothing is sent.{" "}
          {(index.data.total - index.data.indexed).toLocaleString()} mails would
          be sent after turning it on.
        </span>
      )}
      <Button
        variant={enabled ? "outline" : "default"}
        className="self-start"
        disabled={toggle.disabled}
        onClick={toggle.run}
      >
        {enabled ? "Turn off" : "Turn on"}
      </Button>
      <AimeErrorText error={toggle.error} waitSecs={toggle.waitSecs} />
    </>
  );
};

const SearchSection: React.FC = () => (
  <section className="flex flex-col gap-2 w-full">
    <span className="text-2xl font-heading">Search</span>
    <AimeGate>
      <MailSearch />
    </AimeGate>
  </section>
);

export default SearchSection;

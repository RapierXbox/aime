import AimeErrorText from "@/components/AimeErrorText";
import { Button } from "@/components/ui/button";

/** For data of the aime server that did not load, with a way to try again */
export default function QueryError({
  query,
  onRetry = query.refetch,
}: {
  query: { error: unknown; isFetching: boolean; refetch: () => unknown };
  onRetry?: () => unknown;
}) {
  if (!query.error) return null;
  return (
    <div className="flex items-center gap-3">
      <AimeErrorText error={query.error} />
      <Button
        variant="outline"
        size="sm"
        disabled={query.isFetching}
        onClick={() => onRetry()}
      >
        Retry
      </Button>
    </div>
  );
}

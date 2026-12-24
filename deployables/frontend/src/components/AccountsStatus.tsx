import { Button } from "@/components/ui/button";
import { useNavigationStore } from "@/lib/NavigationStore";

// without accounts the sidebar would just be blank
export default function AccountsStatus({
  pending,
  failed,
  empty,
  onRetry,
}: {
  pending: boolean;
  failed: boolean;
  empty: boolean;
  onRetry: () => void;
}) {
  const openSettings = useNavigationStore((s) => s.openSettings);
  if (pending)
    return <p role="status" className="px-2 text-xs text-muted-foreground">Loading accounts…</p>;
  if (failed)
    return (
      <div role="alert" className="flex flex-col items-start gap-2 px-2 text-xs text-destructive">
        Could not load your mail accounts
        <Button variant="outline" size="xs" className="rounded-none text-foreground" onClick={onRetry}>
          Try again
        </Button>
      </div>
    );
  if (!empty) return null;
  return (
    <div className="flex flex-col items-start gap-2 px-2 text-xs text-muted-foreground">
      No mail account yet
      <Button size="sm" className="rounded-none" onClick={() => openSettings("account")}>
        Add account
      </Button>
    </div>
  );
}

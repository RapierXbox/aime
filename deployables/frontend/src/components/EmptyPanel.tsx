import AddGoogleAccount from "@/components/AddGoogleAccount";
import { Button } from "@/components/ui/button";
import { useNavigationStore } from "@/lib/NavigationStore";
import { useAccounts } from "@/lib/useAccounts";

/** Right panel with nothing selected, doubles as the first start screen */
export default function EmptyPanel() {
  const accounts = useAccounts();
  const openSettings = useNavigationStore((state) => state.openSettings);

  if (accounts.isPending) return null;

  if (accounts.isError && !accounts.data)
    return (
      <div role="alert" className="flex items-center gap-3 p-4 text-sm">
        <span className="text-destructive">
          Could not load your mail accounts.
        </span>
        <Button
          variant="outline"
          size="sm"
          disabled={accounts.isFetching}
          onClick={() => void accounts.refetch()}
        >
          Retry
        </Button>
      </div>
    );

  if (accounts.data.length > 0)
    return (
      <div className="p-4 text-sm text-muted-foreground">
        Select an email to view it
      </div>
    );

  return (
    <div className="flex h-full flex-col items-center justify-center gap-4 p-8 text-center">
      <h1 className="font-heading text-2xl">Welcome to AiMe</h1>
      <p className="max-w-sm text-sm text-muted-foreground">
        Add your Gmail account to get started. Your mail is stored on this
        device.
      </p>
      <AddGoogleAccount className="items-center" />
      <p className="max-w-sm text-xs text-muted-foreground">
        An aime account is optional and only needed for features that run on the
        aime server.
      </p>
      <Button variant="link" size="sm" onClick={() => openSettings("account")}>
        Log in to aime
      </Button>
    </div>
  );
}

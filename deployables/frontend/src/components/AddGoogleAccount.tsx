import { useMutation, useQueryClient } from "@tanstack/react-query";
import googleSigninDark from "@/assets/google_signin_dark.svg";
import googleSigninLight from "@/assets/google_signin_light.svg";
import { commands, type AppError, type ListEmailEntry } from "@/bindings";
import { unwrap } from "@/lib/drafts";
import { useNavigationStore } from "@/lib/NavigationStore";
import { qk } from "@/lib/queryKeys";
import { useSyncStore } from "@/lib/SyncStore";
import { cn } from "@/lib/utils";

function addAccountError(error: unknown): string {
  const e = error as AppError;
  if (e === "EmailAuthorizationRequired")
    return "Google did not give access to your mail. Try again and allow it.";
  if (e === "OAuth") return "The sign in could not be verified. Try again.";
  if (e === "KeyringSaveError")
    return "Could not save the login in the keyring of this system.";
  if (e === "EmailNetworkError")
    return "Cannot reach Google. Check your internet connection.";
  return "Could not add the account. See the log for details.";
}

/** The sign in with Google button, the sign in itself happens in the browser */
export default function AddGoogleAccount({
  className = "items-end",
}: {
  className?: string;
}) {
  const queryClient = useQueryClient();
  const add = useMutation({
    mutationFn: async () => {
      const known = queryClient.getQueryData<ListEmailEntry[]>(qk.accounts);
      await unwrap(commands.registerGmailAccount());
      const accounts = await unwrap(commands.emailListAccounts());
      queryClient.setQueryData(qk.accounts, accounts);

      // a new account has no mail yet, so fetch it without being asked
      // also one that was signed out, its mail stopped syncing then. one that still
      // is signed out cannot sync and would only report a failure
      const added = accounts.filter(
        (a) =>
          !a.signed_out && !known?.some((k) => k.id === a.id && !k.signed_out),
      );
      for (const account of added) useSyncStore.getState().sync(account.id);
      const navigation = useNavigationStore.getState();
      if (!navigation.inbox && added[0])
        navigation.openInbox(added[0].id, "INBOX");
    },
    // the browser may report offline and the default would then wait forever
    networkMode: "always",
  });

  return (
    <div className={cn("flex flex-col gap-1", className)}>
      {/* stays enabled: a closed browser tab never answers, clicking again starts over */}
      <button
        type="button"
        className="cursor-pointer"
        onClick={() => add.mutate()}
      >
        <img
          src={googleSigninLight}
          alt="Sign in with Google"
          className="block dark:hidden"
        />
        <img
          src={googleSigninDark}
          alt="Sign in with Google"
          className="hidden dark:block"
        />
      </button>
      {add.isPending && (
        <p role="status" className="text-xs text-muted-foreground">
          Finish signing in in your browser.
        </p>
      )}
      {add.error !== null && (
        <p role="alert" className="text-sm text-destructive">
          {addAccountError(add.error)}
        </p>
      )}
    </div>
  );
}

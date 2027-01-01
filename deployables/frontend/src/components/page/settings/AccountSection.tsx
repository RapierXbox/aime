import { Separator } from "@/components/ui/separator";

import React from "react";
import { Button } from "@/components/ui/button";
import type { ListEmailEntry } from "@/bindings";
import { Progress as ProgressBar } from "radix-ui";
import AddGoogleAccount from "@/components/AddGoogleAccount";
import { useAccounts } from "@/lib/useAccounts";
import { accountSyncState, useSyncStore } from "@/lib/SyncStore";
import AimeGate from "./AimeGate";
import AimeProfile from "./AimeProfile";

const syncBtnText = {
  idle: "Sync",
  syncing: "Syncing…",
  ok: "Synced",
  error: "Retry sync",
} as const;

// a singular entry with sync and refresh buttons
const EmailAccEntry: React.FC<{ acc: ListEmailEntry }> = ({ acc }) => {
  const { status, progress, statusMessage } = useSyncStore((s) =>
    accountSyncState(s, acc.id),
  );
  const sync = useSyncStore((s) => s.sync);

  return (
    <>
      <div className="flex flex-col gap-3 py-3">
        <div className="flex items-center gap-3">
          <div
            className="h-9 w-9 shrink-0 bg-muted text-muted-foreground
                 flex items-center justify-center text-sm font-medium"
          >
            {acc.name.substring(0, 2).toLocaleUpperCase()}
          </div>

          <span className="font-medium mr-auto">{acc.name}</span>

          {acc.signed_out ? (
            <AddGoogleAccount />
          ) : (
            <>
              <Button
                disabled={status === "syncing"}
                onClick={() => sync(acc.id)}
              >
                {syncBtnText[status]}
              </Button>
              <Button variant="destructive" onClick={() => sync(acc.id, true)}>
                Full Sync
              </Button>
            </>
          )}
        </div>
        {acc.signed_out && (
          <p role="alert" className="text-xs text-destructive">
            Signed out, the stored login could not be read. Your mail stays
            here. Sign in as {acc.name} to sync and send again.
          </p>
        )}

        {progress !== null && (
          <div className="flex flex-col gap-1.5">
            {statusMessage !== null && (
              <span
                role={status === "error" ? "alert" : "status"}
                className={
                  status === "error"
                    ? "text-xs text-destructive"
                    : "text-xs text-shimmer"
                }
              >
                {statusMessage}
              </span>
            )}
            <ProgressBar.Root
              value={progress * 100}
              className="w-full h-1.5 bg-muted overflow-hidden rounded-full"
            >
              <ProgressBar.Indicator
                className="h-full bg-primary transition-transform rounded-full"
                style={{ transform: `translateX(-${100 - progress * 100}%)` }}
              />
            </ProgressBar.Root>
          </div>
        )}
      </div>

      <Separator
        orientation="horizontal"
        className="-mx-2 data-horizontal:w-[calc(100%+1rem)]"
      />
    </>
  );
};

const AccountSettings: React.FC = () => {
  const email_accs = useAccounts();

  return (
    <section className="flex w-full flex-col gap-3">
      <h1 className="mb-3 font-heading text-2xl font-medium">Account</h1>
      <AimeGate>
        <AimeProfile />
      </AimeGate>
      <span className="text-xl font-heading">E-Mail Accounts</span>
      <div className="flex flex-col">
        <div className="flex items-center py-3">
          <span className="mr-auto">Add Account</span>
          <AddGoogleAccount />
        </div>

        <Separator
          orientation="horizontal"
          className="-mx-2 data-horizontal:w-[calc(100%+1rem)]"
        />
        {email_accs.data?.map((acc) => (
          <EmailAccEntry acc={acc} key={acc.id} />
        ))}
      </div>
    </section>
  );
};

export default AccountSettings;

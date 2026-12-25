import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { accountSyncState, useSyncStore } from "./SyncStore";

const EVERY_MS = 5000;

/** A first sync takes hours, so the list is loaded again while it runs. Returns whether one does */
export function useRefreshWhileSyncing(accountId: string) {
  const queryClient = useQueryClient();
  const syncing = useSyncStore(
    (s) => accountSyncState(s, accountId).status === "syncing",
  );

  useEffect(() => {
    if (!syncing) return;
    const timer = setInterval(() => {
      void queryClient.invalidateQueries(
        { queryKey: ["inbox", accountId] },
        // a slow reload must not be started over before it is done
        { cancelRefetch: false },
      );
    }, EVERY_MS);
    return () => clearInterval(timer);
  }, [syncing, accountId, queryClient]);

  return syncing;
}

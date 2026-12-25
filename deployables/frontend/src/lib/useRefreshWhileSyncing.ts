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
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    const reload = async () => {
      const started = Date.now();
      await queryClient.invalidateQueries(
        { queryKey: ["inbox", accountId] },
        // a reload that is already running is not started over
        { cancelRefetch: false },
      );
      // a reload fetches every page scrolled to, so a slow one gets a longer pause
      const pause = Math.max(EVERY_MS, 9 * (Date.now() - started));
      if (!stopped) timer = setTimeout(() => void reload(), pause);
    };
    timer = setTimeout(() => void reload(), EVERY_MS);
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [syncing, accountId, queryClient]);

  return syncing;
}

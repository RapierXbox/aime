// Runs in the main window. A sync started from the dev window goes through the app's own store,
// so it looks like every other sync, progress bar included.
import { emitTo, listen } from "@tauri-apps/api/event";
import { useSyncStore } from "@/lib/SyncStore";

const EVENT = "devtools:sync";

/** Called by the dev window. */
export const syncInApp = (accountId: string) =>
  emitTo("main", EVENT, accountId);

/** Called once by the app. Requests during a sync cause one more after it. */
export function followDevTools() {
  const waiting = new Set<string>();
  const start = () => {
    const { byAccount, sync } = useSyncStore.getState();
    for (const id of waiting) {
      if (byAccount[id]?.status === "syncing") continue;
      waiting.delete(id);
      sync(id);
    }
  };
  useSyncStore.subscribe(start);
  void listen<string>(EVENT, ({ payload }) => {
    waiting.add(payload);
    start();
  });
}

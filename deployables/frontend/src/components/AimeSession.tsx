import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { events, type BackupStatus } from "@/bindings";
import LogOutDialog from "@/components/LogOutDialog";
import { useAuthStore } from "@/lib/AuthStore";
import { askAfterLogOut } from "@/lib/logOut";
import { qk } from "@/lib/queryKeys";

/** Follows the aime login, the search index and the backup, drops what was cached for the login after a logout */
export default function AimeSession() {
  const queryClient = useQueryClient();
  const status = useAuthStore((state) => state.status);
  const connect = useAuthStore((state) => state.connect);

  useEffect(() => connect(), [connect]);

  useEffect(() => {
    const unlisten = events.searchIndex.listen((ev) =>
      queryClient.setQueryData(qk.searchIndex, ev.payload),
    );
    return () => void unlisten.then((f) => f());
  }, [queryClient]);

  useEffect(() => {
    const unlisten = events.backupActivity.listen(({ payload: activity }) => {
      queryClient.setQueryData<BackupStatus>(
        qk.backup,
        (status) => status && { ...status, activity },
      );
      if (activity.kind === "Running") return;
      void queryClient.invalidateQueries({ queryKey: qk.backup });
      // also after an error, the server may have stored the backup before the connection was lost
      void queryClient.invalidateQueries({ queryKey: qk.aimeBackups });
    });
    return () => void unlisten.then((f) => f());
  }, [queryClient]);

  useEffect(() => {
    if (status === "loggedOut")
      queryClient.removeQueries({ queryKey: qk.aime });
    // the key belongs to the account
    void queryClient.invalidateQueries({ queryKey: qk.backup });
  }, [status, queryClient]);

  useEffect(() => {
    const unlisten = events.aimeAuth.listen(({ payload: auth }) => {
      if (auth.status === "LoggedOut" && auth.device_removed)
        void askAfterLogOut("removed");
    });
    return () => void unlisten.then((f) => f());
  }, []);

  return <LogOutDialog />;
}

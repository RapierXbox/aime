import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { events } from "@/bindings";
import { useAuthStore } from "@/lib/AuthStore";
import { qk } from "@/lib/queryKeys";

/** Follows the aime login and the search index, drops what was cached for the login after a logout */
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
    if (status === "loggedOut")
      queryClient.removeQueries({ queryKey: qk.aime });
  }, [status, queryClient]);

  return null;
}

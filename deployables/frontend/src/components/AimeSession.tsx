import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useAuthStore } from "@/lib/AuthStore";
import { qk } from "@/lib/queryKeys";

/** Restores the aime login on start and drops what was cached for it after a logout */
export default function AimeSession() {
  const queryClient = useQueryClient();
  const status = useAuthStore((state) => state.status);
  const connect = useAuthStore((state) => state.connect);

  useEffect(() => connect(), [connect]);

  useEffect(() => {
    if (status === "loggedOut")
      queryClient.removeQueries({ queryKey: qk.aime });
  }, [status, queryClient]);

  return null;
}

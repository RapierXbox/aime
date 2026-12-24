import { useQuery } from "@tanstack/react-query";
import { commands } from "@/bindings";
import { unwrap } from "./drafts";
import { qk } from "./queryKeys";

/** the mail accounts on this device */
export const useAccounts = () =>
  useQuery({
    queryKey: qk.accounts,
    queryFn: () => unwrap(commands.emailListAccounts()),
  });

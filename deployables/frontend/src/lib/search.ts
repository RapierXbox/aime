import { queryOptions, useQuery } from "@tanstack/react-query";
import { commands } from "@/bindings";
import { unwrap } from "./drafts";
import { qk } from "./queryKeys";

/** Kept up to date by the events that AimeSession listens to */
export const useSearchIndex = () =>
  useQuery({
    queryKey: qk.searchIndex,
    queryFn: () => unwrap(commands.searchIndex()),
    networkMode: "always",
  });

/** Each call costs credits, so nothing repeats it without the user asking */
export const searchQuery = (query: string) =>
  queryOptions({
    queryKey: qk.aimeSearch(query),
    queryFn: () => unwrap(commands.searchMail(query)),
    enabled: query !== "",
    staleTime: Infinity,
    // or a page that was hidden for long would search again by itself
    gcTime: Infinity,
    retry: false,
    // a failed search counts as stale, so these have to be off too
    retryOnMount: false,
    refetchOnMount: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
    networkMode: "always",
  });

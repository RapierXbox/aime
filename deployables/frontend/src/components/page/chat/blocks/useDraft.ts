import { useQuery } from "@tanstack/react-query";
import { commands } from "@/bindings";
import { unwrap } from "@/lib/drafts";
import { useDraftStore } from "@/lib/DraftStore";
import { qk } from "@/lib/queryKeys";

/** A draft as it is right now, with what the user is typing */
export function useDraft(accountId: string, draftId: string) {
  const { data, error } = useQuery({
    queryKey: qk.draft(accountId, draftId),
    queryFn: () => unwrap(commands.getDraft(draftId)),
    // a deleted draft does not come back
    retry: false,
  });
  const buffer = useDraftStore((it) => it.buffers[draftId]);
  // nobody keeps the buffer of a closed editor up to date
  const live =
    buffer && (buffer.dirty || buffer.draft.revision >= (data?.revision ?? 0));
  const draft = live ? buffer.draft : data;
  return {
    draft,
    fields: live ? buffer.fields : data?.fields,
    gone: draft?.status === "Deleted" || error === ("DraftNotFound" as unknown),
    error: draft ? null : error,
  };
}

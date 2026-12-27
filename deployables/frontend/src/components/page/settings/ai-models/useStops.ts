import { startTransition, useOptimistic } from "react";
import { useMutation } from "@tanstack/react-query";
import type { AiSettings } from "@/bindings";
import { useSaveAiSettings } from "@/lib/models";

/** The stops with every change at once, also while it is still being saved */
export function useStops(saved: AiSettings) {
  const save = useMutation({
    mutationFn: useSaveAiSettings(),
    networkMode: "always",
    // one after the other, so that the last change is the one that stays
    scope: { id: "aiSettings" },
  });
  const [settings, show] = useOptimistic(saved);

  const change = (next: AiSettings) =>
    startTransition(async () => {
      show(next);
      // a failure is in `error`, and what was saved before is shown again
      await save.mutateAsync(next).catch(() => {});
    });

  return { settings, change, error: save.error };
}

import { Check, ChevronRight } from "lucide-react";
import type { Direction } from "@/bindings";
import { sendMessage, useCurrentStop } from "@/lib/composer";
import { cn } from "@/lib/utils";
import { useAnswerView } from "./context";
import { useAction } from "./useAction";

const pickOf = ({ title, detail }: Direction) =>
  title + (detail ? `: ${detail}` : "");

export default function Directions({
  directions,
}: {
  directions: Direction[];
}) {
  const { open, picked } = useAnswerView();
  const stop = useCurrentStop();
  const { busy, error, run } = useAction();
  return (
    <div>
      <ul className="divide-y divide-border border border-border text-xs">
        {directions.map((it, i) => {
          const text = pickOf(it);
          const Icon = picked.includes(text) ? Check : ChevronRight;
          const row = (
            <>
              <span className="min-w-0 flex-1">
                <span className="block text-sm font-semibold">{it.title}</span>
                <span className="block text-muted-foreground">{it.detail}</span>
              </span>
              {(open || picked.includes(text)) && (
                <Icon aria-hidden className="size-4 shrink-0 text-ai" />
              )}
            </>
          );
          const layout = "flex w-full items-center gap-2.5 px-3 py-2.5";
          return (
            <li key={i}>
              {open ? (
                <button
                  type="button"
                  disabled={busy || !stop}
                  className={cn(
                    layout,
                    "cursor-pointer text-left hover:bg-ai-soft focus-visible:outline-2 focus-visible:outline-ai-dot disabled:cursor-default disabled:opacity-60",
                  )}
                  onClick={() =>
                    stop &&
                    void run(() =>
                      sendMessage([{ type: "Picked", text }], stop),
                    )
                  }
                >
                  {row}
                </button>
              ) : (
                <div
                  className={cn(layout, !picked.includes(text) && "opacity-75")}
                >
                  {row}
                  {picked.includes(text) && (
                    <span className="sr-only">Picked</span>
                  )}
                </div>
              )}
            </li>
          );
        })}
      </ul>
      {open && !stop && (
        <p className="mt-1.5 text-xs text-muted-foreground">
          Pick a model below to go on.
        </p>
      )}
      {error && (
        <p role="alert" className="mt-1.5 text-xs text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

import { useState, type ComponentProps, type ReactNode } from "react";
import { useQueries } from "@tanstack/react-query";
import { Check, Search } from "lucide-react";
import type { Model, ModelStop, Provider } from "@/bindings";
import { Button } from "@/components/ui/button";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group";
import { Spinner } from "@/components/ui/spinner";
import { aiErrorMessage, modelsQuery, routeOf } from "@/lib/models";
import { cn } from "@/lib/utils";

/** More than fit without scrolling a lot */
const MANY = 10;

export function MenuRow({
  chosen,
  children,
  ...props
}: ComponentProps<"button"> & { chosen: boolean }) {
  return (
    <button
      type="button"
      aria-pressed={chosen}
      className="flex w-full cursor-pointer items-center gap-2.5 px-3.5 py-2 text-left text-sm outline-none hover:bg-muted focus-visible:bg-muted"
      {...props}
    >
      {children}
      {chosen && <Check aria-hidden className="ml-auto size-4 shrink-0" />}
    </button>
  );
}

const matches = (provider: Provider, { name, id }: Model, wanted: string) => {
  const text = `${routeOf(provider).place} ${name} ${id}`.toLowerCase();
  return wanted.split(/\s+/).every((word) => text.includes(word));
};

/** The models of all providers, each with where the mail goes */
export default function ModelMenu({
  providers,
  stops,
  current,
  className,
  children,
  onPick,
}: {
  providers: Provider[];
  /** a model has the color of its stop */
  stops: ModelStop[];
  current: { provider: string; model: string } | null;
  /** of the list, for its height */
  className?: string;
  /** what comes before the models */
  children?: ReactNode;
  onPick: (provider: Provider, model: Model) => void;
}) {
  const [query, setQuery] = useState("");
  const wanted = query.trim().toLowerCase();
  const results = useQueries({
    queries: providers.map((it) => modelsQuery(it.id)),
  });
  const groups = providers.map((provider, i) => {
    // without tools a model cannot look at any mail
    const usable = (results[i].data ?? []).filter((it) => it.tools);
    const models = usable.filter((it) => matches(provider, it, wanted));
    return { ...results[i], provider, usable, models };
  });

  return (
    <div className="flex h-full flex-col">
      {groups.flatMap((it) => it.usable).length > MANY && (
        <InputGroup className="shrink-0 rounded-none border-0 border-b border-border">
          <InputGroupInput
            type="search"
            aria-label="Search models and providers"
            placeholder="Search models and providers"
            autoComplete="off"
            spellCheck={false}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <InputGroupAddon>
            <Search />
          </InputGroupAddon>
        </InputGroup>
      )}
      <div className={cn("overflow-y-auto pb-1", className)}>
        {!wanted && children}
        {groups.map(({ provider, usable, models, ...result }) => {
          const { place, note } = routeOf(provider);
          if (wanted && models.length === 0) return null;
          return (
            <div key={provider.id} role="group" aria-label={place}>
              <p className="sticky top-0 z-10 flex flex-wrap justify-between gap-x-3 bg-popover px-3.5 pt-2 pb-1 text-xs text-muted-foreground">
                <span className="font-semibold">{place}</span>
                <span>{note}</span>
              </p>
              {result.isPending && (
                <p
                  role="status"
                  className="flex items-center gap-2 px-3.5 py-2 text-xs text-muted-foreground"
                >
                  <Spinner
                    aria-hidden
                    role={undefined}
                    className="size-3.5 motion-reduce:animate-none"
                  />
                  Loading models…
                </p>
              )}
              {result.error && (
                <div
                  role="alert"
                  className="flex items-start gap-2 px-3.5 py-1.5 text-xs text-destructive"
                >
                  {aiErrorMessage(result.error)}
                  <Button
                    variant="outline"
                    size="xs"
                    className="ml-auto rounded-none text-foreground"
                    disabled={result.isFetching}
                    onClick={() => void result.refetch()}
                  >
                    Try again
                  </Button>
                </div>
              )}
              {result.data && usable.length === 0 && (
                <p className="px-3.5 py-1.5 text-xs text-muted-foreground">
                  No model here can work with mail.
                </p>
              )}
              {models.map((model) => {
                const isOne = (it: { provider: string; model: string }) =>
                  it.provider === provider.id && it.model === model.id;
                const chosen = current !== null && isOne(current);
                return (
                  <MenuRow
                    key={model.id}
                    chosen={chosen}
                    title={model.id}
                    onClick={() => onPick(provider, model)}
                  >
                    <span
                      aria-hidden
                      className="size-2.5 shrink-0 rounded-full bg-ai-dot"
                      style={{ background: stops.find(isOne)?.color }}
                    />
                    <span className={cn("truncate", chosen && "font-semibold")}>
                      {model.name}
                    </span>
                  </MenuRow>
                );
              })}
            </div>
          );
        })}
        {wanted && groups.every((it) => it.models.length === 0) && (
          <p
            role="status"
            className="px-3.5 py-5 text-sm text-muted-foreground"
          >
            No model or provider matches “{query.trim()}”.
          </p>
        )}
      </div>
    </div>
  );
}

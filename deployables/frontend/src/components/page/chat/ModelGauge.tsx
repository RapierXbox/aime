import { useEffect, useRef, useState, type PointerEvent } from "react";
import { flushSync } from "react-dom";
import { useQuery } from "@tanstack/react-query";
import { ChevronRight, RotateCcw, SlidersHorizontal } from "lucide-react";
import type { ModelStop } from "@/bindings";
import ModelMenu, { MenuRow } from "@/components/ModelMenu";
import PillSlider from "@/components/PillSlider";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { pickModel, useCurrentStop } from "@/lib/composer";
import {
  aiErrorMessage,
  EFFORT_NAMES,
  modelsQuery,
  nameWithEffort,
  routeOf,
  shortName,
  useAiSettings,
  useProviders,
} from "@/lib/models";
import { useNavigationStore } from "@/lib/NavigationStore";
import { cn } from "@/lib/utils";
import { Dial } from "./composer/Dial";
import { positionOf, sameStop, stopOf } from "./composer/stops";

/** What the dial and the slider show for the model that is used next */
function useGauge() {
  const current = useCurrentStop();
  const settings = useAiSettings().data;
  const providers = useProviders().data ?? [];
  const provider = providers.find((it) => it.id === current?.provider);
  const stops = settings?.stops ?? [];
  const isSingle =
    current !== null &&
    settings !== undefined &&
    !stops.some((it) => sameStop(it, current));
  const models = useQuery({
    ...modelsQuery(provider?.id ?? ""),
    enabled: isSingle && provider !== undefined,
  });
  if (!current) return null;

  const model = models.data?.find((it) => it.id === current.model);
  const stop = isSingle
    ? { ...current, name: model?.name ?? current.name }
    : current;
  const options = isSingle
    ? (model?.efforts ?? []).map((effort): ModelStop => ({ ...stop, effort }))
    : stops;
  return {
    stop,
    isSingle,
    options,
    index: options.findIndex((it) => sameStop(it, stop)),
    stops,
    start: stops[settings?.start ?? 0] as ModelStop | undefined,
    providers,
    provider,
  };
}

type Gauge = NonNullable<ReturnType<typeof useGauge>>;

/** On which model the next message runs. Shows nothing until there is one. */
export default function ModelGauge() {
  const gauge = useGauge();
  const [open, setOpen] = useState<"no" | "hover" | "pinned">("no");
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  if (!gauge) return null;

  const { stop, options, index } = gauge;
  // the way from the button to the card leaves both for a moment
  const hover = {
    onPointerEnter: (e: PointerEvent) => {
      if (e.pointerType !== "mouse") return;
      clearTimeout(timer.current);
      timer.current = setTimeout(
        () => setOpen((it) => (it === "no" ? "hover" : it)),
        200,
      );
    },
    onPointerLeave: () => {
      clearTimeout(timer.current);
      timer.current = setTimeout(
        () => setOpen((it) => (it === "hover" ? "no" : it)),
        250,
      );
    },
  };
  const pin = (to: "no" | "pinned") => {
    clearTimeout(timer.current);
    setOpen(to);
  };

  return (
    <Popover open={open !== "no"} onOpenChange={(it) => !it && pin("no")}>
      <PopoverTrigger
        {...hover}
        aria-label={`Model: ${nameWithEffort(stop)}`}
        className="flex h-8 min-w-0 items-center gap-1.5 px-1.5 text-sm outline-none hover:bg-muted focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset aria-expanded:bg-muted"
        onClick={(e) => {
          // the popover would close on a click after hovering opened it
          e.preventDefault();
          pin(open === "pinned" ? "no" : "pinned");
        }}
      >
        <Dial position={positionOf(index, options.length)} color={stop.color} />
        <span className="truncate font-medium">{stop.name}</span>
      </PopoverTrigger>
      <PopoverContent
        {...hover}
        side="top"
        align="start"
        collisionPadding={8}
        aria-label="Model"
        className="w-87 max-w-[calc(100vw-1rem)] gap-0 p-0 motion-reduce:animate-none! data-closed:animate-none!"
        onPointerDown={() => pin("pinned")}
        // hovering never takes the keyboard out of the message box
        onOpenAutoFocus={(e) => open === "hover" && e.preventDefault()}
        onCloseAutoFocus={(e) =>
          document.activeElement !== document.body && e.preventDefault()
        }
      >
        <Card {...gauge} onClose={() => pin("no")} />
      </PopoverContent>
    </Popover>
  );
}

function Card({ onClose, ...gauge }: Gauge & { onClose: () => void }) {
  const { stop, isSingle, options, index, stops, start, providers, provider } =
    gauge;
  const [listed, setListed] = useState(false);
  const openSettings = useNavigationStore((it) => it.openSettings);
  const pick = (to: ModelStop | undefined) => {
    if (to) pickModel(to);
    setListed(false);
  };
  const effort = stop.effort && EFFORT_NAMES[stop.effort];

  return (
    <>
      <div className="grid grid-cols-[1.875rem_minmax(0,1fr)_1.875rem] items-center px-3 pt-3.5 pb-3">
        <span />
        <button
          type="button"
          aria-expanded={listed}
          aria-label={nameWithEffort(stop)}
          className="flex min-w-0 cursor-pointer flex-col items-center outline-none focus-visible:ring-1 focus-visible:ring-ring"
          onClick={() => setListed(!listed)}
        >
          <span
            aria-live="polite"
            className="max-w-full truncate text-[23px] leading-tight font-medium"
            style={{ color: stop.color }}
          >
            {stop.name}
          </span>
          <span className="flex h-7 items-center gap-0.5 text-sm">
            {effort}
            <ChevronRight
              aria-hidden
              className={cn(
                "size-4 shrink-0 text-muted-foreground transition-transform motion-reduce:transition-none",
                listed && "rotate-90",
              )}
            />
          </span>
        </button>
        {start && !sameStop(start, stop) && (
          <Button
            variant="ghost"
            size="icon-sm"
            className="rounded-none text-muted-foreground"
            aria-label="Back to the default"
            title="Back to the default"
            onClick={() => pick(start)}
          >
            <RotateCcw />
          </Button>
        )}
      </div>
      <div
        className={cn(
          "grid transition-[grid-template-rows] duration-200 ease-out motion-reduce:transition-none",
          listed ? "grid-rows-[1fr]" : "grid-rows-[0fr]",
        )}
      >
        <div className="col-start-1 row-start-1 min-h-0 overflow-hidden">
          <div className="h-[clamp(6rem,var(--radix-popover-content-available-height)-10rem,20rem)]">
            {listed && (
              <div className="h-full border-t border-border motion-safe:animate-in motion-safe:fade-in">
                <ModelMenu
                  providers={providers}
                  stops={stops}
                  current={isSingle ? stop : null}
                  onPick={(provider, model) => pick(stopOf(provider, model))}
                >
                  {stops.length > 0 && (
                    <MenuRow
                      chosen={!isSingle}
                      onClick={() => pick(isSingle ? start : stop)}
                    >
                      <span>Your stops from settings</span>
                    </MenuRow>
                  )}
                </ModelMenu>
              </div>
            )}
          </div>
        </div>
        {options.length > 1 && (
          <div
            inert={listed}
            className={cn(
              "col-start-1 row-start-1 self-start px-4 pb-4",
              listed && "invisible",
            )}
          >
            <PillSlider
              label={isSingle ? "Effort" : "Stop"}
              stops={options.map((it) => ({
                short:
                  isSingle && it.effort
                    ? EFFORT_NAMES[it.effort]
                    : shortName(it.name),
                label: nameWithEffort(it),
                color: isSingle ? undefined : it.color,
              }))}
              index={index}
              color={stop.color}
              onChange={(to) => pickModel(options[to])}
            />
          </div>
        )}
      </div>
      <div className="flex items-center gap-2.5 border-t border-border py-1 pr-1.5 pl-4 text-xs text-muted-foreground">
        <p className="min-w-0 flex-1">
          {provider
            ? routeOf(provider).note
            : aiErrorMessage({ kind: "NoProvider" })}
        </p>
        <Button
          variant="ghost"
          size="sm"
          className="rounded-none"
          onClick={() => {
            // everything behind the settings is frozen, so the card has to be gone before
            flushSync(onClose);
            openSettings("models");
          }}
        >
          <SlidersHorizontal />
          Settings
        </Button>
      </div>
    </>
  );
}

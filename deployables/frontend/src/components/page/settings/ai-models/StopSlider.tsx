import { useState } from "react";
import { Minus, Plus } from "lucide-react";
import type { AiSettings, Provider } from "@/bindings";
import ModelMenu from "@/components/ModelMenu";
import PillSlider from "@/components/PillSlider";
import { Button } from "@/components/ui/button";
import {
  EFFORT_NAMES,
  nameWithEffort,
  shortName,
  startEffort,
} from "@/lib/models";
import StopEditor from "./StopEditor";
import { addStop, changeStop, MAX_STOPS, removeStop } from "./stops";

/** The slider for new chats. The stop that is selected can be changed below it. */
export default function StopSlider({
  settings,
  providers,
  onChange,
}: {
  settings: AiSettings;
  providers: Provider[];
  onChange: (settings: AiSettings) => void;
}) {
  const { stops, start } = settings;
  const [selected, setSelected] = useState(start);
  const at = Math.min(selected, stops.length - 1);
  const stop = stops[at];
  const step = "size-7 rounded-none";

  return (
    <div className="mx-auto flex w-full max-w-110 flex-col">
      <p
        aria-live="polite"
        className="truncate text-center text-[23px] leading-tight font-medium"
        style={{ color: stop.color }}
      >
        {stop.name}
      </p>
      <p className="h-6.5 pt-0.5 text-center text-sm first-letter:uppercase">
        {stop.effort && EFFORT_NAMES[stop.effort]}
      </p>
      <div className="mt-2">
        <PillSlider
          label="Stop"
          stops={stops.map((it, i) => ({
            short: shortName(it.name),
            label: nameWithEffort(it) + (i === start ? ", start" : ""),
            color: it.color,
          }))}
          index={at}
          color={stop.color}
          start={start}
          onChange={setSelected}
        />
      </div>
      <div
        role="group"
        aria-label="Number of stops"
        className="mx-auto mt-3.5 flex items-center border border-border"
      >
        <Button
          variant="ghost"
          size="icon-sm"
          className={step}
          aria-label="Remove this stop"
          title="Remove this stop"
          disabled={stops.length === 1}
          onClick={() => {
            setSelected(Math.max(0, at - (at === stops.length - 1 ? 1 : 0)));
            onChange(removeStop(settings, at));
          }}
        >
          <Minus />
        </Button>
        <span aria-live="polite" className="min-w-14.5 text-center text-sm">
          {stops.length === 1 ? "1 stop" : `${stops.length} stops`}
        </span>
        <Button
          variant="ghost"
          size="icon-sm"
          className={step}
          aria-label="Add a stop"
          title="Add a stop"
          disabled={stops.length >= MAX_STOPS}
          onClick={() => {
            setSelected(at + 1);
            onChange(addStop(settings, at));
          }}
        >
          <Plus />
        </Button>
      </div>
      <div className="mt-3.5 border border-border">
        <ModelMenu
          providers={providers}
          stops={stops}
          current={stop}
          className="max-h-55"
          onPick={(provider, model) =>
            onChange(
              changeStop(settings, at, {
                provider: provider.id,
                model: model.id,
                name: model.name,
                effort:
                  stop.effort && model.efforts.includes(stop.effort)
                    ? stop.effort
                    : startEffort(model),
              }),
            )
          }
        />
      </div>
      <StopEditor
        stop={stop}
        isStart={at === start}
        providers={providers}
        onChange={(it) => onChange(changeStop(settings, at, it))}
        onStart={() => onChange({ stops, start: at })}
      />
    </div>
  );
}

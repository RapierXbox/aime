import { cn } from "@/lib/utils";

type PillStop = {
  /** below the dot, so it has to be short */
  short: string;
  /** what a screen reader says */
  label: string;
  /** nothing if the stops do not differ in color */
  color?: string;
};

/** The slider of the model gauge, filled up to the chosen stop in its color */
export default function PillSlider({
  label,
  stops,
  index,
  color,
  start,
  onChange,
}: {
  label: string;
  stops: PillStop[];
  /** -1 if none of them is chosen */
  index: number;
  color: string;
  /** a stop that always has a ring */
  start?: number;
  onChange: (index: number) => void;
}) {
  const last = stops.length - 1;
  const at = (i: number) => (last === 0 ? 1 : i / last);
  // the first and the last dot sit in the round ends
  const x = (i: number) => `calc(20px + ${at(i)} * (100% - 40px))`;
  const moving = "transition-all duration-200 motion-reduce:transition-none";

  return (
    <div>
      <div className="rounded-full border border-border bg-muted p-[5px] has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-ai-dot">
        <div className="relative h-10">
          {index >= 0 && (
            <>
              <div
                className={cn("absolute inset-y-0 left-0 rounded-full", moving)}
                style={{
                  width: `calc(40px + ${at(index)} * (100% - 40px))`,
                  backgroundColor: color,
                }}
              />
              <div
                className={cn(
                  "absolute top-1 -ml-4 size-8 rounded-full bg-white",
                  moving,
                )}
                style={{ left: x(index) }}
              />
            </>
          )}
          {stops.map((stop, i) => {
            const passed = i < index;
            const own = i === index ? color : stop.color;
            return (
              <span
                key={i}
                aria-hidden
                className={cn(
                  "absolute top-[15px] -ml-[5px] size-2.5 rounded-full",
                  i !== start && (passed ? "opacity-55" : !own && "opacity-50"),
                )}
                style={{
                  left: x(i),
                  background: passed
                    ? "#fff"
                    : (own ?? "var(--muted-foreground)"),
                  outline:
                    i === start
                      ? `2px solid ${passed ? "#fff" : (own ?? "var(--foreground)")}`
                      : undefined,
                  outlineOffset: 4,
                }}
              />
            );
          })}
          <input
            type="range"
            min={0}
            max={last}
            value={Math.max(index, 0)}
            aria-label={label}
            aria-valuetext={stops[index]?.label ?? "Chosen by the provider"}
            className="absolute inset-0 m-0 size-full cursor-pointer opacity-0"
            onChange={(e) => onChange(Number(e.target.value))}
            // the first one is no change for the browser if nothing was chosen
            onClick={(e) =>
              index < 0 && onChange(Number(e.currentTarget.value))
            }
          />
        </div>
      </div>
      <div aria-hidden className="relative mx-1.5 mt-1.5 h-[18px] text-xs">
        {stops.map(({ short }, i) => (
          <span
            key={i}
            className={cn(
              "absolute max-w-18 -translate-x-1/2 truncate first-letter:uppercase",
              i === index ? "font-semibold" : "text-muted-foreground",
            )}
            style={{ left: x(i) }}
          >
            {short}
          </span>
        ))}
      </div>
    </div>
  );
}

import type { AiSettings, ModelStop } from "@/bindings";

/** The backend cuts off everything after it */
export const MAX_STOPS = 6;

/** Puts a copy of a stop next to it */
export const addStop = (
  { stops, start }: AiSettings,
  at: number,
): AiSettings => ({
  stops: [...stops.slice(0, at + 1), ...stops.slice(at)],
  start: at < start ? start + 1 : start,
});

/** New chats start with a neighbor if their stop is the one that goes */
export const removeStop = (
  { stops, start }: AiSettings,
  at: number,
): AiSettings => ({
  stops: stops.filter((_, i) => i !== at),
  start: Math.max(
    0,
    at < start ? start - 1 : Math.min(start, stops.length - 2),
  ),
});

export const changeStop = (
  { stops, start }: AiSettings,
  at: number,
  change: Partial<ModelStop>,
): AiSettings => ({
  stops: stops.map((stop, i) => (i === at ? { ...stop, ...change } : stop)),
  start,
});

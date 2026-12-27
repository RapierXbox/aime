import type { Model, ModelStop, Provider } from "@/bindings";
import { startEffort } from "@/lib/models";

export const sameStop = (a: ModelStop, b: ModelStop) =>
  a.provider === b.provider &&
  a.model === b.model &&
  a.effort === b.effort &&
  a.name === b.name &&
  a.color === b.color;

/** 0 to 1 on the dial. In the middle if nothing on the slider is chosen. */
export const positionOf = (index: number, count: number) =>
  count <= 1 ? 1 : index < 0 ? 0.5 : index / (count - 1);

/** A model from the list. Its color is none of the slider, so it is never taken for a stop there. */
export const stopOf = (provider: Provider, model: Model): ModelStop => ({
  provider: provider.id,
  model: model.id,
  name: model.name,
  effort: startEffort(model),
  color: "var(--ai-dot)",
});

import { queryOptions, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  commands,
  type AiError,
  type AiSettings,
  type Effort,
  type Model,
  type ModelChoice,
  type ModelStop,
  type Provider,
  type ProviderKind,
} from "@/bindings";
import { unwrap } from "./drafts";
import { qk } from "./queryKeys";

export const EFFORT_NAMES: Record<Effort, string> = {
  Off: "off",
  Low: "low",
  Medium: "medium",
  High: "high",
  XHigh: "very high",
  Max: "max",
};

export const PROVIDER_NAMES: Record<ProviderKind, string> = {
  Anthropic: "Anthropic",
  OpenAi: "OpenAI",
  Google: "Google",
  ChatGpt: "ChatGPT",
  Aime: "aime credits",
  Ollama: "Ollama",
  LiteRt: "LiteRT",
  Custom: "Custom",
};

/** For the stops that are set up at first, readable on light and dark */
export const STOP_COLORS = ["#3b78d8", "#b87410", "#d2463c"] as const;

/** Fits below a dot of the slider: "Sonnet 5.6" is Sonnet and "GPT-6.2 Sol" is Sol */
export const shortName = (name: string) =>
  name
    .split(/[\s:/_-]+/)
    .find((it) => /^[a-z]{2,}$/i.test(it) && !/^(gpt|claude)$/i.test(it)) ??
  name;

/** What a model starts with */
export const startEffort = ({ efforts }: Model): Effort | null =>
  efforts.includes("Medium")
    ? "Medium"
    : (efforts[Math.floor(efforts.length / 2)] ?? null);

export const nameWithEffort = ({ name, effort }: ModelStop) =>
  effort ? `${name}, ${EFFORT_NAMES[effort]}` : name;

/** Where the mail of a chat goes, said before anything is sent */
export function routeOf(provider: Provider): { place: string; note: string } {
  if (provider.local)
    return {
      place: `On this device (${provider.name})`,
      note: "Your mail stays on this device.",
    };
  switch (provider.kind) {
    case "ChatGpt":
      return {
        place: "ChatGPT",
        note: "The mail it reads goes to OpenAI and counts towards your ChatGPT plan.",
      };
    case "Aime":
      return {
        place: "aime credits",
        note: "The mail it reads goes through the aime server to the model.",
      };
    case "Custom":
    case "Ollama":
      return {
        place: provider.name,
        note: `The mail it reads goes to ${hostOf(provider.base_url) ?? "your server"}.`,
      };
    default:
      return {
        place: PROVIDER_NAMES[provider.kind],
        note: `The mail it reads goes to ${PROVIDER_NAMES[provider.kind]} with your key.`,
      };
  }
}

function hostOf(url: string | null) {
  try {
    return new URL(url ?? "").host;
  } catch {
    return null;
  }
}

/** Good defaults for the slider, by the models a provider offers right now */
const SUGGESTED: Partial<Record<ProviderKind, string[]>> = {
  Anthropic: ["claude-haiku-5-5", "claude-sonnet-5-6", "claude-opus-5-6"],
  OpenAi: ["gpt-6-luna", "gpt-6.1-terra", "gpt-6.2-sol"],
  Google: ["gemini-3.8-flash", "gemini-4-neon"],
};

/** Fills an empty slider once there is somewhere to run a model */
export async function suggestStops(provider: Provider): Promise<ModelStop[]> {
  const models = (await unwrap(commands.aiModels(provider.id))).filter(
    (it) => it.tools,
  );
  const suggested = (SUGGESTED[provider.kind] ?? []).flatMap(
    (id) => models.find((it) => it.id === id) ?? [],
  );
  const picked = suggested.length > 0 ? suggested : models.slice(0, 2);
  // a bigger model is asked for something harder
  const efforts: Effort[] = ["Medium", "High", "XHigh"];
  return picked.map((it, i) => ({
    provider: provider.id,
    model: it.id,
    name: it.name,
    effort: it.efforts.includes(efforts[i]) ? efforts[i] : startEffort(it),
    color: STOP_COLORS[i],
  }));
}

export const choiceOf = (stop: ModelStop): ModelChoice => ({
  provider: stop.provider,
  model: stop.model,
  effort: stop.effort,
});

const providersQuery = queryOptions({
  queryKey: qk.aiProviders,
  queryFn: () => unwrap(commands.aiProviders()),
  networkMode: "always",
});
export const aiSettingsQuery = queryOptions({
  queryKey: qk.aiSettings,
  queryFn: () => unwrap(commands.aiSettings()),
  networkMode: "always",
});
export const modelsQuery = (provider: string) =>
  queryOptions({
    queryKey: qk.aiModels(provider),
    queryFn: () => unwrap(commands.aiModels(provider)),
    // new models come out and local ones are installed while the app runs
    staleTime: 5 * 60_000,
    retry: false,
    // local ones work offline
    networkMode: "always",
  });

export const useProviders = () => useQuery(providersQuery);
export const useAiSettings = () => useQuery(aiSettingsQuery);

/** Shows the change at once, takes it back if it could not be saved */
export function useSaveAiSettings() {
  const client = useQueryClient();
  return async (settings: AiSettings) => {
    const before = client.getQueryData(aiSettingsQuery.queryKey);
    client.setQueryData(aiSettingsQuery.queryKey, settings);
    try {
      await unwrap(commands.aiSaveSettings(settings));
    } catch (e) {
      client.setQueryData(aiSettingsQuery.queryKey, before);
      throw e;
    }
  };
}

const isAiError = (error: unknown): error is AiError =>
  typeof error === "object" && error !== null && "kind" in error;

/** What happened and what the user can do about it */
export function aiErrorMessage(error: unknown): string {
  if (!isAiError(error))
    return "Something went wrong. See the log for details.";
  switch (error.kind) {
    case "NoProvider":
      return "The place this model runs is not set up anymore. Pick another model.";
    case "KeyMissing":
      return "There is no key for this provider. Add one in Settings, under Models.";
    case "KeyRefused":
      return "The provider did not accept the key. Check it in Settings, under Models.";
    case "LoggedOut":
      return "You are logged out. Log in again in Settings.";
    case "Unreachable":
      return "No answer from the model. Check your connection, or that it is running.";
    case "Busy":
      return "The provider has too much to do right now. Try again in a moment.";
    case "RateLimited":
      return error.retry_after_secs
        ? `Too many requests. Try again in ${error.retry_after_secs} seconds.`
        : "Too many requests. Try again in a moment.";
    case "OutOfCredits":
      return "There are no credits left at this provider.";
    case "PlanUsedUp":
      return "The usage of your ChatGPT plan is used up for now.";
    case "PlanNotEligible":
      return "Your ChatGPT plan or the permission you gave does not include use by other apps.";
    case "OtherProvider":
      return "Another provider worked on this chat before. Agree below first that this one gets all of it.";
    case "ModelNotFound":
      return "The provider does not have this model anymore. Pick another one.";
    case "NotLocal":
      return "This model would run in the cloud of Ollama, not on this device. Pick another one.";
    case "ContextFull":
      return "This chat got too long for the model. Start a new one.";
    case "CutOff":
      return "The answer got too long and was cut off.";
    case "Declined":
      return "The model declined to answer this.";
    case "Provider":
      return error.message
        ? `The provider reports: ${error.message}`
        : `The provider reports an error${error.status ? ` (${error.status})` : ""}.`;
    case "BadAnswer":
      return "The model sent something unexpected. Try again.";
    case "LiteRtMissing":
      return "LiteRT-LM is not installed. Settings, under Models, says how.";
    case "LiteRtFailed":
      return "LiteRT-LM did not start. Another model may need less memory.";
    case "InvalidUrl":
      return "This is not the address of a server. It needs https, only a server in your own network can do without.";
    case "Browser":
      return "Could not open your browser. See the log for details.";
    case "BrowserTimeout":
      return "The browser did not come back in time. Try again.";
    case "Cancelled":
      return "Cancelled.";
    case "Stopped":
      return "Stopped.";
    case "Interrupted":
      return "The app was closed before this was done.";
    case "TooManySteps":
      return "Stopped after many steps. Continue if it is still on the right track.";
    case "ChatNotFound":
      return "This chat does not exist anymore.";
    case "ChatBusy":
      return "The chat is still working. Stop it first.";
    case "NothingToDecide":
      return "This was decided already.";
    case "Keyring":
      return "Could not access the keyring of your system.";
    case "Database":
      return "Could not access the local database. See the log for details.";
  }
}

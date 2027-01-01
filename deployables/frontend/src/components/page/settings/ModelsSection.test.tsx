import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  commands,
  type AiSettings,
  type Model,
  type Provider,
} from "@/bindings";
import ModelsSection from "./ModelsSection";

vi.mock("@/bindings", () => ({
  commands: {
    aiProviders: vi.fn(),
    aiSettings: vi.fn(),
    aiModels: vi.fn(),
    aiSaveProvider: vi.fn(),
    aiDeleteProvider: vi.fn(),
    aiSaveSettings: vi.fn(),
  },
}));

const ok = <T,>(data: T) => ({ status: "ok", data }) as const;
const ANTHROPIC: Provider = {
  id: "Anthropic",
  kind: "Anthropic",
  name: "Anthropic",
  base_url: null,
  has_key: true,
  local: false,
};
const MODELS: Model[] = [
  "claude-haiku-5-5",
  "claude-sonnet-5-6",
  "claude-opus-5-6",
].map((id) => ({
  id,
  name: id,
  tools: true,
  efforts: ["Low", "High"],
}));
const SLIDER: AiSettings = {
  stops: MODELS.slice(0, 2).map(({ id }) => ({
    provider: "Anthropic",
    model: id,
    name: id,
    effort: null,
    color: "#5f9e94",
  })),
  start: 0,
};

const show = (providers: Provider[], settings: AiSettings) => {
  vi.mocked(commands.aiProviders).mockResolvedValue(ok(providers));
  vi.mocked(commands.aiSettings).mockResolvedValue(ok(settings));
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <ModelsSection />
    </QueryClientProvider>,
  );
};

beforeEach(() => {
  vi.mocked(commands.aiModels).mockResolvedValue(ok(MODELS));
  vi.mocked(commands.aiSaveSettings).mockResolvedValue(ok(null));
});
afterEach(cleanup);

it("saves a key, forgets it, checks it and fills the slider", async () => {
  const user = userEvent.setup();
  const { container } = show([], { stops: [], start: 0 });
  vi.mocked(commands.aiSaveProvider).mockImplementation(async () => {
    vi.mocked(commands.aiProviders).mockResolvedValue(ok([ANTHROPIC]));
    return ok(ANTHROPIC);
  });

  await user.click(await screen.findByRole("button", { name: /Anthropic/ }));
  screen.getByRole("dialog", { name: "Add Anthropic" });
  const field = screen.getByLabelText<HTMLInputElement>(/^Key/);
  expect(field.type).toBe("password");
  await user.type(field, "sk-secret");
  await user.click(screen.getByRole("button", { name: "Save" }));

  expect(await screen.findByText("Works, 3 models")).toBeTruthy();
  expect(commands.aiSaveProvider).toHaveBeenCalledExactlyOnceWith({
    id: null,
    kind: "Anthropic",
    name: "Anthropic",
    base_url: null,
    key: "sk-secret",
  });
  await screen.findByText("3 stops");
  expect(vi.mocked(commands.aiSaveSettings).mock.calls[0][0].start).toBe(1);

  await user.click(screen.getByRole("button", { name: "Change key" }));
  expect(screen.getByLabelText<HTMLInputElement>(/^New key/).value).toBe("");
  expect(container.innerHTML).not.toContain("sk-secret");
});

it("saves every change of the slider, and takes it back if that fails", async () => {
  const user = userEvent.setup();
  show([ANTHROPIC], SLIDER);
  const last = () => vi.mocked(commands.aiSaveSettings).mock.lastCall?.[0];
  const slider = await screen.findByRole("slider", { name: "Stop" });
  expect(slider.getAttribute("aria-valuetext")).toBe("claude-haiku-5-5, start");

  fireEvent.change(slider, { target: { value: "1" } });
  await user.click(
    screen.getByRole("button", { name: "Start new chats here" }),
  );
  expect(last()).toEqual({ ...SLIDER, start: 1 });
  screen.getByRole("button", { name: "New chats start here" });

  // another model starts with an effort it has
  await user.click(
    await screen.findByRole("button", { name: "claude-opus-5-6" }),
  );
  await waitFor(() =>
    expect(last()?.stops[1]).toMatchObject({
      model: "claude-opus-5-6",
      effort: "High",
    }),
  );
  await user.click(await screen.findByRole("button", { name: "low" }));
  await waitFor(() => expect(last()?.stops[1].effort).toBe("Low"));

  vi.mocked(commands.aiSaveSettings).mockResolvedValue({
    status: "error",
    error: { kind: "Database" },
  });
  await user.click(screen.getByRole("button", { name: "Add a stop" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /local database/,
  );
  await screen.findByText("2 stops");
});

it("filters configured providers and clears the key when going back", async () => {
  const user = userEvent.setup();
  show([ANTHROPIC], SLIDER);
  const add = await screen.findByRole("button", { name: "Add provider" });
  await user.click(add);
  expect(screen.queryByRole("button", { name: /Anthropic/ })).toBeNull();
  await user.click(screen.getByRole("button", { name: /OpenAI, API key/ }));
  await user.type(screen.getByLabelText(/^Key/), "temporary");
  await user.click(screen.getByRole("button", { name: "Back to providers" }));
  await user.click(screen.getByRole("button", { name: /Google/ }));
  expect(screen.getByLabelText<HTMLInputElement>(/^Key/).value).toBe("");
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).toBeNull();
  await waitFor(() => expect(document.activeElement).toBe(add));
});

it("names the provider and affected stops before removal", async () => {
  const user = userEvent.setup();
  show([ANTHROPIC], SLIDER);
  await user.click(
    await screen.findByRole("button", { name: "Remove Anthropic" }),
  );
  const dialog = screen.getByRole("dialog", { name: "Remove Anthropic?" });
  expect(dialog.textContent).toContain("2 stops");
  await user.click(screen.getByRole("button", { name: "Cancel" }));
  expect(commands.aiDeleteProvider).not.toHaveBeenCalled();
});

import { Activity } from "react";
import { expect, it, vi } from "vitest";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { commands, type Model, type ModelStop } from "@/bindings";
import { useNavigationStore } from "@/lib/NavigationStore";
import ModelGauge from "./ModelGauge";

vi.mock("@/bindings", () => ({
  commands: { aiSettings: vi.fn(), aiProviders: vi.fn(), aiModels: vi.fn() },
}));
// jsdom has none
vi.stubGlobal(
  "ResizeObserver",
  class {
    observe() {}
    unobserve() {}
    disconnect() {}
  },
);

const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const stop = (model: string): ModelStop => ({
  provider: "Anthropic",
  model,
  name: model,
  effort: null,
  color: "#4c8fbd",
});
const model = (id: string, tools: boolean): Model => ({
  id,
  name: id,
  tools,
  efforts: ["Low", "Medium", "High"],
});

function Page() {
  const settings = useNavigationStore((it) => it.settings);
  return (
    <Activity mode={settings ? "hidden" : "visible"}>
      <ModelGauge />
    </Activity>
  );
}

it("moves over the default stops, or over the efforts of one model", async () => {
  vi.mocked(commands.aiSettings).mockResolvedValue(
    ok({
      stops: [stop("Haiku"), { ...stop("Opus"), effort: "High" as const }],
      start: 0,
    }),
  );
  vi.mocked(commands.aiProviders).mockResolvedValue(
    ok([
      {
        id: "Anthropic",
        kind: "Anthropic" as const,
        name: "Anthropic",
        base_url: null,
        has_key: true,
        local: false,
      },
    ]),
  );
  vi.mocked(commands.aiModels).mockResolvedValue(
    ok([model("Sonnet", true), model("Talker", false)]),
  );
  useNavigationStore.setState({ chat: { id: null } });
  render(
    <QueryClientProvider client={new QueryClient()}>
      <Page />
    </QueryClientProvider>,
  );
  const button = (name: string | RegExp) =>
    screen.getByRole("button", { name });
  const slider = (name: string) => screen.getByRole("slider", { name });

  fireEvent.click(await screen.findByRole("button", { name: "Model: Haiku" }));
  fireEvent.change(slider("Stop"), { target: { value: "1" } });
  expect(slider("Stop").getAttribute("aria-valuetext")).toBe("Opus, high");

  const picker = button("Opus, high");
  expect(screen.queryByText(/Default/)).toBeNull();
  fireEvent.click(within(picker).getByText("Opus"));
  expect(picker.getAttribute("aria-expanded")).toBe("true");
  fireEvent.click(await screen.findByRole("button", { name: "Sonnet" }));
  expect(screen.queryByText("Talker")).toBeNull();
  expect(slider("Effort").getAttribute("aria-valuetext")).toBe(
    "Sonnet, medium",
  );
  fireEvent.change(slider("Effort"), { target: { value: "2" } });
  expect(button("Model: Sonnet, high")).toBeTruthy();

  const single = button("Sonnet, high");
  expect(single.firstElementChild?.textContent).toBe("Sonnet");
  fireEvent.click(within(single).getByText("high"));
  expect(single.getAttribute("aria-expanded")).toBe("true");
  fireEvent.click(single);

  fireEvent.click(button("Back to the default"));
  expect(slider("Stop").getAttribute("aria-valuetext")).toBe("Haiku");

  // the app freezes what is behind the settings, the card would stay in front of them
  fireEvent.click(button("Settings"));
  expect(useNavigationStore.getState().settings).toBe("models");
  expect(screen.queryByRole("slider", { hidden: true })).toBeNull();
});

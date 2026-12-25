// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from "vitest";
import { followTheme, useThemeStore } from "./theme";

const appWindow = vi.hoisted(() => ({
  setTheme: vi.fn(async () => {}),
  theme: vi.fn(async () => "dark"),
  onThemeChanged: vi.fn(async () => () => {}),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => appWindow,
}));

const isDark = () => document.documentElement.classList.contains("dark");

beforeEach(() => {
  window.matchMedia = vi.fn().mockReturnValue({ matches: false });
  useThemeStore.setState({ theme: "system" });
});

it("follows the system until a theme is picked", async () => {
  const stop = followTheme();
  await vi.waitFor(() => expect(isDark()).toBe(true));
  expect(appWindow.setTheme).toHaveBeenLastCalledWith(null);

  useThemeStore.getState().setTheme("light");
  expect(isDark()).toBe(false);
  expect(appWindow.setTheme).toHaveBeenLastCalledWith("light");
  stop();
});

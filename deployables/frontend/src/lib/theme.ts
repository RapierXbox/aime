import { getCurrentWindow } from "@tauri-apps/api/window";
import { create } from "zustand";
import { persist } from "zustand/middleware";

export type Theme = "system" | "light" | "dark";

export const useThemeStore = create<{
  theme: Theme;
  setTheme: (theme: Theme) => void;
}>()(
  persist((set) => ({ theme: "system", setTheme: (theme) => set({ theme }) }), {
    name: "theme",
  }),
);

const paint = (dark: boolean) =>
  document.documentElement.classList.toggle("dark", dark);

/** before the first render, so a dark app does not flash white */
export function paintTheme() {
  const { theme } = useThemeStore.getState();
  paint(
    theme === "dark" ||
      (theme === "system" &&
        window.matchMedia?.("(prefers-color-scheme: dark)").matches),
  );
}

/** keeps page and window frame on the chosen theme, returns the cleanup */
export function followTheme(): () => void {
  const appWindow = getCurrentWindow();

  const apply = async () => {
    const { theme } = useThemeStore.getState();
    paintTheme();
    // null hands the window back to the system
    await appWindow.setTheme(theme === "system" ? null : theme);
    // the webview can lag behind the system, the window knows better
    if (theme === "system") {
      const system = await appWindow.theme();
      if (system && useThemeStore.getState().theme === "system")
        paint(system === "dark");
    }
  };

  void apply();
  const unsubscribe = useThemeStore.subscribe(() => void apply());
  const unlisten = appWindow.onThemeChanged(({ payload }) => {
    if (useThemeStore.getState().theme === "system") paint(payload === "dark");
  });

  return () => {
    unsubscribe();
    void unlisten.then((f) => f());
  };
}

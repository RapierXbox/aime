// Dev window next to the app: menu Dev > Dev Window, open from the start with `task dev:mock`. Not part of the production build.
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { getCurrentWindow, Window } from "@tauri-apps/api/window";
import "../index.css";
import { DevTools } from "./DevTools";

const dark = window.matchMedia("(prefers-color-scheme: dark)");
const applyTheme = () =>
  document.documentElement.classList.toggle("dark", dark.matches);
applyTheme();
dark.addEventListener("change", applyTheme);

// close together with the app, otherwise this window keeps the process alive
void Window.getByLabel("main").then((main) =>
  main?.once("tauri://destroyed", () => void getCurrentWindow().destroy()),
);

const queryClient = new QueryClient({
  defaultOptions: { queries: { retry: false } },
});

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <DevTools />
    </QueryClientProvider>
  </StrictMode>,
);

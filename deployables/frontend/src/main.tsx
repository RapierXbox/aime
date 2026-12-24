import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import App from "./App.tsx";
import { TooltipProvider } from "./components/ui/tooltip.tsx";
import { SidebarProvider } from "./components/ui/sidebar.tsx";

if (import.meta.env.DEV)
  void import("./devtools/appSync").then((it) => it.followDevTools());

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <TooltipProvider>
      <SidebarProvider>
        <App />
      </SidebarProvider>
    </TooltipProvider>
  </StrictMode>,
);

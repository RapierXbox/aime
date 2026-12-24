import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, configure, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { commands } from "@/bindings";
import { useNavigationStore } from "@/lib/NavigationStore";
import { SidebarProvider } from "@/components/ui/sidebar";
import { AppSidebar } from "./AppSidebar";

vi.mock("@/bindings", () => ({ commands: { emailListAccounts: vi.fn() } }));
vi.mock("@/components/SidebarUser", () => ({ SidebarUser: () => null }));
vi.stubGlobal("matchMedia", () => ({
  matches: false,
  addEventListener() {},
  removeEventListener() {},
}));

// generous, the first render is slow on a busy machine
configure({ asyncUtilTimeout: 4000 });

const show = () =>
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SidebarProvider>
        <AppSidebar />
      </SidebarProvider>
    </QueryClientProvider>,
  );

describe("AppSidebar", () => {
  afterEach(cleanup);

  it("leads to the account settings while there is no account", async () => {
    vi.mocked(commands.emailListAccounts).mockResolvedValue({ status: "ok", data: [] });
    show();
    fireEvent.click(await screen.findByRole("button", { name: "Add account" }));
    expect(useNavigationStore.getState().settings).toBe("account");
  });

  it("says when the accounts cannot be loaded", async () => {
    vi.mocked(commands.emailListAccounts).mockResolvedValue({ status: "error", error: "KeyringLoadError" });
    show();
    expect((await screen.findByRole("alert")).textContent).toContain("Could not load");
  });
});

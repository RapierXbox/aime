import { afterEach, describe, expect, it, vi } from "vitest";
import {
  cleanup,
  configure,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { commands } from "@/bindings";
import { SidebarProvider } from "@/components/ui/sidebar";
import { useNavigationStore } from "@/lib/NavigationStore";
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

  it("is not blank without an account and leaves adding one to the welcome screen", async () => {
    vi.mocked(commands.emailListAccounts).mockResolvedValue({ status: "ok", data: [] });
    show();
    await screen.findByText("No mail account yet");
    expect(screen.queryByRole("button", { name: "Add account" })).toBeNull();
  });

  it("keeps an account without a login and leads to signing in again", async () => {
    vi.mocked(commands.emailListAccounts).mockResolvedValue({
      status: "ok",
      data: [{ id: "1", name: "a@x.de", signed_out: true }],
    });
    show();
    fireEvent.click(await screen.findByRole("button", { name: /sign in again/ }));
    expect(useNavigationStore.getState().settings).toBe("account");
    expect(screen.getByText("a@x.de")).toBeTruthy();
  });

  it("says when the accounts cannot be loaded", async () => {
    vi.mocked(commands.emailListAccounts).mockResolvedValue({ status: "error", error: "KeyringLoadError" });
    show();
    expect((await screen.findByRole("alert")).textContent).toContain("Could not load");
  });
});

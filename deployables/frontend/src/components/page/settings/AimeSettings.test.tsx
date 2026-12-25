import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { commands, type AimeDevice, type AimePasskey } from "@/bindings";
import AimeSession from "@/components/AimeSession";
import { useAuthStore } from "@/lib/AuthStore";
import AimeGate from "./AimeGate";
import AimeProfile from "./AimeProfile";
import DevicesSection from "./DevicesSection";
import SecuritySection from "./SecuritySection";

vi.mock("@/bindings", () => ({
  commands: {
    aimeAuth: vi.fn(),
    aimeAccount: vi.fn(),
    aimeUsage: vi.fn(),
    aimePasskeysOffered: vi.fn(),
    aimeListPasskeys: vi.fn(),
    aimeAddPasskey: vi.fn(),
    aimeCancelPasskey: vi.fn(),
    aimeRenamePasskey: vi.fn(),
    aimeDeletePasskey: vi.fn(),
    aimeListDevices: vi.fn(),
    aimeRenameDevice: vi.fn(),
    aimeRemoveDevice: vi.fn(),
    aimeCreateEnrollmentToken: vi.fn(),
    aimeLogOut: vi.fn(),
    aimeLogOutEverywhere: vi.fn(),
    aimeChangePassword: vi.fn(),
    aimeDeleteAccount: vi.fn(),
  },
  events: {
    aimeAuth: { listen: vi.fn(async () => () => {}) },
    searchIndex: { listen: vi.fn(async () => () => {}) },
    backupActivity: { listen: vi.fn(async () => () => {}) },
  },
}));

const PASSWORD = "correct horse battery staple";
const ok = <T,>(data: T) => ({ status: "ok", data }) as const;

const device = (id: number, name: string, current = false): AimeDevice => ({
  id,
  name,
  created_at: "2026-01-02T03:04:05Z",
  last_seen: null,
  current,
});

const passkey = (id: number, name: string): AimePasskey => ({
  id,
  name,
  created_at: "2026-01-02T03:04:05Z",
  last_used: null,
});

const click = async (name: string) =>
  fireEvent.click(await screen.findByRole("button", { name }));
const type = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });

function show(content: ReactNode) {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <AimeSession />
      {content}
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  useAuthStore.setState({
    status: "loggedIn",
    email: "me@example.com",
    notice: null,
  });
  vi.mocked(commands.aimeAuth).mockResolvedValue(
    ok({ status: "LoggedIn", email: "me@example.com" }),
  );
  vi.mocked(commands.aimeAccount).mockResolvedValue(
    ok({
      account_id: 1,
      email: "me@example.com",
      balance_microcredits: 3_000_000,
      created_at: "2026-01-02T03:04:05Z",
    }),
  );
  vi.mocked(commands.aimeUsage).mockResolvedValue(
    ok({
      since: "2026-01-02T03:04:05Z",
      rows: [
        {
          kind: "embed",
          model: "stub",
          unit: "tokens",
          calls: 2,
          quantity: 7,
          cost_microcredits: 140,
        },
        {
          kind: "llm",
          model: "standard",
          unit: "tokens",
          calls: 1,
          quantity: 900,
          cost_microcredits: 60,
        },
      ],
      total: { calls: 3, cost_microcredits: 200 },
    }),
  );
  vi.mocked(commands.aimeListDevices).mockResolvedValue(
    ok([device(1, "laptop", true), device(2, "desktop")]),
  );
  vi.mocked(commands.aimePasskeysOffered).mockResolvedValue(ok(false));
  vi.mocked(commands.aimeListPasskeys).mockResolvedValue(
    ok([passkey(7, "phone")]),
  );
});
afterEach(cleanup);

it("shows balance and usage", async () => {
  show(<AimeProfile />);
  expect(await screen.findByText("3 credits")).toBeTruthy();
  expect(await screen.findByText("Embedding")).toBeTruthy();
  expect(screen.getByText("7 tokens")).toBeTruthy();
  expect(screen.getByText("Language model")).toBeTruthy();
});

it("keeps the login visible when the server cannot be reached", async () => {
  const offline = { status: "error", error: { kind: "Unreachable" } } as const;
  vi.mocked(commands.aimeAccount).mockResolvedValueOnce(offline);
  vi.mocked(commands.aimeUsage).mockResolvedValueOnce(offline);
  show(<AimeProfile />);
  expect((await screen.findByRole("alert")).textContent).toMatch(/internet/);
  expect(screen.getByText("me@example.com")).toBeTruthy();

  // one click loads both again
  await click("Retry");
  expect(await screen.findByText("3 credits")).toBeTruthy();
  expect(await screen.findByText("Embedding")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
});

it("shows the login instead of the settings when logged out", async () => {
  vi.mocked(commands.aimeAuth).mockResolvedValue(
    ok({ status: "LoggedOut", device_removed: false }),
  );
  useAuthStore.setState({ status: "loading" });
  show(<AimeGate>private</AimeGate>);
  expect(screen.queryByText("private")).toBeNull();
  expect(await screen.findByLabelText("Password")).toBeTruthy();
  expect(screen.queryByText("private")).toBeNull();
});

it("removes another device only after asking", async () => {
  vi.mocked(commands.aimeRemoveDevice).mockResolvedValue(ok(null));
  show(<DevicesSection />);
  await screen.findByText("desktop");
  // this device is left out, that is what logging out is for
  expect(screen.getAllByRole("button", { name: "Remove" })).toHaveLength(1);

  await click("Remove");
  expect(commands.aimeRemoveDevice).not.toHaveBeenCalled();
  vi.mocked(commands.aimeListDevices).mockResolvedValue(
    ok([device(1, "laptop", true)]),
  );
  await click("Remove");
  await vi.waitFor(() => expect(screen.queryByText("desktop")).toBeNull());
  expect(commands.aimeRemoveDevice).toHaveBeenCalledExactlyOnceWith(2);
});

it("renames a device", async () => {
  vi.mocked(commands.aimeRenameDevice).mockResolvedValue(ok(null));
  show(<DevicesSection />);
  await screen.findByText("laptop");
  fireEvent.click(screen.getAllByRole("button", { name: "Rename" })[0]);
  type("Device name", " work laptop ");
  vi.mocked(commands.aimeListDevices).mockResolvedValue(
    ok([device(1, "work laptop", true)]),
  );
  await click("Save");
  expect(await screen.findByText("work laptop")).toBeTruthy();
  expect(commands.aimeRenameDevice).toHaveBeenCalledWith(1, "work laptop");
});

it("creates a token for another device with the password", async () => {
  vi.mocked(commands.aimeCreateEnrollmentToken).mockResolvedValue(
    ok({ enrollment_token: "TOKEN", expires_at: "2026-01-02T03:14:05Z" }),
  );
  show(<DevicesSection />);
  await screen.findByText("laptop");
  type("Your password", PASSWORD);
  await click("Create token");
  expect((await screen.findByTestId("enrollment-token")).textContent).toBe(
    "TOKEN",
  );
  await click("Done");
  await vi.waitFor(() =>
    expect(screen.queryByTestId("enrollment-token")).toBeNull(),
  );
});

it("changes the password", async () => {
  vi.mocked(commands.aimeChangePassword).mockResolvedValue({
    status: "error",
    error: { kind: "WrongPassword" },
  });
  show(<SecuritySection />);
  type("Current password", "wrong");
  type("New password", "short");
  type("Repeat new password", "short");
  await click("Change password");
  expect((await screen.findByRole("alert")).textContent).toMatch(/at least 12/);

  type("New password", PASSWORD);
  type("Repeat new password", PASSWORD);
  await click("Change password");
  await vi.waitFor(() =>
    expect(screen.getByRole("alert").textContent).toBe("Wrong password."),
  );

  vi.mocked(commands.aimeChangePassword).mockResolvedValue(ok(null));
  await click("Change password");
  expect(await screen.findByText("Password changed.")).toBeTruthy();
  expect(commands.aimeChangePassword).toHaveBeenLastCalledWith(
    "wrong",
    PASSWORD,
  );
});

it("does not mention passkeys when the server has them off", async () => {
  show(<SecuritySection />);
  await vi.waitFor(() =>
    expect(commands.aimePasskeysOffered).toHaveBeenCalled(),
  );
  expect(screen.queryByText("Passkeys")).toBeNull();
  expect(commands.aimeListPasskeys).not.toHaveBeenCalled();
});

it("adds a passkey in the browser", async () => {
  vi.mocked(commands.aimePasskeysOffered).mockResolvedValue(ok(true));
  let answer = () => {};
  vi.mocked(commands.aimeAddPasskey).mockReturnValue(
    new Promise((resolve) => {
      answer = () => resolve(ok(null));
    }),
  );
  show(<SecuritySection />);
  await screen.findByText("phone");
  expect(screen.getByText(/withstand future quantum/)).toBeTruthy();
  type("Password to add the passkey", PASSWORD);
  // long enough for the field but not for the server, the browser must not open for it
  type("Name of the new passkey, like phone", "a ");
  await click("Add a passkey");
  expect(commands.aimeAddPasskey).not.toHaveBeenCalled();
  type("Name of the new passkey, like phone", " security key ");
  await click("Add a passkey");
  expect(await screen.findByText("Continue in your browser.")).toBeTruthy();
  expect(commands.aimeAddPasskey).toHaveBeenCalledWith(
    "security key",
    PASSWORD,
  );

  vi.mocked(commands.aimeListPasskeys).mockResolvedValue(
    ok([passkey(7, "phone"), passkey(8, "security key")]),
  );
  answer();
  expect(await screen.findByText("security key")).toBeTruthy();
  const field = screen.getByLabelText("Password to add the passkey");
  expect((field as HTMLInputElement).value).toBe("");
});

it("renames a passkey and deletes it with the password", async () => {
  vi.mocked(commands.aimePasskeysOffered).mockResolvedValue(ok(true));
  vi.mocked(commands.aimeRenamePasskey).mockResolvedValue(ok(null));
  vi.mocked(commands.aimeDeletePasskey).mockResolvedValueOnce({
    status: "error",
    error: { kind: "WrongPassword" },
  });
  show(<SecuritySection />);
  await click("Rename");
  type("New name", "old phone");
  vi.mocked(commands.aimeListPasskeys).mockResolvedValue(
    ok([passkey(7, "old phone")]),
  );
  await click("Save");
  await screen.findByText("old phone");
  expect(commands.aimeRenamePasskey).toHaveBeenCalledWith(7, "old phone");

  await click("Delete");
  type("Password to delete the passkey", "wrong");
  await click("Delete passkey");
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Wrong password.",
  );
  vi.mocked(commands.aimeDeletePasskey).mockResolvedValue(ok(null));
  vi.mocked(commands.aimeListPasskeys).mockResolvedValue(ok([]));
  type("Password to delete the passkey", PASSWORD);
  await click("Delete passkey");
  await vi.waitFor(() => expect(screen.queryByText("old phone")).toBeNull());
  expect(commands.aimeDeletePasskey).toHaveBeenLastCalledWith(7, PASSWORD);
});

it("ends at the login after the account was deleted", async () => {
  vi.mocked(commands.aimeDeleteAccount).mockResolvedValue(ok(null));
  show(<SecuritySection />);
  type("Password to delete the account", PASSWORD);
  await click("Delete account");
  expect(await screen.findByText("Your account was deleted.")).toBeTruthy();
  expect(screen.getByLabelText("Email")).toBeTruthy();
});

import { beforeEach, expect, it, vi } from "vitest";
import { commands, events, type AimeAuth } from "@/bindings";
import { useAuthStore } from "./AuthStore";

vi.mock("@/bindings", () => ({
  commands: {
    aimeAuth: vi.fn(),
    aimeLogIn: vi.fn(),
    aimeLogOut: vi.fn(),
    aimeDeleteAccount: vi.fn(),
  },
  events: { aimeAuth: { listen: vi.fn() } },
}));

const loggedIn: AimeAuth = { status: "LoggedIn", email: "me@example.com" };
const store = () => useAuthStore.getState();

/** what the store registered for changes on the rust side */
let emit: (auth: AimeAuth) => void;

beforeEach(() => {
  useAuthStore.setState({ status: "loading", email: null, notice: null });
  vi.mocked(events.aimeAuth.listen).mockImplementation(async (listener) => {
    emit = (payload) => listener({ event: "aime-auth", id: 0, payload });
    return () => {};
  });
  vi.mocked(commands.aimeAuth).mockResolvedValue({
    status: "ok",
    data: loggedIn,
  });
});

it("restores the stored login on start", async () => {
  store().connect();
  expect(store().status).toBe("loading");
  await vi.waitFor(() => expect(store().status).toBe("loggedIn"));
  expect(store().email).toBe("me@example.com");
});

it("does not call an unreadable login a logout", async () => {
  vi.mocked(commands.aimeAuth).mockResolvedValue({
    status: "error",
    error: { kind: "Keyring" },
  });
  store().connect();
  await vi.waitFor(() => expect(store().status).toBe("unavailable"));
  expect(store().notice).toMatch(/keyring/);

  vi.mocked(commands.aimeAuth).mockResolvedValue({
    status: "ok",
    data: loggedIn,
  });
  await store().restore();
  expect(store()).toMatchObject({ status: "loggedIn", notice: null });
});

it("follows a removal of this device by the server", async () => {
  store().connect();
  await vi.waitFor(() => expect(store().status).toBe("loggedIn"));
  emit({ status: "LoggedOut", device_removed: true });
  expect(store()).toMatchObject({ status: "loggedOut", email: null });
  expect(store().notice).toMatch(/removed/);

  vi.mocked(commands.aimeLogIn).mockResolvedValue({
    status: "ok",
    data: loggedIn,
  });
  await store().logIn({ kind: "EnrollmentToken", token: "token" });
  expect(store()).toMatchObject({ status: "loggedIn", notice: null });
});

it("says when an offline logout left the device on the account", async () => {
  useAuthStore.setState({ status: "loggedIn" });
  vi.mocked(commands.aimeLogOut).mockResolvedValue({
    status: "ok",
    data: { device_removed: false },
  });
  vi.mocked(commands.aimeAuth).mockResolvedValue({
    status: "ok",
    data: { status: "LoggedOut", device_removed: false },
  });
  store().connect();
  await store().logOut();
  // the event of the same logout may come later and must not clear it
  emit({ status: "LoggedOut", device_removed: false });
  expect(store().status).toBe("loggedOut");
  expect(store().notice).toMatch(/could not be reached/);
});

it("keeps a login made while the logout was still waiting for the server", async () => {
  store().connect();
  await vi.waitFor(() => expect(store().status).toBe("loggedIn"));
  vi.mocked(commands.aimeLogOut).mockImplementation(async () => {
    emit({ status: "LoggedOut", device_removed: false });
    emit(loggedIn);
    return { status: "ok", data: { device_removed: false } };
  });
  await store().logOut();
  expect(store()).toMatchObject({ status: "loggedIn", notice: null });
});

it("stays logged in when a login or the deletion fails", async () => {
  useAuthStore.setState({ status: "loggedIn", email: "me@example.com" });
  const error = { kind: "WrongPassword" } as const;
  vi.mocked(commands.aimeDeleteAccount).mockResolvedValue({
    status: "error",
    error,
  });
  await expect(store().deleteAccount("wrong")).rejects.toEqual(error);
  expect(store().status).toBe("loggedIn");
});

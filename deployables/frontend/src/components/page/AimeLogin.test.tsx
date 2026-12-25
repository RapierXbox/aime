import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { commands, type AimeError } from "@/bindings";
import { useAuthStore } from "@/lib/AuthStore";
import AimeLogin from "./AimeLogin";

vi.mock("@/bindings", () => ({
  commands: {
    aimeSignUp: vi.fn(),
    aimeLogIn: vi.fn(),
    aimePasskeysOffered: vi.fn(),
    aimeCancelPasskey: vi.fn(),
  },
  events: {},
}));

const PASSWORD = "correct horse battery staple";

const fail = (error: AimeError) => ({ status: "error", error }) as const;
const type = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
const click = (name: string) =>
  fireEvent.click(screen.getByRole("button", { name }));
const alertText = async () => (await screen.findByRole("alert")).textContent;

const show = () =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <AimeLogin />
    </QueryClientProvider>,
  );

beforeEach(() => {
  vi.clearAllMocks();
  useAuthStore.setState({ status: "loggedOut", email: null, notice: null });
  vi.mocked(commands.aimeLogIn).mockResolvedValue({
    status: "ok",
    data: { status: "LoggedIn", email: "me@example.com" },
  });
  vi.mocked(commands.aimeSignUp).mockResolvedValue({
    status: "ok",
    data: null,
  });
  vi.mocked(commands.aimePasskeysOffered).mockResolvedValue({
    status: "ok",
    data: false,
  });
  show();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

it("logs in and shows that it is working", async () => {
  let answer = () => {};
  vi.mocked(commands.aimeLogIn).mockReturnValue(
    new Promise((resolve) => {
      answer = () =>
        resolve({
          status: "ok",
          data: { status: "LoggedIn", email: "me@example.com" },
        });
    }),
  );
  type("Email", "me@example.com");
  type("Password", PASSWORD);
  click("Log in");

  const button = await screen.findByRole("button", { name: "Logging in…" });
  expect((button as HTMLButtonElement).disabled).toBe(true);
  answer();
  await vi.waitFor(() =>
    expect(useAuthStore.getState().status).toBe("loggedIn"),
  );
  expect(commands.aimeLogIn).toHaveBeenCalledExactlyOnceWith({
    kind: "Password",
    email: "me@example.com",
    password: PASSWORD,
  });
});

it("tells a wrong password from an unreachable server", async () => {
  type("Email", "me@example.com");
  type("Password", "wrong");
  vi.mocked(commands.aimeLogIn).mockResolvedValue(
    fail({ kind: "WrongPassword" }),
  );
  click("Log in");
  expect(await alertText()).toBe("Wrong email or password.");

  vi.mocked(commands.aimeLogIn).mockResolvedValue(
    fail({ kind: "Unreachable" }),
  );
  click("Log in");
  await vi.waitFor(async () => expect(await alertText()).toMatch(/internet/));
});

it("tries even when the browser believes to be offline", async () => {
  const online = vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
  type("Email", "me@example.com");
  type("Password", PASSWORD);
  click("Log in");
  await vi.waitFor(() => expect(commands.aimeLogIn).toHaveBeenCalled());
  online.mockRestore();
});

it("blocks another try until the rate limit is over", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  vi.mocked(commands.aimeLogIn).mockResolvedValue(
    fail({ kind: "RateLimited", retry_after_secs: 3 }),
  );
  type("Email", "me@example.com");
  type("Password", PASSWORD);
  click("Log in");
  expect(await alertText()).toMatch(/Try again in 3s/);
  const button = () =>
    screen.getByRole("button", { name: "Log in" }) as HTMLButtonElement;
  expect(button().disabled).toBe(true);

  // every second renders and starts the next timer
  const nextSecond = () => act(() => vi.advanceTimersByTimeAsync(1000));
  await nextSecond();
  expect(await alertText()).toMatch(/Try again in 2s/);
  await nextSecond();
  await nextSecond();
  expect(button().disabled).toBe(false);
  expect(await alertText()).toMatch(/now/);
});

it("checks a new password before it creates the account", async () => {
  click("Create account");
  type("Email", "me@example.com");
  type("Password", "short");
  type("Repeat password", "short");
  click("Create account");
  expect(await alertText()).toMatch(/at least 12/);

  type("Password", PASSWORD);
  click("Create account");
  expect(await alertText()).toMatch(/not the same/);
  expect(commands.aimeSignUp).not.toHaveBeenCalled();

  type("Repeat password", PASSWORD);
  click("Create account");
  await vi.waitFor(() =>
    expect(useAuthStore.getState().status).toBe("loggedIn"),
  );
  expect(commands.aimeSignUp).toHaveBeenCalledOnce();
});

it("only logs in again when the login after a sign up failed", async () => {
  click("Create account");
  type("Email", "me@example.com");
  type("Password", PASSWORD);
  type("Repeat password", PASSWORD);
  vi.mocked(commands.aimeLogIn).mockResolvedValueOnce(
    fail({ kind: "Unreachable" }),
  );
  click("Create account");
  expect(await alertText()).toMatch(/internet/);

  click("Log in");
  await vi.waitFor(() =>
    expect(useAuthStore.getState().status).toBe("loggedIn"),
  );
  expect(commands.aimeSignUp).toHaveBeenCalledOnce();
});

it("logs in with a token of another device", async () => {
  click("Login with a token");
  type("Token", "ABC");
  click("Log in");
  await vi.waitFor(() =>
    expect(commands.aimeLogIn).toHaveBeenCalledWith({
      kind: "EnrollmentToken",
      token: "ABC",
    }),
  );
});

it("offers a passkey only if the server does", async () => {
  await vi.waitFor(() =>
    expect(commands.aimePasskeysOffered).toHaveBeenCalled(),
  );
  await act(async () => {});
  expect(screen.queryByRole("button", { name: /passkey/ })).toBeNull();
});

it("waits for the browser and can be cancelled", async () => {
  cleanup();
  vi.mocked(commands.aimePasskeysOffered).mockResolvedValue({
    status: "ok",
    data: true,
  });
  let end: (error: AimeError) => void = () => {};
  vi.mocked(commands.aimeLogIn).mockReturnValueOnce(
    new Promise((resolve) => {
      end = (error) => resolve(fail(error));
    }),
  );
  show();
  // no email or password needed
  await screen.findByRole("button", { name: "Log in with a passkey" });
  click("Log in with a passkey");
  expect((await screen.findByRole("status")).textContent).toMatch(/browser/);
  const logIn = screen.getByRole("button", { name: "Log in" });
  expect((logIn as HTMLButtonElement).disabled).toBe(true);

  click("Cancel");
  expect(commands.aimeCancelPasskey).toHaveBeenCalledOnce();
  end({ kind: "Cancelled" });
  expect(await alertText()).toBe("Cancelled.");

  click("Log in with a passkey");
  await vi.waitFor(() =>
    expect(useAuthStore.getState().status).toBe("loggedIn"),
  );
  expect(commands.aimeLogIn).toHaveBeenLastCalledWith({ kind: "Passkey" });
});

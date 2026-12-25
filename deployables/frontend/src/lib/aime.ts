import { queryOptions } from "@tanstack/react-query";
import { commands, type AimeError } from "@/bindings";
import { unwrap } from "./drafts";
import { qk } from "./queryKeys";

/** checked by the server too, here only to say it before the request */
export const MIN_PASSWORD_LENGTH = 12;

/** the server counts characters, not utf-16 units */
export const isPasswordLongEnough = (password: string) =>
  [...password].length >= MIN_PASSWORD_LENGTH;

function isAimeError(error: unknown): error is AimeError {
  return typeof error === "object" && error !== null && "kind" in error;
}

/** seconds the server asked to wait, null if waiting is not the problem */
export function retryAfterSecs(error: unknown): number | null {
  return isAimeError(error) && "retry_after_secs" in error
    ? error.retry_after_secs
    : null;
}

/** `waitSecs` is what is left of the time the server asked to wait */
export function aimeErrorMessage(
  error: unknown,
  waitSecs = 0,
  wrongPassword = "Wrong password.",
): string {
  if (!isAimeError(error))
    return "Something went wrong. See the log for details.";
  const retry =
    waitSecs > 0 ? `Try again in ${waitSecs}s.` : "You can try again now.";

  switch (error.kind) {
    case "LoggedOut":
      return "You are logged out. Log in again to continue.";
    case "AlreadyLoggedIn":
      return "This device is already logged in.";
    case "Unreachable":
      return "Cannot reach the aime server. Check your internet connection.";
    case "WrongPassword":
      return wrongPassword;
    case "InvalidEnrollmentToken":
      return "This token is wrong, expired or already used. Create a new one.";
    case "PasskeyRefused":
      return "The server did not accept this passkey. Try another one or log in with your password.";
    case "Browser":
      return "Could not open your browser. See the log for details.";
    case "BrowserTimeout":
      return "The browser did not come back in time. Try again.";
    case "Cancelled":
      return "Cancelled.";
    case "EmailTaken":
      return "There already is an account with this email. Log in instead.";
    case "UnknownDevice":
      return "This device is not on your account anymore.";
    case "RateLimited":
      return `Too many attempts. ${retry}`;
    case "Busy":
      return `The aime server is busy. ${retry}`;
    case "Rejected":
      return `The server rejected this: ${error.message}.`;
    case "Server":
      return `The aime server has a problem (HTTP ${error.status}). Try again later.`;
    case "BadResponse":
      return "The aime server sent an unexpected answer. The app may be outdated.";
    case "Keyring":
      return "Could not access the keyring of this system, where the login is kept.";
    case "OutOfCredits":
      return "You have no credits left.";
    case "SearchOff":
      return "The search is turned off. Turn it on in the settings.";
    case "Database":
      return "Could not read the mail on this device. See the log for details.";
  }
}

// the cached state on the server changes without telling us, so always refetch on mount.
// networkMode: the default waits forever when offline instead of failing
const live = { staleTime: 0, retry: false, networkMode: "always" } as const;

export const USAGE_DAYS = 30;

export const aimeQueries = {
  account: queryOptions({
    queryKey: qk.aimeAccount,
    queryFn: () => unwrap(commands.aimeAccount()),
    ...live,
  }),
  usage: queryOptions({
    queryKey: qk.aimeUsage,
    queryFn: () => unwrap(commands.aimeUsage(USAGE_DAYS)),
    ...live,
  }),
  /** the server has passkeys turned off by default */
  passkeysOffered: queryOptions({
    queryKey: qk.aimePasskeysOffered,
    queryFn: () => unwrap(commands.aimePasskeysOffered()),
    ...live,
  }),
  passkeys: queryOptions({
    queryKey: qk.aimePasskeys,
    queryFn: () => unwrap(commands.aimeListPasskeys()),
    ...live,
  }),
  devices: queryOptions({
    queryKey: qk.aimeDevices,
    queryFn: () => unwrap(commands.aimeListDevices()),
    ...live,
  }),
};

const MICROCREDITS_PER_CREDIT = 1_000_000;

export const formatCredits = (microcredits: number) =>
  new Intl.NumberFormat(undefined, { maximumFractionDigits: 6 }).format(
    microcredits / MICROCREDITS_PER_CREDIT,
  );
